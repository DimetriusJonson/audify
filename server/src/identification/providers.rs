//! The provider abstraction and the rate limiter (plan §7.1, §7.5).

use std::time::{Duration, Instant};

use async_trait::async_trait;
use thiserror::Error;
use tokio::sync::Mutex;

use crate::db::DbPool;
use crate::models::MetadataCandidate;

/// Everything the lookup needs about one track.
#[derive(Debug, Clone)]
pub struct LookupRequest {
    pub fingerprint_b64: String,
    pub duration_s: u32,
    pub missing: Vec<crate::identification::merge::MissingField>,
    pub existing: super::merge::ExistingTags,
}

/// What the providers found for one track. Cached as JSON, hence serde.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct LookupResult {
    pub candidate: MetadataCandidate,
    pub acoustid_id: Option<String>,
    /// AcoustID match score (0..1); always taken from the AcoustID response.
    pub score: Option<f64>,
    /// `acoustid|manual` (`musicbrainz` only exists on historical rows).
    pub source: String,
    /// True when a Cover Art Archive image was found for the release.
    #[serde(default)]
    pub cover_available: bool,
}

#[derive(Debug, Error)]
pub enum ProviderError {
    /// The API key was rejected (401/403): stop the job, do not retry.
    #[error("неверный ключ AcoustID")]
    InvalidKey,
    /// Rate-limited; the limiter already waited out `Retry-After`.
    #[error("лимит запросов: {0}")]
    RateLimited(String),
    /// Any other transient failure (network, 5xx, bad JSON).
    #[error("{0}")]
    Transient(String),
}

impl ProviderError {
    pub fn is_invalid_key(&self) -> bool {
        matches!(self, ProviderError::InvalidKey)
    }
}

#[async_trait]
pub trait MetadataProvider: Send + Sync {
    async fn lookup(&self, req: &LookupRequest) -> Result<Option<LookupResult>, ProviderError>;
}

/// A provider that returns a canned candidate (plan §7.1, for tests).
pub struct MockProvider {
    pub result: Option<LookupResult>,
    pub error: Option<ProviderError>,
}

impl MockProvider {
    pub fn new(result: Option<LookupResult>) -> Self {
        Self { result, error: None }
    }
    pub fn failing(error: ProviderError) -> Self {
        Self { result: None, error: Some(error) }
    }
}

#[async_trait]
impl MetadataProvider for MockProvider {
    async fn lookup(&self, _req: &LookupRequest) -> Result<Option<LookupResult>, ProviderError> {
        if let Some(e) = &self.error {
            return Err(ProviderError::Transient(e.to_string()));
        }
        Ok(self.result.clone())
    }
}

/// Serializes one request at a time with a minimum interval between them
/// (plan §7.5): AcoustID 400 ms, Cover Art Archive 1000 ms.
#[derive(Clone)]
pub struct RateLimiter {
    min_interval: Duration,
    next_at: std::sync::Arc<Mutex<Instant>>,
}

impl RateLimiter {
    pub fn new(min_interval: Duration) -> Self {
        Self { min_interval, next_at: std::sync::Arc::new(Mutex::new(Instant::now())) }
    }

    /// Sleeps until the slot is free, then moves `next_at` forward.
    pub async fn wait(&self) {
        let mut next = self.next_at.lock().await;
        let now = Instant::now();
        if now < *next {
            tokio::time::sleep(*next - now).await;
        }
        *next = Instant::now() + self.min_interval;
    }

    /// Records an external cooldown (`Retry-After`): the next `wait` will not
    /// start before `until`.
    pub async fn cool_down(&self, until: Duration) {
        let mut next = self.next_at.lock().await;
        let candidate = Instant::now() + until;
        if candidate > *next {
            *next = candidate;
        }
    }
}

/// Clears expired cache rows; called opportunistically by the manager.
pub async fn purge_expired_cache(pool: &DbPool) -> Result<(), crate::error::AppError> {
    let now = crate::models::now_rfc3339();
    sqlx::query("DELETE FROM metadata_cache WHERE expires_at IS NOT NULL AND expires_at < ?")
        .bind(&now)
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn limiter_enforces_min_interval() {
        let limiter = RateLimiter::new(Duration::from_millis(400));
        let start = Instant::now();
        limiter.wait().await;
        limiter.wait().await;
        let elapsed = start.elapsed();
        assert!(elapsed >= Duration::from_millis(400), "elapsed: {elapsed:?}");
        assert!(elapsed < Duration::from_millis(5000));
    }

    #[tokio::test]
    async fn cool_down_delays_next_slot() {
        let limiter = RateLimiter::new(Duration::from_millis(1));
        limiter.cool_down(Duration::from_millis(300)).await;
        let start = Instant::now();
        limiter.wait().await;
        assert!(start.elapsed() >= Duration::from_millis(299));
    }
}
