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
        // Queueing and active-job selection are one transaction. If draining
        // wins just before this call, a replacement job is created for the new
        // backlog instead of returning an already-drained job.
        let job = identification::start_job(
            &self.pool,
            trigger,
            track_ids,
            options.force,
            options.retry_no_match,
            options.retry_failed,
            IDENTIFICATION_VERSION,
        )
        .await?;
        self.spawn_workers();
        self.kick();
        Ok(job)
    }

    /// Cancels the active job. Status change and recovery of this job's claims
    /// are atomic; a late result is dropped by the job/token/`running` guards.
    pub async fn cancel(&self, job_id: i64) -> Result<(), AppError> {
        let job = identification::get_job(&self.pool, job_id).await?;
        if !job.is_active() {
            return Ok(());
        }
        identification::cancel_job(&self.pool, job_id).await?;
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
                   ti.attempts, ti.claim_job_id, ti.claim_token,
                   ti.fingerprint, ti.fingerprint_hash,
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
            // Manual apply is not an automatic claim; `apply` uses these fields
            // only for the automatic path.
            job_id: row.get::<Option<i64>, _>("claim_job_id").unwrap_or(0),
            title: row.get("title"),
            path: row.get("path"),
            attempts: row.get("attempts"),
            claim_token: row.get("claim_token"),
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

        self.apply(&track, &result, &settings, Some(fields))
            .await
            .map_err(AppError::InvalidInput)?;
        // A manual apply can remove a pending row from the automatic backlog.
        self.kick();
        if let Some(job) = identification::active_job(&self.pool).await? {
            self.publish_job(job.id).await;
        }
        Ok(())
    }

    /// "Это не тот трек" (plan §8.2): `no_match` + `locked` so neither the
    /// worker nor a later scan touches the track again.
    pub async fn reject(&self, track_id: i64) -> Result<(), AppError> {
        identification::reject_track(&self.pool, track_id).await?;
        self.kick();
        if let Some(job) = identification::active_job(&self.pool).await? {
            self.publish_job(job.id).await;
        }
        Ok(())
    }

    /// "Не трогать автоматически" (plan §10.5). `locked=true` also moves a
    /// `review` track to `no_match` so it leaves the review list.
    pub async fn set_locked(&self, track_id: i64, locked: bool) -> Result<(), AppError> {
        identification::set_lock(&self.pool, track_id, locked).await?;
        self.kick();
        if let Some(job) = identification::active_job(&self.pool).await? {
            self.publish_job(job.id).await;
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
            // Register before the database check. `notify_waiters` does not store
            // a permit, so a kick between the check and the wait must not be lost.
            let wake = self.notify.notified();
            tokio::pin!(wake);
            wake.as_mut().enable();

            // Idle until there is an active job.
            let job = match identification::active_job(&self.pool).await {
                Ok(Some(job)) if job.is_active() => job,
                _ => {
                    tokio::select! {
                        _ = wake.as_mut() => {}
                        _ = tokio::time::sleep(std::time::Duration::from_secs(60)) => {}
                    }
                    continue;
                }
            };

            match identification::claim_next(&self.pool, job.id, IDENTIFICATION_VERSION).await {
                Ok(None) => {
                    // Backlog drained (or nothing eligible right now — failed
                    // retries wake up via the 60 s poll).
                    if identification::finish_if_drained(&self.pool, job.id).await.unwrap_or(false)
                    {
                        self.publish_job(job.id).await;
                    }
                    tokio::select! {
                        _ = wake.as_mut() => {}
                        _ = tokio::time::sleep(std::time::Duration::from_secs(60)) => {}
                    }
                }
                Ok(Some(track)) => {
                    // The terminal save and its counter update are atomic. A
                    // separate counter write would double-count the track.
                    let _ = self.process(&track).await;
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

    /// Identifies one track end-to-end, persisting the outcome.
    async fn fail(&self, track: &QueuedTrack, message: &str) -> JobOutcome {
        match identification::save_failed(
            &self.pool,
            track.track_id,
            track.job_id,
            track.claim_token,
            track.attempts,
            message,
        )
        .await
        {
            Ok(true) => failure_outcome(track.attempts),
            Ok(false) => JobOutcome::Ignored,
            Err(e) => {
                tracing::warn!(track_id = track.track_id, "save_failed failed: {e}");
                JobOutcome::Ignored
            }
        }
    }

    async fn skip(&self, track: &QueuedTrack, reason: &str) -> JobOutcome {
        match identification::save_skipped(
            &self.pool,
            track.track_id,
            track.job_id,
            track.claim_token,
            track.attempts,
            IDENTIFICATION_VERSION,
            reason,
        )
        .await
        {
            Ok(true) => JobOutcome::Skipped,
            Ok(false) => JobOutcome::Ignored,
            Err(e) => {
                tracing::warn!(track_id = track.track_id, "save_skipped failed: {e}");
                JobOutcome::Ignored
            }
        }
    }

    async fn done_empty(&self, track: &QueuedTrack) -> JobOutcome {
        match identification::save_done_empty(
            &self.pool,
            track.track_id,
            track.job_id,
            track.claim_token,
            track.attempts,
            IDENTIFICATION_VERSION,
        )
        .await
        {
            Ok(true) => JobOutcome::Nothing,
            Ok(false) => JobOutcome::Ignored,
            Err(e) => {
                tracing::warn!(track_id = track.track_id, "save_done_empty failed: {e}");
                JobOutcome::Ignored
            }
        }
    }

    async fn save_lookup(
        &self,
        track: &QueuedTrack,
        result: &LookupResult,
        status: &str,
        outcome: JobOutcome,
    ) -> JobOutcome {
        match identification::save_result(
            &self.pool,
            track.track_id,
            track.job_id,
            track.claim_token,
            track.attempts,
            IDENTIFICATION_VERSION,
            result,
            status,
        )
        .await
        {
            Ok(true) => outcome,
            Ok(false) => JobOutcome::Ignored,
            Err(e) => {
                tracing::warn!(track_id = track.track_id, "save_result failed: {e}");
                JobOutcome::Ignored
            }
        }
    }

    async fn process(&self, track: &QueuedTrack) -> JobOutcome {
        let settings = self.settings().await;

        // Missing fields are recomputed from the *current* data (the worker
        // may run long after the row was queued).
        let state = match self.track_tags(track).await {
            Ok(Some(state)) => state,
            Ok(None) => return self.done_empty(track).await,
            Err(e) => return self.fail(track, &e.to_string()).await,
        };

        let missing = missing_from_json(&state.missing_json);
        if missing.is_empty() {
            return self.done_empty(track).await;
        }

        // Feature gates (plan §7.6): no network calls without key/consent.
        if let Some(reason) = settings.disabled_reason() {
            return self.skip(track, &reason).await;
        }

        // Fingerprint: reuse the stored one when present (retry never
        // re-decodes), else decode + Chromaprint in a blocking task.
        let fp = match self.fingerprint_for(track, &settings).await {
            Ok(fp) => fp,
            Err(FpError::Stale) => return JobOutcome::Ignored,
            Err(FpError::Skipped(reason)) => return self.skip(track, reason).await,
            Err(FpError::Failed(message)) => {
                tracing::warn!(track_id = track.track_id, "fingerprint failed: {message}");
                return self.fail(track, &message).await;
            }
        };

        // Providers: AcoustID (cached).
        let request = LookupRequest {
            fingerprint_b64: fp.base64.clone(),
            duration_s: fp.duration_s,
            missing: missing.clone(),
            existing: state.existing_tags(),
        };

        let result = match self.lookup(&fp, &request, &settings).await {
            Ok(Some(result)) => result,
            Ok(None) => {
                return self
                    .save_lookup(track, &empty_result(), "no_match", JobOutcome::NoMatch)
                    .await;
            }
            Err(ProviderError::InvalidKey) => {
                return self.fail(track, "неверный ключ AcoustID").await;
            }
            Err(e) => {
                tracing::warn!(track_id = track.track_id, "lookup failed: {e}");
                return self.fail(track, &e.to_string()).await;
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
                    tracing::warn!(track_id = track.track_id, "apply failed: {e}");
                    self.fail(track, &e).await
                }
            },
            Decision::Review => {
                self.save_lookup(track, &result, "review", JobOutcome::Review).await
            }
            Decision::NoMatch => {
                self.save_lookup(track, &result, "no_match", JobOutcome::NoMatch).await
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

        match identification::save_fingerprint(
            &self.pool,
            track.track_id,
            track.job_id,
            track.claim_token,
            track.attempts,
            &fp.base64,
            &fp.hash,
            i64::from(fp.algo),
            i64::from(fp.duration_s),
        )
        .await
        {
            Ok(true) => Ok(fp),
            Ok(false) => Err(FpError::Stale),
            Err(e) => Err(FpError::Failed(format!("сохранение отпечатка: {e}"))),
        }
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
        // Take the SQLite write lock before checking ownership. Cancellation,
        // re-queueing, or a newer claim cannot interleave with the apply.
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|e| e.to_string())?;

        let row = sqlx::query(
            r#"
            SELECT ti.locked, ti.missing_fields, ti.status,
                   ti.claim_job_id, ti.claim_token, ti.attempts,
                   EXISTS (
                       SELECT 1 FROM identification_jobs j
                       WHERE j.id = ti.claim_job_id
                         AND j.status IN ('queued', 'running')
                   ) AS claim_active,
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
        let manual_flag = i64::from(manual);
        if !manual {
            let claim_job_id = row.get::<Option<i64>, _>("claim_job_id");
            let claim_token = row.get::<i64, _>("claim_token");
            let attempts = row.get::<i64, _>("attempts");
            let claim_active = row.get::<i64, _>("claim_active");
            if status != "running"
                || claim_job_id != Some(track.job_id)
                || claim_token != track.claim_token
                || attempts != track.attempts
                || claim_active == 0
            {
                tx.rollback().await.map_err(|e| e.to_string())?;
                return Err("захват трека изменился, автоматическое применение отменено".into());
            }
        } else if status == "running"
            || row.get::<Option<i64>, _>("claim_job_id").is_some()
        {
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
            let updated = sqlx::query(
                r#"
                UPDATE track_identification
                SET status = 'done', version = ?, source = ?, acoustid_id = ?,
                    release_group_mbid = ?, match_score = ?, candidate = ?,
                    applied_fields = '[]', identified_at = ?, applied_at = ?, updated_at = ?,
                    claim_job_id = NULL, claim_token = claim_token + 1,
                    tags_written_at = NULL, tag_error = NULL,
                    error = NULL, next_attempt_at = NULL
                WHERE track_id = ? AND locked = 0 AND (
                    (? = 1 AND claim_job_id IS NULL AND claim_token = ? AND status <> 'running')
                    OR (
                        ? = 0 AND claim_job_id = ? AND claim_token = ? AND attempts = ?
                        AND status = 'running'
                        AND EXISTS (
                            SELECT 1 FROM identification_jobs j
                            WHERE j.id = ? AND j.status IN ('queued', 'running')
                        )
                    )
                )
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
            .bind(manual_flag)
            .bind(track.claim_token)
            .bind(manual_flag)
            .bind(track.job_id)
            .bind(track.claim_token)
            .bind(track.attempts)
            .bind(track.job_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?
            .rows_affected();
            if updated != 1 {
                tx.rollback().await.map_err(|e| e.to_string())?;
                return Err("захват трека изменился во время применения".into());
            }
            finish_apply(tx, &self.pool, track, manual, JobOutcome::Nothing).await?;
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
        let updated = sqlx::query(
            r#"
            UPDATE track_identification
            SET status = 'done', version = ?, source = ?, acoustid_id = ?,
                release_group_mbid = ?, match_score = ?, candidate = ?,
                applied_fields = ?, identified_at = ?, applied_at = ?, updated_at = ?,
                claim_job_id = NULL, claim_token = claim_token + 1,
                tags_written_at = NULL, tag_error = NULL,
                error = NULL, next_attempt_at = NULL
            WHERE track_id = ? AND locked = 0 AND (
                (? = 1 AND claim_job_id IS NULL AND claim_token = ? AND status <> 'running')
                OR (
                    ? = 0 AND claim_job_id = ? AND claim_token = ? AND attempts = ?
                    AND status = 'running'
                    AND EXISTS (
                        SELECT 1 FROM identification_jobs j
                        WHERE j.id = ? AND j.status IN ('queued', 'running')
                    )
                )
            )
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
        .bind(manual_flag)
        .bind(track.claim_token)
        .bind(manual_flag)
        .bind(track.job_id)
        .bind(track.claim_token)
        .bind(track.attempts)
        .bind(track.job_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?
        .rows_affected();
        if updated != 1 {
            tx.rollback().await.map_err(|e| e.to_string())?;
            return Err("захват трека изменился во время применения".into());
        }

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

        finish_apply(tx, &self.pool, track, manual, JobOutcome::Identified).await?;

        // Tag write-back happens *after* the commit: the UI already sees the
        // correct data, and a failed file write is not a job failure. The apply
        // incremented the generation token, so later requeue/claim cannot make
        // this write-back update a newer generation's metadata.
        if settings.write_tags {
            self
                .write_back_tags(
                    track,
                    result,
                    &fields,
                    settings,
                    cover_bytes,
                    track.claim_token + 1,
                )
                .await;
        }

        Ok(())
    }

    /// Writes the applied fields into the media file (plan §8.4). Errors are
    /// recorded in `tag_error`, never fail the job. `cover` is the already
    /// downloaded CAA cover, if any.
    ///
    /// The write lock is held from the generation check through the file write
    /// and metadata commit. A requeue, lock, cancellation, or newer claim cannot
    /// change the generation during the write. The file write itself is not a
    /// database transaction, but its generation is stable for the whole sequence.
    async fn write_back_tags(
        &self,
        track: &QueuedTrack,
        result: &LookupResult,
        fields: &[MissingField],
        settings: &IdentificationSettings,
        cover: Option<Vec<u8>>,
        generation: i64,
    ) {
        let mut tx = match self.pool.begin_with("BEGIN IMMEDIATE").await {
            Ok(tx) => tx,
            Err(e) => {
                tracing::warn!(track_id = track.track_id, "tag write transaction failed: {e}");
                return;
            }
        };

        let matches = sqlx::query_scalar::<_, i64>(
            r#"
            SELECT COUNT(*) FROM track_identification
            WHERE track_id = ? AND status = 'done' AND version = ?
              AND claim_token = ? AND claim_job_id IS NULL AND locked = 0
            "#,
        )
        .bind(track.track_id)
        .bind(IDENTIFICATION_VERSION)
        .bind(generation)
        .fetch_one(&mut *tx)
        .await;
        let matches = match matches {
            Ok(count) => count == 1,
            Err(e) => {
                let _ = tx.rollback().await;
                tracing::warn!(track_id = track.track_id, "generation check failed: {e}");
                return;
            }
        };
        if !matches {
            if let Err(e) = tx.rollback().await {
                tracing::warn!(track_id = track.track_id, "tag write rollback failed: {e}");
            }
            return;
        }

        let Some(path) = crate::importer::media_path_for(&self.paths, &track.path) else {
            let message = "файл вне библиотеки";
            let recorded = Self::record_tag_error_tx(&mut tx, track.track_id, generation, message).await;
            match recorded {
                Ok(true) => {
                    if let Err(e) = tx.commit().await {
                        tracing::warn!(track_id = track.track_id, "tag error commit failed: {e}");
                    }
                }
                Ok(false) => {
                    let _ = tx.rollback().await;
                }
                Err(e) => {
                    let _ = tx.rollback().await;
                    tracing::warn!(track_id = track.track_id, "tag error write failed: {e}");
                }
            }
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

        // Both metadata updates use the same transaction and generation guard.
        // A failed metadata write rolls back without turning a file-write error
        // into a failed identification job.
        let metadata = match outcome {
            Ok(Ok(size)) => {
                Self::record_tag_success_tx(&mut tx, track.track_id, generation, size).await
            }
            Ok(Err(message)) => {
                tracing::warn!(track_id = track.track_id, "tag write failed: {message}");
                Self::record_tag_error_tx(&mut tx, track.track_id, generation, &message).await
            }
            Err(e) => {
                let message = format!("внутренняя ошибка: {e}");
                Self::record_tag_error_tx(&mut tx, track.track_id, generation, &message).await
            }
        };

        match metadata {
            Ok(true) => {
                if let Err(e) = tx.commit().await {
                    tracing::warn!(track_id = track.track_id, "tag metadata commit failed: {e}");
                }
            }
            Ok(false) => {
                if let Err(e) = tx.rollback().await {
                    tracing::warn!(track_id = track.track_id, "tag metadata rollback failed: {e}");
                }
            }
            Err(e) => {
                if let Err(rollback) = tx.rollback().await {
                    tracing::warn!(track_id = track.track_id, "tag metadata rollback failed: {rollback}");
                }
                tracing::warn!(track_id = track.track_id, "tag metadata write failed: {e}");
            }
        }
    }

    /// Generation-scoped metadata helpers for the write-back transaction.
    async fn record_tag_success_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::sqlite::Sqlite>,
        track_id: i64,
        generation: i64,
        size: u64,
    ) -> Result<bool, AppError> {
        let now = crate::models::now_rfc3339();
        let updated = sqlx::query(
            r#"
            UPDATE track_identification
            SET tags_written_at = ?, tag_error = NULL, updated_at = ?
            WHERE track_id = ? AND status = 'done' AND version = ?
              AND claim_token = ? AND claim_job_id IS NULL AND locked = 0
            "#,
        )
        .bind(&now)
        .bind(&now)
        .bind(track_id)
        .bind(IDENTIFICATION_VERSION)
        .bind(generation)
        .execute(&mut **tx)
        .await?;
        if updated.rows_affected() != 1 {
            return Ok(false);
        }
        // `file_hash` deliberately remains unchanged. Refresh size only through
        // the same applied identification generation.
        let sized = sqlx::query(
            r#"
            UPDATE tracks SET size_bytes = ?
            WHERE id = ? AND EXISTS (
                SELECT 1 FROM track_identification ti
                WHERE ti.track_id = tracks.id AND ti.status = 'done'
                  AND ti.version = ? AND ti.claim_token = ?
                  AND ti.claim_job_id IS NULL AND ti.locked = 0
            )
            "#,
        )
        .bind(size as i64)
        .bind(track_id)
        .bind(IDENTIFICATION_VERSION)
        .bind(generation)
        .execute(&mut **tx)
        .await?;
        Ok(sized.rows_affected() == 1)
    }

    async fn record_tag_error_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::sqlite::Sqlite>,
        track_id: i64,
        generation: i64,
        message: &str,
    ) -> Result<bool, AppError> {
        let now = crate::models::now_rfc3339();
        let updated = sqlx::query(
            r#"
            UPDATE track_identification SET tag_error = ?, updated_at = ?
            WHERE track_id = ? AND status = 'done' AND version = ?
              AND claim_token = ? AND claim_job_id IS NULL AND locked = 0
            "#,
        )
        .bind(message)
        .bind(&now)
        .bind(track_id)
        .bind(IDENTIFICATION_VERSION)
        .bind(generation)
        .execute(&mut **tx)
        .await?;
        Ok(updated.rows_affected() == 1)
    }

    async fn publish_job(&self, job_id: i64) {
        if let Ok(job) = identification::get_job(&self.pool, job_id).await {
            self.events.publish(crate::models::IdentificationEvent { job });
        }
    }
}

/// Finishes an apply transaction with its job accounting. Automatic applies
/// count exactly one terminal track; manual review applies only refresh the
/// active job's backlog total and never count as worker progress. If an
/// automatic counter write or commit fails, recover only the original claim.
async fn finish_apply(
    mut tx: sqlx::Transaction<'_, sqlx::sqlite::Sqlite>,
    pool: &DbPool,
    track: &QueuedTrack,
    manual: bool,
    outcome: JobOutcome,
) -> Result<(), String> {
    let accounting = if manual {
        identification::refresh_active_job_totals_tx(&mut tx).await
    } else {
        identification::update_job_tx(
            &mut tx,
            track.job_id,
            Some(&track.title),
            Some(track.track_id),
            outcome,
        )
        .await
    };
    if let Err(e) = accounting {
        tx.rollback().await.map_err(|e| e.to_string())?;
        if !manual {
            identification::recover_claim(
                pool,
                track.track_id,
                track.job_id,
                track.claim_token,
                track.attempts,
            )
            .await
            .map_err(|e| e.to_string())?;
        }
        return Err(format!("apply accounting failed: {e}"));
    }
    if let Err(e) = tx.commit().await {
        if !manual {
            identification::recover_claim(
                pool,
                track.track_id,
                track.job_id,
                track.claim_token,
                track.attempts,
            )
            .await
            .map_err(|e| e.to_string())?;
        }
        return Err(format!("apply commit failed: {e}"));
    }
    Ok(())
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
    Stale,
    Skipped(&'static str),
    Failed(String),
}

/// The first two failures stay in the backlog; the third is terminal.
fn failure_outcome(attempts: i64) -> JobOutcome {
    if (1..=2).contains(&attempts) {
        JobOutcome::Retry
    } else {
        JobOutcome::Failed
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identification::merge::missing_to_json;
    use crate::models::MetadataCandidate;

    fn candidate(title: &str) -> MetadataCandidate {
        MetadataCandidate { title: Some(title.to_string()), ..MetadataCandidate::default() }
    }

    struct Env {
        manager: IdentificationManager,
        pool: DbPool,
        paths: AppPaths,
    }

    async fn env(tag: &str) -> Env {
        let dir = std::env::temp_dir().join(format!(
            "audify-ident-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let paths = AppPaths::build(dir.clone());
        let pool = crate::db::create_pool(&paths).await.unwrap();
        let manager = IdentificationManager::new(pool.clone(), paths.clone());
        Env { manager, pool, paths }
    }

    fn wav_bytes() -> Vec<u8> {
        let sample_rate = 44_100u32;
        let frames = sample_rate as usize * 3;
        let mut pcm = Vec::with_capacity(frames);
        for i in 0..frames {
            let sample =
                (8000.0 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / sample_rate as f32).sin())
                    as i16;
            pcm.extend_from_slice(&sample.to_le_bytes());
        }
        let data_len = pcm.len() as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(data_len + 36).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        out.extend_from_slice(&pcm);
        out
    }

    async fn add_track(
        env: &Env,
        name: &str,
        title: &str,
        status: &str,
        missing: &[MissingField],
        candidate: &LookupResult,
    ) -> (i64, std::path::PathBuf) {
        std::fs::create_dir_all(env.paths.media_dir()).unwrap();
        let file = env.paths.media_dir().join(format!("{name}.wav"));
        std::fs::write(&file, wav_bytes()).unwrap();
        sqlx::query("INSERT OR IGNORE INTO artists (name) VALUES ('Unknown Artist')")
            .execute(&env.pool)
            .await
            .unwrap();
        let artist_id: (i64,) = sqlx::query_as("SELECT id FROM artists WHERE name = 'Unknown Artist'")
            .fetch_one(&env.pool)
            .await
            .unwrap();
        let rel_path = format!("media/{name}.wav");
        let track_id: (i64,) = sqlx::query_as(
            "INSERT INTO tracks (artist_id, title, duration_ms, path, file_hash, added_at) \
             VALUES (?, ?, 3000, ?, ?, ?) RETURNING id",
        )
        .bind(artist_id.0)
        .bind(title)
        .bind(&rel_path)
        .bind(format!("hash-{name}"))
        .bind(crate::models::now_rfc3339())
        .fetch_one(&env.pool)
        .await
        .unwrap();
        let candidate_json = serde_json::to_string(&candidate.candidate).unwrap();
        sqlx::query(
            "INSERT INTO track_identification \
             (track_id, status, version, missing_fields, candidate, match_score, source) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(track_id.0)
        .bind(status)
        .bind(IDENTIFICATION_VERSION)
        .bind(missing_to_json(missing))
        .bind(candidate_json)
        .bind(candidate.score)
        .bind(&candidate.source)
        .execute(&env.pool)
        .await
        .unwrap();
        (track_id.0, file)
    }

    fn settings(write_tags: bool) -> IdentificationSettings {
        IdentificationSettings {
            enabled: true,
            write_tags,
            download_covers: false,
            acoustid_key: "test-key".into(),
            auto_apply_score: 0.85,
            review_score: 0.65,
            cache_days: 30,
            has_consent: true,
        }
    }

    fn result(title: &str) -> LookupResult {
        LookupResult {
            candidate: candidate(title),
            acoustid_id: Some("acoustid-id".into()),
            score: Some(0.95),
            source: "acoustid".into(),
            cover_available: false,
        }
    }

    async fn track_title(pool: &DbPool, track_id: i64) -> String {
        sqlx::query_scalar("SELECT title FROM tracks WHERE id = ?")
            .bind(track_id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn identification_state(
        pool: &DbPool,
        track_id: i64,
    ) -> (String, Option<i64>, i64, i64, String, Option<String>, Option<String>) {
        sqlx::query_as(
            "SELECT status, claim_job_id, claim_token, attempts, applied_fields, \
                    tags_written_at, tag_error \
             FROM track_identification WHERE track_id = ?",
        )
        .bind(track_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn queued_for_manual(pool: &DbPool, track_id: i64) -> QueuedTrack {
        let row = sqlx::query(
            "SELECT t.title, t.path, ti.attempts, ti.claim_token \
             FROM tracks t JOIN track_identification ti ON ti.track_id = t.id \
             WHERE t.id = ?",
        )
        .bind(track_id)
        .fetch_one(pool)
        .await
        .unwrap();
        use sqlx::Row;
        QueuedTrack {
            track_id,
            job_id: 0,
            title: row.get("title"),
            path: row.get("path"),
            attempts: row.get("attempts"),
            claim_token: row.get("claim_token"),
            fingerprint: None,
            fingerprint_hash: None,
            fingerprint_algo: None,
            duration_s: None,
        }
    }

    #[tokio::test]
    async fn automatic_apply_counts_identified_and_empty_as_processed() {
        let env = env("auto-count").await;
        let (normal_id, _) =
            add_track(&env, "normal", "Unknown", "pending", &[MissingField::Title], &result("ID"))
                .await;
        let (empty_id, _) = add_track(
            &env,
            "empty",
            "Already present",
            "pending",
            &[MissingField::Title],
            &result("Should not overwrite"),
        )
        .await;
        let job = identification::create_job(&env.pool, "manual", 0).await.unwrap();
        let normal_claim =
            identification::claim_next(&env.pool, job.id, IDENTIFICATION_VERSION).await.unwrap().unwrap();
        let empty_claim =
            identification::claim_next(&env.pool, job.id, IDENTIFICATION_VERSION).await.unwrap().unwrap();
        assert_eq!((normal_claim.track_id, empty_claim.track_id), (normal_id, empty_id));

        env.manager
            .apply(&normal_claim, &result("Identified"), &settings(false), None)
            .await
            .unwrap();
        let current = identification::get_job(&env.pool, job.id).await.unwrap();
        assert_eq!(
            (current.processed, current.total, current.identified, current.skipped),
            (1, 2, 1, 0)
        );

        // Nothing applicable still completes the row as a processed track.
        env.manager
            .apply(&empty_claim, &result("Should not overwrite"), &settings(false), None)
            .await
            .unwrap();
        let current = identification::get_job(&env.pool, job.id).await.unwrap();
        assert_eq!(
            (current.processed, current.total, current.identified, current.skipped),
            (2, 2, 1, 0)
        );
        assert_eq!(track_title(&env.pool, normal_id).await, "Identified");
        assert_eq!(track_title(&env.pool, empty_id).await, "Already present");
        let (status, owner, _, _, applied, _, _) =
            identification_state(&env.pool, normal_id).await;
        assert_eq!((status.as_str(), owner, applied.as_str()), ("done", None, "[\"title\"]"));
        let (status, owner, _, _, applied, _, _) = identification_state(&env.pool, empty_id).await;
        assert_eq!((status.as_str(), owner, applied.as_str()), ("done", None, "[]"));
        assert!(identification::finish_if_drained(&env.pool, job.id).await.unwrap());
    }

    #[tokio::test]
    async fn automatic_apply_requires_live_claim() {
        let env = env("auto-owner").await;
        let (id, _) =
            add_track(&env, "owner", "Unknown", "pending", &[MissingField::Title], &result("ID"))
                .await;
        let job = identification::create_job(&env.pool, "manual", 0).await.unwrap();
        let claim =
            identification::claim_next(&env.pool, job.id, IDENTIFICATION_VERSION).await.unwrap().unwrap();
        assert!(identification::cancel_job(&env.pool, job.id).await.unwrap());

        let err = env
            .manager
            .apply(&claim, &result("Stale apply"), &settings(false), None)
            .await
            .unwrap_err();
        assert!(err.contains("захват"));
        assert_eq!(track_title(&env.pool, id).await, "Unknown");
        let (status, owner, token, _, applied, _, _) = identification_state(&env.pool, id).await;
        assert_eq!(
            (status.as_str(), owner, token, applied.as_str()),
            ("pending", None, claim.claim_token + 1, "[]")
        );
        let current = identification::get_job(&env.pool, job.id).await.unwrap();
        assert_eq!((current.status.as_str(), current.processed, current.identified), ("canceled", 0, 0));
    }

    #[tokio::test]
    async fn automatic_apply_counter_failure_recovers_exact_claim() {
        let env = env("auto-counter").await;
        let (id, _) =
            add_track(&env, "counter", "Unknown", "pending", &[MissingField::Title], &result("ID"))
                .await;
        let job = identification::create_job(&env.pool, "manual", 0).await.unwrap();
        let claim =
            identification::claim_next(&env.pool, job.id, IDENTIFICATION_VERSION).await.unwrap().unwrap();
        sqlx::query(
            "CREATE TRIGGER fail_identification_counter BEFORE UPDATE ON identification_jobs \
             BEGIN SELECT RAISE(ABORT, 'forced counter failure'); END",
        )
        .execute(&env.pool)
        .await
        .unwrap();

        let err = env
            .manager
            .apply(&claim, &result("Rolled back"), &settings(false), None)
            .await
            .unwrap_err();
        assert!(err.contains("apply accounting failed"));
        assert_eq!(track_title(&env.pool, id).await, "Unknown");
        let (status, owner, token, attempts, applied, _, _) =
            identification_state(&env.pool, id).await;
        assert_eq!(
            (status.as_str(), owner, token, attempts, applied.as_str()),
            ("pending", None, claim.claim_token + 1, claim.attempts, "[]")
        );
        let current = identification::get_job(&env.pool, job.id).await.unwrap();
        assert_eq!(
            (current.processed, current.total, current.identified),
            (0, 1, 0)
        );

        sqlx::query("DROP TRIGGER fail_identification_counter").execute(&env.pool).await.unwrap();
        let fresh =
            identification::claim_next(&env.pool, job.id, IDENTIFICATION_VERSION).await.unwrap().unwrap();
        assert_ne!(fresh.claim_token, claim.claim_token);
        env.manager
            .apply(&fresh, &result("Recovered"), &settings(false), None)
            .await
            .unwrap();
        let current = identification::get_job(&env.pool, job.id).await.unwrap();
        assert_eq!(
            (current.processed, current.total, current.identified),
            (1, 1, 1)
        );
    }

    #[tokio::test]
    async fn manual_apply_refreshes_backlog_without_worker_progress() {
        let env = env("manual-apply").await;
        let (review_id, _) = add_track(
            &env,
            "review",
            "Unknown",
            "review",
            &[MissingField::Title],
            &result("Manual Title"),
        )
        .await;
        let (pending_id, _) =
            add_track(&env, "pending", "Unknown", "pending", &[MissingField::Title], &result("Pending"))
                .await;
        let job = identification::create_job(&env.pool, "manual", 0).await.unwrap();
        assert_eq!(job.total, 1, "only the pending row is part of the backlog");
        let manual = queued_for_manual(&env.pool, review_id).await;
        env.manager
            .apply(
                &manual,
                &result("Manual Title"),
                &settings(false),
                Some(&[MissingField::Title]),
            )
            .await
            .unwrap();
        assert_eq!(track_title(&env.pool, review_id).await, "Manual Title");
        let (status, owner, token, _, applied, _, _) =
            identification_state(&env.pool, review_id).await;
        assert_eq!(
            (status.as_str(), owner, token, applied.as_str()),
            ("done", None, manual.claim_token + 1, "[\"title\"]")
        );
        let current = identification::get_job(&env.pool, job.id).await.unwrap();
        assert_eq!(
            (current.processed, current.total, current.identified, current.review),
            (0, 1, 0, 0),
            "manual apply must not count as worker progress"
        );

        let claimed =
            identification::claim_next(&env.pool, job.id, IDENTIFICATION_VERSION).await.unwrap().unwrap();
        assert_eq!(claimed.track_id, pending_id);
        let err = env
            .manager
            .apply(
                &claimed,
                &result("Overwrite"),
                &settings(false),
                Some(&[MissingField::Title]),
            )
            .await
            .unwrap_err();
        assert!(err.contains("обрабатывается"));
        let (status, owner, token, attempts, _, _, _) =
            identification_state(&env.pool, pending_id).await;
        assert_eq!(
            (status.as_str(), owner, token, attempts),
            ("running", Some(job.id), claimed.claim_token, claimed.attempts)
        );
        assert_eq!(track_title(&env.pool, pending_id).await, "Unknown");
    }

    #[tokio::test]
    async fn write_back_is_scoped_to_the_applied_generation() {
        let env = env("writeback-gen").await;
        let (id, file) =
            add_track(&env, "tags", "Unknown", "pending", &[MissingField::Title], &result("ID"))
                .await;
        let job = identification::create_job(&env.pool, "manual", 0).await.unwrap();
        let claim =
            identification::claim_next(&env.pool, job.id, IDENTIFICATION_VERSION).await.unwrap().unwrap();
        env.manager
            .apply(&claim, &result("Identified"), &settings(false), None)
            .await
            .unwrap();
        let generation = claim.claim_token + 1;
        env.manager
            .write_back_tags(
                &claim,
                &result("Identified"),
                &[MissingField::Title],
                &settings(true),
                None,
                generation,
            )
            .await;
        assert_eq!(
            crate::importer::tags::read_audio_meta(&std::fs::read(&file).unwrap())
                .unwrap()
                .title
                .as_deref(),
            Some("Identified")
        );
        let (_, _, _, _, _, written_at, tag_error) = identification_state(&env.pool, id).await;
        assert!(written_at.is_some());
        assert_eq!(tag_error, None);

        identification::queue_tracks(
            &env.pool,
            &[id],
            true,
            false,
            false,
            IDENTIFICATION_VERSION,
        )
        .await
        .unwrap();
        let (status, owner, token, _, _, written_after_requeue, _) =
            identification_state(&env.pool, id).await;
        assert_eq!((status.as_str(), owner, token), ("pending", None, generation + 1));
        env.manager
            .write_back_tags(
                &claim,
                &result("Stale write"),
                &[MissingField::Title],
                &settings(true),
                None,
                generation,
            )
            .await;
        assert_eq!(
            crate::importer::tags::read_audio_meta(&std::fs::read(&file).unwrap())
                .unwrap()
                .title
                .as_deref(),
            Some("Identified"),
            "a stale generation must not touch the media file"
        );
        let (_, _, _, _, _, written_after_stale, tag_error) =
            identification_state(&env.pool, id).await;
        assert_eq!(written_after_stale, written_after_requeue);
        assert_eq!(tag_error, None);
    }

    #[tokio::test]
    async fn write_back_metadata_failure_keeps_identified_job_outcome() {
        let env = env("writeback-fail").await;
        let (id, _) =
            add_track(&env, "tagfail", "Unknown", "pending", &[MissingField::Title], &result("ID"))
                .await;
        let job = identification::create_job(&env.pool, "manual", 0).await.unwrap();
        let claim =
            identification::claim_next(&env.pool, job.id, IDENTIFICATION_VERSION).await.unwrap().unwrap();
        sqlx::query(
            "CREATE TRIGGER fail_tag_metadata BEFORE UPDATE ON track_identification \
             WHEN NEW.tags_written_at IS NOT NULL \
             BEGIN SELECT RAISE(ABORT, 'forced tag metadata failure'); END",
        )
        .execute(&env.pool)
        .await
        .unwrap();

        env.manager
            .apply(&claim, &result("Identified"), &settings(true), None)
            .await
            .expect("tag metadata failure must not fail an applied identification");
        let (status, owner, _, _, _, written_at, tag_error) =
            identification_state(&env.pool, id).await;
        assert_eq!((status.as_str(), owner), ("done", None));
        assert_eq!(written_at, None);
        assert_eq!(tag_error, None);
        let current = identification::get_job(&env.pool, job.id).await.unwrap();
        assert_eq!(
            (current.processed, current.total, current.identified, current.failed),
            (1, 1, 1, 0)
        );
        assert!(identification::finish_if_drained(&env.pool, job.id).await.unwrap());
    }
}
