use crate::{db::DbPool, error::AppError, models::now_rfc3339};

/// Records one listen: bumps the counter, refreshes `last_played_at` and appends to
/// the history. `playlist_id` names the playlist the track was played from, when the
/// player got the queue from one. A missing track is a 404, everything else is one
/// small transaction.
pub async fn mark_played(
    pool: &DbPool,
    track_id: i64,
    playlist_id: Option<i64>,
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

    sqlx::query("INSERT INTO play_history (track_id, playlist_id, played_at) VALUES (?, ?, ?)")
        .bind(track_id)
        .bind(playlist_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(())
}
