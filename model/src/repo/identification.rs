//! Persistence for metadata identification: the `track_identification` rows
//! and the `identification_jobs` progress rows (plan §9.1).
//!
//! Mirrors `repo/analysis.rs`: one atomic claim per track, attempt-guarded
//! saves so a stale worker can never overwrite a re-queued track, and the same
//! exponential retry ladder (1 min → 10 min → 1 h).

use sqlx::Row;

use crate::db::DbPool;
use crate::error::AppError;
use crate::identification::merge::missing_to_json;
use crate::identification::providers::LookupResult;
use crate::models::{IdentificationJob, IdentificationStatus, TrackIdentification, now_rfc3339};

/// A track claimed by a worker: what the pipeline needs to identify it.
pub struct QueuedTrack {
    pub track_id: i64,
    pub title: String,
    pub path: String,
    /// The `attempts` value this claim wrote: the save queries carry it so a
    /// track that cancel/reset re-queued (bumping `attempts`) cannot be
    /// overwritten by the stale worker's result.
    pub attempts: i64,
    /// The fingerprint stored on the row, when one was computed before: a
    /// retry never re-decodes the file.
    pub fingerprint: Option<String>,
    pub fingerprint_hash: Option<String>,
    pub fingerprint_algo: Option<i64>,
    pub duration_s: Option<i64>,
}

/// The fields missing *right now* (plan §5.1) plus whether a cover is absent.
pub struct TrackState {
    pub track_id: i64,
    pub file_stem: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub track_no: Option<i32>,
    pub disc_no: Option<i32>,
    /// `albums.cover_path` of the track's album.
    pub album_cover: Option<String>,
    /// Whether the file itself carries an embedded picture.
    pub embedded_picture: bool,
    pub locked: bool,
    pub missing_json: String,
}

/// Atomically claims the next pending track (`pending → running`, plan §9.2).
pub async fn claim_next(pool: &DbPool, version: i64) -> Result<Option<QueuedTrack>, AppError> {
    let now = now_rfc3339();
    let row = sqlx::query(
        r#"
        UPDATE track_identification
        SET status = 'running', attempts = attempts + 1, updated_at = ?
        WHERE track_id = (
            SELECT track_id
            FROM track_identification
            WHERE status = 'pending'
              AND locked = 0
              AND (next_attempt_at IS NULL OR next_attempt_at <= ?)
              -- `<=`: re-queued rows (skip→pending, retry ladder) keep the
              -- current version stamp; only rows from a *newer* pipeline stay out.
              AND version <= ?
            ORDER BY
              CASE WHEN attempts = 0 THEN 0 ELSE 1 END,
              next_attempt_at,
              track_id
            LIMIT 1
        )
        RETURNING track_id, attempts
        "#,
    )
    .bind(&now)
    .bind(&now)
    .bind(version)
    .fetch_optional(pool)
    .await?;

    let Some(track_id) = row.as_ref().map(|r| r.get::<i64, _>("track_id")) else {
        return Ok(None);
    };
    let attempts = row.map(|r| r.get::<i64, _>("attempts")).unwrap_or(0);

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
        title: r.get("title"),
        path: r.get("path"),
        attempts,
        fingerprint: r.get("fingerprint"),
        fingerprint_hash: r.get("fingerprint_hash"),
        fingerprint_algo: r.get("fingerprint_algo"),
        duration_s: r.get("duration_s"),
    }))
}

