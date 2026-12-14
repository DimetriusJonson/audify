//! The background identification worker pool (plan §9.2).
//!
//! Jobs are rows in `identification_jobs`; the actual queue lives in
//! `track_identification` so it survives restarts. The worker claims tracks
//! atomically, fingerprints (CPU-heavy, `spawn_blocking`), queries the
//! providers with rate limiting, and applies only the fields that were
//! missing — automatically above `auto_apply_score`, otherwise kept in
//! `review` for the user.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::Notify;

use crate::config::AppPaths;
use crate::db::DbPool;
use crate::error::AppError;
use crate::identification::cache;
use crate::identification::merge::{
    Decision, ExistingTags, MissingField, Thresholds, applicable_fields, decide, missing_from_json,
    missing_to_json,
};
use crate::identification::providers::{LookupRequest, LookupResult, ProviderError};
use crate::identification::{
    IDENTIFICATION_VERSION, USER_AGENT, acoustid::AcoustIdClient, coverart::CoverArtArchiveClient,
    fingerprint,
};
use crate::models::IdentificationJob;
use crate::repo::identification::{self, IdentificationSettings, JobOutcome, QueuedTrack};

use super::event_bus::IdentificationEvents;
use super::writeback;

/// Process-wide handle for starting/cancelling identification and subscribing
/// to progress. Cloning is cheap; one instance is shared by the server.
pub struct IdentificationManager {
    pool: DbPool,
    paths: AppPaths,
    events: IdentificationEvents,
    notify: Arc<Notify>,
    acoustid: Arc<AcoustIdClient>,
    cover_art: Arc<CoverArtArchiveClient>,
    http: reqwest::Client,
    settings: Arc<tokio::sync::RwLock<CachedSettings>>,
    started: AtomicBool,
}

impl Clone for IdentificationManager {
    fn clone(&self) -> Self {
        Self {
            pool: self.pool.clone(),
            paths: self.paths.clone(),
            events: self.events.clone(),
            notify: self.notify.clone(),
            acoustid: self.acoustid.clone(),
            cover_art: self.cover_art.clone(),
            http: self.http.clone(),
            settings: self.settings.clone(),
            started: AtomicBool::new(self.started.load(Ordering::Relaxed)),
        }
    }
}

/// Settings snapshot + when it was read (plan §9.4: re-read every 5 s so UI
/// changes apply without a restart).
struct CachedSettings {
    value: IdentificationSettings,
    read_at: std::time::Instant,
}

const SETTINGS_TTL: std::time::Duration = std::time::Duration::from_secs(5);

impl IdentificationManager {
    /// Creates the manager. Call [`IdentificationManager::resume`] once at
    /// startup — it recovers stale rows, spawns the workers and kicks the queue.
    pub fn new(pool: DbPool, paths: AppPaths) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(std::time::Duration::from_secs(5))
            // 60 s per request to api.acoustid.org / coverartarchive.org.
            .timeout(std::time::Duration::from_secs(60))
            .build()
            .expect("reqwest client");

