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
    error: Option<String>,
    #[serde(default)]
    results: Vec<AcoustIdResult>,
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
            .await
            .map_err(|e| ProviderError::Transient(format!("acoustid: {e}")))?;

        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(ProviderError::InvalidKey);
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            let retry = resp
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(5);
            self.limiter.cool_down(std::time::Duration::from_secs(retry)).await;
            return Err(ProviderError::RateLimited(format!("Retry-After: {retry}s")));
        }
        if !status.is_success() {
            return Err(ProviderError::Transient(format!("acoustid: HTTP {status}")));
        }

        let body: AcoustIdResponse = resp
            .json()
            .await
            .map_err(|e| ProviderError::Transient(format!("acoustid: битый JSON: {e}")))?;

        if body.status != "ok" {
            // An explicit API error (invalid key, bad fingerprint, …).
            let msg = body.error.unwrap_or_else(|| body.status.clone());
            if msg.to_lowercase().contains("key") || msg.to_lowercase().contains("no results") {
                return Err(ProviderError::InvalidKey);
            }
            return Err(ProviderError::Transient(format!("acoustid: {msg}")));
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
