//! Persistence for background audio analysis: the `track_analysis` feature
//! rows and the `analysis_jobs` progress rows.

use sqlx::Row;

use crate::db::DbPool;
use crate::error::AppError;
use crate::models::{AnalysisJob, AnalysisStatus, TrackFeatures, TrackFeaturesPatch, now_rfc3339};

/// A track claimed by a worker, with everything the DSP pipeline needs.
pub struct QueuedTrack {
    pub track_id: i64,
    /// The job that made this claim. Claims and saves are tied to that job so
    /// a worker from a canceled job cannot write into a later job.
    pub job_id: i64,
    pub title: String,
    pub path: String,
    /// Best available raw genre tag: track → album → artist.
    pub genre_hint: Option<String>,
    /// The `attempts` value this claim wrote.
    pub attempts: i64,
    /// A per-row generation token. It changes on every claim, so a stale worker
    /// cannot overwrite a new claim even if re-queueing reset `attempts`.
    pub claim_token: i64,
}

/// Atomically claims the next pending track for one active job (`pending → running`).
///
/// Single `UPDATE ... RETURNING` so two workers never take the same track.
/// The job predicate closes the cancellation/claim race: a worker cannot claim
/// after its job has been canceled or replaced. Only rows older than the target
/// algorithm version are eligible. Retry delays and locks are respected;
/// never-tried tracks go first. The per-row token makes every claim distinct.
pub async fn claim_next(
    pool: &DbPool,
    job_id: i64,
    version: i64,
) -> Result<Option<QueuedTrack>, AppError> {
    let now = now_rfc3339();
    let row = sqlx::query(
        r#"
        UPDATE track_analysis
        SET status = 'running', attempts = attempts + 1,
            claim_job_id = ?, claim_token = claim_token + 1, updated_at = ?
        WHERE track_id = (
            SELECT track_id FROM track_analysis
            WHERE status = 'pending'
              AND (next_attempt_at IS NULL OR next_attempt_at <= ?)
              AND version < ?
              AND locked = 0
              AND EXISTS (
                  SELECT 1 FROM analysis_jobs
                  WHERE id = ? AND status IN ('queued','running')
              )
            ORDER BY
              CASE WHEN attempts = 0 THEN 0 ELSE 1 END,
              next_attempt_at, track_id
            LIMIT 1
        )
        RETURNING track_id, attempts, claim_token
        "#,
    )
    .bind(job_id)
    .bind(&now)
    .bind(&now)
    .bind(version)
    .bind(job_id)
    .fetch_optional(pool)
    .await?;

    let Some(track_id) = row.as_ref().map(|r| r.get::<i64, _>("track_id")) else {
        return Ok(None);
    };
    let attempts = row.as_ref().map(|r| r.get::<i64, _>("attempts")).unwrap_or(0);
    let claim_token = row.map(|r| r.get::<i64, _>("claim_token")).unwrap_or(0);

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
        job_id,
        title: r.get("title"),
        path: r.get("path"),
        genre_hint: r.get("genre_hint"),
        attempts,
        claim_token,
    }))
}

