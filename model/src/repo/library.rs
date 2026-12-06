use sqlx::Row;

use crate::{
    db::DbPool,
    error::AppError,
    models::{
        AlbumSummary, AlbumWithArtist, ArtistDetail, ArtistSummary, ArtistWithCounts,
        SearchResults, TRACK_VIEW_COLUMNS, TRACK_VIEW_FROM, TrackPage, TrackView,
    },
};

/// Escapes a user query into a safe FTS5 `MATCH` expression: every token becomes a
/// double-quoted phrase, so quotes and operators in the input can never break the
/// query syntax. Tokens are AND-ed together.
pub fn build_fts_query(q: &str) -> String {
    q.split_whitespace()
        .map(|token| format!("\"{}\"", token.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

pub async fn search(pool: &DbPool, q: &str, limit: i64) -> Result<SearchResults, AppError> {
    let q = q.trim();
    if q.is_empty() {
        return Ok(SearchResults {
            tracks: vec![],
            artists: vec![],
            albums: vec![],
            playlists: vec![],
        });
    }

    let like = format!("%{q}%");
    let per_group = limit.max(1);

    let match_expr = build_fts_query(q);
    let tracks: Vec<TrackView> = if match_expr.is_empty() {
        vec![]
    } else {
        let sql = format!(
            "SELECT {TRACK_VIEW_COLUMNS} {TRACK_VIEW_FROM} \
             JOIN tracks_fts ON tracks_fts.rowid = t.id \
             WHERE tracks_fts MATCH ? ORDER BY bm25(tracks_fts) LIMIT ?"
        );
        sqlx::query_as(crate::sqlsafe::safe(sql))
            .bind(&match_expr)
            .bind(per_group)
            .fetch_all(pool)
            .await?
    };

    let artists: Vec<ArtistSummary> = sqlx::query_as(
        "SELECT id, name, genre FROM artists WHERE name LIKE ? ORDER BY name LIMIT ?",
    )
    .bind(&like)
    .bind(per_group)
    .fetch_all(pool)
    .await?;

    let albums: Vec<AlbumSummary> = sqlx::query_as(
        "SELECT al.id AS id, al.artist_id AS artist_id, ar.name AS artist_name, \
         al.title AS title, al.year AS year \
         FROM albums al JOIN artists ar ON ar.id = al.artist_id \
         WHERE al.title LIKE ? ORDER BY al.title LIMIT ?",
    )
    .bind(&like)
    .bind(per_group)
    .fetch_all(pool)
    .await?;

    let playlists = super::playlists::search(pool, q, per_group).await?;

    Ok(SearchResults { tracks, artists, albums, playlists })
}

/// Recently played tracks first, then tracks added in the last 30 days, deduplicated,
/// capped at `limit`. Two small queries instead of one UNION keep the ordering
/// deterministic and the SQL readable.
pub async fn recent(pool: &DbPool, limit: i64) -> Result<Vec<TrackView>, AppError> {
    let limit = limit.clamp(1, 100);

    let played: Vec<TrackView> = sqlx::query_as(crate::sqlsafe::safe(format!(
        "SELECT {TRACK_VIEW_COLUMNS} {TRACK_VIEW_FROM} \
         JOIN play_history ph ON ph.track_id = t.id \
         ORDER BY ph.played_at DESC, ph.id DESC LIMIT ?"
    )))
    .bind(limit)
    .fetch_all(pool)
    .await?;

    if played.len() as i64 >= limit {
        return Ok(played);
    }

    let fresh: Vec<TrackView> = sqlx::query_as(crate::sqlsafe::safe(format!(
        "SELECT {TRACK_VIEW_COLUMNS} {TRACK_VIEW_FROM} \
         WHERE t.added_at >= strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-30 days') \
         ORDER BY t.added_at DESC LIMIT ?"
    )))
    .bind(limit - played.len() as i64)
    .fetch_all(pool)
    .await?;

    let mut seen: Vec<i64> = played.iter().map(|t| t.id).collect();
    let mut out = played;
    for track in fresh {
        if !seen.contains(&track.id) {
            seen.push(track.id);
            out.push(track);
        }
    }

    Ok(out)
}

pub async fn list_tracks(pool: &DbPool, limit: i64, offset: i64) -> Result<TrackPage, AppError> {
    let limit = limit.clamp(1, 500);
    let offset = offset.max(0);

    let tracks: Vec<TrackView> = sqlx::query_as(crate::sqlsafe::safe(format!(
        "SELECT {TRACK_VIEW_COLUMNS} {TRACK_VIEW_FROM} ORDER BY t.added_at DESC, t.id DESC \
         LIMIT ? OFFSET ?"
    )))
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;

    let total: i64 = sqlx::query("SELECT COUNT(*) AS c FROM tracks")
        .fetch_one(pool)
        .await?
        .try_get("c")
        .unwrap_or(0);

    Ok(TrackPage { tracks, total })
}

pub async fn get_track(pool: &DbPool, id: i64) -> Result<crate::models::Track, AppError> {
    sqlx::query_as("SELECT * FROM tracks WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::not_found(format!("трек {id}")))
}

pub async fn list_artists(pool: &DbPool) -> Result<Vec<ArtistWithCounts>, AppError> {
    Ok(sqlx::query_as(
        "SELECT a.id AS id, a.name AS name, a.genre AS genre, a.bio AS bio, \
         a.image_path AS image_path, a.created_at AS created_at, \
         (SELECT COUNT(*) FROM tracks t WHERE t.artist_id = a.id) AS track_count, \
         (SELECT COUNT(*) FROM albums al WHERE al.artist_id = a.id) AS album_count \
         FROM artists a ORDER BY a.name COLLATE NOCASE",
    )
    .fetch_all(pool)
    .await?)
}

pub async fn get_artist(pool: &DbPool, id: i64) -> Result<ArtistDetail, AppError> {
    let artist: ArtistWithCounts = sqlx::query_as(
        "SELECT a.id AS id, a.name AS name, a.genre AS genre, a.bio AS bio, \
         a.image_path AS image_path, a.created_at AS created_at, \
         (SELECT COUNT(*) FROM tracks t WHERE t.artist_id = a.id) AS track_count, \
         (SELECT COUNT(*) FROM albums al WHERE al.artist_id = a.id) AS album_count \
         FROM artists a WHERE a.id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::not_found(format!("артист {id}")))?;

    let albums = artist_albums(pool, id).await?;
    let tracks = artist_tracks(pool, id).await?;

    Ok(ArtistDetail { artist, albums, tracks })
}

pub async fn artist_albums(
    pool: &DbPool,
    artist_id: i64,
) -> Result<Vec<AlbumWithArtist>, AppError> {
    Ok(sqlx::query_as(
        "SELECT al.id AS id, al.artist_id AS artist_id, ar.name AS artist_name, \
         al.title AS title, al.year AS year, al.genre AS genre, al.cover_path AS cover_path, \
         al.created_at AS created_at, \
         (SELECT COUNT(*) FROM tracks t WHERE t.album_id = al.id) AS track_count \
         FROM albums al JOIN artists ar ON ar.id = al.artist_id \
         WHERE al.artist_id = ? \
         ORDER BY al.year IS NULL, al.year DESC, al.title COLLATE NOCASE",
    )
    .bind(artist_id)
    .fetch_all(pool)
    .await?)
}

pub async fn artist_tracks(pool: &DbPool, artist_id: i64) -> Result<Vec<TrackView>, AppError> {
    Ok(sqlx::query_as(crate::sqlsafe::safe(format!(
        "SELECT {TRACK_VIEW_COLUMNS} {TRACK_VIEW_FROM} \
         WHERE t.artist_id = ? \
         ORDER BY al.year IS NULL, al.year, al.title COLLATE NOCASE, \
                  t.disc_no, t.track_no, t.title COLLATE NOCASE"
    )))
    .bind(artist_id)
    .fetch_all(pool)
    .await?)
}

pub async fn get_album(pool: &DbPool, id: i64) -> Result<crate::models::AlbumDetail, AppError> {
    let album: AlbumWithArtist = sqlx::query_as(
        "SELECT al.id AS id, al.artist_id AS artist_id, ar.name AS artist_name, \
         al.title AS title, al.year AS year, al.genre AS genre, al.cover_path AS cover_path, \
         al.created_at AS created_at, \
         (SELECT COUNT(*) FROM tracks t WHERE t.album_id = al.id) AS track_count \
         FROM albums al JOIN artists ar ON ar.id = al.artist_id WHERE al.id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::not_found(format!("альбом {id}")))?;

    let tracks = album_tracks(pool, id).await?;

    Ok(crate::models::AlbumDetail { album, tracks })
}

pub async fn album_tracks(pool: &DbPool, album_id: i64) -> Result<Vec<TrackView>, AppError> {
    Ok(sqlx::query_as(crate::sqlsafe::safe(format!(
        "SELECT {TRACK_VIEW_COLUMNS} {TRACK_VIEW_FROM} \
         WHERE t.album_id = ? ORDER BY t.disc_no, t.track_no, t.title COLLATE NOCASE"
    )))
    .bind(album_id)
    .fetch_all(pool)
    .await?)
}
