//! The background analysis worker pool (plan §6.1).
//!
//! Jobs are rows in `analysis_jobs`; the actual queue lives in
//! `track_analysis` so it survives restarts. Workers claim tracks atomically,
//! run the CPU-heavy DSP in `spawn_blocking` and publish throttled progress
//! over the analysis event bus.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::Notify;

use crate::config::AppPaths;
use crate::db::DbPool;
use crate::error::AppError;
use crate::models::AnalysisJob;
use crate::repo::analysis::{self, JobOutcome, QueuedTrack};

use super::event_bus::AnalysisEvents;
use super::{ANALYSIS_VERSION, decode, features};

/// Process-wide handle for starting/cancelling analysis and subscribing to
/// progress. Cloning is cheap; one instance is shared by the server.
pub struct AnalysisManager {
    pool: DbPool,
    paths: AppPaths,
    events: AnalysisEvents,
    notify: Arc<Notify>,
    workers: usize,
    started: AtomicBool,
}

/// Number of concurrent analysis workers.
fn worker_count() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(2, 4)
}

impl AnalysisManager {
    /// Creates the manager. Call [`AnalysisManager::resume`] once at startup —
    /// it recovers stale rows, spawns the workers and kicks the queue.
    pub fn new(pool: DbPool, paths: AppPaths) -> Self {
        Self {
            pool,
            paths,
            events: AnalysisEvents::new(),
            notify: Arc::new(Notify::new()),
            workers: worker_count(),
            started: AtomicBool::new(false),
        }
    }

    pub fn events(&self) -> &AnalysisEvents {
        &self.events
    }

    /// Wakes idle workers (new tracks queued, …).
    pub fn kick(&self) {
        self.notify.notify_waiters();
    }

    /// Startup recovery (plan §6.2): stale `running` rows go back to
    /// `pending`, outdated versions are re-queued, a `backfill` job is
    /// created when there is a backlog, and the worker pool is spawned.
    pub async fn resume(&self) -> Result<(), AppError> {
        analysis::reset_running(&self.pool).await?;
        analysis::reset_versions(&self.pool, ANALYSIS_VERSION).await?;

        let backlog = analysis::backlog_count(&self.pool).await?;
        if backlog > 0 && analysis::active_job(&self.pool).await?.is_none() {
            analysis::create_job(&self.pool, "backfill", backlog).await?;
        }

        self.spawn_workers();
        self.kick();
        Ok(())
    }

    /// Starts (or returns the already active) analysis job for the whole
    /// library or the given tracks (plan §8.3).
    pub async fn start(
        &self,
        trigger: &str,
        track_ids: &[i64],
        force: bool,
    ) -> Result<AnalysisJob, AppError> {
        // CODE_REVIEW №2: анализ не запускается поверх активного переноса
        // библиотеки — пути к трекам физически меняются во время копирования.
        if crate::library::active_job(&self.pool).await?.is_some() {
            return Err(AppError::library(
                "library_busy",
                "сначала дождитесь окончания переноса библиотеки",
            ));
        }
        // Queueing and active-job selection are one transaction. If a drain
        // finishes just before this call, start_job creates a replacement job
        // for the newly queued backlog instead of returning a done job.
        let job = analysis::start_job(&self.pool, trigger, track_ids, force, ANALYSIS_VERSION).await?;
        self.spawn_workers();
        self.kick();
        Ok(job)
    }

    /// Cancels the active job. Workers notice between tracks; a track being
    /// decoded is reset back to the queue, and its worker's late result is
    /// dropped by the job/claim-token/`running` guards in the save queries
    /// (CODE_REVIEW №11) — it can neither resurrect the track nor bump the
    /// canceled job's counters.
    pub async fn cancel(&self, job_id: i64) -> Result<(), AppError> {
        let job = analysis::get_job(&self.pool, job_id).await?;
        if !job.is_active() {
            return Ok(());
        }
        // Status change and recovery of this job's claims are atomic. Only
        // claims owned by the canceled job are reset; a newer job's live claims
        // remain untouched.
        analysis::cancel_job(&self.pool, job_id).await?;
        // Broadcast the canceled row right away: no worker will publish it,
        // and the UI would otherwise keep the progress card spinning forever.
        self.publish_job(job_id).await;
        self.kick();
        Ok(())
    }

