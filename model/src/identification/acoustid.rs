//! AcoustID client (plan §7.2): fingerprint lookup → best recording.
//!
//! The web service returns `recordings` and `releasegroups` in *separate*
//! responses, so one lookup is two POSTs (`meta=recordings`,
//! `meta=releasegroups`) combined by [`combine`].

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
    #[serde(default)]
    releasegroups: Vec<AcoustIdReleaseGroup>,
}

#[derive(Debug, Deserialize)]
struct AcoustIdRecording {
    id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    artists: Vec<AcoustIdArtist>,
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
    #[serde(default)]
    artists: Vec<AcoustIdArtist>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

impl AcoustIdClient {
    pub fn new(http: reqwest::Client) -> Self {
        Self { http, limiter: RateLimiter::new(std::time::Duration::from_millis(ACOUSTID_INTERVAL_MS)) }
    }

    pub fn limiter(&self) -> &RateLimiter {
        &self.limiter
    }

    /// Looks the fingerprint up with two POSTs (`meta=recordings` and
    /// `meta=releasegroups`) and combines the answers. `Ok(None)` means
    /// "no match" (empty results are handled by `merge::decide`).
    pub async fn lookup(&self, key: &str, req: &LookupRequest) -> Result<Option<LookupResult>, ProviderError> {
        let recordings = self.post_meta(key, req, "recordings").await?;
        let releasegroups = self.post_meta(key, req, "releasegroups").await?;
        Ok(combine(&recordings, &releasegroups))
    }

    /// One lookup POST with a single `meta` value; logging and error handling
    /// live here so both lookups share them.
    async fn post_meta(
        &self,
        key: &str,
        req: &LookupRequest,
        meta: &str,
    ) -> Result<AcoustIdResponse, ProviderError> {
        self.limiter.wait().await;

        // Request/response logging for debugging (the API key is never logged).
        tracing::info!(
            url = ACOUSTID_URL,
            duration_s = req.duration_s,
            meta = meta,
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
                ("meta", meta),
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

        Ok(body)
    }
}

/// Best recording result + the release group of the *same* lookup id. The
/// two API answers are matched by `results[].id`.
fn combine(
    recordings: &AcoustIdResponse,
    releasegroups: &AcoustIdResponse,
) -> Option<LookupResult> {
    // Best score wins (plan §7.2).
    let best = recordings.results.iter().max_by(|a, b| a.score.total_cmp(&b.score))?;
    let rec = best.recordings.first()?;
    let group = releasegroups
        .results
        .iter()
        .find(|r| r.id == best.id)
        .and_then(|r| pick_release_group(&r.releasegroups));
    let artist = rec.artists.first();

    Some(LookupResult {
        candidate: MetadataCandidate {
            title: rec.title.clone().filter(|s| !s.trim().is_empty()),
            artist: artist.and_then(|a| a.name.clone()).filter(|s| !s.trim().is_empty()),
            album: group.and_then(|g| g.title.clone()).filter(|s| !s.trim().is_empty()),
            album_artist: group
                .and_then(|g| g.artists.first())
                .and_then(|a| a.name.clone())
                .filter(|s| !s.trim().is_empty()),
            year: None,
            genre: None,
            track_no: None,
            disc_no: None,
            acoustid_id: Some(best.id.clone()),
            recording_mbid: Some(rec.id.clone()),
            release_mbid: None,
            release_group_mbid: group.and_then(|g| g.id.clone()),
            artist_mbid: artist.and_then(|a| a.id.clone()),
            cover_available: false,
        },
        acoustid_id: Some(best.id.clone()),
        score: Some(best.score),
        source: "acoustid".to_string(),
        cover_available: false,
    })
}

/// Among several release groups prefer `Album`, then `EP`, then `Single`;
/// a missing `type` keeps the API order.
fn pick_release_group(groups: &[AcoustIdReleaseGroup]) -> Option<&AcoustIdReleaseGroup> {
    groups.iter().min_by_key(|g| match g.kind.as_deref() {
        Some("Album") => 0,
        Some("EP") => 1,
        Some("Single") => 2,
        _ => 3,
    })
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

    /// Real AcoustID answer for `meta=recordings` (fingerprint omitted).
    const RECORDINGS: &str = r#"{
      "results": [
        {
          "id": "b5d2637c-aab4-44df-ae18-e846c9af1a3d",
          "recordings": [
            {
              "artists": [
                {
                  "id": "9aa69733-db92-44b2-b1dc-76cc68b462cc",
                  "name": "Megaherz"
                }
              ],
              "duration": 274.6,
              "id": "0be4399f-d292-47c3-afbd-e1bfa3d4d356",
              "title": "Die Krone der Schöpfung: An ein Kind"
            }
          ],
          "score": 0.96640956
        }
      ],
      "status": "ok"
    }"#;

