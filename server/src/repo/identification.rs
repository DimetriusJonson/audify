//! Persistence for metadata identification: the `track_identification` rows
//! and the `identification_jobs` progress rows (plan §9.1).
//!
//! Mirrors `repo/analysis.rs`: one atomic, job-owned claim per track, token-
//! and attempt-guarded saves so a stale worker cannot overwrite a re-queued
//! track, and the same retry ladder (1 min → 10 min → terminal third failure).

use sqlx::Row;

use crate::db::DbPool;
use crate::error::AppError;
use crate::identification::merge::missing_to_json;
use crate::identification::providers::LookupResult;
use crate::models::{IdentificationJob, IdentificationStatus, TrackIdentification, now_rfc3339};

/// A track claimed by a worker: what the pipeline needs to identify it.
pub struct QueuedTrack {
    pub track_id: i64,
    /// The job that made this claim. All automatic saves, including the apply
    /// transaction, are restricted to this owner and token.
    pub job_id: i64,
    pub title: String,
    pub path: String,
    /// The `attempts` value this claim wrote.
    pub attempts: i64,
    /// A per-row generation token; unlike `attempts`, it never resets when a
    /// track is re-queued.
    pub claim_token: i64,
    /// The fingerprint stored on the row, when one was computed before: a
    /// retry never re-decodes the file.
    pub fingerprint: Option<String>,
    pub fingerprint_hash: Option<String>,
    pub fingerprint_algo: Option<i64>,
    pub duration_s: Option<i64>,
}

/// Atomically claims the next pending track for one active job
/// (`pending → running`, plan §9.2). The job predicate closes the
/// cancellation/claim race, and the token distinguishes every claim even when
/// a reset restored the same attempt number.
pub async fn claim_next(
    pool: &DbPool,
    job_id: i64,
    version: i64,
) -> Result<Option<QueuedTrack>, AppError> {
    let now = now_rfc3339();
    let row = sqlx::query(
        r#"
        UPDATE track_identification
        SET status = 'running', attempts = attempts + 1,
            claim_job_id = ?, claim_token = claim_token + 1, updated_at = ?
        WHERE track_id = (
            SELECT track_id
            FROM track_identification
            WHERE status = 'pending'
              AND locked = 0
              AND (next_attempt_at IS NULL OR next_attempt_at <= ?)
              -- `<=`: opted-in re-queued rows keep the current version stamp;
              -- only rows from a newer pipeline stay out.
              AND version <= ?
              AND EXISTS (
                  SELECT 1 FROM identification_jobs
                  WHERE id = ? AND status IN ('queued','running')
              )
            ORDER BY
              CASE WHEN attempts = 0 THEN 0 ELSE 1 END,
              next_attempt_at,
              track_id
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
               ti.fingerprint, ti.fingerprint_hash, ti.fingerprint_algo, ti.duration_s
        FROM tracks t
        JOIN track_identification ti ON ti.track_id = t.id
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
        attempts,
        claim_token,
        fingerprint: r.get("fingerprint"),
        fingerprint_hash: r.get("fingerprint_hash"),
        fingerprint_algo: r.get("fingerprint_algo"),
        duration_s: r.get("duration_s"),
    }))
}

