use chrono::{Datelike, Timelike};

use crate::{db::DbPool, error::AppError, models::now_rfc3339};

/// Optional context of one listen (plan: local time-of-day personalization).
#[derive(Debug, Clone, Default)]
pub struct PlayContext {
    /// Which smart playlist the queue came from (`smart_key`).
    pub smart_key: Option<String>,
    /// Where the play originated: album|artist|playlist|smart|library|home.
    pub source: Option<String>,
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

    // Local-time context for the smart playlists; computed on the server clock.
    let local = chrono::Local::now();
    let hour = local.hour();
    let weekday = local.weekday().num_days_from_monday();
    let bucket = match hour {
        5..=10 => "morning",
        11..=16 => "day",
        17..=21 => "evening",
        _ => "night",
    };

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
