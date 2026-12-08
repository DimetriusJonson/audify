//! Persistence for background audio analysis: the `track_analysis` feature
//! rows and the `analysis_jobs` progress rows.

use sqlx::Row;

use crate::db::DbPool;
use crate::error::AppError;
use crate::models::{AnalysisJob, AnalysisStatus, TrackFeatures, TrackFeaturesPatch, now_rfc3339};

/// A track claimed by a worker, with everything the DSP pipeline needs.
pub struct QueuedTrack {
    pub track_id: i64,
    pub title: String,
    pub path: String,
    /// Best available raw genre tag: track → album → artist.
    pub genre_hint: Option<String>,
}

/// Atomically claims the next pending track (`pending → running`).
///
/// Single `UPDATE ... RETURNING` so two workers never take the same track.
/// Only tracks whose `version` is older than `version` and whose retry delay
/// has elapsed are eligible; never-tryed tracks go first.
pub async fn claim_next(pool: &DbPool, version: i64) -> Result<Option<QueuedTrack>, AppError> {
    let now = now_rfc3339();
    let row = sqlx::query(
        r#"
        UPDATE track_analysis
        SET status = 'running', attempts = attempts + 1, updated_at = ?
        WHERE track_id = (
            SELECT track_id FROM track_analysis
            WHERE status = 'pending'
              AND (next_attempt_at IS NULL OR next_attempt_at <= ?)
              AND version < ?
              AND locked = 0
            ORDER BY
              CASE WHEN attempts = 0 THEN 0 ELSE 1 END,
              next_attempt_at, track_id
            LIMIT 1
        )
        RETURNING track_id
        "#,
    )
    .bind(&now)
    .bind(&now)
    .bind(version)
    .fetch_optional(pool)
    .await?;

    let Some(track_id) = row.map(|r| r.get::<i64, _>("track_id")) else {
        return Ok(None);
    };

    let track = sqlx::query(
        r#"
        SELECT t.id AS track_id, t.title, t.path,
               COALESCE(al.genre, ar.genre) AS genre_hint
        FROM tracks t
        LEFT JOIN albums al ON al.id = t.album_id
        LEFT JOIN artists ar ON ar.id = t.artist_id
        WHERE t.id = ?
        "#,
    )
    .bind(track_id)
    .fetch_optional(pool)
    .await?;

    Ok(track.map(|r| QueuedTrack {
        track_id: r.get("track_id"),
        title: r.get("title"),
        path: r.get("path"),
        genre_hint: r.get("genre_hint"),
    }))
}

