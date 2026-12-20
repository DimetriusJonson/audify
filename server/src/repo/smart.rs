//! Candidate queries for smart playlists (plan §7.3). Coarse SQL filters
//! first, scoring happens in Rust.
//!
//! The candidate query has one fixed shape: every optional filter is written
//! as `(? IS NULL OR col OP ?)` and always bound (NULL when absent), so the
//! parameter order never depends on which filters the preset uses.

use sqlx::Row;

use crate::db::DbPool;
use crate::error::AppError;
use crate::models::TRACK_VIEW_COLUMNS;
use crate::smart::presets::{Preset, PresetFilters};

/// A raw candidate row: track view + analysis features + listening history.
#[derive(Debug, Clone)]
pub struct Candidate {
    // TrackView columns.
    pub id: i64,
    pub title: String,
    pub artist_id: i64,
    pub artist_name: String,
    pub album_id: Option<i64>,
    pub album_title: Option<String>,
    pub duration_ms: i64,
    pub track_no: Option<i32>,
    pub disc_no: Option<i32>,
    pub play_count: i64,
    pub added_at: String,
    // Analysis features.
    pub bpm: Option<f64>,
    pub energy: Option<f64>,
    pub valence: Option<f64>,
    pub danceability: Option<f64>,
    pub acousticness: Option<f64>,
    pub instrumentalness: Option<f64>,
    pub loudness_lufs: Option<f64>,
    pub sample_peak_dbfs: Option<f64>,
    pub album_loudness_lufs: Option<f64>,
    // Whole-track BS.1770 measurement (normalization, plan §4).
    pub integrated_lufs: Option<f64>,
    pub true_peak_dbtp: Option<f64>,
    pub album_integrated_lufs: Option<f64>,
    pub album_true_peak_dbtp: Option<f64>,
    /// `tracks.cover_path` — cache-busting key for the track cover.
    pub cover_key: Option<String>,
    pub musical_mode: Option<i64>,
    pub genre_family: Option<String>,
    pub mood_tags: String,
    // Listening history.
    pub total_plays: i64,
    pub bucket_plays: i64,
    pub last_played_at: Option<String>,
}

/// Short/long track bounds shared by all candidate queries: exclude jingles
/// and multi-hour mixes.
const MIN_DURATION_MS: i64 = 30_000;
const MAX_DURATION_MS: i64 = 60 * 60_000;

/// How much of the preset's filter set is applied (degradation ladder,
/// plan §7.8): strict → drop BPM → drop energy/valence/genres → metadata
/// fallback. Each level is a superset of the previous one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterLevel {
    Strict,
    NoBpm,
    NoMood,
}

/// Analyzed candidates matching the preset's coarse filters.
pub async fn candidates(
    pool: &DbPool,
    preset: &Preset,
    bucket: &str,
    version: i64,
    level: FilterLevel,
) -> Result<Vec<Candidate>, AppError> {
    let sql = candidates_sql(preset, level);
    let query = sqlx::query(crate::sqlsafe::safe(sql))
        .bind(bucket) // hs subquery
        .bind(version)
        .bind(MIN_DURATION_MS)
        .bind(MAX_DURATION_MS);
    let query = bind_candidate_filters(query, &preset.filters, level);
    let rows = query.fetch_all(pool).await?;
    Ok(rows.iter().map(row_to_candidate).collect())
}

/// CODE_REVIEW №6: the preset index page only needs to know *how many*
/// candidates a preset would pick — capped at `cap`, which is exactly the size
/// the generated playlist opens with (the diversify pass fills
/// `min(candidates, limit)` slots). `COUNT(*)` over a `LIMIT`-capped subquery
/// keeps the index from materializing the whole library ten times per load.
pub async fn candidates_count(
    pool: &DbPool,
    preset: &Preset,
    bucket: &str,
    version: i64,
    level: FilterLevel,
    cap: i64,
) -> Result<i64, AppError> {
    let inner = candidates_sql(preset, level);
    let sql = format!("SELECT COUNT(*) FROM ({inner} LIMIT ?)");
    let query = sqlx::query(crate::sqlsafe::safe(sql))
        .bind(bucket)
        .bind(version)
        .bind(MIN_DURATION_MS)
        .bind(MAX_DURATION_MS);
    let query = bind_candidate_filters(query, &preset.filters, level);
    let row = query.bind(cap).fetch_one(pool).await?;
    Ok(row.get(0))
}

