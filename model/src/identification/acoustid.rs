//! AcoustID client (plan §7.2): fingerprint lookup → best recording.

use serde::Deserialize;

use super::providers::{LookupRequest, LookupResult, ProviderError, RateLimiter};
use crate::models::MetadataCandidate;

pub const ACOUSTID_URL: &str = "https://api.acoustid.org/v2/lookup";
/// The web service caps at 3 req/s; 400 ms between requests stays under it.
pub const ACOUSTID_INTERVAL_MS: u64 = 400;

pub struct AcoustIdClient {
    http: reqwest::Client,
    limiter: RateLimiter,
}

#[derive(Debug, Deserialize)]
struct AcoustIdResponse {
    status: String,
    #[serde(default)]
    error: Option<AcoustIdError>,
    #[serde(default)]
    results: Vec<AcoustIdResult>,
}

/// The API reports errors as an object: `{"code": 4, "message": "invalid API key"}`.
/// (Code 4 = invalid API key, 9 = invalid/unsupported fingerprint.)
#[derive(Debug, Deserialize)]
struct AcoustIdError {
    #[serde(default)]
    code: u32,
    #[serde(default)]
    message: String,
}

impl AcoustIdError {
    fn is_key_error(&self) -> bool {
        self.code == 4 || self.message.to_lowercase().contains("key")
    }
}

#[derive(Debug, Deserialize)]
struct AcoustIdResult {
    id: String,
    #[serde(default)]
    score: f64,
    #[serde(default)]
    recordings: Vec<AcoustIdRecording>,
}

#[derive(Debug, Deserialize)]
struct AcoustIdRecording {
    id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    artists: Vec<AcoustIdArtist>,
    #[serde(default)]
    releasegroups: Vec<AcoustIdReleaseGroup>,
}

#[derive(Debug, Deserialize)]
struct AcoustIdArtist {
    id: Option<String>,
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AcoustIdReleaseGroup {
    id: Option<String>,
    #[serde(default)]
    title: Option<String>,
}

impl AcoustIdClient {
    pub fn new(http: reqwest::Client) -> Self {
        Self { http, limiter: RateLimiter::new(std::time::Duration::from_millis(ACOUSTID_INTERVAL_MS)) }
    }

    pub fn limiter(&self) -> &RateLimiter {
        &self.limiter
    }

    /// Looks the fingerprint up. `Ok(None)` means "no match" (empty results or
    /// a score below the caller's threshold is handled by `merge::decide`).
    pub async fn lookup(&self, key: &str, req: &LookupRequest) -> Result<Option<LookupResult>, ProviderError> {
        self.limiter.wait().await;

        // Request/response logging for debugging (the API key is never logged).
        tracing::info!(
            url = ACOUSTID_URL,
            duration_s = req.duration_s,
            meta = "recordings+releasegroups",
            "acoustid: запрос"
        );
        let started = std::time::Instant::now();
        let resp = self
            .http
            .post(ACOUSTID_URL)
            .form(&[
                ("client", key),
                ("duration", &req.duration_s.to_string()),
                ("fingerprint", &req.fingerprint_b64),
                ("meta", "recordings+releasegroups"),
            ])
            .send()
            .await;
        let resp = match resp {
            Ok(resp) => resp,
            Err(e) => {
                tracing::warn!("acoustid: запрос не удался: {e}");
                return Err(ProviderError::Transient(format!("acoustid: {e}")));
            }
        };

        let status = resp.status();
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok());
        let body_text = resp.text().await.unwrap_or_default();
        tracing::info!(
            status = %status,
            elapsed_ms = started.elapsed().as_millis(),
            body = %truncate_for_log(&body_text),
            "acoustid: ответ"
        );

        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(ProviderError::InvalidKey);
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            let retry = retry_after.unwrap_or(5);
            self.limiter.cool_down(std::time::Duration::from_secs(retry)).await;
            return Err(ProviderError::RateLimited(format!("Retry-After: {retry}s")));
        }
        let body: AcoustIdResponse = serde_json::from_str(&body_text).map_err(|e| {
            ProviderError::Transient(format!("acoustid: HTTP {status}: битый JSON: {e}"))
        })?;

