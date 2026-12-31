use sqlx::Row;

use crate::{
    db::DbPool,
    error::AppError,
    models::{
        AlbumSummary, AlbumWithArtist, ArtistDetail, ArtistSummary, ArtistWithCounts,
        PlaylistSummary, RecentItem, RecentPlayed, SearchResults, SmartRecent, TRACK_VIEW_COLUMNS,
        TRACK_VIEW_FROM, TrackPage, TrackView,
    },
};

/// Escapes a user query into a safe FTS5 `MATCH` expression: every token becomes a
/// double-quoted phrase with a trailing `*`, so quotes and operators in the input
/// can never break the query syntax. The `*` makes each token a prefix query —
/// typing a part of a title ("по…") still finds the track. Tokens are AND-ed
/// together. The same index powers artists and albums (migration 0018): the
/// unicode61 tokenizer folds the case of every character, unlike `LIKE`/`NOCASE`,
/// which only fold ASCII.
pub fn build_fts_query(q: &str) -> String {
    q.split_whitespace()
        .map(|token| format!("\"{}\"*", token.replace('"', "\"\"")))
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

    // Artists and albums go through FTS too (migration 0018): LIKE/NOCASE fold
    // the case of ASCII only, so «тараканы» never matched «Тараканы».
    let artists: Vec<ArtistSummary> = if match_expr.is_empty() {
        vec![]
    } else {
        sqlx::query_as(
            "SELECT ar.id AS id, ar.name AS name, ar.genre AS genre \
             FROM artists ar JOIN artists_fts ON artists_fts.rowid = ar.id \
             WHERE artists_fts MATCH ? ORDER BY ar.name LIMIT ?",
        )
        .bind(&match_expr)
        .bind(per_group)
        .fetch_all(pool)
        .await?
    };

    let albums: Vec<AlbumSummary> = if match_expr.is_empty() {
        vec![]
    } else {
        sqlx::query_as(
            "SELECT al.id AS id, al.artist_id AS artist_id, ar.name AS artist_name, \
             al.title AS title, al.year AS year \
             FROM albums al JOIN artists ar ON ar.id = al.artist_id \
             JOIN albums_fts ON albums_fts.rowid = al.id \
             WHERE albums_fts MATCH ? ORDER BY al.title LIMIT ?",
        )
        .bind(&match_expr)
        .bind(per_group)
        .fetch_all(pool)
        .await?
    };

    let playlists = super::playlists::search(pool, q, per_group).await?;

    Ok(SearchResults { tracks, artists, albums, playlists })
}

/// The "recent" shelf: everything played recently, as one interleaved list
/// sorted by the newest listen. A listen registers cards per entity, taken
/// from `play_history.source`/`smart_key`/`playlist_id`:
/// - `smart_key` set → the smart playlist itself;
/// - `playlist_id` set → that playlist, plus the track's album and artist;
/// - `source = 'artist'` → the track's artist;
/// - `source = 'album'`, or an unattributed listen (`library`/`home`/rows
///   without a source) → the track's album.
///
/// `played_at` is an RFC3339 UTC string, so sorting the merged list by it
/// (descending) orders the cards by recency across all kinds.
///
/// CODE_REVIEW №8: один доминирующий тип больше не вытесняет остальные —
/// у каждого типа с кандидатами гарантированная квота (`limit / present`),
/// остаток добирается самыми свежими карточками любого типа.
#[derive(sqlx::FromRow)]
struct RecentAlbumRow {
    played_at: String,
    #[sqlx(flatten)]
    album: AlbumWithArtist,
}

#[derive(sqlx::FromRow)]
struct RecentArtistRow {
    played_at: String,
    #[sqlx(flatten)]
    artist: ArtistWithCounts,
}

#[derive(sqlx::FromRow)]
struct RecentPlaylistRow {
    played_at: String,
    #[sqlx(flatten)]
    playlist: PlaylistSummary,
}

