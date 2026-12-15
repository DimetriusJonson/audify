//! Background audio analysis: decode → DSP features → `track_analysis`.
//!
//! The pipeline is fully local (symphonia + rustfft + rubato + ebur128, no
//! ffmpeg/ML). Progress is persisted in the DB so an interrupted library
//! resumes on the next start.

pub mod classify;
pub mod decode;
pub mod dsp;
pub mod event_bus;
pub mod features;
pub mod genre;
pub mod key;
pub mod manager;
pub mod tempo;

pub use event_bus::AnalysisEvents;
pub use manager::AnalysisManager;

/// Bumping this re-queues the whole library for background analysis —
/// increment whenever feature formulas or thresholds change (plan §6.3).
/// v3: whole-track BS.1770 measurement (`integrated_lufs`/`true_peak_dbtp`)
/// for Spotify-style normalization (doc/spotify-normalization-plan.md).
pub const ANALYSIS_VERSION: i64 = 3;