/// The candidate SELECT text (no `COUNT` wrapper). Built exclusively from
/// constants; every value is a bind parameter, so the text never depends on
/// user input.
fn candidates_sql(preset: &Preset, level: FilterLevel) -> String {
    let f = &preset.filters;

    let mut conditions: Vec<&'static str> = Vec::new();

    if level == FilterLevel::Strict || level == FilterLevel::NoMood {
        conditions.push("(? IS NULL OR ta.danceability >= ?)");
        conditions.push("(? IS NULL OR ta.danceability <= ?)");
    }
    if level == FilterLevel::Strict {
        // BPM is dropped at the NoBpm level — the whole point of the ladder.
        conditions.push("(? IS NULL OR ta.bpm >= ?)");
        conditions.push("(? IS NULL OR ta.bpm <= ?)");
    }
    if level != FilterLevel::NoMood {
        // Energy
        conditions.push("(? IS NULL OR ta.energy >= ?)");
        conditions.push("(? IS NULL OR ta.energy <= ?)");
        // Valence
        conditions.push("(? IS NULL OR ta.valence >= ?)");
        conditions.push("(? IS NULL OR ta.valence <= ?)");
    }
    conditions.push("(? IS NULL OR ta.acousticness >= ?)");
    conditions.push("(? IS NULL OR ta.acousticness <= ?)");
    conditions.push("(? IS NULL OR ta.instrumentalness >= ?)");
    conditions.push("(? IS NULL OR ta.instrumentalness <= ?)");

    // Genre lists are &'static, so they can be inlined as bind parameters in a
    // fixed trailing block.
    let exclude_placeholders = if level != FilterLevel::NoMood && !f.exclude_genres.is_empty() {
        let ph = vec!["?"; f.exclude_genres.len()].join(",");
        Some(format!("(ta.genre_family IS NULL OR ta.genre_family NOT IN ({ph}))"))
    } else {
        None
    };
    let include_clause = if level != FilterLevel::NoMood && !f.include_genres.is_empty() {
        let ph = vec!["?"; f.include_genres.len()].join(",");
        Some(format!("ta.genre_family IN ({ph})"))
    } else {
        None
    };

    let where_clause = {
        let mut parts: Vec<String> = conditions.iter().map(|s| s.to_string()).collect();
        parts.push("(? IS NULL OR ta.loudness_lufs <= ?)".into());
        parts.push("(? IS NULL OR t.play_count >= ?)".into());
        parts.push("(? IS NULL OR julianday(t.added_at) >= julianday('now') - ?)".into());
        parts.push("(? IS NULL OR julianday('now') - julianday(COALESCE(hs.last_played_at, t.added_at)) >= ?)".into());
        if let Some(c) = exclude_placeholders.clone() {
            parts.push(c);
        }
        if let Some(c) = include_clause.clone() {
            parts.push(c);
        }
        format!(" AND {}", parts.join(" AND "))
    };

    format!(
        "SELECT {TRACK_VIEW_COLUMNS}, \
         ta.bpm, ta.energy, ta.valence, ta.danceability, ta.acousticness, \
         ta.instrumentalness, ta.musical_mode, ta.genre_family, ta.mood_tags, \
         COALESCE(hs.total_plays, 0) AS total_plays, \
         COALESCE(hs.bucket_plays, 0) AS bucket_plays, \
         hs.last_played_at \
         FROM tracks t \
         JOIN artists ar ON ar.id = t.artist_id \
         LEFT JOIN albums al ON al.id = t.album_id \
         JOIN track_analysis ta ON ta.track_id = t.id \
         LEFT JOIN ( \
             SELECT track_id, \
                    COUNT(*) AS total_plays, \
                    SUM(CASE WHEN time_bucket = ? THEN 1 ELSE 0 END) AS bucket_plays, \
                    MAX(played_at) AS last_played_at \
             FROM play_history GROUP BY track_id \
         ) hs ON hs.track_id = t.id \
         WHERE ta.status = 'done' AND ta.version = ? \
           AND t.duration_ms BETWEEN ? AND ? \
           {where_clause}"
    )
}