pub async fn recent(pool: &DbPool, limit: i64) -> Result<RecentPlayed, AppError> {
    let limit = limit.clamp(1, 100);

    // Smart playlist keys with the time of their newest listen, newest first.
    // Unknown keys (a preset renamed or removed since) are dropped below.
    let smart_rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT ph.smart_key AS smart_key, MAX(ph.played_at) AS played_at \
         FROM play_history ph \
         WHERE ph.smart_key IS NOT NULL \
         GROUP BY ph.smart_key \
         ORDER BY MAX(ph.played_at) DESC, MAX(ph.id) DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;

    // CODE_REVIEW №8: у альбома «давность» считается по любым прослушиваниям
    // его треков, кроме умных подборок, — прослушивание из плейлиста
    // засчитывается и альбому.
    let album_rows: Vec<RecentAlbumRow> = sqlx::query_as(
        "SELECT MAX(ph.played_at) AS played_at, \
         al.id AS id, al.artist_id AS artist_id, ar.name AS artist_name, \
         al.title AS title, al.year AS year, al.genre AS genre, \
         al.cover_path AS cover_path, al.cover_preview_path AS cover_preview_path, \
         al.created_at AS created_at, \
         (SELECT COUNT(*) FROM tracks t WHERE t.album_id = al.id) AS track_count \
         FROM albums al \
         JOIN artists ar ON ar.id = al.artist_id \
         JOIN tracks pl ON pl.album_id = al.id \
         JOIN play_history ph ON ph.track_id = pl.id \
          AND ph.smart_key IS NULL \
          AND (ph.source IS NULL OR ph.source IN ('album', 'library', 'home') \
               OR ph.playlist_id IS NOT NULL) \
         GROUP BY al.id \
         ORDER BY MAX(ph.played_at) DESC, MAX(ph.id) DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;

    // CODE_REVIEW №8: артист «недавний» не только при `source = 'artist'`,
    // но и при прослушивании из плейлиста.
    let artist_rows: Vec<RecentArtistRow> = sqlx::query_as(
        "SELECT MAX(ph.played_at) AS played_at, \
         a.id AS id, a.name AS name, a.genre AS genre, a.bio AS bio, \
         a.image_path AS image_path, a.image_preview_path AS image_preview_path, \
         a.created_at AS created_at, \
         (SELECT COUNT(*) FROM tracks t WHERE t.artist_id = a.id) AS track_count, \
         (SELECT COUNT(*) FROM albums al WHERE al.artist_id = a.id) AS album_count \
         FROM artists a \
         JOIN tracks pl ON pl.artist_id = a.id \
         JOIN play_history ph ON ph.track_id = pl.id \
          AND (ph.source = 'artist' OR ph.playlist_id IS NOT NULL) \
         GROUP BY a.id \
         ORDER BY MAX(ph.played_at) DESC, MAX(ph.id) DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;

    let playlist_rows: Vec<RecentPlaylistRow> = sqlx::query_as(
        "SELECT MAX(ph.played_at) AS played_at, \
         p.id AS id, p.title AS title, p.genre AS genre, p.description AS description, \
         p.cover_path AS cover_path, p.created_at AS created_at, p.updated_at AS updated_at, \
         (SELECT COUNT(*) FROM playlist_tracks pt WHERE pt.playlist_id = p.id) AS track_count \
         FROM playlists p \
         JOIN play_history ph ON ph.playlist_id = p.id \
         GROUP BY p.id \
         ORDER BY MAX(ph.played_at) DESC, MAX(ph.id) DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;

    // CODE_REVIEW №8: квота на тип + добор, а не слепой общий truncate —
    // иначе 30 свежих альбомов вытесняют артиста с одним свежим прослушиванием.
    let smart_items: Vec<RecentItem> = smart_rows
        .into_iter()
        .filter_map(|(key, played_at)| {
            let preset = crate::smart::presets::by_key(&key)?;
            Some(RecentItem::Smart {
                played_at,
                item: SmartRecent {
                    key,
                    title: preset.title.to_string(),
                    description: preset.description.to_string(),
                    icon: preset.icon.to_string(),
                },
            })
        })
        .collect();
    let album_items: Vec<RecentItem> = album_rows
        .into_iter()
        .map(|r| RecentItem::Album { played_at: r.played_at, item: r.album })
        .collect();
    let artist_items: Vec<RecentItem> = artist_rows
        .into_iter()
        .map(|r| RecentItem::Artist { played_at: r.played_at, item: r.artist })
        .collect();
    let playlist_items: Vec<RecentItem> = playlist_rows
        .into_iter()
        .map(|r| RecentItem::Playlist { played_at: r.played_at, item: r.playlist })
        .collect();

    let mut groups = [smart_items, album_items, artist_items, playlist_items];
    let present = groups.iter().filter(|g| !g.is_empty()).count();
    let mut items: Vec<RecentItem> = Vec::new();
    if present > 0 {
        let quota = (limit as usize).div_ceil(present);
        let mut rest: Vec<RecentItem> = Vec::new();
        for group in &mut groups {
            let take = group.len().min(quota as usize);
            items.extend(group.drain(..take));
            rest.append(group);
        }
        // Добор: самые свежие оставшиеся карточки любого типа.
        rest.sort_by(|a, b| b.played_at().cmp(a.played_at()));
        items.extend(rest.into_iter().take((limit as usize).saturating_sub(items.len())));
    }
    items.truncate(limit as usize);

    // Interleave the kinds by the time of the last listen, newest first.
    // Stable sort: equal timestamps keep the per-group order from above.
    items.sort_by(|a, b| b.played_at().cmp(a.played_at()));

    Ok(RecentPlayed { items })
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
         a.image_path AS image_path, a.image_preview_path AS image_preview_path, a.created_at AS created_at, \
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
         a.image_path AS image_path, a.image_preview_path AS image_preview_path, a.created_at AS created_at, \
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
         al.title AS title, al.year AS year, al.genre AS genre, al.cover_path AS cover_path, al.cover_preview_path AS cover_preview_path, \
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
         al.title AS title, al.year AS year, al.genre AS genre, al.cover_path AS cover_path, al.cover_preview_path AS cover_preview_path, \
         al.created_at AS created_at, \
         (SELECT COUNT(*) FROM tracks t WHERE t.album_id = al.id) AS track_count \
         FROM albums al JOIN artists ar ON ar.id = al.artist_id WHERE al.id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::not_found(format!("альбом {id}")))?;

    let tracks = album_tracks(pool, id).await?;
    let images = album_images(pool, id).await?;

    Ok(crate::models::AlbumDetail { album, tracks, images })
}

/// All images of an album's gallery, in import order.
pub async fn album_images(
    pool: &DbPool,
    album_id: i64,
) -> Result<Vec<crate::models::AlbumImage>, AppError> {
    Ok(sqlx::query_as(
        "SELECT id, album_id, path, preview_path, position FROM album_images \
         WHERE album_id = ? ORDER BY position, id",
    )
    .bind(album_id)
    .fetch_all(pool)
    .await?)
}

/// One gallery image by its row id.
pub async fn album_image(pool: &DbPool, id: i64) -> Result<crate::models::AlbumImage, AppError> {
    sqlx::query_as(
        "SELECT id, album_id, path, preview_path, position FROM album_images WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::not_found(format!("изображение альбома {id}")))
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

/// Deletes a single track from the library: playlist memberships, play history,
/// analysis and identification rows cascade away, and the FTS trigger cleans the
/// search index. The track's cover file stays on disk — cover names are a hash of
/// the image bytes, so tracks with the same cover share one file.
///
/// Returns the data-dir-relative audio path so the caller can remove it from disk.
pub async fn delete_track(pool: &DbPool, id: i64) -> Result<Vec<String>, AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let track: (String,) = sqlx::query_as("SELECT path FROM tracks WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::not_found(format!("трек {id}")))?;

    sqlx::query("DELETE FROM tracks WHERE id = ?").bind(id).execute(&mut *tx).await?;
    refresh_processing_totals_tx(&mut tx).await?;
    tx.commit().await?;
    Ok(vec![track.0])
}

/// Removing tracks cascades their queue rows, so active analysis and
/// identification jobs must recompute `total` from the remaining backlog in the
/// same transaction. Otherwise a job can never reach `processed == total`.
async fn refresh_processing_totals_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::sqlite::Sqlite>,
) -> Result<(), AppError> {
    crate::repo::analysis::refresh_active_job_totals_tx(tx).await?;
    crate::repo::identification::refresh_active_job_totals_tx(tx).await
}

/// Deletes an artist together with all their albums and tracks (the schema cascades).
///
/// Returns the data-dir-relative paths of every file that belonged to the artist —
/// audio files, album covers, gallery images and the artist image — so the caller
/// can remove them from disk.
pub async fn delete_artist(pool: &DbPool, id: i64) -> Result<Vec<String>, AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let image: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT image_path, image_preview_path FROM artists WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::not_found(format!("артист {id}")))?;

    let tracks: Vec<(String,)> = sqlx::query_as("SELECT path FROM tracks WHERE artist_id = ?")
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
    let covers: Vec<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT cover_path, cover_preview_path FROM albums WHERE artist_id = ?")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
    let gallery: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT ai.path, ai.preview_path FROM album_images ai \
         JOIN albums al ON al.id = ai.album_id WHERE al.artist_id = ?",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;

    let result = sqlx::query("DELETE FROM artists WHERE id = ?").bind(id).execute(&mut *tx).await?;
    if result.rows_affected() == 0 {
        tx.rollback().await?;
        return Err(AppError::not_found(format!("артист {id}")));
    }
    refresh_processing_totals_tx(&mut tx).await?;
    tx.commit().await?;

    let mut files: Vec<String> = tracks
        .into_iter()
        .map(|(path,)| path)
        .chain(
            covers.into_iter().flat_map(|(cover, preview)| [cover, preview].into_iter().flatten()),
        )
        .chain(gallery.into_iter().flat_map(|(path, preview)| std::iter::once(path).chain(preview)))
        .collect();
    files.extend(image.0);
    files.extend(image.1);
    Ok(files)
}

/// Sets the artist's cover image and its preview. Returns the previous
/// data-dir-relative paths (image + preview, if any) so the caller can remove
/// the old files from disk.
pub async fn set_artist_image(
    pool: &DbPool,
    id: i64,
    path: &str,
    preview_path: &str,
) -> Result<Vec<String>, AppError> {
    let old: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT image_path, image_preview_path FROM artists WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| AppError::not_found(format!("артист {id}")))?;

    sqlx::query("UPDATE artists SET image_path = ?, image_preview_path = ? WHERE id = ?")
        .bind(path)
        .bind(preview_path)
        .bind(id)
        .execute(pool)
        .await?;
    Ok([old.0, old.1].into_iter().flatten().collect())
}

