//! Auto-identification of track metadata: Chromaprint fingerprint →
//! AcoustID → Cover Art Archive (plan §3).
//!
//! The pipeline runs in the background: tracks are queued in
//! `track_identification`, a single worker claims them atomically, merges only
//! the fields that were missing at import time, and writes the tags to the
//! file. Progress is persisted in the DB so an interrupted library resumes on
//! the next start.

pub mod acoustid;
pub mod cache;
pub mod coverart;
pub mod event_bus;
pub mod fingerprint;
pub mod manager;
pub mod merge;
pub mod providers;
pub mod writeback;

pub use event_bus::IdentificationEvents;
pub use manager::IdentificationManager;
pub use merge::MissingField;

/// Bumping this re-queues the whole library for identification — increment
/// whenever merge rules, release selection or thresholds change (plan §4.6).
/// v2: MusicBrainz enrichment removed; metadata comes from AcoustID only.
pub const IDENTIFICATION_VERSION: i64 = 2;

/// Shared User-Agent for the HTTP clients: Cover Art Archive (and other
/// providers) expect a meaningful contact string.
pub const USER_AGENT: &str = "Audify/0.1.0 (https://github.com/audify/audify)";