/// Persists a computed fingerprint so a retry never re-decodes the file.
pub async fn save_fingerprint(
    pool: &DbPool,
    track_id: i64,
    fingerprint_b64: &str,
    fingerprint_hash: &str,
    algo: i64,
    duration_s: i64,
) -> Result<(), AppError> {
    let now = now_rfc3339();
    sqlx::query(
        r#"
        UPDATE track_identification
        SET fingerprint = ?, fingerprint_hash = ?, fingerprint_algo = ?,
            duration_s = ?, updated_at = ?
        WHERE track_id = ?
        "#,
    )
    .bind(fingerprint_b64)
    .bind(fingerprint_hash)
    .bind(algo)
    .bind(duration_s)
    .bind(&now)
    .bind(track_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Stores a lookup result: status follows the thresholds (`review`/`done`),
/// the candidate JSON is kept for the review UI. Only lands while the row is
/// still this worker's claim (see [`crate::repo::analysis::save_result`]).
pub async fn save_result(
    pool: &DbPool,
    track_id: i64,
    attempts: i64,
    version: i64,
    result: &LookupResult,
    status: &str,
) -> Result<bool, AppError> {
    let now = now_rfc3339();
    let candidate = serde_json::to_string(&result.candidate)
        .map_err(|e| AppError::invalid(format!("кандидат: {e}")))?;

    let row = sqlx::query(
        r#"
        UPDATE track_identification
        SET status = ?, version = ?, error = NULL, next_attempt_at = NULL,
            source = ?, acoustid_id = ?, recording_mbid = ?, release_mbid = ?,
            release_group_mbid = ?, artist_mbid = ?, match_score = ?, candidate = ?,
            identified_at = ?, updated_at = ?
        WHERE track_id = ? AND locked = 0 AND status = 'running' AND attempts = ?
        "#,
    )
    .bind(status)
    .bind(version)
    .bind(result.source.clone())
    .bind(&result.candidate.acoustid_id)
    .bind(&result.candidate.recording_mbid)
    .bind(&result.candidate.release_mbid)
    .bind(&result.candidate.release_group_mbid)
    .bind(&result.candidate.artist_mbid)
    .bind(result.score)
    .bind(&candidate)
    .bind(&now)
    .bind(&now)
    .bind(track_id)
    .bind(attempts)
    .execute(pool)
    .await?;
    Ok(row.rows_affected() > 0)
}

/// Marks a track as permanently skipped (`disabled|no_key|no_consent|codec|too_short`).
pub async fn save_skipped(
    pool: &DbPool,
    track_id: i64,
    attempts: i64,
    version: i64,
    reason: &str,
) -> Result<bool, AppError> {
    let now = now_rfc3339();
    let result = sqlx::query(
        r#"
        UPDATE track_identification
        SET status = 'skipped', version = ?, error = ?, updated_at = ?
        WHERE track_id = ? AND status = 'running' AND attempts = ?
        "#,
    )
    .bind(version)
    .bind(reason)
    .bind(&now)
    .bind(track_id)
    .bind(attempts)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// Records a failed attempt: back to `pending` with the retry ladder
/// (1 min → 10 min → 1 h) before the third failure, terminally `failed` after.
pub async fn save_failed(
    pool: &DbPool,
    track_id: i64,
    attempts: i64,
    error: &str,
) -> Result<bool, AppError> {
    let now = now_rfc3339();
    let (next_status, delay_secs) = if attempts < 3 {
        let delay = match attempts {
            1 => 60,
            2 => 600,
            _ => 3600,
        };
        ("pending", Some(delay))
    } else {
        ("failed", None)
    };

    let next = delay_secs.and_then(|s| {
        chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp() + s, 0)
            .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    });
    let result = sqlx::query(
        r#"
        UPDATE track_identification
        SET status = ?, error = ?, next_attempt_at = ?, updated_at = ?
        WHERE track_id = ? AND status = 'running' AND attempts = ?
        "#,
    )
    .bind(next_status)
    .bind(error)
    .bind(&next)
    .bind(&now)
    .bind(track_id)
    .bind(attempts)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// Marks a track `done` with no changes (nothing was missing / nothing applicable).
pub async fn save_done_empty(pool: &DbPool, track_id: i64, attempts: i64, version: i64) -> Result<bool, AppError> {
    let now = now_rfc3339();
    let result = sqlx::query(
        r#"
        UPDATE track_identification
        SET status = 'done', version = ?, error = NULL, next_attempt_at = NULL,
            identified_at = ?, updated_at = ?
        WHERE track_id = ? AND status = 'running' AND attempts = ?
        "#,
    )
    .bind(version)
    .bind(&now)
    .bind(&now)
    .bind(track_id)
    .bind(attempts)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

// ---------------------------------------------------------------------------
// Apply transaction helpers (plan §8.3)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Queue management
// ---------------------------------------------------------------------------

/// The `track_identification` row of one track (API `GET /api/tracks/:id/identification`).
pub async fn get_identification(
    pool: &DbPool,
    track_id: i64,
) -> Result<Option<TrackIdentification>, AppError> {
    let row = sqlx::query(
        r#"
        SELECT ti.track_id, ti.status, ti.match_score AS score, ti.source,
               ti.missing_fields, ti.applied_fields, ti.locked, ti.candidate,
               ti.recording_mbid, ti.release_mbid, ti.release_group_mbid,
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
    let candidate = candidate_json
        .as_deref()
        .and_then(|j| serde_json::from_str(j).ok());

    Ok(Some(TrackIdentification {
        track_id: row.get("track_id"),
        title: row.get("title"),
        artist_name: row.get("artist_name"),
        status: row.get("status"),
        score: row.get("score"),
        source: row.get("source"),
        missing_fields: serde_json::from_str::<Vec<String>>(row.get("missing_fields")).unwrap_or_default(),
        applied_fields: serde_json::from_str::<Vec<String>>(row.get("applied_fields")).unwrap_or_default(),
        locked: row.get::<i64, _>("locked") != 0,
        candidate,
        links: crate::models::IdentificationLinks {
            recording: row
                .get::<Option<String>, _>("recording_mbid")
                .map(|m| format!("https://musicbrainz.org/recording/{m}")),
            release: row
                .get::<Option<String>, _>("release_mbid")
                .map(|m| format!("https://musicbrainz.org/release/{m}")),
            release_group: row
                .get::<Option<String>, _>("release_group_mbid")
                .map(|m| format!("https://musicbrainz.org/release-group/{m}")),
        },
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
               ti.recording_mbid, ti.release_mbid, ti.release_group_mbid,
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
            let candidate =
                candidate_json.as_deref().and_then(|j| serde_json::from_str(j).ok());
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
                links: crate::models::IdentificationLinks {
                    recording: row
                        .get::<Option<String>, _>("recording_mbid")
                        .map(|m| format!("https://musicbrainz.org/recording/{m}")),
                    release: row
                        .get::<Option<String>, _>("release_mbid")
                        .map(|m| format!("https://musicbrainz.org/release/{m}")),
                    release_group: row
                        .get::<Option<String>, _>("release_group_mbid")
                        .map(|m| format!("https://musicbrainz.org/release-group/{m}")),
                },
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
    let flag = |key: &str, default: bool| {
        get(key).map(|v| v == "true" || v == "1").unwrap_or(default)
    };
    let number = |key: &str, default: f64| {
        get(key).and_then(|v| v.parse().ok()).unwrap_or(default)
    };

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

pub async fn create_job(pool: &DbPool, trigger: &str, total: i64) -> Result<IdentificationJob, AppError> {
    let result = sqlx::query(
        r#"
        INSERT INTO identification_jobs ("trigger", status, total, started_at)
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
}

/// Adds one processed track to the job counters (canceled jobs are frozen).
pub async fn update_job(
    pool: &DbPool,
    job_id: i64,
    current_track: Option<&str>,
    outcome: JobOutcome,
) -> Result<(), AppError> {
    let (identified, review, no_match, skipped, failed) = match outcome {
        JobOutcome::Identified => (1, 0, 0, 0, 0),
        JobOutcome::Review => (0, 1, 0, 0, 0),
        JobOutcome::NoMatch => (0, 0, 1, 0, 0),
        JobOutcome::Skipped | JobOutcome::Nothing => (0, 0, 0, 1, 0),
        JobOutcome::Failed => (0, 0, 0, 0, 1),
    };
    sqlx::query(
        r#"
        UPDATE identification_jobs
        SET processed = processed + 1,
            identified = identified + ?,
            review = review + ?,
            no_match = no_match + ?,
            skipped = skipped + ?,
            failed = failed + ?,
            current_track = COALESCE(?, current_track)
        WHERE id = ? AND status != 'canceled'
        "#,
    )
    .bind(identified)
    .bind(review)
    .bind(no_match)
    .bind(skipped)
    .bind(failed)
    .bind(current_track)
    .bind(job_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Marks the job done once its backlog is fully drained.
pub async fn finish_if_drained(pool: &DbPool, job_id: i64) -> Result<bool, AppError> {
    let backlog: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM track_identification WHERE status IN ('pending','running') AND locked = 0",
    )
    .fetch_one(pool)
    .await?;
    if backlog == 0 {
        let now = now_rfc3339();
        sqlx::query(
            r#"
            UPDATE track_identification SET status = 'pending', updated_at = ?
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

/// Tracks waiting to be (or currently being) identified.
pub async fn backlog_count(pool: &DbPool) -> Result<i64, AppError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM track_identification WHERE status IN ('pending','running') AND locked = 0",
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
        UPDATE track_identification SET status = 'pending', updated_at = ?
        WHERE status = 'running'
        "#,
    )
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(())
}

/// App crash recovery: `running` tracks go back to `pending`, stale jobs canceled.
pub async fn reset_running(pool: &DbPool) -> Result<(), AppError> {
    reset_running_tracks(pool).await?;
    sqlx::query(
        "UPDATE identification_jobs SET status = 'canceled', finished_at = ? WHERE status IN ('queued','running')",
    )
    .bind(now_rfc3339())
    .execute(pool)
    .await?;
    Ok(())
}

/// Re-queues tracks whose identification version is outdated (never `locked`).
pub async fn reset_versions(pool: &DbPool, version: i64) -> Result<u64, AppError> {
    let result = sqlx::query(
        r#"
        UPDATE track_identification
        SET status = 'pending', attempts = 0, next_attempt_at = NULL, updated_at = ?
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
/// `locked` rows are never touched.
#[allow(clippy::too_many_arguments)]
pub async fn queue_tracks(
    pool: &DbPool,
    track_ids: &[i64],
    force: bool,
    retry_no_match: bool,
    retry_failed: bool,
    version: i64,
) -> Result<u64, AppError> {
    let now = now_rfc3339();

    // Terminal states the caller wants reset, depending on the flags.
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
        "status = 'pending', version = 0, attempts = 0, next_attempt_at = NULL, error = NULL, updated_at = ?"
    } else {
        "status = 'pending', attempts = 0, next_attempt_at = NULL, error = NULL, updated_at = ?"
    };

    // Without force only the opted-in states (or rows with an outdated
    // version) are eligible; with force everything except `locked` is reset.
    let mut conditions: Vec<String> = vec![format!("version < {version}")];
    for state in &states {
        conditions.push(format!("status = '{state}'"));
    }
    let eligibility = format!(" AND ({})", conditions.join(" OR "));

    let mut count = 0;
    if track_ids.is_empty() {
        let sql =
            format!("UPDATE track_identification SET {set_clause} WHERE locked = 0{eligibility}");
        count = sqlx::query(crate::sqlsafe::safe(sql))
            .bind(&now)
            .execute(pool)
            .await?
            .rows_affected();
        return Ok(count);
    }

    for chunk in track_ids.chunks(400) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        // Built from a fixed placeholder list only — ids are bind parameters.
        let sql = format!(
            "UPDATE track_identification SET {set_clause} \
             WHERE locked = 0 AND track_id IN ({placeholders}){eligibility}"
        );
        let mut query = sqlx::query(crate::sqlsafe::safe(sql)).bind(&now);
        for id in chunk {
            query = query.bind(id);
        }
        count += query.execute(pool).await?.rows_affected();
    }
    Ok(count)
}

/// Re-queues rows skipped due to `disabled`/`no_key`/`no_consent` once the
/// feature is enabled again (plan §7.6).
pub async fn requeue_unavailable(pool: &DbPool) -> Result<u64, AppError> {
    let result = sqlx::query(
        r#"
        UPDATE track_identification
        SET status = 'pending', attempts = 0, next_attempt_at = NULL, error = NULL, updated_at = ?
        WHERE status = 'skipped' AND error IN ('disabled', 'no_key', 'no_consent')
        "#,
    )
    .bind(now_rfc3339())
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// Ensures every library track has a `track_identification` row (the 0007
/// backfill covers existing rows; import inserts its own, this is the belt).
pub async fn enqueue(pool: &DbPool, track_id: i64, missing: &[crate::identification::merge::MissingField]) -> Result<(), AppError> {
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
