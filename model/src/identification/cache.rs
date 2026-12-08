//! `metadata_cache` (plan §4.3): provider responses are cached so the same
//! fingerprint in MP3/FLAC/M4A never hits the network twice.

use serde::de::DeserializeOwned;

use crate::db::DbPool;
use crate::models::now_rfc3339;

/// Reads a cached response for `(provider, key)` that has not expired yet.
pub async fn get<T: DeserializeOwned>(
    pool: &DbPool,
    provider: &str,
    key: &str,
) -> Result<Option<T>, crate::error::AppError> {
    let now = now_rfc3339();
    let row: Option<(String,)> = sqlx::query_as(
        r#"
        SELECT response FROM metadata_cache
        WHERE provider = ? AND cache_key = ?
          AND (expires_at IS NULL OR expires_at > ?)
        "#,
    )
    .bind(provider)
    .bind(key)
    .bind(&now)
    .fetch_optional(pool)
    .await?;

    let Some((response,)) = row else {
        return Ok(None);
    };
    Ok(serde_json::from_str(&response).ok())
}

/// Stores (or replaces) a cached response. `ttl_days = 0` disables expiry.
pub async fn put(
    pool: &DbPool,
    provider: &str,
    key: &str,
    value: &serde_json::Value,
    ttl_days: i64,
) -> Result<(), crate::error::AppError> {
    let now = now_rfc3339();
    let expires = if ttl_days > 0 {
        chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp() + ttl_days * 86400, 0)
            .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    } else {
        None
    };

    sqlx::query(
        r#"
        INSERT INTO metadata_cache (provider, cache_key, response, fetched_at, expires_at)
        VALUES (?, ?, ?, ?, ?)
        ON CONFLICT(provider, cache_key) DO UPDATE SET
          response = excluded.response,
          fetched_at = excluded.fetched_at,
          expires_at = excluded.expires_at
        "#,
    )
    .bind(provider)
    .bind(key)
    .bind(value.to_string())
    .bind(&now)
    .bind(expires)
    .execute(pool)
    .await?;
    Ok(())
}

/// Cache key for an AcoustID lookup: the fingerprint itself identifies the
/// audio; duration is metadata of the same file and part of the lookup input.
pub fn acoustid_key(fingerprint_hash: &str, duration_s: u32) -> String {
    format!("{fingerprint_hash}:{duration_s}")
}

/// Cache key for a MusicBrainz recording lookup.
pub fn musicbrainz_key(recording_mbid: &str) -> String {
    recording_mbid.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn roundtrip_and_expiry() {
        let pool = crate::db::create_temp_pool("cache-roundtrip").await;
        let value = serde_json::json!({"title": "Weightless"});
        put(&pool, "acoustid", "k1", &value, 30).await.unwrap();

        let got: Option<serde_json::Value> = get(&pool, "acoustid", "k1").await.unwrap();
        assert_eq!(got, Some(value));

        // Expired rows are invisible.
        let past = "2000-01-01T00:00:00.000Z";
        sqlx::query("UPDATE metadata_cache SET expires_at = ?")
            .bind(past)
            .execute(&pool)
            .await
            .unwrap();
        let got: Option<serde_json::Value> = get(&pool, "acoustid", "k1").await.unwrap();
        assert_eq!(got, None);
    }

    #[tokio::test]
    async fn purge_deletes_expired() {
        let pool = crate::db::create_temp_pool("cache-purge").await;
        let value = serde_json::json!({});
        put(&pool, "acoustid", "k1", &value, 0).await.unwrap();
        put(&pool, "acoustid", "k2", &value, 30).await.unwrap();
        sqlx::query("UPDATE metadata_cache SET expires_at = '2000-01-01T00:00:00.000Z' WHERE cache_key = 'k2'")
            .execute(&pool)
            .await
            .unwrap();

        super::super::providers::purge_expired_cache(&pool).await.unwrap();
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM metadata_cache")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 1);
    }
}