/// Persists a computed fingerprint only while this exact claim is still live.
/// A stale worker must not overwrite a fingerprint belonging to a newer claim.
#[allow(clippy::too_many_arguments)]
pub async fn save_fingerprint(
    pool: &DbPool,
    track_id: i64,
    job_id: i64,
    claim_token: i64,
    attempts: i64,
    fingerprint_b64: &str,
    fingerprint_hash: &str,
    algo: i64,
    duration_s: i64,
) -> Result<bool, AppError> {
    let now = now_rfc3339();
    let result = sqlx::query(
        r#"
        UPDATE track_identification
        SET fingerprint = ?, fingerprint_hash = ?, fingerprint_algo = ?,
            duration_s = ?, updated_at = ?
        WHERE track_id = ? AND claim_job_id = ? AND claim_token = ?
          AND locked = 0 AND status = 'running' AND attempts = ?
          AND EXISTS (
              SELECT 1 FROM identification_jobs
              WHERE id = ? AND status IN ('queued','running')
          )
        "#,
    )
    .bind(fingerprint_b64)
    .bind(fingerprint_hash)
    .bind(algo)
    .bind(duration_s)
    .bind(&now)
    .bind(track_id)
    .bind(job_id)
    .bind(claim_token)
    .bind(attempts)
    .bind(job_id)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// Stores a lookup result only while the row is still this worker's claim.
/// The candidate JSON is kept for the review UI.
#[allow(clippy::too_many_arguments)]
pub async fn save_result(
    pool: &DbPool,
    track_id: i64,
    job_id: i64,
    claim_token: i64,
    attempts: i64,
    version: i64,
    result: &LookupResult,
    status: &str,
) -> Result<bool, AppError> {
    let now = now_rfc3339();
    let candidate = serde_json::to_string(&result.candidate)
        .map_err(|e| AppError::invalid(format!("кандидат: {e}")))?;
    let outcome = match status {
        "done" => JobOutcome::Identified,
        "review" => JobOutcome::Review,
        "no_match" => JobOutcome::NoMatch,
        _ => return Err(AppError::invalid(format!("неподдерживаемый статус: {status}"))),
    };
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    let row = sqlx::query(
        r#"
        UPDATE track_identification
        SET status = ?, version = ?, error = NULL, next_attempt_at = NULL,
            source = ?, acoustid_id = ?, release_group_mbid = ?, match_score = ?,
            candidate = ?, identified_at = ?, updated_at = ?, claim_job_id = NULL,
            claim_token = claim_token + 1, tags_written_at = NULL, tag_error = NULL
        WHERE track_id = ? AND claim_job_id = ? AND claim_token = ?
          AND locked = 0 AND status = 'running' AND attempts = ?
          AND EXISTS (
              SELECT 1 FROM identification_jobs
              WHERE id = ? AND status IN ('queued','running')
          )
        "#,
    )
    .bind(status)
    .bind(version)
    .bind(result.source.clone())
    .bind(&result.candidate.acoustid_id)
    .bind(&result.candidate.release_group_mbid)
    .bind(result.score)
    .bind(&candidate)
    .bind(&now)
    .bind(&now)
    .bind(track_id)
    .bind(job_id)
    .bind(claim_token)
    .bind(attempts)
    .bind(job_id)
    .execute(&mut *tx)
    .await?;
    if row.rows_affected() == 0 {
        tx.rollback().await?;
        return Ok(false);
    }
    finish_save(tx, pool, track_id, job_id, claim_token, attempts, outcome).await?;
    Ok(true)
}

/// Marks a track permanently skipped, without touching a lock or another claim.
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
        UPDATE track_identification
        SET status = 'skipped', version = ?, error = ?, updated_at = ?, claim_job_id = NULL,
            claim_token = claim_token + 1, tags_written_at = NULL, tag_error = NULL
        WHERE track_id = ? AND claim_job_id = ? AND claim_token = ?
          AND locked = 0 AND status = 'running' AND attempts = ?
          AND EXISTS (
              SELECT 1 FROM identification_jobs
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

/// Records a failed attempt: first two failures return to `pending` with delays
/// of 1 min and 10 min; the third failure is terminal.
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
    let outcome = if attempts <= 2 { JobOutcome::Retry } else { JobOutcome::Failed };
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let result = sqlx::query(
        r#"
        UPDATE track_identification
        SET status = ?, error = ?, next_attempt_at = ?, updated_at = ?, claim_job_id = NULL,
            claim_token = claim_token + 1, tags_written_at = NULL, tag_error = NULL
        WHERE track_id = ? AND claim_job_id = ? AND claim_token = ?
          AND locked = 0 AND status = 'running' AND attempts = ?
          AND EXISTS (
              SELECT 1 FROM identification_jobs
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

/// Marks a track `done` with no changes, only if its claim is still live.
pub async fn save_done_empty(
    pool: &DbPool,
    track_id: i64,
    job_id: i64,
    claim_token: i64,
    attempts: i64,
    version: i64,
) -> Result<bool, AppError> {
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let result = sqlx::query(
        r#"
        UPDATE track_identification
        SET status = 'done', version = ?, error = NULL, next_attempt_at = NULL,
            identified_at = ?, updated_at = ?, claim_job_id = NULL,
            claim_token = claim_token + 1, tags_written_at = NULL, tag_error = NULL
        WHERE track_id = ? AND claim_job_id = ? AND claim_token = ?
          AND locked = 0 AND status = 'running' AND attempts = ?
          AND EXISTS (
              SELECT 1 FROM identification_jobs
              WHERE id = ? AND status IN ('queued','running')
          )
        "#,
    )
    .bind(version)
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
    finish_save(tx, pool, track_id, job_id, claim_token, attempts, JobOutcome::Nothing).await?;
    Ok(true)
}

// ---------------------------------------------------------------------------
// Apply transaction helpers (plan §8.3)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Queue management
// ---------------------------------------------------------------------------

/// The `track_identification` row of one track (API `GET /api/tracks/:id/identification`).
/// The UI works with the candidate JSON instead of the MBID columns.
pub async fn get_identification(
    pool: &DbPool,
    track_id: i64,
) -> Result<Option<TrackIdentification>, AppError> {
    let row = sqlx::query(
        r#"
        SELECT ti.track_id, ti.status, ti.match_score AS score, ti.source,
               ti.missing_fields, ti.applied_fields, ti.locked, ti.candidate,
               ti.error, ti.tags_written_at, ti.tag_error,
               t.title, ar.name AS artist_name
        FROM track_identification ti
        JOIN tracks t ON t.id = ti.track_id
        JOIN artists ar ON ar.id = t.artist_id
        WHERE ti.track_id = ?
        "#,
    )
    .bind(track_id)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };

    let candidate_json: Option<String> = row.get("candidate");
    let candidate = candidate_json.as_deref().and_then(|j| serde_json::from_str(j).ok());

    Ok(Some(TrackIdentification {
        track_id: row.get("track_id"),
        title: row.get("title"),
        artist_name: row.get("artist_name"),
        status: row.get("status"),
        score: row.get("score"),
        source: row.get("source"),
        missing_fields: serde_json::from_str::<Vec<String>>(row.get("missing_fields"))
            .unwrap_or_default(),
        applied_fields: serde_json::from_str::<Vec<String>>(row.get("applied_fields"))
            .unwrap_or_default(),
        locked: row.get::<i64, _>("locked") != 0,
        candidate,
        error: row.get("error"),
        tags_written_at: row.get("tags_written_at"),
        tag_error: row.get("tag_error"),
    }))
}

/// Tracks waiting in the queue (status `review`), best score first.
pub async fn review_list(pool: &DbPool, limit: i64) -> Result<Vec<TrackIdentification>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT ti.track_id, ti.status, ti.match_score AS score, ti.source,
               ti.missing_fields, ti.applied_fields, ti.locked, ti.candidate,
               ti.error, ti.tags_written_at, ti.tag_error,
               t.title, ar.name AS artist_name
        FROM track_identification ti
        JOIN tracks t ON t.id = ti.track_id
        JOIN artists ar ON ar.id = t.artist_id
        WHERE ti.status = 'review'
        ORDER BY ti.match_score DESC, ti.track_id
        LIMIT ?
        "#,
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;

    rows.iter()
        .map(|row| {
            let candidate_json: Option<String> = row.get("candidate");
            let candidate = candidate_json.as_deref().and_then(|j| serde_json::from_str(j).ok());
            Ok(crate::models::TrackIdentification {
                track_id: row.get("track_id"),
                title: row.get("title"),
                artist_name: row.get("artist_name"),
                status: row.get("status"),
                score: row.get("score"),
                source: row.get("source"),
                missing_fields: serde_json::from_str(row.get("missing_fields")).unwrap_or_default(),
                applied_fields: serde_json::from_str(row.get("applied_fields")).unwrap_or_default(),
                locked: row.get::<i64, _>("locked") != 0,
                candidate,
                error: row.get("error"),
                tags_written_at: row.get("tags_written_at"),
                tag_error: row.get("tag_error"),
            })
        })
        .collect()
}

/// Library-wide identification counters (plan §10.1). The settings-driven
/// fields are filled by the caller (manager reads them from the DB).
pub async fn status_counts(
    pool: &DbPool,
    version: i64,
    settings: &IdentificationSettings,
) -> Result<IdentificationStatus, AppError> {
    let row = sqlx::query(
        r#"
        SELECT COUNT(*) AS total,
               SUM(CASE WHEN status = 'done' AND version = ? THEN 1 ELSE 0 END) AS done,
               SUM(CASE WHEN status = 'review' THEN 1 ELSE 0 END) AS review,
               SUM(CASE WHEN status = 'no_match' THEN 1 ELSE 0 END) AS no_match,
               SUM(CASE WHEN status IN ('pending','running') AND locked = 0 THEN 1 ELSE 0 END) AS pending,
               SUM(CASE WHEN status = 'failed' THEN 1 ELSE 0 END) AS failed,
               SUM(CASE WHEN status = 'skipped' THEN 1 ELSE 0 END) AS skipped,
               SUM(CASE WHEN status IN ('pending','running') AND locked = 1 THEN 1 ELSE 0 END) AS locked
        FROM track_identification
        "#,
    )
    .bind(version)
    .fetch_one(pool)
    .await?;

    let get = |name: &str| -> i64 { row.try_get::<i64, _>(name).unwrap_or(0) };
    let job = active_job(pool).await?;

    Ok(IdentificationStatus {
        status: if job.as_ref().is_some_and(|j| j.is_active()) { "running" } else { "idle" }.into(),
        total: get("total"),
        done: get("done"),
        review: get("review"),
        no_match: get("no_match"),
        pending: get("pending"),
        failed: get("failed"),
        skipped: get("skipped"),
        locked: get("locked"),
        version,
        enabled: settings.enabled,
        write_tags: settings.write_tags,
        key_set: !settings.acoustid_key.is_empty(),
        auto_apply_score: settings.auto_apply_score,
        review_score: settings.review_score,
        disabled_reason: settings.disabled_reason(),
        job,
    })
}

/// The settings snapshot the pipeline decides against (plan §16).
#[derive(Debug, Clone)]
pub struct IdentificationSettings {
    pub enabled: bool,
    pub write_tags: bool,
    pub download_covers: bool,
    pub acoustid_key: String,
    pub auto_apply_score: f64,
    pub review_score: f64,
    pub cache_days: i64,
    pub has_consent: bool,
}

impl IdentificationSettings {
    /// `no_key|disabled|no_consent|None` (plan §10.1).
    pub fn disabled_reason(&self) -> Option<String> {
        if self.acoustid_key.is_empty() {
            return Some("no_key".into());
        }
        if !self.enabled {
            return Some("disabled".into());
        }
        if !self.has_consent {
            return Some("no_consent".into());
        }
        None
    }
}

impl Default for IdentificationSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            write_tags: true,
            download_covers: true,
            acoustid_key: String::new(),
            auto_apply_score: 0.85,
            review_score: 0.65,
            cache_days: 30,
            has_consent: false,
        }
    }
}