    fn spawn_workers(&self) {
        if self.started.swap(true, Ordering::Relaxed) {
            return;
        }
        for _ in 0..self.workers {
            let manager = AnalysisManager {
                pool: self.pool.clone(),
                paths: self.paths.clone(),
                events: self.events.clone(),
                notify: self.notify.clone(),
                workers: self.workers,
                started: AtomicBool::new(true),
            };
            tokio::spawn(async move {
                manager.run_worker().await;
            });
        }
    }

    async fn run_worker(&self) {
        let mut since_publish = std::time::Instant::now();
        loop {
            // Register before checking the database. `notify_waiters` does not
            // store a permit, so creating the future only after the check can
            // lose a kick between the check and the wait.
            let wake = self.notify.notified();
            tokio::pin!(wake);
            wake.as_mut().enable();

            // Idle until there is an active job.
            let job = match analysis::active_job(&self.pool).await {
                Ok(Some(job)) if job.is_active() => job,
                _ => {
                    tokio::select! {
                        _ = wake.as_mut() => {}
                        _ = tokio::time::sleep(std::time::Duration::from_secs(60)) => {}
                    }
                    continue;
                }
            };

            match analysis::claim_next(&self.pool, job.id, ANALYSIS_VERSION).await {
                Ok(None) => {
                    // Backlog drained (or nothing eligible right now — failed
                    // retries wake up via the 60 s poll).
                    if analysis::finish_if_drained(&self.pool, job.id).await.unwrap_or(false) {
                        self.publish_job(job.id).await;
                    }
                    tokio::select! {
                        _ = wake.as_mut() => {}
                        _ = tokio::time::sleep(std::time::Duration::from_secs(60)) => {}
                    }
                }
                Ok(Some(track)) => {
                    // Terminal saves update the row and this job's counters in
                    // one transaction. Do not apply the outcome a second time.
                    let _ = self.process(&track).await;
                    // Throttled progress broadcast: every 500 ms or every 10th
                    // track. The counter is read *before* this track was
                    // processed, so the track just finished is `processed + 1`
                    // (CODE_REVIEW №12 — the old `% 10 == 9` missed by one).
                    if since_publish.elapsed() >= std::time::Duration::from_millis(500)
                        || (job.processed + 1) % 10 == 0
                    {
                        self.publish_job(job.id).await;
                        since_publish = std::time::Instant::now();
                    }
                }
                Err(e) => {
                    tracing::warn!("analysis claim failed: {e}");
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                }
            }
        }
    }