/// Stores a successful analysis result. `locked` rows are left untouched.
///
/// The write only lands while the row is still `running` with the *same*
/// `attempts` this worker's claim produced (CODE_REVIEW №11): a cancel reset
/// (or a re-claim by another worker) makes the update a no-op and the result
/// `false`, so a stale worker can never resurrect a canceled/reset track.
#[allow(clippy::too_many_arguments)]
pub async fn save_result(
    pool: &DbPool,
    track_id: i64,
    job_id: i64,
    claim_token: i64,
    attempts: i64,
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
    sample_peak_dbfs: Option<f64>,
    // Whole-track LUFS-I (ITU-R BS.1770) for normalization; `None` when the
    // signal was silent or the analyzer could not run.
    integrated_lufs: Option<f64>,
    // Whole-track true peak in dBTP; `None` for silence or unsupported layouts.
    true_peak_dbtp: Option<f64>,
    dynamic_range_db: Option<f64>,
    spectral_centroid_hz: f64,
    spectral_flatness: f64,
    onset_rate: f64,
    genre_family: &str,
    mood_tags: &str,
    activity_tags: &str,
) -> Result<bool, AppError> {
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let result = sqlx::query(
        r#"
        UPDATE track_analysis
        SET status = 'done', version = ?, error = NULL, next_attempt_at = NULL,
            bpm = ?, bpm_confidence = ?, musical_key = ?, musical_mode = ?, key_confidence = ?,
            energy = ?, valence = ?, danceability = ?, acousticness = ?, instrumentalness = ?,
            loudness_lufs = ?, sample_peak_dbfs = ?, dynamic_range_db = ?, spectral_centroid_hz = ?,
            spectral_flatness = ?, onset_rate = ?, duration_analyzed_ms = ?,
            integrated_lufs = ?, true_peak_dbtp = ?,
            genre_family = ?, mood_tags = ?, activity_tags = ?,
            analyzed_at = ?, updated_at = ?, claim_job_id = NULL
        WHERE track_id = ? AND claim_job_id = ? AND claim_token = ?
          AND locked = 0 AND status = 'running' AND attempts = ?
          AND EXISTS (
              SELECT 1 FROM analysis_jobs
              WHERE id = ? AND status IN ('queued','running')
          )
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
    .bind(sample_peak_dbfs)
    .bind(dynamic_range_db)
    .bind(spectral_centroid_hz)
    .bind(spectral_flatness)
    .bind(onset_rate)
    .bind(duration_ms)
    .bind(integrated_lufs)
    .bind(true_peak_dbtp)
    .bind(genre_family)
    .bind(mood_tags)
    .bind(activity_tags)
    .bind(&now)
    .bind(&now)
    .bind(track_id)
    .bind(job_id)
    .bind(claim_token)
    .bind(attempts)
    .bind(job_id)
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() == 0 {
        tx.rollback().await?;
        return Ok(false);
    }
    // The terminal row and its counter are one transaction. A second worker
    // therefore cannot finish the job between these two writes.
    finish_save(tx, pool, track_id, job_id, claim_token, attempts, JobOutcome::Analyzed).await?;
    Ok(true)
}

/// Marks a track as permanently skipped (unsupported codec). Not retried.
/// Only lands while the row is still this worker's claim (see [`save_result`]).
pub async fn save_skipped(
    pool: &DbPool,
    track_id: i64,
    job_id: i64,
    claim_token: i64,
    attempts: i64,
    version: i64,
    reason: &str,
) -> Result<bool, AppError> {
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let result = sqlx::query(
        r#"
        UPDATE track_analysis
        SET status = 'skipped', version = ?, error = ?, updated_at = ?, claim_job_id = NULL
        WHERE track_id = ? AND claim_job_id = ? AND claim_token = ?
          AND locked = 0 AND status = 'running' AND attempts = ?
          AND EXISTS (
              SELECT 1 FROM analysis_jobs
              WHERE id = ? AND status IN ('queued','running')
          )
        "#,
    )
    .bind(version)
    .bind(reason)
    .bind(&now)
    .bind(track_id)
    .bind(job_id)
    .bind(claim_token)
    .bind(attempts)
    .bind(job_id)
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() == 0 {
        tx.rollback().await?;
        return Ok(false);
    }
    finish_save(tx, pool, track_id, job_id, claim_token, attempts, JobOutcome::Skipped).await?;
    Ok(true)
}

/// Records a failed attempt. The first two failures go back to `pending`
/// with delays of 1 min → 10 min; the third failure is terminal.
///
/// `attempts` is the value this worker's claim wrote. The job, claim-token,
/// and attempt guards prevent a stale worker from downgrading a re-claimed
/// track, and `locked = 0` keeps manual locks authoritative for every outcome.
pub async fn save_failed(
    pool: &DbPool,
    track_id: i64,
    job_id: i64,
    claim_token: i64,
    attempts: i64,
    error: &str,
) -> Result<bool, AppError> {
    let now = now_rfc3339();
    let (next_status, delay_secs) = match attempts {
        1 => ("pending", Some(60)),
        2 => ("pending", Some(600)),
        _ => ("failed", None),
    };

    let next = delay_secs.and_then(|s| {
        chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp() + s, 0)
            .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    });
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let outcome = if attempts <= 2 { JobOutcome::Retry } else { JobOutcome::Failed };
    let result = sqlx::query(
        r#"
        UPDATE track_analysis
        SET status = ?, error = ?, next_attempt_at = ?, updated_at = ?, claim_job_id = NULL
        WHERE track_id = ? AND claim_job_id = ? AND claim_token = ?
          AND locked = 0 AND status = 'running' AND attempts = ?
          AND EXISTS (
              SELECT 1 FROM analysis_jobs
              WHERE id = ? AND status IN ('queued','running')
          )
        "#,
    )
    .bind(next_status)
    .bind(error)
    .bind(&next)
    .bind(&now)
    .bind(track_id)
    .bind(job_id)
    .bind(claim_token)
    .bind(attempts)
    .bind(job_id)
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() == 0 {
        tx.rollback().await?;
        return Ok(false);
    }
    finish_save(tx, pool, track_id, job_id, claim_token, attempts, outcome).await?;
    Ok(true)
}