/// Deletes an album together with its tracks (playlist memberships and listen
/// history cascade away with them).
///
/// Returns the data-dir-relative paths of the audio files, the cover and the
/// gallery images to remove from disk.
pub async fn delete_album(pool: &DbPool, id: i64) -> Result<Vec<String>, AppError> {
    let cover: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT cover_path, cover_preview_path FROM albums WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| AppError::not_found(format!("альбом {id}")))?;

    let tracks: Vec<(String,)> = sqlx::query_as("SELECT path FROM tracks WHERE album_id = ?")
        .bind(id)
        .fetch_all(pool)
        .await?;
    let gallery: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT path, preview_path FROM album_images WHERE album_id = ?")
            .bind(id)
            .fetch_all(pool)
            .await?;

    // Tracks first, so their cascades run while the transaction is open.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("DELETE FROM tracks WHERE album_id = ?").bind(id).execute(&mut *tx).await?;
    let result = sqlx::query("DELETE FROM albums WHERE id = ?").bind(id).execute(&mut *tx).await?;
    if result.rows_affected() == 0 {
        tx.rollback().await?;
        return Err(AppError::not_found(format!("альбом {id}")));
    }
    refresh_processing_totals_tx(&mut tx).await?;
    tx.commit().await?;

    let mut files: Vec<String> = tracks.into_iter().map(|(path,)| path).collect();
    files.extend(cover.0);
    files.extend(cover.1);
    files.extend(
        gallery.into_iter().flat_map(|(path, preview)| std::iter::once(path).chain(preview)),
    );
    Ok(files)
}
