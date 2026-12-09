//! Cover Art Archive client (plan §7.4): cover images by release /
//! release-group MBID. CAA is not part of the MusicBrainz web API.

use super::providers::{ProviderError, RateLimiter};
use super::USER_AGENT;

pub const CAA_BASE: &str = "https://coverartarchive.org";
/// CAA images: 20 s timeout, 5 MB cap, jpeg/png/webp only (plan §7.4).
pub const CAA_MAX_BYTES: usize = 5 * 1024 * 1024;
/// 1000 ms between requests to Cover Art Archive (plan §7.5).
pub const CAA_INTERVAL_MS: u64 = 1000;

pub struct CoverArtArchiveClient {
    http: reqwest::Client,
    limiter: RateLimiter,
}

impl CoverArtArchiveClient {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            limiter: RateLimiter::new(std::time::Duration::from_millis(CAA_INTERVAL_MS)),
        }
    }

    /// Checks Cover Art Archive for the cover. A 404 is not an error — just
    /// no cover (plan §7.4). Lookup key: release-group MBID (AcoustID result).
    pub async fn fetch_cover(&self, rg_mbid: Option<&str>) -> Result<Option<Vec<u8>>, ProviderError> {
        for url in cover_urls(rg_mbid) {
            self.limiter.wait().await;
            // Request logging for debugging (plan §7.4; no personal data).
            tracing::info!(url = %url, "caa: запрос");
            let started = std::time::Instant::now();
            let resp = match self
                .http
                .get(&url)
                .header(reqwest::header::USER_AGENT, USER_AGENT)
                .send()
                .await
            {
                Ok(resp) => resp,
                Err(e) => {
                    tracing::warn!(url = %url, "caa: запрос не удался: {e}");
                    return Err(ProviderError::Transient(format!("caa: {e}")));
                }
            };

            let status = resp.status();
            let mime = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let content_length = resp.content_length();

            if status == reqwest::StatusCode::NOT_FOUND {
                tracing::info!(
                    url = %url,
                    status = %status,
                    elapsed_ms = started.elapsed().as_millis(),
                    "caa: ответ"
                );
                continue;
            }
            if !status.is_success() {
                tracing::warn!(
                    url = %url,
                    status = %status,
                    elapsed_ms = started.elapsed().as_millis(),
                    "caa: ответ"
                );
                return Err(ProviderError::Transient(format!("caa: HTTP {status}")));
            }

            if !matches!(mime.as_str(), "image/jpeg" | "image/png" | "image/webp") {
                tracing::info!(
                    url = %url,
                    status = %status,
                    mime = %mime,
                    elapsed_ms = started.elapsed().as_millis(),
                    "caa: ответ, MIME не подходит"
                );
                continue;
            }

            let bytes = resp
                .bytes()
                .await
                .map_err(|e| ProviderError::Transient(format!("caa: {e}")))?;
            if bytes.len() > CAA_MAX_BYTES {
                tracing::info!(
                    url = %url,
                    bytes = bytes.len(),
                    elapsed_ms = started.elapsed().as_millis(),
                    "caa: ответ, файл больше {CAA_MAX_BYTES} байт"
                );
                continue;
            }
            // Header check through imagesize (plan §7.4).
            if imagesize::blob_size(&bytes).is_err() {
                tracing::info!(
                    url = %url,
                    bytes = bytes.len(),
                    elapsed_ms = started.elapsed().as_millis(),
                    "caa: ответ, битый заголовок изображения"
                );
                continue;
            }
            tracing::info!(
                url = %url,
                status = %status,
                mime = %mime,
                content_length,
                bytes = bytes.len(),
                elapsed_ms = started.elapsed().as_millis(),
                "caa: ответ"
            );
            return Ok(Some(bytes.to_vec()));
        }
        Ok(None)
    }
}

/// Candidate URLs: release-group front cover (the main path for AcoustID
/// results).
fn cover_urls(rg_mbid: Option<&str>) -> Vec<String> {
    rg_mbid
        .map(|m| vec![format!("{CAA_BASE}/release-group/{m}/front-500")])
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_url_uses_release_group() {
        let urls = cover_urls(Some("rg-1"));
        assert_eq!(urls, vec![format!("{CAA_BASE}/release-group/rg-1/front-500")]);
    }

    #[test]
    fn cover_url_without_mbid_is_empty() {
        assert!(cover_urls(None).is_empty());
    }
}