/// Applies a standalone counter adjustment. Track saves use [`update_job_tx`]
/// inside the same transaction as the row save; do not call this after a save.
pub async fn update_job(
    pool: &DbPool,
    job_id: i64,
    current_track: Option<&str>,
    outcome: JobOutcome,
) -> Result<(), AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    update_job_tx(&mut tx, job_id, current_track, None, outcome).await?;
    tx.commit().await?;
    Ok(())
}

/// The transactional counterpart used by saves and automatic apply. Keeping the
/// row update and counter update together prevents a drain from observing an
/// uncounted terminal row.
pub(crate) async fn update_job_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::sqlite::Sqlite>,
    job_id: i64,
    current_track: Option<&str>,
    track_id: Option<i64>,
    outcome: JobOutcome,
) -> Result<(), AppError> {
    let (processed_delta, analyzed, skipped, failed) = match outcome {
        JobOutcome::Analyzed => (1, 1, 0, 0),
        JobOutcome::Skipped => (1, 0, 1, 0),
        JobOutcome::Failed => (1, 0, 0, 1),
        JobOutcome::Retry | JobOutcome::Ignored => (0, 0, 0, 0),
    };
    sqlx::query(
        r#"
        UPDATE analysis_jobs
        SET processed = processed + ?,
            total = processed + ? + (
                SELECT COUNT(*) FROM track_analysis
                WHERE status IN ('pending','running') AND locked = 0
            ),
            analyzed = analyzed + ?,
            skipped = skipped + ?,
            failed = failed + ?,
            current_track = COALESCE(?, (SELECT title FROM tracks WHERE id = ?), current_track)
        WHERE id = ? AND status IN ('queued','running')
        "#,
    )
    .bind(processed_delta)
    .bind(processed_delta)
    .bind(analyzed)
    .bind(skipped)
    .bind(failed)
    .bind(current_track)
    .bind(track_id)
    .bind(job_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Returns this exact claim to the queue if its transaction could not commit.
/// The token predicate is essential: a recovery must never reset a newer claim.
pub(crate) async fn recover_claim(
    pool: &DbPool,
    track_id: i64,
    job_id: i64,
    claim_token: i64,
    attempts: i64,
) -> Result<(), AppError> {
    sqlx::query(
        r#"
        UPDATE track_analysis
        SET status = 'pending', claim_job_id = NULL, claim_token = claim_token + 1,
            error = NULL, next_attempt_at = NULL, updated_at = ?
        WHERE track_id = ? AND status = 'running' AND claim_job_id = ?
          AND claim_token = ? AND attempts = ? AND locked = 0
        "#,
    )
    .bind(now_rfc3339())
    .bind(track_id)
    .bind(job_id)
    .bind(claim_token)
    .bind(attempts)
    .execute(pool)
    .await?;
    Ok(())
}

/// Commits a track save and its counter update. If either write fails, roll
/// back and recover only the claim that was being saved; the row cannot remain
/// stuck in `running` because progress accounting failed.
async fn finish_save(
    mut tx: sqlx::Transaction<'_, sqlx::sqlite::Sqlite>,
    pool: &DbPool,
    track_id: i64,
    job_id: i64,
    claim_token: i64,
    attempts: i64,
    outcome: JobOutcome,
) -> Result<(), AppError> {
    if let Err(e) = update_job_tx(&mut tx, job_id, None, Some(track_id), outcome).await {
        tx.rollback().await?;
        recover_claim(pool, track_id, job_id, claim_token, attempts).await?;
        return Err(e);
    }
    if let Err(e) = tx.commit().await {
        recover_claim(pool, track_id, job_id, claim_token, attempts).await?;
        return Err(AppError::Db(e));
    }
    Ok(())
}

/// Refresh every active job after a manual queue/lock change. Usually there is
/// one active job; updating all also repairs legacy competing rows safely.
pub(crate) async fn refresh_active_job_totals_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::sqlite::Sqlite>,
) -> Result<(), AppError> {
    sqlx::query(
        r#"
        UPDATE analysis_jobs
        SET total = processed + (
            SELECT COUNT(*) FROM track_analysis
            WHERE status IN ('pending','running') AND locked = 0
        )
        WHERE status IN ('queued','running')
        "#,
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Recompute an active job's total after new tracks are queued. Pending rows
/// already in the backlog are not double-counted.
pub async fn refresh_job_total(pool: &DbPool, job_id: i64) -> Result<(), AppError> {
    sqlx::query(
        r#"
        UPDATE analysis_jobs
        SET total = processed + (
            SELECT COUNT(*) FROM track_analysis
            WHERE status IN ('pending','running') AND locked = 0
        )
        WHERE id = ? AND status IN ('queued','running')
        "#,
    )
    .bind(job_id)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Clone, Copy)]
pub enum JobOutcome {
    Analyzed,
    Skipped,
    Failed,
    /// A failed attempt was scheduled for another retry; it remains backlog.
    Retry,
    /// The save was rejected because the row was locked, reset, or the job was
    /// canceled; this is not a processed analysis outcome.
    Ignored,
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
               sample_peak_dbfs, integrated_lufs, true_peak_dbtp,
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

    // A manual edit must not overwrite or lock a live worker claim. The write
    // transaction makes the status/owner check and the edit atomic.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let state = sqlx::query("SELECT status, claim_job_id FROM track_analysis WHERE track_id = ?")
        .bind(track_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(state) = state else {
        tx.rollback().await?;
        return Err(AppError::NotFound(format!("трек {track_id} не найден")));
    };
    let status: String = state.get("status");
    let claim_job_id: Option<i64> = state.get("claim_job_id");
    if status == "running" || claim_job_id.is_some() {
        tx.rollback().await?;
        return Err(AppError::InvalidInput(
            "трек сейчас обрабатывается, повторите позже".into(),
        ));
    }

    sqlx::query(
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
    .execute(&mut *tx)
    .await?;
    refresh_active_job_totals_tx(&mut tx).await?;
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------

pub async fn create_job(pool: &DbPool, trigger: &str, _total: i64) -> Result<AnalysisJob, AppError> {
    // A job owns the shared queue, so concurrent starts must not create two
    // active jobs whose totals both describe the same backlog. BEGIN IMMEDIATE
    // makes the active-job check and insert one atomic operation.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing = sqlx::query_as::<_, AnalysisJob>(
        r#"
        SELECT id, "trigger", status, total, processed, analyzed, skipped, failed,
               current_track, error, started_at, finished_at
        FROM analysis_jobs
        WHERE status IN ('queued','running')
        ORDER BY id DESC LIMIT 1
        "#,
    )
    .fetch_optional(&mut *tx)
    .await?;

    if let Some(job) = existing {
        sqlx::query(
            r#"
            UPDATE analysis_jobs
            SET total = processed + (
                SELECT COUNT(*) FROM track_analysis
                WHERE status IN ('pending','running') AND locked = 0
            )
            WHERE id = ?
            "#,
        )
        .bind(job.id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return get_job(pool, job.id).await;
    }

    // Keep the public signature, but never trust a stale caller-supplied total:
    // the persisted total is the actual backlog inside the same write transaction.
    let result = sqlx::query(
        r#"
        INSERT INTO analysis_jobs ("trigger", status, total, started_at)
        VALUES (?, 'running', (
            SELECT COUNT(*) FROM track_analysis
            WHERE status IN ('pending','running') AND locked = 0
        ), ?)
        "#,
    )
    .bind(trigger)
    .bind(now_rfc3339())
    .execute(&mut *tx)
    .await?;
    let job_id = result.last_insert_rowid();
    tx.commit().await?;
    get_job(pool, job_id).await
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

/// Cancels an active job and returns its live claims to the queue in one
/// write transaction. The job predicate prevents a claim from landing between
/// the status change and recovery; scoping by `claim_job_id` protects claims
/// owned by a newer job.
pub async fn cancel_job(pool: &DbPool, job_id: i64) -> Result<bool, AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = now_rfc3339();
    let result = sqlx::query(
        r#"
        UPDATE analysis_jobs
        SET status = 'canceled', finished_at = ?
        WHERE id = ? AND status IN ('queued','running')
        "#,
    )
    .bind(&now)
    .bind(job_id)
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() == 0 {
        tx.rollback().await?;
        return Ok(false);
    }
    sqlx::query(
        r#"
        UPDATE track_analysis
        SET status = 'pending', claim_job_id = NULL, claim_token = claim_token + 1, updated_at = ?
        WHERE status = 'running' AND claim_job_id = ? AND locked = 0
        "#,
    )
    .bind(&now)
    .bind(job_id)
    .execute(&mut *tx)
    .await?;
    refresh_active_job_totals_tx(&mut tx).await?;
    tx.commit().await?;
    Ok(true)
}

/// Marks an active job done once its backlog is fully drained.
///
/// Never resets `running` rows here: they may be live claims owned by another
/// worker. Crash/cancel recovery is handled explicitly by `reset_running` and
/// `cancel`; resetting live claims would make their late saves fail.
pub async fn finish_if_drained(pool: &DbPool, job_id: i64) -> Result<bool, AppError> {
    // Keep the count and job status update in one write transaction. Do not
    // reset running rows: a live claim must remain owned by its worker.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let backlog: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM track_analysis WHERE status IN ('pending','running') AND locked = 0",
    )
    .fetch_one(&mut *tx)
    .await?;
    if backlog > 0 {
        tx.rollback().await?;
        return Ok(false);
    }
    // A terminal save and its counter update are separate statements. If another
    // worker sees backlog == 0 before that update, finishing now would lose the
    // just-saved track from `processed`/`total`. Wait until the counter invariant
    // holds; the worker's next loop will finish the job.
    let now = now_rfc3339();
    let result = sqlx::query(
        r#"
        UPDATE analysis_jobs
        SET status = 'done', total = processed, finished_at = ?
        WHERE id = ? AND status IN ('queued','running') AND processed = total
        "#,
    )
    .bind(&now)
    .bind(job_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(result.rows_affected() > 0)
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
        UPDATE track_analysis
        SET status = 'pending', claim_job_id = NULL, claim_token = claim_token + 1, updated_at = ?
        WHERE status = 'running' AND locked = 0
        "#,
    )
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Cancellation recovery is scoped to the canceled job. A new job may already
/// have live claims; they must not be reset by this operation.
pub async fn reset_running_for_job(pool: &DbPool, job_id: i64) -> Result<(), AppError> {
    sqlx::query(
        r#"
        UPDATE track_analysis
        SET status = 'pending', claim_job_id = NULL, claim_token = claim_token + 1, updated_at = ?
        WHERE status = 'running' AND claim_job_id = ? AND locked = 0
        "#,
    )
    .bind(now_rfc3339())
    .bind(job_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// App crash recovery: `running` tracks go back to `pending`, stale jobs are
/// canceled.
pub async fn reset_running(pool: &DbPool) -> Result<(), AppError> {
    // Startup recovery is atomic: no worker can claim a row after the rows are
    // reset but before the old jobs are canceled.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = now_rfc3339();
    sqlx::query(
        r#"
        UPDATE track_analysis
        SET status = 'pending', claim_job_id = NULL, claim_token = claim_token + 1, updated_at = ?
        WHERE status = 'running' AND locked = 0
        "#,
    )
    .bind(&now)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE analysis_jobs SET status = 'canceled', finished_at = ? WHERE status IN ('queued','running')",
    )
    .bind(&now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Re-queues tracks whose algorithm version is outdated (never `locked`).
pub async fn reset_versions(pool: &DbPool, version: i64) -> Result<u64, AppError> {
    let result = sqlx::query(
        r#"
        UPDATE track_analysis
        SET status = 'pending', attempts = 0, next_attempt_at = NULL,
            claim_job_id = NULL, claim_token = claim_token + 1, updated_at = ?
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
/// Empty `track_ids` means the whole library. `locked` and live `running` rows
/// are never touched.
async fn queue_tracks_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::sqlite::Sqlite>,
    track_ids: &[i64],
    force: bool,
    version: i64,
) -> Result<u64, AppError> {
    let set_clause = if force {
        "status = 'pending', version = 0, attempts = 0, next_attempt_at = NULL,
         claim_job_id = NULL, claim_token = claim_token + 1, updated_at = ?"
    } else {
        "status = 'pending', attempts = 0, next_attempt_at = NULL, error = NULL,
         claim_job_id = NULL, claim_token = claim_token + 1, updated_at = ?"
    };
    let eligibility = if force {
        String::new()
    } else {
        format!(" AND (version < {version} OR status = 'failed')")
    };
    let now = now_rfc3339();

    let mut count = 0;
    if track_ids.is_empty() {
        // A live claim must not be reset: another worker could claim it with
        // the same attempt number and the original worker's late save would
        // then be accepted. Pending rows are safe to refresh.
        let sql = format!("UPDATE track_analysis SET {set_clause} WHERE locked = 0 AND status <> 'running'{eligibility}");
        count = sqlx::query(crate::sqlsafe::safe(sql))
            .bind(now)
            .execute(&mut **tx)
            .await?
            .rows_affected();
        return Ok(count);
    }

    for chunk in track_ids.chunks(400) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        // Built from a fixed placeholder list only — ids are bind parameters.
        let sql = format!(
            "UPDATE track_analysis SET {set_clause} WHERE locked = 0 AND status <> 'running' AND track_id IN ({placeholders}){eligibility}"
        );
        let mut query = sqlx::query(crate::sqlsafe::safe(sql)).bind(&now);
        for id in chunk {
            query = query.bind(id);
        }
        count += query.execute(&mut **tx).await?.rows_affected();
    }
    Ok(count)
}

pub async fn queue_tracks(
    pool: &DbPool,
    track_ids: &[i64],
    force: bool,
    version: i64,
) -> Result<u64, AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let count = queue_tracks_tx(&mut tx, track_ids, force, version).await?;
    refresh_active_job_totals_tx(&mut tx).await?;
    tx.commit().await?;
    Ok(count)
}

/// Queue requested tracks and select/create the active job in one write
/// transaction. This closes the start-versus-drain race: if draining wins, the
/// new backlog gets a replacement job; if starting wins, draining sees the backlog.
pub async fn start_job(
    pool: &DbPool,
    trigger: &str,
    track_ids: &[i64],
    force: bool,
    version: i64,
) -> Result<AnalysisJob, AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    queue_tracks_tx(&mut tx, track_ids, force, version).await?;
    let existing = sqlx::query_as::<_, AnalysisJob>(
        r#"
        SELECT id, "trigger", status, total, processed, analyzed, skipped, failed,
               current_track, error, started_at, finished_at
        FROM analysis_jobs
        WHERE status IN ('queued','running')
        ORDER BY id DESC LIMIT 1
        "#,
    )
    .fetch_optional(&mut *tx)
    .await?;

    if let Some(job) = existing {
        sqlx::query(
            r#"
            UPDATE analysis_jobs
            SET total = processed + (
                SELECT COUNT(*) FROM track_analysis
                WHERE status IN ('pending','running') AND locked = 0
            )
            WHERE id = ?
            "#,
        )
        .bind(job.id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return get_job(pool, job.id).await;
    }

    let result = sqlx::query(
        r#"
        INSERT INTO analysis_jobs ("trigger", status, total, started_at)
        VALUES (?, 'running', (
            SELECT COUNT(*) FROM track_analysis
            WHERE status IN ('pending','running') AND locked = 0
        ), ?)
        "#,
    )
    .bind(trigger)
    .bind(now_rfc3339())
    .execute(&mut *tx)
    .await?;
    let job_id = result.last_insert_rowid();
    tx.commit().await?;
    get_job(pool, job_id).await
}