        Self {
            pool,
            paths,
            events: IdentificationEvents::new(),
            notify: Arc::new(Notify::new()),
            acoustid: Arc::new(AcoustIdClient::new(http.clone())),
            cover_art: Arc::new(CoverArtArchiveClient::new(http.clone())),
            http,
            settings: Arc::new(tokio::sync::RwLock::new(CachedSettings {
                value: IdentificationSettings::default(),
                // Epoch-like: the first `settings()` call always reloads.
                read_at: std::time::Instant::now()
                    .checked_sub(SETTINGS_TTL)
                    .unwrap_or_else(std::time::Instant::now),
            })),
            started: AtomicBool::new(false),
        }
    }

    pub fn events(&self) -> &IdentificationEvents {
        &self.events
    }

    /// Wakes idle workers (new tracks queued, settings changed, …).
    pub fn kick(&self) {
        self.notify.notify_waiters();
    }

    /// Drops the settings cache so the next [`settings`] call re-reads the DB
    /// (used right after `PUT /api/settings`).
    pub async fn invalidate_settings(&self) {
        let mut cache = self.settings.write().await;
        cache.read_at = std::time::Instant::now()
            .checked_sub(SETTINGS_TTL)
            .unwrap_or_else(std::time::Instant::now);
    }

    /// The settings snapshot, re-read from the DB at most every 5 s.
    pub async fn settings(&self) -> IdentificationSettings {
        {
            let cache = self.settings.read().await;
            if cache.read_at.elapsed() < SETTINGS_TTL {
                return cache.value.clone();
            }
        }
        let value = identification::load_settings(&self.pool).await.unwrap_or_else(|e| {
            tracing::warn!("settings load failed: {e}");
            IdentificationSettings::default()
        });
        let mut cache = self.settings.write().await;
        cache.value = value.clone();
        cache.read_at = std::time::Instant::now();
        value
    }

    /// Startup recovery (plan §9.4): stale `running` rows go back to
    /// `pending`, outdated versions are re-queued, `disabled/no_key/no_consent`
    /// skips are re-queued when the feature is usable again, a `backfill` job
    /// is created for the backlog (only when the pipeline is usable — without
    /// a key nothing is collected at startup), and the worker pool is spawned.
    pub async fn resume(&self) -> Result<(), AppError> {
        identification::reset_running(&self.pool).await?;
        identification::reset_versions(&self.pool, IDENTIFICATION_VERSION).await?;

        let settings = identification::load_settings(&self.pool).await?;
        {
            let mut cache = self.settings.write().await;
            cache.value = settings.clone();
            cache.read_at = std::time::Instant::now();
        }
        // Without a usable pipeline (no key/disabled/no consent) the queue is
        // left untouched: no backfill job, no collection at startup. It picks
        // up via `ensure_backfill` once the gate opens (PUT /api/settings).
        if settings.disabled_reason().is_none() {
            identification::requeue_unavailable(&self.pool).await?;
            self.ensure_backfill().await?;
        }

        self.spawn_workers();
        self.kick();
        Ok(())
    }

    /// Creates a `backfill` job when the queue is non-empty and no job is
    /// active. Called at startup (only when the pipeline is usable) and after
    /// a gate-changing settings update, so pending tracks are never stranded.
    pub async fn ensure_backfill(&self) -> Result<(), AppError> {
        let backlog = identification::backlog_count(&self.pool).await?;
        if backlog > 0 && identification::active_job(&self.pool).await?.is_none() {
            identification::create_job(&self.pool, "backfill", backlog).await?;
        }
        Ok(())
    }

    /// Starts (or returns the already active) identification job for the
    /// whole library or the given tracks (plan §10.2).
    pub async fn start(
        &self,
        trigger: &str,
        track_ids: &[i64],
        options: StartOptions,
    ) -> Result<IdentificationJob, AppError> {
        // CODE_REVIEW №2: идентификация не запускается поверх активного
        // переноса библиотеки — файлы физически меняются во время копирования.
        if crate::library::active_job(&self.pool).await?.is_some() {
            return Err(AppError::library(
                "library_busy",
                "сначала дождитесь окончания переноса библиотеки",
            ));
        }
        // An in-flight job already consumes the pending backlog — appending
        // tracks and returning the current job is enough. The kick matters:
        // idle workers would otherwise sleep up to 60 s before noticing.
        if let Some(job) = identification::active_job(&self.pool).await? {
            identification::queue_tracks(
                &self.pool,
                track_ids,
                options.force,
                options.retry_no_match,
                options.retry_failed,
                IDENTIFICATION_VERSION,
            )
            .await?;
            self.kick();
            return Ok(job);
        }

        identification::queue_tracks(
            &self.pool,
            track_ids,
            options.force,
            options.retry_no_match,
            options.retry_failed,
            IDENTIFICATION_VERSION,
        )
        .await?;
        let backlog = identification::backlog_count(&self.pool).await?;
        let job = identification::create_job(&self.pool, trigger, backlog).await?;
        self.spawn_workers();
        self.kick();
        Ok(job)
    }

    /// Cancels the active job. The worker notices between tracks; a track
    /// being processed is reset back to the queue, and its late result is
    /// dropped by the `running`+`attempts` guard in the save queries.
    pub async fn cancel(&self, job_id: i64) -> Result<(), AppError> {
        let job = identification::get_job(&self.pool, job_id).await?;
        if !job.is_active() {
            return Ok(());
        }
        identification::set_status(&self.pool, job_id, "canceled").await?;
        identification::reset_running_tracks(&self.pool).await?;
        self.publish_job(job_id).await;
        self.kick();
        Ok(())
    }

    /// Manual "Применить" from the review UI (plan §10.4). Re-checks `locked`
    /// and the candidate, applies the requested subset of fields through the
    /// same transaction as the worker, writes tags per settings.
    pub async fn manual_apply(
        &self,
        track_id: i64,
        fields: &[MissingField],
    ) -> Result<(), AppError> {
        let settings = self.settings().await;

        let row = sqlx::query(
            r#"
            SELECT t.id AS track_id, t.title, t.path,
                   ti.attempts, ti.fingerprint, ti.fingerprint_hash,
                   ti.fingerprint_algo, ti.duration_s,
                   ti.candidate, ti.locked, ti.status, ti.match_score, ti.source
            FROM tracks t
            JOIN track_identification ti ON ti.track_id = t.id
            WHERE t.id = ?
            "#,
        )
        .bind(track_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("трек {track_id} не найден")))?;

        use sqlx::Row;
        let locked: i64 = row.get("locked");
        if locked != 0 {
            return Err(AppError::InvalidInput("трек заблокирован".into()));
        }
        let status: String = row.get("status");
        if status == "running" {
            return Err(AppError::InvalidInput(
                "трек сейчас обрабатывается, повторите позже".into(),
            ));
        }
        let candidate_json: Option<String> = row.get("candidate");
        let candidate: crate::models::MetadataCandidate =
            serde_json::from_str(candidate_json.as_deref().ok_or_else(|| {
                AppError::InvalidInput("для трека нет кандидата метаданных".to_string())
            })?)
            .map_err(|e| AppError::InvalidInput(format!("кандидат повреждён: {e}")))?;

        let track = QueuedTrack {
            track_id: row.get("track_id"),
            title: row.get("title"),
            path: row.get("path"),
            attempts: row.get("attempts"),
            fingerprint: row.get("fingerprint"),
            fingerprint_hash: row.get("fingerprint_hash"),
            fingerprint_algo: row.get("fingerprint_algo"),
            duration_s: row.get("duration_s"),
        };
        let result = LookupResult {
            acoustid_id: candidate.acoustid_id.clone(),
            score: row.get("match_score"),
            source: row
                .try_get::<Option<String>, _>("source")
                .ok()
                .flatten()
                .unwrap_or_else(|| "manual".to_string()),
            cover_available: candidate.cover_available,
            candidate,
        };

        self.apply(&track, &result, &settings, Some(fields)).await.map_err(AppError::InvalidInput)
    }

    /// "Это не тот трек" (plan §8.2): `no_match` + `locked` so neither the
    /// worker nor a later scan touches the track again.
    pub async fn reject(&self, track_id: i64) -> Result<(), AppError> {
        let result = sqlx::query(
            "UPDATE track_identification SET status = 'no_match', locked = 1, updated_at = ? \
             WHERE track_id = ?",
        )
        .bind(crate::models::now_rfc3339())
        .bind(track_id)
        .execute(&self.pool)
        .await?;
        if result.rows_affected() == 0 {
            return Err(AppError::NotFound(format!("трек {track_id} не найден")));
        }
        Ok(())
    }

    /// "Не трогать автоматически" (plan §10.5). `locked=true` also moves a
    /// `review` track to `no_match` so it leaves the review list.
    pub async fn set_locked(&self, track_id: i64, locked: bool) -> Result<(), AppError> {
        let now = crate::models::now_rfc3339();
        let flag = i64::from(locked);
        let result = sqlx::query(
            "UPDATE track_identification \
             SET locked = ?, \
                 status = CASE WHEN ? = 1 AND status = 'review' THEN 'no_match' ELSE status END, \
                 updated_at = ? \
             WHERE track_id = ?",
        )
        .bind(flag)
        .bind(flag)
        .bind(&now)
        .bind(track_id)
        .execute(&self.pool)
        .await?;
        if result.rows_affected() == 0 {
            return Err(AppError::NotFound(format!("трек {track_id} не найден")));
        }
        Ok(())
    }

    fn spawn_workers(&self) {
        if self.started.swap(true, Ordering::Relaxed) {
            return;
        }
        let manager = IdentificationManager {
            pool: self.pool.clone(),
            paths: self.paths.clone(),
            events: self.events.clone(),
            notify: self.notify.clone(),
            acoustid: self.acoustid.clone(),
            cover_art: self.cover_art.clone(),
            http: self.http.clone(),
            settings: self.settings.clone(),
            started: AtomicBool::new(true),
        };
        tokio::spawn(async move {
            manager.run_worker().await;
        });
    }

    async fn run_worker(&self) {
        let mut since_publish = std::time::Instant::now();
        loop {
            // Idle until there is an active job.
            let job = match identification::active_job(&self.pool).await {
                Ok(Some(job)) if job.is_active() => job,
                _ => {
                    self.wait().await;
                    continue;
                }
            };

            match identification::claim_next(&self.pool, IDENTIFICATION_VERSION).await {
                Ok(None) => {
                    // Backlog drained (or nothing eligible right now — failed
                    // retries wake up via the 60 s poll).
                    if identification::finish_if_drained(&self.pool, job.id).await.unwrap_or(false)
                    {
                        self.publish_job(job.id).await;
                    }
                    self.wait().await;
                }
                Ok(Some(track)) => {
                    let outcome = self.process(&track).await;
                    if let Err(e) =
                        identification::update_job(&self.pool, job.id, Some(&track.title), outcome)
                            .await
                    {
                        // The track outcome is already persisted; a failed
                        // counter write must not kill the worker and strand
                        // the job as `running` forever.
                        tracing::warn!("identification update_job failed: {e}");
                    }
                    // Throttled progress broadcast: every 500 ms or every 10th
                    // track (read *before* this track finished, so the track
                    // just done is `processed + 1`).
                    if since_publish.elapsed() >= std::time::Duration::from_millis(500)
                        || (job.processed + 1) % 10 == 0
                    {
                        self.publish_job(job.id).await;
                        since_publish = std::time::Instant::now();
                    }
                }
                Err(e) => {
                    tracing::warn!("identification claim failed: {e}");
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                }
            }
        }
    }

    async fn wait(&self) {
        tokio::select! {
            _ = self.notify.notified() => {}
            _ = tokio::time::sleep(std::time::Duration::from_secs(60)) => {}
        }
    }

    /// Identifies one track end-to-end, persisting the outcome.
    async fn process(&self, track: &QueuedTrack) -> JobOutcome {
        let title = track.title.clone();
        let track_id = track.track_id;

        let settings = self.settings().await;

        // Missing fields are recomputed from the *current* data (the worker
        // may run long after the row was queued).
        let state = match self.track_tags(track).await {
            Ok(Some(state)) => state,
            Ok(None) => {
                // Track row vanished (deleted between claim and now).
                let _ = identification::save_done_empty(
                    &self.pool,
                    track_id,
                    track.attempts,
                    IDENTIFICATION_VERSION,
                )
                .await;
                return JobOutcome::Nothing;
            }
            Err(e) => {
                let _ = identification::save_failed(
                    &self.pool,
                    track_id,
                    track.attempts,
                    &e.to_string(),
                )
                .await;
                return JobOutcome::Failed;
            }
        };

        let missing = missing_from_json(&state.missing_json);
        if missing.is_empty() {
            let _ = identification::save_done_empty(
                &self.pool,
                track_id,
                track.attempts,
                IDENTIFICATION_VERSION,
            )
            .await;
            return JobOutcome::Nothing;
        }

        // Feature gates (plan §7.6): no network calls without key/consent.
        if let Some(reason) = settings.disabled_reason() {
            let _ = identification::save_skipped(
                &self.pool,
                track_id,
                track.attempts,
                IDENTIFICATION_VERSION,
                &reason,
            )
            .await;
            return JobOutcome::Skipped;
        }

        // Fingerprint: reuse the stored one when present (retry never
        // re-decodes), else decode + Chromaprint in a blocking task.
        let fp = match self.fingerprint_for(track, &settings).await {
            Ok(fp) => fp,
            Err(FpError::Skipped(reason)) => {
                let _ = identification::save_skipped(
                    &self.pool,
                    track_id,
                    track.attempts,
                    IDENTIFICATION_VERSION,
                    reason,
                )
                .await;
                tracing::debug!(track = %title, "skipped: {reason}");
                return JobOutcome::Skipped;
            }
            Err(FpError::Failed(message)) => {
                let _ = identification::save_failed(&self.pool, track_id, track.attempts, &message)
                    .await;
                tracing::warn!(track = %title, "fingerprint failed: {message}");
                return JobOutcome::Failed;
            }
        };

        // Providers: AcoustID (cached).
        let request = LookupRequest {
            fingerprint_b64: fp.base64.clone(),
            duration_s: fp.duration_s,
            missing: missing.clone(),
            existing: state.existing_tags(),
        };

        let result = self.lookup(&fp, &request, &settings).await;
        let result = match result {
            Ok(Some(result)) => result,
            Ok(None) => {
                let _ = identification::save_result(
                    &self.pool,
                    track_id,
                    track.attempts,
                    IDENTIFICATION_VERSION,
                    &empty_result(),
                    "no_match",
                )
                .await;
                return JobOutcome::NoMatch;
            }
            Err(ProviderError::InvalidKey) => {
                // Stop hammering the API: the whole track goes back for retry,
                // the user sees the key error in settings.
                let _ = identification::save_failed(
                    &self.pool,
                    track_id,
                    track.attempts,
                    "неверный ключ AcoustID",
                )
                .await;
                return JobOutcome::Failed;
            }
            Err(e) => {
                let _ = identification::save_failed(
                    &self.pool,
                    track_id,
                    track.attempts,
                    &e.to_string(),
                )
                .await;
                tracing::warn!(track = %title, "lookup failed: {e}");
                return JobOutcome::Failed;
            }
        };

        // Thresholds decide the outcome (plan §4.5).
        let thresholds = Thresholds {
            auto_apply_score: settings.auto_apply_score,
            review_score: settings.review_score,
        };
        match decide(result.score, thresholds) {
            Decision::AutoApply => match self.apply(track, &result, &settings, None).await {
                Ok(()) => JobOutcome::Identified,
                Err(e) => {
                    let _ =
                        identification::save_failed(&self.pool, track_id, track.attempts, &e).await;
                    tracing::warn!(track = %title, "apply failed: {e}");
                    JobOutcome::Failed
                }
            },
            Decision::Review => {
                let _ = identification::save_result(
                    &self.pool,
                    track_id,
                    track.attempts,
                    IDENTIFICATION_VERSION,
                    &result,
                    "review",
                )
                .await;
                JobOutcome::Review
            }
            Decision::NoMatch => {
                let _ = identification::save_result(
                    &self.pool,
                    track_id,
                    track.attempts,
                    IDENTIFICATION_VERSION,
                    &result,
                    "no_match",
                )
                .await;
                JobOutcome::NoMatch
            }
        }
    }

    /// Reads the current tag values + missing-fields state for one track.
    async fn track_tags(&self, track: &QueuedTrack) -> Result<Option<TrackTags>, AppError> {
        let row = sqlx::query(
            r#"
            SELECT t.title, t.track_no, t.disc_no,
                   ar.name AS artist_name,
                   al.title AS album_title, al.year AS album_year, al.genre AS album_genre,
                   ar.genre AS artist_genre,
                   al.cover_path AS album_cover,
                   ti.missing_fields, ti.locked
            FROM tracks t
            JOIN track_identification ti ON ti.track_id = t.id
            LEFT JOIN artists ar ON ar.id = t.artist_id
            LEFT JOIN albums al ON al.id = t.album_id
            WHERE t.id = ?
            "#,
        )
        .bind(track.track_id)
        .fetch_optional(&self.pool)
        .await?;

        let Some(row) = row else {
            return Ok(None);
        };
        use sqlx::Row;
        let album_cover: Option<String> = row.get("album_cover");
        let title: Option<String> = row.get("title");
        let artist: Option<String> = row.get("artist_name");

        Ok(Some(TrackTags {
            title,
            artist,
            album: row.get("album_title"),
            year: row.get("album_year"),
            genre: row
                .get::<Option<String>, _>("album_genre")
                .or_else(|| row.get("artist_genre"))
                .or_else(|| row.get("album_genre")),
            track_no: row.get("track_no"),
            disc_no: row.get("disc_no"),
            album_cover,
            missing_json: row.get("missing_fields"),
            locked: row.get::<i64, _>("locked") != 0,
        }))
    }

    /// Reuses the stored fingerprint or computes a new one (CPU-heavy).
    async fn fingerprint_for(
        &self,
        track: &QueuedTrack,
        _settings: &IdentificationSettings,
    ) -> Result<fingerprint::Fingerprint, FpError> {
        if let (Some(b64), Some(hash)) = (&track.fingerprint, &track.fingerprint_hash) {
            return Ok(fingerprint::Fingerprint {
                compressed: Vec::new(),
                base64: b64.clone(),
                hash: hash.clone(),
                duration_s: track.duration_s.unwrap_or(0) as u32,
                algo: track.fingerprint_algo.unwrap_or(1) as u8,
            });
        }

        let path = crate::importer::media_path_for(&self.paths, &track.path)
            .ok_or_else(|| FpError::Failed(format!("файл вне библиотеки: {}", track.path)))?;
        if !path.exists() {
            return Err(FpError::Failed("file missing".into()));
        }

        let fp = tokio::task::spawn_blocking(move || fingerprint::fingerprint_file(&path))
            .await
            .map_err(|e| FpError::Failed(format!("внутренняя ошибка: {e}")))?
            .map_err(map_fp_error)?;

        let _ = identification::save_fingerprint(
            &self.pool,
            track.track_id,
            &fp.base64,
            &fp.hash,
            i64::from(fp.algo),
            i64::from(fp.duration_s),
        )
        .await;

        Ok(fp)
    }

    /// AcoustID lookup (cached by fingerprint hash). Cover availability is
    /// only checked here; the actual download happens in [`apply`].
    async fn lookup(
        &self,
        fp: &fingerprint::Fingerprint,
        request: &LookupRequest,
        settings: &IdentificationSettings,
    ) -> Result<Option<LookupResult>, ProviderError> {
        let cache_key = cache::acoustid_key(&fp.hash, fp.duration_s);
        let ttl = settings.cache_days;

        // AcoustID (cached).
        let mut result: Option<LookupResult> =
            match cache::get::<LookupResult>(&self.pool, "acoustid", &cache_key)
                .await
                .map_err(|e| ProviderError::Transient(format!("cache: {e}")))?
            {
                Some(cached) => Some(cached),
                None => {
                    let found = self.acoustid.lookup(&settings.acoustid_key, request).await?;
                    if let Some(r) = &found {
                        let _ = cache::put(
                            &self.pool,
                            "acoustid",
                            &cache_key,
                            &serde_json::to_value(r).unwrap_or_default(),
                            ttl,
                        )
                        .await;
                    }
                    found
                }
            };

        // Cover availability check (only when a cover is missing).
        if let Some(r) = result.as_mut()
            && request.missing.contains(&MissingField::Cover) && settings.download_covers {
                r.cover_available = r.candidate.release_group_mbid.is_some();
            }

        Ok(result)
    }

    /// The apply transaction (plan §8.3) + tag write-back (plan §8.4).
    /// `manual_fields` is `Some` for the review-UI path: only the listed
    /// fields may be applied (empty list = everything applicable).
    async fn apply(
        &self,
        track: &QueuedTrack,
        result: &LookupResult,
        settings: &IdentificationSettings,
        manual_fields: Option<&[MissingField]>,
    ) -> Result<(), String> {
        let track_id = track.track_id;
        let candidate = &result.candidate;

        // 1–2. Re-read the values inside the transaction (race protection),
        // re-check `locked` and `missing_fields`.
        let mut tx = self.pool.begin().await.map_err(|e| e.to_string())?;

        let row = sqlx::query(
            r#"
            SELECT ti.locked, ti.missing_fields, ti.status,
                   t.title, t.artist_id, t.album_id, t.track_no, t.disc_no,
                   al.cover_path AS album_cover, al.id AS album_id,
                   ar.name AS artist_name
            FROM tracks t
            JOIN track_identification ti ON ti.track_id = t.id
            LEFT JOIN albums al ON al.id = t.album_id
            LEFT JOIN artists ar ON ar.id = t.artist_id
            WHERE t.id = ?
            "#,
        )
        .bind(track_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "трек не найден".to_string())?;

        use sqlx::Row;
        let locked: i64 = row.get("locked");
        if locked != 0 {
            tx.rollback().await.map_err(|e| e.to_string())?;
            return Err("трек заблокирован".into());
        }
        let status: String = row.get("status");
        let manual = manual_fields.is_some();
        if !manual && status != "running" {
            tx.rollback().await.map_err(|e| e.to_string())?;
            return Err(format!("трек в статусе {status}, применение отменено"));
        }
        if manual && status == "running" {
            tx.rollback().await.map_err(|e| e.to_string())?;
            return Err("трек сейчас обрабатывается, повторите позже".into());
        }
        let missing_now = missing_from_json(row.get::<String, _>("missing_fields").as_str());

        let existing = ExistingTags {
            title: row.get("title"),
            artist: row.get("artist_name"),
            album: None,
            year: None,
            genre: None,
            track_no: row.get("track_no"),
            disc_no: row.get("disc_no"),
            cover_path: row.get::<Option<String>, _>("album_cover"),
        };
        let file_stem = std::path::Path::new(&track.path)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();

        // Album fields need the album row's own values.
        let (album_title, album_year, album_cover): (Option<String>, Option<i32>, Option<String>) =
            sqlx::query(
                "SELECT al.title, al.year, al.cover_path FROM albums al JOIN tracks t ON t.album_id = al.id WHERE t.id = ?",
            )
            .bind(track_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| e.to_string())?
            .map(|r| (r.get("title"), r.get("year"), r.get("cover_path")))
            .unwrap_or((None, None, None));

        let existing = ExistingTags {
            album: album_title,
            year: album_year,
            cover_path: album_cover,
            ..existing
        };

        let mut fields = applicable_fields(candidate, &missing_now, &existing, &file_stem);
        // Manual path: only the fields the user picked (empty = everything).
        if let Some(picked) = manual_fields
            && !picked.is_empty() {
                fields.retain(|f| picked.contains(f));
            }
        if fields.is_empty() {
            // Nothing applicable anymore (user filled the fields meanwhile or
            // the candidate lacks them, e.g. disc_no). Still mark the row
            // `done` so it leaves the queue — otherwise it stays `running`,
            // is re-queued as `pending` and loops forever without any result.
            let now = crate::models::now_rfc3339();
            let candidate_json =
                serde_json::to_string(candidate).map_err(|e| format!("кандидат: {e}"))?;
            sqlx::query(
                r#"
                UPDATE track_identification
                SET status = 'done', version = ?, source = ?, acoustid_id = ?,
                    release_group_mbid = ?, match_score = ?, candidate = ?,
                    applied_fields = '[]', identified_at = ?, applied_at = ?, updated_at = ?
                WHERE track_id = ?
                "#,
            )
            .bind(IDENTIFICATION_VERSION)
            .bind(result.source.clone())
            .bind(&candidate.acoustid_id)
            .bind(&candidate.release_group_mbid)
            .bind(result.score)
            .bind(&candidate_json)
            .bind(&now)
            .bind(&now)
            .bind(&now)
            .bind(track_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
            tx.commit().await.map_err(|e| e.to_string())?;
            return Ok(());
        }

        // 3. Artist upsert (only when artist is missing).
        let mut artist_id: i64 = row.get("artist_id");
        if fields.contains(&MissingField::Artist)
            && let Some(name) = &candidate.artist {
                let id: i64 = sqlx::query(
                    "INSERT INTO artists (name, created_at) VALUES (?, ?) \
                     ON CONFLICT(name) DO UPDATE SET name = excluded.name RETURNING id",
                )
                .bind(name)
                .bind(crate::models::now_rfc3339())
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?
                .get("id");
                artist_id = id;
            }

        // 4. Album upsert under the album artist (only when album is missing).
        // Album artist: candidate → track artist fallback (AcoustID does not
        // always report the release-group artist).
        let mut album_id: Option<i64> = row.try_get("album_id").unwrap_or(None);
        if fields.contains(&MissingField::Album) {
            let album_artist = candidate
                .album_artist
                .as_deref()
                .or(candidate.artist.as_deref())
                .or(existing.artist.as_deref());
            if let (Some(title), Some(album_artist)) = (&candidate.album, album_artist) {
                let aid: i64 = sqlx::query(
                    "INSERT INTO artists (name, created_at) VALUES (?, ?) \
                     ON CONFLICT(name) DO UPDATE SET name = excluded.name RETURNING id",
                )
                .bind(album_artist)
                .bind(crate::models::now_rfc3339())
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?
                .get("id");

                let id: i64 = sqlx::query(
                    "INSERT INTO albums (artist_id, title, year, created_at) VALUES (?, ?, ?, ?) \
                     ON CONFLICT(artist_id, title) DO UPDATE SET title = excluded.title RETURNING id",
                )
                .bind(aid)
                .bind(title)
                .bind(candidate.year)
                .bind(crate::models::now_rfc3339())
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?
                .get("id");
                album_id = Some(id);
            }
        }

        // 4b. Cover (plan §7.4): download once through the shared store, fill
        // `albums.cover_path` in the same transaction, embed into tags later.
        let mut cover_bytes: Option<Vec<u8>> = None;
        if fields.contains(&MissingField::Cover) && settings.download_covers {
            match self.cover_art.fetch_cover(candidate.release_group_mbid.as_deref()).await {
                Ok(Some(bytes)) => {
                    let name = blake3::hash(&bytes).to_hex().to_string();
                    if let Some(stored) = crate::importer::cover_preview::store_cover_and_preview(
                        &self.paths.covers_dir(),
                        "albums",
                        &name,
                        cover_ext(&bytes),
                        &bytes,
                    ) {
                        if let Some(album_id) = album_id {
                            sqlx::query(
                                "UPDATE albums SET cover_path = ?, \
                                 cover_preview_path = COALESCE(?, cover_preview_path) \
                                 WHERE id = ?",
                            )
                            .bind(&stored.original_rel)
                            .bind(stored.preview_rel.as_deref())
                            .bind(album_id)
                            .execute(&mut *tx)
                            .await
                            .map_err(|e| e.to_string())?;
                        }
                        cover_bytes = Some(bytes);
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::debug!(track_id, "cover fetch failed: {e}");
                }
            }
        }

        // 5. UPDATE tracks: only the applicable fields (fixed SET fragments,
        // values are bind parameters in the same order).
        let now = crate::models::now_rfc3339();
        let mut sets: Vec<String> = Vec::new();
        let mut values: Vec<String> = Vec::new();
        if fields.contains(&MissingField::Title)
            && let Some(title) = &candidate.title {
                sets.push("title = ?".into());
                values.push(title.clone());
            }
        if fields.contains(&MissingField::Artist) {
            sets.push("artist_id = ?".into());
            values.push(artist_id.to_string());
        }
        if let Some(new_album_id) = album_id.filter(|_| fields.contains(&MissingField::Album)) {
            sets.push("album_id = ?".into());
            values.push(new_album_id.to_string());
        }
        if fields.contains(&MissingField::TrackNo)
            && let Some(no) = candidate.track_no {
                sets.push("track_no = ?".into());
                values.push(no.to_string());
            }
        if fields.contains(&MissingField::DiscNo)
            && let Some(no) = candidate.disc_no {
                sets.push("disc_no = ?".into());
                values.push(no.to_string());
            }
        if !sets.is_empty() {
            let sql = format!("UPDATE tracks SET {} WHERE id = ?", sets.join(", "));
            let mut q = sqlx::query(crate::sqlsafe::safe(sql));
            for value in values {
                q = q.bind(value);
            }
            q = q.bind(track_id);
            q.execute(&mut *tx).await.map_err(|e| e.to_string())?;
        }

        // 6. Album genre/year/cover refresh (when the album row exists).
        if let Some(album_id) = album_id {
            if fields.contains(&MissingField::Year)
                && let Some(year) = candidate.year {
                    sqlx::query("UPDATE albums SET year = COALESCE(year, ?) WHERE id = ?")
                        .bind(year)
                        .bind(album_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;
                }
            if fields.contains(&MissingField::Genre)
                && let Some(genre) = &candidate.genre {
                    sqlx::query("UPDATE albums SET genre = COALESCE(genre, ?) WHERE id = ?")
                        .bind(genre)
                        .bind(album_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;
                }
        }

        // 7. track_identification: done + applied_fields + release-group/score.
        let applied = missing_to_json(&fields);
        let candidate_json =
            serde_json::to_string(candidate).map_err(|e| format!("кандидат: {e}"))?;
        sqlx::query(
            r#"
            UPDATE track_identification
            SET status = 'done', version = ?, source = ?, acoustid_id = ?,
                release_group_mbid = ?, match_score = ?, candidate = ?,
                applied_fields = ?, identified_at = ?, applied_at = ?, updated_at = ?
            WHERE track_id = ?
            "#,
        )
        .bind(IDENTIFICATION_VERSION)
        .bind(result.source.clone())
        .bind(&candidate.acoustid_id)
        .bind(&candidate.release_group_mbid)
        .bind(result.score)
        .bind(&candidate_json)
        .bind(&applied)
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .bind(track_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        // 8. Empty placeholder cleanup (plan §8.3).
        sqlx::query(
            "DELETE FROM albums \
             WHERE title IN ('Синглы','Unknown Album') \
               AND NOT EXISTS (SELECT 1 FROM tracks WHERE album_id = albums.id)",
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
        sqlx::query(
            "DELETE FROM artists \
             WHERE name IN ('Неизвестный артист','Unknown Artist') \
               AND NOT EXISTS (SELECT 1 FROM tracks WHERE artist_id = artists.id) \
               AND NOT EXISTS (SELECT 1 FROM albums WHERE artist_id = artists.id)",
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        tx.commit().await.map_err(|e| e.to_string())?;

        // Tag write-back happens *after* the commit: the UI already sees the
        // correct data, and a failed file write is not a job failure.
        if settings.write_tags {
            self.write_back_tags(track, result, &fields, settings, cover_bytes).await;
        } else {
            sqlx::query(
                "UPDATE track_identification SET tags_written_at = NULL, updated_at = ? WHERE track_id = ?",
            )
            .bind(&now)
            .bind(track_id)
            .execute(&self.pool)
            .await
            .map_err(|e| e.to_string())?;
        }

        Ok(())
    }

    /// Writes the applied fields into the media file (plan §8.4). Errors are
    /// recorded in `tag_error`, never fail the job. `cover` is the already
    /// downloaded CAA cover, if any.
    async fn write_back_tags(
        &self,
        track: &QueuedTrack,
        result: &LookupResult,
        fields: &[MissingField],
        settings: &IdentificationSettings,
        cover: Option<Vec<u8>>,
    ) {
        let Some(path) = crate::importer::media_path_for(&self.paths, &track.path) else {
            let _ = self.record_tag_error(track.track_id, "файл вне библиотеки").await;
            return;
        };

        let candidate = &result.candidate;
        let mut write = writeback::TagWrite::default();
        if fields.contains(&MissingField::Title) {
            write.title = candidate.title.clone();
        }
        if fields.contains(&MissingField::Artist) {
            write.artist = candidate.artist.clone();
        }
        if fields.contains(&MissingField::Album) {
            write.album = candidate.album.clone();
            write.album_artist =
                candidate.album_artist.clone().or_else(|| candidate.artist.clone());
        }
        if fields.contains(&MissingField::Year) {
            write.year = candidate.year;
        }
        if fields.contains(&MissingField::Genre) {
            write.genre = candidate.genre.clone();
        }
        if fields.contains(&MissingField::TrackNo) {
            write.track_no = candidate.track_no;
        }
        if fields.contains(&MissingField::DiscNo) {
            write.disc_no = candidate.disc_no;
        }
        if fields.contains(&MissingField::Cover) && settings.download_covers {
            write.cover = cover;
        }

        let path_cloned = path.clone();
        let outcome =
            tokio::task::spawn_blocking(move || writeback::write_tags(&path_cloned, &write)).await;

        match outcome {
            Ok(Ok(size)) => {
                let now = crate::models::now_rfc3339();
                // size_bytes refresh; file_hash deliberately untouched.
                let _ =
                    sqlx::query("UPDATE tracks SET size_bytes = ?, updated_at = ? WHERE id = ?")
                        .bind(size as i64)
                        .bind(&now)
                        .bind(track.track_id)
                        .execute(&self.pool)
                        .await;
                let _ = sqlx::query(
                    "UPDATE track_identification SET tags_written_at = ?, tag_error = NULL, updated_at = ? WHERE track_id = ?",
                )
                .bind(&now)
                .bind(&now)
                .bind(track.track_id)
                .execute(&self.pool)
                .await;
            }
            Ok(Err(message)) => {
                tracing::warn!(track_id = track.track_id, "tag write failed: {message}");
                let _ = self.record_tag_error(track.track_id, &message).await;
            }
            Err(e) => {
                let _ =
                    self.record_tag_error(track.track_id, &format!("внутренняя ошибка: {e}")).await;
            }
        }
    }

    async fn record_tag_error(&self, track_id: i64, message: &str) -> Result<(), AppError> {
        let now = crate::models::now_rfc3339();
        sqlx::query(
            "UPDATE track_identification SET tag_error = ?, updated_at = ? WHERE track_id = ?",
        )
        .bind(message)
        .bind(&now)
        .bind(track_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn publish_job(&self, job_id: i64) {
        if let Ok(job) = identification::get_job(&self.pool, job_id).await {
            self.events.publish(crate::models::IdentificationEvent { job });
        }
    }
}

/// The tag state of one track as the merge policy sees it.
struct TrackTags {
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    year: Option<i32>,
    genre: Option<String>,
    track_no: Option<i32>,
    disc_no: Option<i32>,
    album_cover: Option<String>,
    missing_json: String,
    #[allow(dead_code)]
    locked: bool,
}

impl TrackTags {
    fn existing_tags(&self) -> ExistingTags {
        ExistingTags {
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            year: self.year,
            genre: self.genre.clone(),
            track_no: self.track_no,
            disc_no: self.disc_no,
            cover_path: self.album_cover.clone(),
        }
    }
}

enum FpError {
    Skipped(&'static str),
    Failed(String),
}

fn map_fp_error(e: fingerprint::FingerprintError) -> FpError {
    match e {
        fingerprint::FingerprintError::Codec => FpError::Skipped("codec"),
        fingerprint::FingerprintError::TooShort => FpError::Skipped("too_short"),
        other => FpError::Failed(other.to_string()),
    }
}

fn empty_result() -> LookupResult {
    LookupResult {
        candidate: crate::models::MetadataCandidate::default(),
        acoustid_id: None,
        score: None,
        source: "acoustid".to_string(),
        cover_available: false,
    }
}

/// File extension for CAA cover bytes (jpeg/png/webp only, plan §7.4).
fn cover_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some("png")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

/// Options for [`IdentificationManager::start`] (plan §10.2).
#[derive(Debug, Clone, Default, Copy)]
pub struct StartOptions {
    pub force: bool,
    pub retry_no_match: bool,
    pub retry_failed: bool,
}
