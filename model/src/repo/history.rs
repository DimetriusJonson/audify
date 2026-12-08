use chrono::{Datelike, Timelike};

use crate::smart::context::TimeBucket;
use crate::{db::DbPool, error::AppError, models::now_rfc3339};

/// Optional context of one listen (plan: local time-of-day personalization).
#[derive(Debug, Clone, Default)]
pub struct PlayContext {
    /// Which smart playlist the queue came from (`smart_key`).
    pub smart_key: Option<String>,
    /// Where the play originated: album|artist|playlist|smart|library|home.
    pub source: Option<String>,
    /// The listener's local hour (0–23) and weekday (0 = Mon), taken from the
    /// device that played the track. Without them the server clock would be
    /// used, which drifts from the user when the server runs in another TZ
    /// (CODE_REVIEW №15).
    pub local_hour: Option<u8>,
    pub local_weekday: Option<u8>,
}

/// Records one listen: bumps the counter, refreshes `last_played_at` and appends to
/// the history with local-time context. `playlist_id` names the playlist the track
/// was played from, when the player got the queue from one. A missing track is a
/// 404, everything else is one small transaction.
pub async fn mark_played(
    pool: &DbPool,
    track_id: i64,
    playlist_id: Option<i64>,
    context: &PlayContext,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;

    let now = now_rfc3339();
    let result = sqlx::query(
        "UPDATE tracks SET play_count = play_count + 1, last_played_at = ? WHERE id = ?",
    )
    .bind(&now)
    .bind(track_id)
    .execute(&mut *tx)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::not_found(format!("трек {track_id}")));
    }

    // Local-time context for the smart playlists. Preferred source is the
    // listening device; the server clock is only the fallback. The bucket
    // comes from the single `TimeBucket` definition shared with generation
    // (CODE_REVIEW №15).
    let server_local = chrono::Local::now();
    let hour = context.local_hour.unwrap_or_else(|| server_local.hour() as u8).min(23);
    let weekday = context
        .local_weekday
        .unwrap_or_else(|| server_local.weekday().num_days_from_monday() as u8)
        .min(6);
    let bucket = TimeBucket::from_hour(hour).as_str();

    sqlx::query(
        "INSERT INTO play_history \
         (track_id, playlist_id, played_at, local_hour, local_weekday, time_bucket, smart_key, source) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(track_id)
    .bind(playlist_id)
    .bind(&now)
    .bind(hour as i64)
    .bind(weekday as i64)
    .bind(bucket)
    .bind(context.smart_key.as_deref())
    .bind(context.source.as_deref())
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}