/// Loads the settings snapshot (plan §16). Key resolution order: the setting
/// overrides the environment, which overrides the build-time value.
pub async fn load_settings(pool: &DbPool) -> Result<IdentificationSettings, AppError> {
    let map = crate::repo::settings::all(pool).await?;
    let get = |key: &str| map.get(key).cloned();
    let flag =
        |key: &str, default: bool| get(key).map(|v| v == "true" || v == "1").unwrap_or(default);
    let number = |key: &str, default: f64| get(key).and_then(|v| v.parse().ok()).unwrap_or(default);

    let key = get("metadata.acoustid_key")
        .filter(|k| !k.trim().is_empty())
        .or_else(|| std::env::var("AUDIFY_ACOUSTID_KEY").ok().filter(|k| !k.trim().is_empty()))
        .or_else(|| option_env!("AUDIFY_ACOUSTID_KEY").map(str::to_string))
        .unwrap_or_default();

    Ok(IdentificationSettings {
        enabled: flag("metadata.enabled", false),
        write_tags: flag("metadata.write_tags", true),
        download_covers: flag("metadata.download_covers", true),
        acoustid_key: key.trim().to_string(),
        auto_apply_score: number("metadata.auto_apply_score", 0.85),
        review_score: number("metadata.review_score", 0.65),
        cache_days: get("metadata.cache_days").and_then(|v| v.parse().ok()).unwrap_or(30),
        has_consent: get("metadata.consent_at").is_some_and(|v| !v.trim().is_empty()),
    })
}