/// Binds the preset filter values in the fixed order `candidates_sql` emits
/// them (after the leading bucket/version/duration binds). Shared by the row
/// and the `COUNT` variant so the two can never drift apart.
///
/// Filter order: [danceability], [bpm, energy, valence], acousticness,
/// instrumentalness, loudness, play_count, added_at, last_played, exclude
/// genres, include genres.
fn bind_candidate_filters<'a>(
    mut query: sqlx::query::Query<'a, sqlx::Sqlite, sqlx::sqlite::SqliteArguments>,
    f: &PresetFilters,
    level: FilterLevel,
) -> sqlx::query::Query<'a, sqlx::Sqlite, sqlx::sqlite::SqliteArguments> {
    if level == FilterLevel::Strict || level == FilterLevel::NoMood {
        query = query.bind(f.danceability.min).bind(f.danceability.min);
        query = query.bind(f.danceability.max).bind(f.danceability.max);
    }
    if level == FilterLevel::Strict {
        query = query.bind(f.bpm.min).bind(f.bpm.min).bind(f.bpm.max).bind(f.bpm.max);
    }
    if level != FilterLevel::NoMood {
        query = query.bind(f.energy.min).bind(f.energy.min).bind(f.energy.max).bind(f.energy.max);
        query =
            query.bind(f.valence.min).bind(f.valence.min).bind(f.valence.max).bind(f.valence.max);
    }
    query = query.bind(f.acousticness.min).bind(f.acousticness.min);
    query = query.bind(f.acousticness.max).bind(f.acousticness.max);
    query = query.bind(f.instrumentalness.min).bind(f.instrumentalness.min);
    query = query.bind(f.instrumentalness.max).bind(f.instrumentalness.max);
    query = query.bind(f.loudness_max).bind(f.loudness_max);
    query = query.bind(f.min_play_count).bind(f.min_play_count);
    query = query.bind(f.added_within_days).bind(f.added_within_days);
    query = query.bind(f.last_played_older_days).bind(f.last_played_older_days);
    if level != FilterLevel::NoMood && !f.exclude_genres.is_empty() {
        for g in f.exclude_genres {
            query = query.bind(*g);
        }
    }
    if level != FilterLevel::NoMood && !f.include_genres.is_empty() {
        for g in f.include_genres {
            query = query.bind(*g);
        }
    }
    query
}

/// Metadata-only fallback (plan §7.8): no analysis requirement, coarse
/// duration filter, same history stats. Tracks are marked provisional by the
/// caller.
pub async fn fallback_candidates(pool: &DbPool, bucket: &str) -> Result<Vec<Candidate>, AppError> {
    let sql = fallback_sql();
    let rows = sqlx::query(crate::sqlsafe::safe(sql))
        .bind(bucket)
        .bind(MIN_DURATION_MS)
        .bind(MAX_DURATION_MS)
        .fetch_all(pool)
        .await?;
    Ok(rows.iter().map(row_to_candidate).collect())
}

/// CODE_REVIEW №6: capped `COUNT` twin of [`fallback_candidates`] for the
/// preset index page — the fallback fills exactly `min(candidates, limit)`
/// slots, so the card never needs the rows themselves.
pub async fn fallback_count(pool: &DbPool, bucket: &str, cap: i64) -> Result<i64, AppError> {
    let inner = fallback_sql();
    let sql = format!("SELECT COUNT(*) FROM ({inner} LIMIT ?)");
    let row = sqlx::query(crate::sqlsafe::safe(sql))
        .bind(bucket)
        .bind(MIN_DURATION_MS)
        .bind(MAX_DURATION_MS)
        .bind(cap)
        .fetch_one(pool)
        .await?;
    Ok(row.get(0))
}

fn fallback_sql() -> String {
    format!(
        "SELECT {TRACK_VIEW_COLUMNS}, \
         NULL AS bpm, NULL AS energy, NULL AS valence, NULL AS danceability, \
         NULL AS acousticness, NULL AS instrumentalness, \
         NULL AS musical_mode, NULL AS genre_family, '[]' AS mood_tags, \
         COALESCE(hs.total_plays, 0) AS total_plays, \
         COALESCE(hs.bucket_plays, 0) AS bucket_plays, \
         hs.last_played_at \
         FROM tracks t \
         JOIN artists ar ON ar.id = t.artist_id \
         LEFT JOIN albums al ON al.id = t.album_id \
         LEFT JOIN ( \
             SELECT track_id, \
                    COUNT(*) AS total_plays, \
                    SUM(CASE WHEN time_bucket = ? THEN 1 ELSE 0 END) AS bucket_plays, \
                    MAX(played_at) AS last_played_at \
             FROM play_history GROUP BY track_id \
         ) hs ON hs.track_id = t.id \
         WHERE t.duration_ms BETWEEN ? AND ?"
    )
}