    /// Decodes and analyses one track, persisting the outcome.
    async fn process(&self, track: &QueuedTrack) -> JobOutcome {
        let genre_hint = track.genre_hint.clone();
        let title = track.title.clone();
        let maybe_path = crate::importer::media_path_for(&self.paths, &track.path);

        let result = match maybe_path {
            None => Ok(Err(AnalyzeError::Failed(format!("файл вне библиотеки: {}", track.path)))),
            Some(path) => {
                tokio::task::spawn_blocking(move || -> Result<_, AnalyzeError> {
                    if decode::codec_is_unsupported(&path) {
                        return Err(AnalyzeError::Skipped(
                            format!("codec not supported {:?}", path),
                        ));
                    }
                    match decode::decode_analysis(&path) {
                        Ok(None) => {
                            Err(AnalyzeError::Failed(format!("пустой файл {:?}", path)))
                        }
                        Ok(Some(analysis)) => {
                            let features =
                                features::extract(&analysis.fragment, genre_hint.as_deref());
                            Ok((features, analysis.fragment.duration_ms, analysis.normalization))
                        }
                        Err(e) => Err(AnalyzeError::Failed(e.to_string())),
                    }
                })
                .await
            }
        };

        match result {
            Ok(Ok((features, duration_ms, normalization))) => {
                let mood =
                    serde_json::to_string(&features.mood_tags).unwrap_or_else(|_| "[]".into());
                let activity =
                    serde_json::to_string(&features.activity_tags).unwrap_or_else(|_| "[]".into());
                let saved = analysis::save_result(
                    &self.pool,
                    track.track_id,
                    track.job_id,
                    track.claim_token,
                    track.attempts,
                    ANALYSIS_VERSION,
                    duration_ms,
                    features.bpm,
                    features.bpm_confidence,
                    features.musical_key,
                    features.musical_mode,
                    features.key_confidence,
                    features.energy,
                    features.valence,
                    features.danceability,
                    features.acousticness,
                    features.instrumentalness,
                    features.loudness_lufs,
                    features.sample_peak_dbfs,
                    normalization.integrated_lufs,
                    normalization.true_peak_dbtp,
                    features.dynamic_range_db,
                    features.spectral_centroid_hz,
                    features.spectral_flatness,
                    features.onset_rate,
                    &features.genre_family,
                    &mood,
                    &activity,
                )
                .await;
                match saved {
                    Ok(true) => JobOutcome::Analyzed,
                    // The row was reset (cancel) or locked mid-analysis: the
                    // result was dropped on purpose, the track belongs to the
                    // queue/user again (CODE_REVIEW №11).
                    Ok(false) => {
                        tracing::debug!(
                            track_id = track.track_id,
                            "result dropped: track re-queued or locked"
                        );
                        JobOutcome::Ignored
                    }
                    Err(e) => {
                        tracing::warn!(track_id = track.track_id, "save_result failed: {e}");
                        JobOutcome::Ignored
                    }
                }
            }
            Ok(Err(AnalyzeError::Skipped(reason))) => {
                let saved = analysis::save_skipped(
                    &self.pool,
                    track.track_id,
                    track.job_id,
                    track.claim_token,
                    track.attempts,
                    ANALYSIS_VERSION,
                    &reason,
                )
                .await;
                match saved {
                    Ok(true) => {
                        tracing::debug!(track = %title, "skipped: {reason}");
                        JobOutcome::Skipped
                    }
                    Ok(false) => JobOutcome::Ignored,
                    Err(e) => {
                        tracing::warn!(track = %title, "save_skipped failed: {e}");
                        JobOutcome::Ignored
                    }
                }
            }
            Ok(Err(AnalyzeError::Failed(message))) => {
                let saved = analysis::save_failed(
                    &self.pool,
                    track.track_id,
                    track.job_id,
                    track.claim_token,
                    track.attempts,
                    &message,
                )
                .await;
                match saved {
                    Ok(true) => {
                        tracing::warn!(track = %title, "analysis failed: {message}");
                        failure_outcome(track.attempts)
                    }
                    Ok(false) => JobOutcome::Ignored,
                    Err(e) => {
                        tracing::warn!(track = %title, "save_failed failed: {e}");
                        JobOutcome::Ignored
                    }
                }
            }
            Err(join_err) => {
                let message = format!("внутренняя ошибка: {join_err}");
                let saved = analysis::save_failed(
                    &self.pool,
                    track.track_id,
                    track.job_id,
                    track.claim_token,
                    track.attempts,
                    &message,
                )
                .await;
                match saved {
                    Ok(true) => {
                        tracing::warn!(track = %title, "analysis task failed: {join_err}");
                        failure_outcome(track.attempts)
                    }
                    Ok(false) => JobOutcome::Ignored,
                    Err(e) => {
                        tracing::warn!(track = %title, "save_failed failed: {e}");
                        JobOutcome::Ignored
                    }
                }
            }
        }
    }

    async fn publish_job(&self, job_id: i64) {
        if let Ok(job) = analysis::get_job(&self.pool, job_id).await {
            self.events.publish(crate::models::AnalysisEvent { job });
        }
    }
}

/// The first two failures are retries; the third is terminal. A retry is
/// still in the backlog and must not increment `processed` or `failed`.
fn failure_outcome(attempts: i64) -> JobOutcome {
    if (1..=2).contains(&attempts) {
        JobOutcome::Retry
    } else {
        JobOutcome::Failed
    }
}

enum AnalyzeError {
    Skipped(String),
    Failed(String),
}