        // An explicit API error (invalid key, bad fingerprint, …). AcoustID
        // signals an invalid key with HTTP 400 (not 401/403), so check the
        // body before treating the status as a generic failure.
        if body.status != "ok" || !status.is_success() {
            let err = body.error.unwrap_or(AcoustIdError { code: 0, message: body.status.clone() });
            if err.is_key_error() {
                return Err(ProviderError::InvalidKey);
            }
            return Err(ProviderError::Transient(format!(
                "acoustid: HTTP {status}: {} ({})",
                err.message, err.code
            )));
        }

        // Best score wins (plan §7.2).
        let best = body.results.iter().max_by(|a, b| a.score.total_cmp(&b.score));
        let Some(best) = best else {
            return Ok(None);
        };
        let Some(rec) = best.recordings.first() else {
            return Ok(None);
        };

        let artist = rec.artists.first();
        let rg = rec.releasegroups.first();

        Ok(Some(LookupResult {
            candidate: MetadataCandidate {
                title: rec.title.clone().filter(|s| !s.trim().is_empty()),
                artist: artist.and_then(|a| a.name.clone()).filter(|s| !s.trim().is_empty()),
                album: rg.and_then(|g| g.title.clone()).filter(|s| !s.trim().is_empty()),
                album_artist: None,
                year: None,
                genre: None,
                track_no: None,
                disc_no: None,
                acoustid_id: Some(best.id.clone()),
                recording_mbid: Some(rec.id.clone()),
                release_mbid: None,
                release_group_mbid: rg.and_then(|g| g.id.clone()),
                artist_mbid: artist.and_then(|a| a.id.clone()),
                cover_available: false,
            },
            acoustid_id: Some(best.id.clone()),
            score: Some(best.score),
            source: "acoustid".to_string(),
            cover_available: false,
        }))
    }
}

/// The first 500 characters of a provider body — enough for debugging, keeps
/// the log line readable (the response can carry dozens of recordings).
fn truncate_for_log(body: &str) -> String {
    const MAX: usize = 500;
    if body.chars().count() <= MAX {
        return body.to_string();
    }
    let mut out: String = body.chars().take(MAX).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_object_error_and_detects_invalid_key() {
        // The real AcoustID reply for a bad key: HTTP 400 with an error *object*.
        let body = r#"{"error": {"code": 4, "message": "invalid API key"}, "status": "error"}"#;
        let parsed: AcoustIdResponse = serde_json::from_str(body).unwrap();
        assert_eq!(parsed.status, "error");
        let err = parsed.error.unwrap();
        assert!(err.is_key_error());
    }

    #[test]
    fn ok_response_has_no_error() {
        let body = r#"{"status":"ok","results":[]}"#;
        let parsed: AcoustIdResponse = serde_json::from_str(body).unwrap();
        assert_eq!(parsed.status, "ok");
        assert!(parsed.error.is_none());
        assert!(parsed.results.is_empty());
    }

    #[test]
    fn non_key_error_is_not_a_key_error() {
        let body = r#"{"error": {"code": 9, "message": "invalid fingerprint"}, "status": "error"}"#;
        let parsed: AcoustIdResponse = serde_json::from_str(body).unwrap();
        assert!(!parsed.error.unwrap().is_key_error());
    }

    #[test]
    fn truncation_caps_at_500_chars() {
        let long = "x".repeat(600);
        let truncated = truncate_for_log(&long);
        assert_eq!(truncated.chars().count(), 501); // 500 + ellipsis
        assert!(truncated.ends_with('…'));
        assert_eq!(truncate_for_log("short"), "short");
    }
}