/// Number of tracks analyzed with the current version (drives the
/// "is analysis ready?" decision).
pub async fn analyzed_count(pool: &DbPool, version: i64) -> Result<i64, AppError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM track_analysis WHERE status = 'done' AND version = ?",
    )
    .bind(version)
    .fetch_one(pool)
    .await?;
    Ok(count)
}

/// Saves a generated smart playlist as a regular playlist + its tracks.
/// Returns the new playlist id.
///
/// `track_ids` are deduplicated (first occurrence wins) and validated against
/// `tracks` up front: a missing id is a 400, not an FK 500, and positions are
/// contiguous because no row is silently skipped (CODE_REVIEW №14).
pub async fn save_playlist(
    pool: &DbPool,
    title: &str,
    description: &str,
    track_ids: &[i64],
) -> Result<i64, AppError> {
    let mut seen = std::collections::HashSet::new();
    let ids: Vec<i64> = track_ids.iter().copied().filter(|id| seen.insert(*id)).collect();

    // Every id must exist; chunked IN-query keeps the placeholder count sane.
    for chunk in ids.chunks(400) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT COUNT(*) FROM tracks WHERE id IN ({placeholders})");
        let mut query = sqlx::query_scalar::<_, i64>(crate::sqlsafe::safe(sql));
        for id in chunk {
            query = query.bind(id);
        }
        let found = query.fetch_one(pool).await?;
        if found != chunk.len() as i64 {
            return Err(AppError::invalid("в списке есть несуществующие id треков"));
        }
    }

    let now = crate::models::now_rfc3339();
    let mut tx = pool.begin().await?;

    let result =
        sqlx::query("INSERT INTO playlists (title, description, updated_at) VALUES (?, ?, ?)")
            .bind(title)
            .bind(description)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
    let playlist_id = result.last_insert_rowid();

    for (position, track_id) in ids.iter().enumerate() {
        sqlx::query(
            "INSERT INTO playlist_tracks (playlist_id, track_id, position) VALUES (?, ?, ?)",
        )
        .bind(playlist_id)
        .bind(track_id)
        .bind(position as i64 + 1)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(playlist_id)
}

fn row_to_candidate(row: &sqlx::sqlite::SqliteRow) -> Candidate {
    Candidate {
        id: row.get("id"),
        title: row.get("title"),
        artist_id: row.get("artist_id"),
        artist_name: row.get("artist_name"),
        album_id: row.get("album_id"),
        album_title: row.get("album_title"),
        duration_ms: row.get("duration_ms"),
        track_no: row.get("track_no"),
        disc_no: row.get("disc_no"),
        play_count: row.get("play_count"),
        added_at: row.get("added_at"),
        bpm: row.get("bpm"),
        energy: row.get("energy"),
        valence: row.get("valence"),
        danceability: row.get("danceability"),
        acousticness: row.get("acousticness"),
        instrumentalness: row.get("instrumentalness"),
        loudness_lufs: row.get("loudness_lufs"),
        sample_peak_dbfs: row.get("sample_peak_dbfs"),
        album_loudness_lufs: row.get("album_loudness_lufs"),
        integrated_lufs: row.get("integrated_lufs"),
        true_peak_dbtp: row.get("true_peak_dbtp"),
        album_integrated_lufs: row.get("album_integrated_lufs"),
        album_true_peak_dbtp: row.get("album_true_peak_dbtp"),
        cover_key: row.get("cover_key"),
        musical_mode: row.get("musical_mode"),
        genre_family: row.get("genre_family"),
        mood_tags: row.get("mood_tags"),
        total_plays: row.get("total_plays"),
        bucket_plays: row.get("bucket_plays"),
        last_played_at: row.get("last_played_at"),
    }
}