    /// Real AcoustID answer for `meta=releasegroups` (same fingerprint).
    const RELEASEGROUPS: &str = r#"{
      "results": [
        {
          "id": "b5d2637c-aab4-44df-ae18-e846c9af1a3d",
          "releasegroups": [
            {
              "artists": [
                {
                  "id": "9aa69733-db92-44b2-b1dc-76cc68b462cc",
                  "name": "Megaherz"
                }
              ],
              "id": "9c6b33b8-a76e-380b-ba42-f05789924846",
              "title": "Herzwerk",
              "type": "Album"
            }
          ],
          "score": 0.96640956
        }
      ],
      "status": "ok"
    }"#;

    fn fixture(body: &str) -> AcoustIdResponse {
        serde_json::from_str(body).unwrap()
    }

    #[test]
    fn combine_uses_real_response_fixtures() {
        let recs = fixture(RECORDINGS);
        let rgs = fixture(RELEASEGROUPS);
        let result = combine(&recs, &rgs).unwrap();

        assert_eq!(result.candidate.title.as_deref(), Some("Die Krone der Schöpfung: An ein Kind"));
        assert_eq!(result.candidate.artist.as_deref(), Some("Megaherz"));
        assert_eq!(result.candidate.album.as_deref(), Some("Herzwerk"));
        assert_eq!(result.candidate.album_artist.as_deref(), Some("Megaherz"));
        assert_eq!(result.candidate.recording_mbid.as_deref(), Some("0be4399f-d292-47c3-afbd-e1bfa3d4d356"));
        assert_eq!(result.candidate.release_group_mbid.as_deref(), Some("9c6b33b8-a76e-380b-ba42-f05789924846"));
        assert_eq!(result.candidate.artist_mbid.as_deref(), Some("9aa69733-db92-44b2-b1dc-76cc68b462cc"));
        assert_eq!(result.candidate.acoustid_id.as_deref(), Some("b5d2637c-aab4-44df-ae18-e846c9af1a3d"));
        assert_eq!(result.acoustid_id.as_deref(), Some("b5d2637c-aab4-44df-ae18-e846c9af1a3d"));
        assert_eq!(result.score, Some(0.96640956));
        assert_eq!(result.source, "acoustid");

        // Fields AcoustID does not provide must stay empty — this guards
        // against MusicBrainz enrichment sneaking back in.
        assert_eq!(result.candidate.release_mbid, None);
        assert_eq!(result.candidate.year, None);
        assert_eq!(result.candidate.genre, None);
        assert_eq!(result.candidate.track_no, None);
        assert_eq!(result.candidate.disc_no, None);
    }

    #[test]
    fn combine_without_release_group_artists_keeps_result() {
        let recs = fixture(RECORDINGS);
        let rgs = fixture(
            r#"{
              "results": [
                {
                  "id": "b5d2637c-aab4-44df-ae18-e846c9af1a3d",
                  "releasegroups": [
                    {"id": "9c6b33b8-a76e-380b-ba42-f05789924846", "title": "Herzwerk"}
                  ],
                  "score": 0.9
                }
              ],
              "status": "ok"
            }"#,
        );
        let result = combine(&recs, &rgs).unwrap();
        assert_eq!(result.candidate.album.as_deref(), Some("Herzwerk"));
        assert_eq!(result.candidate.album_artist, None);
        assert_eq!(result.candidate.release_group_mbid.as_deref(), Some("9c6b33b8-a76e-380b-ba42-f05789924846"));
    }

    #[test]
    fn combine_prefers_album_type_among_several_groups() {
        let recs = fixture(RECORDINGS);
        let rgs = fixture(
            r#"{
              "results": [
                {
                  "id": "b5d2637c-aab4-44df-ae18-e846c9af1a3d",
                  "releasegroups": [
                    {"id": "single-1", "title": "Single Track", "type": "Single"},
                    {"id": "album-1", "title": "Herzwerk", "type": "Album"},
                    {"id": "ep-1", "title": "EP Thing", "type": "EP"}
                  ],
                  "score": 0.9
                }
              ],
              "status": "ok"
            }"#,
        );
        let result = combine(&recs, &rgs).unwrap();
        assert_eq!(result.candidate.album.as_deref(), Some("Herzwerk"));
        assert_eq!(result.candidate.release_group_mbid.as_deref(), Some("album-1"));
    }

    #[test]
    fn combine_matches_release_group_by_lookup_id() {
        // The releasegroups answer carries a *different* result id: the
        // group must not leak into this candidate.
        let recs = fixture(RECORDINGS);
        let rgs = fixture(
            r#"{
              "results": [
                {
                  "id": "some-other-id",
                  "releasegroups": [{"id": "foreign-rg", "title": "Foreign", "type": "Album"}],
                  "score": 0.9
                }
              ],
              "status": "ok"
            }"#,
        );
        let result = combine(&recs, &rgs).unwrap();
        assert_eq!(result.candidate.album, None);
        assert_eq!(result.candidate.release_group_mbid, None);
    }

    #[test]
    fn combine_without_results_is_none() {
        let empty = fixture(r#"{"status":"ok","results":[]}"#);
        assert!(combine(&empty, &empty).is_none());
    }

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
