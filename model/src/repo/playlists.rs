use sqlx::Row;

use crate::{
    db::DbPool,
    error::AppError,
    models::{
        Playlist, PlaylistDetail, PlaylistSummary, TRACK_VIEW_COLUMNS, TRACK_VIEW_FROM, TrackView,
        now_rfc3339,
    },
};

const PLAYLIST_COLUMNS: &str = "p.id AS id, p.title AS title, p.genre AS genre, \
     p.description AS description, p.cover_path AS cover_path, \
     p.created_at AS created_at, p.updated_at AS updated_at";

const PLAYLIST_COUNT: &str =
    "(SELECT COUNT(*) FROM playlist_tracks pt WHERE pt.playlist_id = p.id) AS track_count";

pub async fn search(pool: &DbPool, q: &str, limit: i64) -> Result<Vec<PlaylistSummary>, AppError> {
    let like = format!("%{q}%");
    Ok(sqlx::query_as(crate::sqlsafe::safe(format!(
        "SELECT {PLAYLIST_COLUMNS}, {PLAYLIST_COUNT} FROM playlists p \
         WHERE p.title LIKE ? ORDER BY p.updated_at DESC LIMIT ?"
    )))
    .bind(like)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

pub async fn list(pool: &DbPool) -> Result<Vec<PlaylistSummary>, AppError> {
    Ok(sqlx::query_as(crate::sqlsafe::safe(format!(
        "SELECT {PLAYLIST_COLUMNS}, {PLAYLIST_COUNT} FROM playlists p ORDER BY p.updated_at DESC"
    )))
    .fetch_all(pool)
    .await?)
}

pub async fn get_summary(pool: &DbPool, id: i64) -> Result<PlaylistSummary, AppError> {
    sqlx::query_as(crate::sqlsafe::safe(format!(
        "SELECT {PLAYLIST_COLUMNS}, {PLAYLIST_COUNT} FROM playlists p WHERE p.id = ?"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::not_found(format!("плейлист {id}")))
}

pub async fn get(pool: &DbPool, id: i64) -> Result<Playlist, AppError> {
    sqlx::query_as("SELECT * FROM playlists WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::not_found(format!("плейлист {id}")))
}

pub async fn detail(pool: &DbPool, id: i64) -> Result<PlaylistDetail, AppError> {
    let playlist = get_summary(pool, id).await?;
    let tracks = tracks_of(pool, id).await?;
    Ok(PlaylistDetail { playlist, tracks })
}

pub async fn tracks_of(pool: &DbPool, playlist_id: i64) -> Result<Vec<TrackView>, AppError> {
    Ok(sqlx::query_as(crate::sqlsafe::safe(format!(
        "SELECT {TRACK_VIEW_COLUMNS} {TRACK_VIEW_FROM} \
         JOIN playlist_tracks pt ON pt.track_id = t.id \
         WHERE pt.playlist_id = ? ORDER BY pt.position"
    )))
    .bind(playlist_id)
    .fetch_all(pool)
    .await?)
}

pub async fn create(
    pool: &DbPool,
    title: &str,
    genre: Option<&str>,
    description: Option<&str>,
) -> Result<PlaylistSummary, AppError> {
    let title = title.trim();
    if title.is_empty() {
        return Err(AppError::invalid("название плейлиста не может быть пустым"));
    }

    let now = now_rfc3339();
    // `last_insert_rowid()` is connection-scoped: INSERT and the read share a tx.
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO playlists (title, genre, description, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(title)
    .bind(genre.map(str::trim).filter(|s| !s.is_empty()))
    .bind(description.map(str::trim).filter(|s| !s.is_empty()))
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let id: i64 = sqlx::query_scalar("SELECT last_insert_rowid()").fetch_one(&mut *tx).await?;
    tx.commit().await?;

    get_summary(pool, id).await
}

/// Patches the editable fields; `None` keeps the current value, an empty-after-trim
/// string clears it.
pub async fn update(
    pool: &DbPool,
    id: i64,
    title: Option<&str>,
    genre: Option<&str>,
    description: Option<&str>,
) -> Result<PlaylistSummary, AppError> {
    let current = get(pool, id).await?;

    let title = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or(current.title.clone());

    let genre = match genre {
        Some(g) => Some(g.trim().to_owned()).filter(|s| !s.is_empty()),
        None => current.genre.clone(),
    };
    let description = match description {
        Some(d) => Some(d.trim().to_owned()).filter(|s| !s.is_empty()),
        None => current.description.clone(),
    };

    sqlx::query(
        "UPDATE playlists SET title = ?, genre = ?, description = ?, updated_at = ? WHERE id = ?",
    )
    .bind(title)
    .bind(genre)
    .bind(description)
    .bind(now_rfc3339())
    .bind(id)
    .execute(pool)
    .await?;

    get_summary(pool, id).await
}

/// Deletes only the playlist row from its own table: track memberships cascade
/// away. Artists, albums, tracks and their files are never touched. Returns the
/// data-dir-relative path of the playlist's own cover (if any) so the caller
/// can remove that single file from disk.
pub async fn delete(pool: &DbPool, id: i64) -> Result<Vec<String>, AppError> {
    let cover: (Option<String>,) = sqlx::query_as("SELECT cover_path FROM playlists WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::not_found(format!("плейлист {id}")))?;

    let result = sqlx::query("DELETE FROM playlists WHERE id = ?").bind(id).execute(pool).await?;
    if result.rows_affected() == 0 {
        return Err(AppError::not_found(format!("плейлист {id}")));
    }
    Ok(cover.0.into_iter().collect())
}

pub async fn add_track(pool: &DbPool, playlist_id: i64, track_id: i64) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;

    let exists: Option<(i64,)> = sqlx::query_as("SELECT id FROM tracks WHERE id = ?")
        .bind(track_id)
        .fetch_optional(&mut *tx)
        .await?;
    if exists.is_none() {
        return Err(AppError::not_found(format!("трек {track_id}")));
    }

    let position: i64 = sqlx::query(
        "SELECT COALESCE(MAX(position), 0) + 1 AS p FROM playlist_tracks WHERE playlist_id = ?",
    )
    .bind(playlist_id)
    .fetch_one(&mut *tx)
    .await?
    .try_get("p")
    .unwrap_or(1);

    // Re-adding an existing track is a no-op, not an error: the UI can call this
    // after every click without checking state first.
    sqlx::query(
        "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position) VALUES (?, ?, ?)",
    )
    .bind(playlist_id)
    .bind(track_id)
    .bind(position)
    .execute(&mut *tx)
    .await?;

    // The touch must ride the same transaction: a second pooled connection would
    // wait on this transaction's write lock and deadlock until busy_timeout.
    sqlx::query("UPDATE playlists SET updated_at = ? WHERE id = ?")
        .bind(now_rfc3339())
        .bind(playlist_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(())
}

pub async fn remove_track(pool: &DbPool, playlist_id: i64, track_id: i64) -> Result<(), AppError> {
    sqlx::query("DELETE FROM playlist_tracks WHERE playlist_id = ? AND track_id = ?")
        .bind(playlist_id)
        .bind(track_id)
        .execute(pool)
        .await?;
    touch(pool, playlist_id).await?;
    Ok(())
}

/// Rewrites positions to 1..=n following the given order; ids missing from the
/// playlist keep their relative place at the end.
pub async fn reorder(
    pool: &DbPool,
    playlist_id: i64,
    track_ids: &[i64],
) -> Result<PlaylistDetail, AppError> {
    let mut tx = pool.begin().await?;

    for (index, track_id) in track_ids.iter().enumerate() {
        sqlx::query(
            "UPDATE playlist_tracks SET position = ? WHERE playlist_id = ? AND track_id = ?",
        )
        .bind(index as i64 + 1)
        .bind(playlist_id)
        .bind(*track_id)
        .execute(&mut *tx)
        .await?;
    }

    // Anything not mentioned keeps ordering after the moved ones.
    let rest: Vec<(i64,)> = sqlx::query_as(
        "SELECT track_id FROM playlist_tracks WHERE playlist_id = ? ORDER BY position",
    )
    .bind(playlist_id)
    .fetch_all(&mut *tx)
    .await?;

    let mut next = track_ids.len() as i64 + 1;
    for (track_id,) in rest {
        if !track_ids.contains(&track_id) {
            sqlx::query(
                "UPDATE playlist_tracks SET position = ? WHERE playlist_id = ? AND track_id = ?",
            )
            .bind(next)
            .bind(playlist_id)
            .bind(track_id)
            .execute(&mut *tx)
            .await?;
            next += 1;
        }
    }

    sqlx::query("UPDATE playlists SET updated_at = ? WHERE id = ?")
        .bind(now_rfc3339())
        .bind(playlist_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    detail(pool, playlist_id).await
}

async fn touch(pool: &DbPool, playlist_id: i64) -> Result<(), AppError> {
    sqlx::query("UPDATE playlists SET updated_at = ? WHERE id = ?")
        .bind(now_rfc3339())
        .bind(playlist_id)
        .execute(pool)
        .await?;
    Ok(())
}