/// Stores a successful analysis result. `locked` rows are left untouched.
#[allow(clippy::too_many_arguments)]
pub async fn save_result(
    pool: &DbPool,
    track_id: i64,
    version: i64,
    duration_ms: i64,
    bpm: Option<f64>,
    bpm_confidence: f64,
    musical_key: Option<i64>,
    musical_mode: Option<i64>,
    key_confidence: f64,
    energy: f64,
    valence: f64,
    danceability: f64,
    acousticness: f64,
    instrumentalness: f64,
    loudness_lufs: Option<f64>,
    dynamic_range_db: Option<f64>,
    spectral_centroid_hz: f64,
    spectral_flatness: f64,
    onset_rate: f64,
    genre_family: &str,
    mood_tags: &str,
    activity_tags: &str,
) -> Result<(), AppError> {
    let now = now_rfc3339();
    sqlx::query(
        r#"
        UPDATE track_analysis
        SET status = 'done', version = ?, error = NULL, next_attempt_at = NULL,
            bpm = ?, bpm_confidence = ?, musical_key = ?, musical_mode = ?, key_confidence = ?,
            energy = ?, valence = ?, danceability = ?, acousticness = ?, instrumentalness = ?,
            loudness_lufs = ?, dynamic_range_db = ?, spectral_centroid_hz = ?,
            spectral_flatness = ?, onset_rate = ?, duration_analyzed_ms = ?,
            genre_family = ?, mood_tags = ?, activity_tags = ?,
            analyzed_at = ?, updated_at = ?
        WHERE track_id = ? AND locked = 0
        "#,
    )
    .bind(version)
    .bind(bpm)
    .bind(bpm_confidence)
    .bind(musical_key)
    .bind(musical_mode)
    .bind(key_confidence)
    .bind(energy)
    .bind(valence)
    .bind(danceability)
    .bind(acousticness)
    .bind(instrumentalness)
    .bind(loudness_lufs)
    .bind(dynamic_range_db)
    .bind(spectral_centroid_hz)
    .bind(spectral_flatness)
    .bind(onset_rate)
    .bind(duration_ms)
    .bind(genre_family)
    .bind(mood_tags)
    .bind(activity_tags)
    .bind(&now)
    .bind(&now)
    .bind(track_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Marks a track as permanently skipped (unsupported codec). Not retried.
pub async fn save_skipped(
    pool: &DbPool,
    track_id: i64,
    version: i64,
    reason: &str,
) -> Result<(), AppError> {
    let now = now_rfc3339();
    sqlx::query(
        r#"
        UPDATE track_analysis
        SET status = 'skipped', version = ?, error = ?, updated_at = ?
        WHERE track_id = ?
        "#,
    )
    .bind(version)
    .bind(reason)
    .bind(&now)
    .bind(track_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Records a failed attempt. Before the third failure the track goes back to
/// `pending` with an exponential retry delay (1 min → 10 min → 1 h); after
/// that it is terminally `failed`.
pub async fn save_failed(pool: &DbPool, track_id: i64, error: &str) -> Result<(), AppError> {
    let now = now_rfc3339();
    // attempts was already incremented by claim_next.
    let row = sqlx::query("SELECT attempts FROM track_analysis WHERE track_id = ?")
        .bind(track_id)
        .fetch_optional(pool)
        .await?;
    let attempts = row.map(|r| r.get::<i64, _>("attempts")).unwrap_or(0);

    if attempts < 3 {
        let delay_secs = match attempts {
            1 => 60,
            2 => 600,
            _ => 3600,
        };
        let next = chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp() + delay_secs, 0)
            .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
            .unwrap_or_else(|| now.clone());
        sqlx::query(
            r#"
            UPDATE track_analysis
            SET status = 'pending', error = ?, next_attempt_at = ?, updated_at = ?
            WHERE track_id = ?
            "#,
        )
        .bind(error)
        .bind(&next)
        .bind(&now)
        .bind(track_id)
        .execute(pool)
        .await?;
    } else {
        sqlx::query(
            r#"
            UPDATE track_analysis
            SET status = 'failed', error = ?, updated_at = ?
            WHERE track_id = ?
            "#,
        )
        .bind(error)
        .bind(&now)
        .bind(track_id)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// Adds one processed track to the job counters and updates the current name.
#[allow(clippy::too_many_arguments)]
pub async fn update_job(
    pool: &DbPool,
    job_id: i64,
    current_track: Option<&str>,
    outcome: JobOutcome,
) -> Result<(), AppError> {
    let (analyzed, skipped, failed) = match outcome {
        JobOutcome::Analyzed => (1, 0, 0),
        JobOutcome::Skipped => (0, 1, 0),
        JobOutcome::Failed => (0, 0, 1),
    };
    sqlx::query(
        r#"
        UPDATE analysis_jobs
        SET processed = processed + 1,
            analyzed = analyzed + ?,
            skipped = skipped + ?,
            failed = failed + ?,
            current_track = COALESCE(?, current_track)
        WHERE id = ?
        "#,
    )
    .bind(analyzed)
    .bind(skipped)
    .bind(failed)
    .bind(current_track)
    .bind(job_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub enum JobOutcome {
    Analyzed,
    Skipped,
    Failed,
}

/// Library-wide analysis counters.
pub async fn status_counts(pool: &DbPool, version: i64) -> Result<AnalysisStatus, AppError> {
    let row = sqlx::query(
        r#"
        SELECT COUNT(*) AS total,
               SUM(CASE WHEN status = 'done' AND version = ? THEN 1 ELSE 0 END) AS done,
               SUM(CASE WHEN status IN ('pending','running') AND locked = 0 THEN 1 ELSE 0 END) AS pending,
               SUM(CASE WHEN status = 'failed' THEN 1 ELSE 0 END) AS failed,
               SUM(CASE WHEN status = 'skipped' THEN 1 ELSE 0 END) AS skipped,
               SUM(CASE WHEN status IN ('pending','running') AND locked = 1 THEN 1 ELSE 0 END) AS locked
        FROM track_analysis
        "#,
    )
    .bind(version)
    .fetch_one(pool)
    .await?;

    let total: i64 = row.get("total");
    let done: i64 = row.try_get("done").unwrap_or(0);
    let pending: i64 = row.try_get("pending").unwrap_or(0);
    let failed: i64 = row.try_get("failed").unwrap_or(0);
    let skipped: i64 = row.try_get("skipped").unwrap_or(0);
    let locked: i64 = row.try_get("locked").unwrap_or(0);
    let mut active = None;

    let status = if let Some(job) = active_job(pool).await? {
        active = Some(job);
        "running"
    } else {
        "idle"
    };

    Ok(AnalysisStatus {
        status: status.to_string(),
        total,
        done,
        pending,
        failed,
        skipped,
        locked,
        version,
        active,
    })
}

/// The features row of one track (for `GET /api/tracks/:id/features`).
pub async fn get_features(pool: &DbPool, track_id: i64) -> Result<Option<TrackFeatures>, AppError> {
    let row = sqlx::query_as::<_, TrackFeatures>(
        r#"
        SELECT track_id, status, locked, version, bpm, bpm_confidence,
               musical_key, musical_mode, key_confidence, energy, valence,
               danceability, acousticness, instrumentalness, loudness_lufs,
               dynamic_range_db, spectral_centroid_hz, spectral_flatness,
               onset_rate, duration_analyzed_ms, genre_family, mood_tags,
               activity_tags, analyzed_at
        FROM track_analysis
        WHERE track_id = ?
        "#,
    )
    .bind(track_id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

/// Applies a manual edit. Only non-null patch fields are written; tags are
/// stored as JSON arrays.
pub async fn patch_features(
    pool: &DbPool,
    track_id: i64,
    patch: &TrackFeaturesPatch,
) -> Result<(), AppError> {
    let now = now_rfc3339();
    let mood = patch
        .mood_tags
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|e| AppError::invalid(format!("mood_tags: {e}")))?;
    let activity = patch
        .activity_tags
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|e| AppError::invalid(format!("activity_tags: {e}")))?;

    let result = sqlx::query(
        r#"
        UPDATE track_analysis
        SET bpm = COALESCE(?, bpm),
            energy = COALESCE(?, energy),
            valence = COALESCE(?, valence),
            danceability = COALESCE(?, danceability),
            acousticness = COALESCE(?, acousticness),
            instrumentalness = COALESCE(?, instrumentalness),
            genre_family = COALESCE(?, genre_family),
            mood_tags = COALESCE(?, mood_tags),
            activity_tags = COALESCE(?, activity_tags),
            locked = COALESCE(?, locked),
            updated_at = ?
        WHERE track_id = ?
        "#,
    )
    .bind(patch.bpm)
    .bind(patch.energy)
    .bind(patch.valence)
    .bind(patch.danceability)
    .bind(patch.acousticness)
    .bind(patch.instrumentalness)
    .bind(patch.genre_family.as_deref())
    .bind(mood)
    .bind(activity)
    .bind(patch.locked.map(i64::from))
    .bind(&now)
    .bind(track_id)
    .execute(pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("трек {track_id} не найден")));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------

pub async fn create_job(pool: &DbPool, trigger: &str, total: i64) -> Result<AnalysisJob, AppError> {
    let result = sqlx::query(
        r#"
        INSERT INTO analysis_jobs ("trigger", status, total, started_at)
        VALUES (?, 'running', ?, ?)
        "#,
    )
    .bind(trigger)
    .bind(total)
    .bind(now_rfc3339())
    .execute(pool)
    .await?;
    get_job(pool, result.last_insert_rowid()).await
}

/// Fetches one job by id.
pub async fn get_job(pool: &DbPool, job_id: i64) -> Result<AnalysisJob, AppError> {
    let job = sqlx::query_as::<_, AnalysisJob>(
        r#"
        SELECT id, "trigger", status, total, processed, analyzed, skipped, failed,
               current_track, error, started_at, finished_at
        FROM analysis_jobs WHERE id = ?
        "#,
    )
    .bind(job_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("задача анализа {job_id} не найдена")))?;
    Ok(job)
}

/// The queued/running job, if any.
pub async fn active_job(pool: &DbPool) -> Result<Option<AnalysisJob>, AppError> {
    let job = sqlx::query_as::<_, AnalysisJob>(
        r#"
        SELECT id, "trigger", status, total, processed, analyzed, skipped, failed,
               current_track, error, started_at, finished_at
        FROM analysis_jobs
        WHERE status IN ('queued','running')
        ORDER BY id DESC LIMIT 1
        "#,
    )
    .fetch_optional(pool)
    .await?;
    Ok(job)
}

pub async fn set_status(pool: &DbPool, job_id: i64, status: &str) -> Result<(), AppError> {
    sqlx::query(
        r#"
        UPDATE analysis_jobs
        SET status = ?, finished_at = CASE WHEN ? IN ('done','failed','canceled') THEN ? ELSE finished_at END
        WHERE id = ?
        "#,
    )
    .bind(status)
    .bind(status)
    .bind(now_rfc3339())
    .bind(job_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Marks the job done once its backlog is fully drained: no `pending` and no
/// `running` tracks left (a crash/cancel can leave `running` rows behind —
/// they are reset here). Returns true when the job was finished.
pub async fn finish_if_drained(pool: &DbPool, job_id: i64) -> Result<bool, AppError> {
    let backlog: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM track_analysis WHERE status IN ('pending','running') AND locked = 0",
    )
    .fetch_one(pool)
    .await?;
    if backlog == 0 {
        let now = now_rfc3339();
        sqlx::query(
            r#"
            UPDATE track_analysis SET status = 'pending', updated_at = ?
            WHERE status = 'running'
            "#,
        )
        .bind(&now)
        .execute(pool)
        .await?;
        set_status(pool, job_id, "done").await?;
        return Ok(true);
    }
    Ok(false)
}

/// Tracks waiting to be (or currently being) analysed.
pub async fn backlog_count(pool: &DbPool) -> Result<i64, AppError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM track_analysis WHERE status IN ('pending','running') AND locked = 0",
    )
    .fetch_one(pool)
    .await?;
    Ok(count)
}

/// `running` tracks go back to `pending` (crash/cancel recovery).
pub async fn reset_running_tracks(pool: &DbPool) -> Result<(), AppError> {
    let now = now_rfc3339();
    sqlx::query(
        r#"
        UPDATE track_analysis SET status = 'pending', updated_at = ?
        WHERE status = 'running'
        "#,
    )
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(())
}

/// App crash recovery: `running` tracks go back to `pending`, stale jobs are
/// canceled.
pub async fn reset_running(pool: &DbPool) -> Result<(), AppError> {
    reset_running_tracks(pool).await?;
    sqlx::query("UPDATE analysis_jobs SET status = 'canceled', finished_at = ? WHERE status IN ('queued','running')")
        .bind(now_rfc3339())
        .execute(pool)
        .await?;
    Ok(())
}

/// Re-queues tracks whose algorithm version is outdated (never `locked`).
pub async fn reset_versions(pool: &DbPool, version: i64) -> Result<u64, AppError> {
    let result = sqlx::query(
        r#"
        UPDATE track_analysis
        SET status = 'pending', attempts = 0, next_attempt_at = NULL, updated_at = ?
        WHERE version < ? AND locked = 0 AND status IN ('done','failed','skipped')
        "#,
    )
    .bind(now_rfc3339())
    .bind(version)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// Re-queues tracks for analysis. `force` also resets `version` so already
/// analyzed tracks are processed again; without force only tracks that are
/// outdated (`version < version`) or terminally `failed` are touched.
/// Empty `track_ids` means the whole library. `locked` rows are never touched.
pub async fn queue_tracks(
    pool: &DbPool,
    track_ids: &[i64],
    force: bool,
    version: i64,
) -> Result<u64, AppError> {
    let set_clause = if force {
        "status = 'pending', version = 0, attempts = 0, next_attempt_at = NULL, updated_at = ?"
    } else {
        "status = 'pending', attempts = 0, next_attempt_at = NULL, error = NULL, updated_at = ?"
    };
    let eligibility = if force {
        String::new()
    } else {
        format!(" AND (version < {version} OR status = 'failed')")
    };

    let mut count = 0;
    if track_ids.is_empty() {
        let sql = format!("UPDATE track_analysis SET {set_clause} WHERE locked = 0{eligibility}");
        count = sqlx::query(crate::sqlsafe::safe(sql))
            .bind(now_rfc3339())
            .execute(pool)
            .await?
            .rows_affected();
        return Ok(count);
    }

    for chunk in track_ids.chunks(400) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        // Built from a fixed placeholder list only — ids are bind parameters.
        let sql = format!(
            "UPDATE track_analysis SET {set_clause} WHERE locked = 0 AND track_id IN ({placeholders}){eligibility}"
        );
        let mut query = sqlx::query(crate::sqlsafe::safe(sql)).bind(now_rfc3339());
        for id in chunk {
            query = query.bind(id);
        }
        count += query.execute(pool).await?.rows_affected();
    }
    Ok(count)
}