// ---------------------------------------------------------------------------
// Jobs (plan §9.1)
// ---------------------------------------------------------------------------

pub async fn create_job(
    pool: &DbPool,
    trigger: &str,
    _total: i64,
) -> Result<IdentificationJob, AppError> {
    // The queue is shared, so concurrent starts must return the one active job
    // rather than create two jobs describing the same backlog.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing = sqlx::query_as::<_, IdentificationJob>(
        r#"
        SELECT id, "trigger", status, total, processed, identified, review, no_match,
               skipped, failed, current_track, error, started_at, finished_at
        FROM identification_jobs
        WHERE status IN ('queued','running')
        ORDER BY id DESC LIMIT 1
        "#,
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(job) = existing {
        sqlx::query(
            r#"
            UPDATE identification_jobs
            SET total = processed + (
                SELECT COUNT(*) FROM track_identification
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

    // Keep the public signature, but derive the persisted total from the actual
    // backlog inside the same write transaction rather than trusting a stale argument.
    let result = sqlx::query(
        r#"
        INSERT INTO identification_jobs ("trigger", status, total, started_at)
        VALUES (?, 'running', (
            SELECT COUNT(*) FROM track_identification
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

pub async fn get_job(pool: &DbPool, job_id: i64) -> Result<IdentificationJob, AppError> {
    let job = sqlx::query_as::<_, IdentificationJob>(
        r#"
        SELECT id, "trigger", status, total, processed, identified, review, no_match,
               skipped, failed, current_track, error, started_at, finished_at
        FROM identification_jobs WHERE id = ?
        "#,
    )
    .bind(job_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("задача идентификации {job_id} не найдена")))?;
    Ok(job)
}

/// The queued/running job, if any.
pub async fn active_job(pool: &DbPool) -> Result<Option<IdentificationJob>, AppError> {
    let job = sqlx::query_as::<_, IdentificationJob>(
        r#"
        SELECT id, "trigger", status, total, processed, identified, review, no_match,
               skipped, failed, current_track, error, started_at, finished_at
        FROM identification_jobs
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
        UPDATE identification_jobs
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

/// Atomically cancels an active job and resets only its own unlocked claims.
pub async fn cancel_job(pool: &DbPool, job_id: i64) -> Result<bool, AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = now_rfc3339();
    let result = sqlx::query(
        r#"
        UPDATE identification_jobs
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
        UPDATE track_identification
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

#[derive(Clone, Copy)]
pub enum JobOutcome {
    /// Auto-applied (status `done`).
    Identified,
    /// Kept for manual review.
    Review,
    /// No candidate above the review threshold.
    NoMatch,
    /// Skipped without network (`disabled|no_key|no_consent|codec|too_short`).
    Skipped,
    Failed,
    /// Nothing to do: the track is fully tagged.
    Nothing,
    /// A failed attempt remains pending for another retry.
    Retry,
    /// The save was rejected because the claim, lock, or job changed.
    Ignored,
}

/// Applies one terminal outcome and keeps `total = processed + current backlog`.
/// Retries and ignored stale saves are not processed tracks. The single UPDATE
/// makes the counter and total changes atomic; inactive jobs are frozen.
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

/// Transactional counterpart used by terminal track saves and automatic apply.
/// `track_id` supplies the current title without a second database read.
pub(crate) async fn update_job_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::sqlite::Sqlite>,
    job_id: i64,
    current_track: Option<&str>,
    track_id: Option<i64>,
    outcome: JobOutcome,
) -> Result<(), AppError> {
    let (processed_delta, identified, review, no_match, skipped, failed) = match outcome {
        JobOutcome::Identified => (1, 1, 0, 0, 0, 0),
        JobOutcome::Review => (1, 0, 1, 0, 0, 0),
        JobOutcome::NoMatch => (1, 0, 0, 1, 0, 0),
        JobOutcome::Skipped => (1, 0, 0, 0, 1, 0),
        // A fully tagged track is processed, not a settings-driven skip.
        JobOutcome::Nothing => (1, 0, 0, 0, 0, 0),
        JobOutcome::Failed => (1, 0, 0, 0, 0, 1),
        JobOutcome::Retry | JobOutcome::Ignored => (0, 0, 0, 0, 0, 0),
    };
    sqlx::query(
        r#"
        UPDATE identification_jobs
        SET processed = processed + ?,
            total = processed + ? + (
                SELECT COUNT(*) FROM track_identification
                WHERE status IN ('pending','running') AND locked = 0
            ),
            identified = identified + ?,
            review = review + ?,
            no_match = no_match + ?,
            skipped = skipped + ?,
            failed = failed + ?,
            current_track = COALESCE(?, (SELECT title FROM tracks WHERE id = ?), current_track)
        WHERE id = ? AND status IN ('queued','running')
        "#,
    )
    .bind(processed_delta)
    .bind(processed_delta)
    .bind(identified)
    .bind(review)
    .bind(no_match)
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
/// The token predicate prevents recovery from touching a newer worker's claim.
pub(crate) async fn recover_claim(
    pool: &DbPool,
    track_id: i64,
    job_id: i64,
    claim_token: i64,
    attempts: i64,
) -> Result<(), AppError> {
    sqlx::query(
        r#"
        UPDATE track_identification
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

/// Commits a track save and its counter update atomically. A failed counter or
/// commit recovers the exact claim instead of leaving it stuck in `running`.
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

/// Refresh all active jobs after a manual queue/lock change.
pub(crate) async fn refresh_active_job_totals_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::sqlite::Sqlite>,
) -> Result<(), AppError> {
    sqlx::query(
        r#"
        UPDATE identification_jobs
        SET total = processed + (
            SELECT COUNT(*) FROM track_identification
            WHERE status IN ('pending','running') AND locked = 0
        )
        WHERE status IN ('queued','running')
        "#,
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Recomputes an active job's total after queue changes without double-counting
/// rows that were already pending.
pub async fn refresh_job_total(pool: &DbPool, job_id: i64) -> Result<(), AppError> {
    sqlx::query(
        r#"
        UPDATE identification_jobs
        SET total = processed + (
            SELECT COUNT(*) FROM track_identification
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

/// Manual rejection is allowed only outside a live worker claim. The write
/// transaction and owner predicate prevent a concurrent claim from being
/// overwritten; the lock remains authoritative afterward.
pub async fn reject_track(pool: &DbPool, track_id: i64) -> Result<(), AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let state = sqlx::query("SELECT status, claim_job_id FROM track_identification WHERE track_id = ?")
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

    let result = sqlx::query(
        r#"
        UPDATE track_identification
        SET status = 'no_match', locked = 1, claim_job_id = NULL,
            claim_token = claim_token + 1, tags_written_at = NULL, tag_error = NULL,
            updated_at = ?
        WHERE track_id = ? AND status <> 'running' AND claim_job_id IS NULL
        "#,
    )
    .bind(now_rfc3339())
    .bind(track_id)
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() == 0 {
        tx.rollback().await?;
        return Err(AppError::InvalidInput("захват трека изменился".into()));
    }
    refresh_active_job_totals_tx(&mut tx).await?;
    tx.commit().await?;
    Ok(())
}

/// Manual lock/unlock never overwrites a live claim. Locking a review row also
/// removes it from the review list; unlocking a pending row makes it eligible
/// again and refreshes the active job's actual backlog.
pub async fn set_lock(pool: &DbPool, track_id: i64, locked: bool) -> Result<(), AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let state = sqlx::query("SELECT status, claim_job_id FROM track_identification WHERE track_id = ?")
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

    let flag = i64::from(locked);
    let result = sqlx::query(
        r#"
        UPDATE track_identification
        SET locked = ?,
            status = CASE WHEN ? = 1 AND status = 'review' THEN 'no_match' ELSE status END,
            claim_job_id = NULL, claim_token = claim_token + 1, updated_at = ?
        WHERE track_id = ? AND status <> 'running' AND claim_job_id IS NULL
        "#,
    )
    .bind(flag)
    .bind(flag)
    .bind(now_rfc3339())
    .bind(track_id)
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() == 0 {
        tx.rollback().await?;
        return Err(AppError::InvalidInput("захват трека изменился".into()));
    }
    refresh_active_job_totals_tx(&mut tx).await?;
    tx.commit().await?;
    Ok(())
}

/// Marks an active job done once its backlog is fully drained. Live `running`
/// claims are never reset here; crash/cancel recovery handles them explicitly.
pub async fn finish_if_drained(pool: &DbPool, job_id: i64) -> Result<bool, AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let backlog: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM track_identification WHERE status IN ('pending','running') AND locked = 0",
    )
    .fetch_one(&mut *tx)
    .await?;
    if backlog > 0 {
        tx.rollback().await?;
        return Ok(false);
    }
    // Do not finish between a terminal save and its counter update. Otherwise
    // another worker could mark the job done with `processed` still too low.
    let now = now_rfc3339();
    let result = sqlx::query(
        r#"
        UPDATE identification_jobs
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

/// Tracks waiting to be (or currently being) identified.
pub async fn backlog_count(pool: &DbPool) -> Result<i64, AppError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM track_identification WHERE status IN ('pending','running') AND locked = 0",
    )
    .fetch_one(pool)
    .await?;
    Ok(count)
}

/// Crash recovery: unlocked `running` tracks go back to `pending` and their
/// ownership is cleared. Locked rows remain manually managed.
pub async fn reset_running_tracks(pool: &DbPool) -> Result<(), AppError> {
    let now = now_rfc3339();
    sqlx::query(
        r#"
        UPDATE track_identification
        SET status = 'pending', claim_job_id = NULL, claim_token = claim_token + 1, updated_at = ?
        WHERE status = 'running' AND locked = 0
        "#,
    )
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Cancellation recovery is scoped to the canceled job; it must not reset a
/// newer job's live claims.
pub async fn reset_running_for_job(pool: &DbPool, job_id: i64) -> Result<(), AppError> {
    sqlx::query(
        r#"
        UPDATE track_identification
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

/// App crash recovery, atomic with cancellation of stale jobs.
pub async fn reset_running(pool: &DbPool) -> Result<(), AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = now_rfc3339();
    sqlx::query(
        r#"
        UPDATE track_identification
        SET status = 'pending', claim_job_id = NULL, claim_token = claim_token + 1, updated_at = ?
        WHERE status = 'running' AND locked = 0
        "#,
    )
    .bind(&now)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE identification_jobs SET status = 'canceled', finished_at = ? WHERE status IN ('queued','running')",
    )
    .bind(&now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Re-queues tracks whose identification version is outdated (never `locked`).
pub async fn reset_versions(pool: &DbPool, version: i64) -> Result<u64, AppError> {
    let result = sqlx::query(
        r#"
        UPDATE track_identification
        SET status = 'pending', attempts = 0, next_attempt_at = NULL,
            claim_job_id = NULL, claim_token = claim_token + 1, updated_at = ?
        WHERE version < ? AND locked = 0 AND status IN ('done','failed','skipped','review','no_match')
        "#,
    )
    .bind(now_rfc3339())
    .bind(version)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// Re-queues tracks for identification (plan §10.2). `force` resets
/// `done/review/no_match`; `retry_no_match`/`retry_failed` opt those states
/// back in individually. Empty `track_ids` means the whole library.
/// `locked` and live `running` rows are never touched.
#[allow(clippy::too_many_arguments)]
async fn queue_tracks_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::sqlite::Sqlite>,
    track_ids: &[i64],
    force: bool,
    retry_no_match: bool,
    retry_failed: bool,
    version: i64,
) -> Result<u64, AppError> {
    let now = now_rfc3339();
    let mut states: Vec<&str> = Vec::new();
    if force {
        states.extend(["done", "review", "no_match"]);
    }
    if retry_no_match {
        states.push("no_match");
    }
    if retry_failed {
        states.push("failed");
    }
    let set_clause = if force {
        "status = 'pending', version = 0, attempts = 0, next_attempt_at = NULL, error = NULL,
         claim_job_id = NULL, claim_token = claim_token + 1, updated_at = ?"
    } else {
        "status = 'pending', attempts = 0, next_attempt_at = NULL, error = NULL,
         claim_job_id = NULL, claim_token = claim_token + 1, updated_at = ?"
    };
    let mut conditions: Vec<String> = vec![format!("version < {version}")];
    for state in &states {
        conditions.push(format!("status = '{state}'"));
    }
    let eligibility = format!(" AND ({})", conditions.join(" OR "));

    let mut count = 0;
    if track_ids.is_empty() {
        let sql =
            format!("UPDATE track_identification SET {set_clause} WHERE locked = 0 AND status <> 'running'{eligibility}");
        count = sqlx::query(crate::sqlsafe::safe(sql))
            .bind(&now)
            .execute(&mut **tx)
            .await?
            .rows_affected();
        return Ok(count);
    }
    for chunk in track_ids.chunks(400) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "UPDATE track_identification SET {set_clause} \
             WHERE locked = 0 AND status <> 'running' AND track_id IN ({placeholders}){eligibility}"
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
    retry_no_match: bool,
    retry_failed: bool,
    version: i64,
) -> Result<u64, AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let count = queue_tracks_tx(&mut tx, track_ids, force, retry_no_match, retry_failed, version).await?;
    refresh_active_job_totals_tx(&mut tx).await?;
    tx.commit().await?;
    Ok(count)
}

/// Atomically queues tracks and selects/creates the active identification job.
pub async fn start_job(
    pool: &DbPool,
    trigger: &str,
    track_ids: &[i64],
    force: bool,
    retry_no_match: bool,
    retry_failed: bool,
    version: i64,
) -> Result<IdentificationJob, AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    queue_tracks_tx(&mut tx, track_ids, force, retry_no_match, retry_failed, version).await?;
    let existing = sqlx::query_as::<_, IdentificationJob>(
        r#"
        SELECT id, "trigger", status, total, processed, identified, review, no_match,
               skipped, failed, current_track, error, started_at, finished_at
        FROM identification_jobs
        WHERE status IN ('queued','running')
        ORDER BY id DESC LIMIT 1
        "#,
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(job) = existing {
        sqlx::query(
            r#"
            UPDATE identification_jobs
            SET total = processed + (
                SELECT COUNT(*) FROM track_identification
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
        INSERT INTO identification_jobs ("trigger", status, total, started_at)
        VALUES (?, 'running', (
            SELECT COUNT(*) FROM track_identification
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

/// Re-queues rows skipped due to `disabled`/`no_key`/`no_consent` once the
/// feature is enabled again (plan §7.6).
pub async fn requeue_unavailable(pool: &DbPool) -> Result<u64, AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = now_rfc3339();
    let requeued = sqlx::query(
        r#"
        UPDATE track_identification
        SET status = 'pending', attempts = 0, next_attempt_at = NULL, error = NULL,
            claim_job_id = NULL, claim_token = claim_token + 1, updated_at = ?
        WHERE status = 'skipped' AND locked = 0
          AND error IN ('disabled', 'no_key', 'no_consent')
        "#,
    )
    .bind(&now)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    // Derive the total from the actual backlog instead of adding `requeued` to
    // the old total: rows already pending must not be counted twice.
    sqlx::query(
        r#"
        UPDATE identification_jobs
        SET total = processed + (
            SELECT COUNT(*) FROM track_identification
            WHERE status IN ('pending','running') AND locked = 0
        )
        WHERE status IN ('queued','running')
        "#,
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(requeued)
}

/// Ensures every library track has a `track_identification` row (the 0007
/// backfill covers existing rows; import inserts its own, this is the belt).
pub async fn enqueue(
    pool: &DbPool,
    track_id: i64,
    missing: &[crate::identification::merge::MissingField],
) -> Result<(), AppError> {
    let now = now_rfc3339();
    sqlx::query(
        r#"
        INSERT INTO track_identification (track_id, status, version, missing_fields)
        VALUES (?, 'pending', 0, ?)
        ON CONFLICT(track_id) DO UPDATE SET
          missing_fields = excluded.missing_fields,
          updated_at = excluded.updated_at
        "#,
    )
    .bind(track_id)
    .bind(missing_to_json(missing))
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Wipes every cached provider response (plan §11.2 «Очистить кэш»).
pub async fn clear_cache(pool: &DbPool) -> Result<u64, AppError> {
    let result = sqlx::query("DELETE FROM metadata_cache").execute(pool).await?;
    Ok(result.rows_affected())
}
