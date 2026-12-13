use serde::{Deserialize, Serialize};
use sqlx::FromRow;

/// UTC timestamp written by the application (`2026-12-06T12:34:56.789Z`).
pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Artist {
    pub id: i64,
    pub name: String,
    pub genre: Option<String>,
    pub bio: Option<String>,
    pub image_path: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Album {
    pub id: i64,
    pub artist_id: i64,
    pub title: String,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub cover_path: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Track {
    pub id: i64,
    pub album_id: Option<i64>,
    pub artist_id: i64,
    pub title: String,
    pub track_no: Option<i32>,
    pub disc_no: Option<i32>,
    pub duration_ms: i64,
    pub path: String,
    pub file_hash: String,
    pub size_bytes: Option<i64>,
    pub codec: Option<String>,
    pub bitrate: Option<i32>,
    pub sample_rate: Option<i32>,
    pub channels: Option<i32>,
    pub play_count: i64,
    pub last_played_at: Option<String>,
    pub added_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Playlist {
    pub id: i64,
    pub title: String,
    pub genre: Option<String>,
    pub description: Option<String>,
    pub cover_path: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ImportJob {
    pub id: i64,
    pub source_path: Option<String>,
    pub status: String,
    pub total: i64,
    pub processed: i64,
    pub imported: i64,
    pub skipped: i64,
    pub failed: i64,
    pub current_file: Option<String>,
    pub error: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

impl ImportJob {
    pub fn is_active(&self) -> bool {
        self.status == "queued" || self.status == "running"
    }
}

/// One SSE frame: the whole job row, so the UI never has to reconcile deltas.
#[derive(Debug, Clone, Serialize)]
pub struct ImportEvent {
    pub job: ImportJob,
}

// ---------------------------------------------------------------------------
// Library move (plan: doc/library-folder-plan.md §6)
// ---------------------------------------------------------------------------

/// One library-move job. `active` is 1 while the job runs and NULL in terminal
/// phases; the partial unique index in migration 0015 enforces one active move.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct LibraryMoveJob {
    pub id: i64,
    pub from_path: String,
    pub to_path: String,
    pub phase: String,
    pub active: Option<i64>,
    pub total_files: i64,
    pub copied_files: i64,
    pub total_bytes: i64,
    pub copied_bytes: i64,
    pub current_path: Option<String>,
    pub delete_source: bool,
    pub verify_hashes: bool,
    pub error: Option<String>,
    pub started_at: String,
    pub finished_at: Option<String>,
}

impl LibraryMoveJob {
    pub fn is_active(&self) -> bool {
        !matches!(self.phase.as_str(), "done" | "failed" | "canceled")
    }
}

/// One SSE frame of `GET /api/library/events`. The `kind` tag keeps this stream
/// separate from `/api/events`, whose frames deserialize as `{ job }`.
#[derive(Debug, Clone, Serialize)]
pub struct LibraryMoveEvent {
    pub kind: &'static str,
    pub job: LibraryMoveJob,
}

impl LibraryMoveEvent {
    pub fn new(job: LibraryMoveJob) -> Self {
        Self { kind: "library_move", job }
    }
}

// ---------------------------------------------------------------------------
// Read models (query DTOs)
// ---------------------------------------------------------------------------

/// A track joined with the names the UI shows next to it. `album_id`/`album_title`
/// are null for orphaned tracks (the album row was deleted).
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct TrackView {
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
    /// The track's identification status (`pending|running|done|review|
    /// no_match|failed|skipped`), null when the row does not exist yet.
    #[serde(default)]
    pub metadata_status: Option<String>,
    /// Integrated loudness (EBU R128) measured by the background analysis, in LUFS.
    /// The player turns it into a gain per `doc/volume-normalization-plan.md`;
    /// `None` while the track has no finished analysis (the player leaves it untouched).
    #[serde(default)]
    pub loudness_lufs: Option<f64>,
    /// Sample peak of the track in dBFS; the player caps the normalization
    /// boost with it. `None` when unanalyzed or silent.
    #[serde(default)]
    pub sample_peak_dbfs: Option<f64>,
    /// Mean loudness of the track's album, in LUFS — the reference level for
    /// album-mode normalization (plan §5). Null for orphaned tracks, albums
    /// without a finished analysis, or single-track rows.
    #[serde(default)]
    pub album_loudness_lufs: Option<f64>,
}

/// Columns shared by every track-view query; kept here so joins cannot drift apart.
pub const TRACK_VIEW_COLUMNS: &str = "t.id AS id, t.title AS title, t.artist_id AS artist_id, \
     ar.name AS artist_name, t.album_id AS album_id, al.title AS album_title, \
     t.duration_ms AS duration_ms, t.track_no AS track_no, t.disc_no AS disc_no, \
     t.play_count AS play_count, t.added_at AS added_at, \
     (SELECT ti.status FROM track_identification ti WHERE ti.track_id = t.id) AS metadata_status, \
     (SELECT ta.loudness_lufs FROM track_analysis ta WHERE ta.track_id = t.id) AS loudness_lufs, \
     (SELECT ta3.sample_peak_dbfs FROM track_analysis ta3 WHERE ta3.track_id = t.id) AS sample_peak_dbfs, \
     (SELECT AVG(ta2.loudness_lufs) FROM track_analysis ta2
        JOIN tracks t2 ON t2.id = ta2.track_id
        WHERE t2.album_id = t.album_id AND ta2.loudness_lufs IS NOT NULL) AS album_loudness_lufs";

pub const TRACK_VIEW_FROM: &str = "FROM tracks t \
     JOIN artists ar ON ar.id = t.artist_id \
     LEFT JOIN albums al ON al.id = t.album_id";

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ArtistSummary {
    pub id: i64,
    pub name: String,
    pub genre: Option<String>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ArtistWithCounts {
    pub id: i64,
    pub name: String,
    pub genre: Option<String>,
    pub bio: Option<String>,
    pub image_path: Option<String>,
    /// JPEG preview derivative of `image_path` (plan `doc/cover-preview-plan.md`);
    /// `None` when generation failed or the row predates the feature.
    pub image_preview_path: Option<String>,
    pub track_count: i64,
    pub album_count: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct AlbumSummary {
    pub id: i64,
    pub artist_id: i64,
    pub artist_name: String,
    pub title: String,
    pub year: Option<i32>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct AlbumWithArtist {
    pub id: i64,
    pub artist_id: i64,
    pub artist_name: String,
    pub title: String,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub cover_path: Option<String>,
    /// JPEG preview derivative of `cover_path`; served by default, the API
    /// falls back to `cover_path` when this is `None` or the file is missing.
    pub cover_preview_path: Option<String>,
    pub track_count: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct PlaylistSummary {
    pub id: i64,
    pub title: String,
    pub genre: Option<String>,
    pub description: Option<String>,
    pub cover_path: Option<String>,
    pub track_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResults {
    pub tracks: Vec<TrackView>,
    pub artists: Vec<ArtistSummary>,
    pub albums: Vec<AlbumSummary>,
    pub playlists: Vec<PlaylistSummary>,
}

/// A smart playlist the user played recently, derived from `play_history.smart_key`
/// (presets live in code, so only key + metadata travel over the wire).
#[derive(Debug, Clone, Serialize)]
pub struct SmartRecent {
    pub key: String,
    pub title: String,
    pub description: String,
    pub icon: String,
}

/// One card on the home-page «Недавние» shelf: a smart playlist, album, artist
/// or regular playlist, plus the time it was last played. The shelf lists all
/// items sorted by `played_at`, newest first, regardless of their kind.
#[derive(Debug, Clone, Serialize)]
pub enum RecentItem {
    Smart { played_at: String, item: SmartRecent },
    Album { played_at: String, item: AlbumWithArtist },
    Artist { played_at: String, item: ArtistWithCounts },
    Playlist { played_at: String, item: PlaylistSummary },
}

impl RecentItem {
    /// The time this item was last played (RFC3339 UTC).
    pub fn played_at(&self) -> &str {
        match self {
            RecentItem::Smart { played_at, .. }
            | RecentItem::Album { played_at, .. }
            | RecentItem::Artist { played_at, .. }
            | RecentItem::Playlist { played_at, .. } => played_at,
        }
    }
}

/// The "recent" shelf on the home page: everything played recently — smart
/// playlists, albums, artists and playlists — as one list sorted by the time
/// of the last listen, newest first. Every listen registers exactly one card:
/// the entity the player was pointed at (smart preset, playlist, artist or
/// album) — a listen never fans out into several cards.
#[derive(Debug, Clone, Serialize)]
pub struct RecentPlayed {
    pub items: Vec<RecentItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArtistDetail {
    pub artist: ArtistWithCounts,
    pub albums: Vec<AlbumWithArtist>,
    pub tracks: Vec<TrackView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AlbumDetail {
    pub album: AlbumWithArtist,
    pub tracks: Vec<TrackView>,
    /// All images imported from the album folder, in import order.
    pub images: Vec<AlbumImage>,
}

/// One image of an album's gallery (a sidecar from the album folder).
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct AlbumImage {
    pub id: i64,
    pub album_id: i64,
    pub path: String,
    /// Small JPEG derivative served to the slider; `None` until generated or
    /// when the original could not be decoded.
    pub preview_path: Option<String>,
    pub position: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlaylistDetail {
    pub playlist: PlaylistSummary,
    pub tracks: Vec<TrackView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrackPage {
    pub tracks: Vec<TrackView>,
    pub total: i64,
}

// ---------------------------------------------------------------------------
// Audio analysis
// ---------------------------------------------------------------------------

/// One background analysis job row. The whole row travels over SSE, so the UI
/// never has to reconcile deltas.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct AnalysisJob {
    pub id: i64,
    /// `import|backfill|manual|version` — why the job exists.
    pub trigger: String,
    /// `queued|running|done|failed|canceled`.
    pub status: String,
    pub total: i64,
    pub processed: i64,
    pub analyzed: i64,
    pub skipped: i64,
    pub failed: i64,
    pub current_track: Option<String>,
    pub error: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

impl AnalysisJob {
    pub fn is_active(&self) -> bool {
        self.status == "queued" || self.status == "running"
    }
}

/// One SSE frame on the `analysis` channel.
#[derive(Debug, Clone, Serialize)]
pub struct AnalysisEvent {
    pub job: AnalysisJob,
}

/// Library-wide analysis counters (`GET /api/analysis/status`).
#[derive(Debug, Clone, Serialize)]
pub struct AnalysisStatus {
    /// `idle|running` — driven by the active job, if any.
    pub status: String,
    pub total: i64,
    pub done: i64,
    /// Queue the workers can actually claim (`locked` rows excluded — they
    /// match `backlog_count`/`finish_if_drained`).
    pub pending: i64,
    pub failed: i64,
    pub skipped: i64,
    /// Locked rows with `pending`/`running` status: manually managed, never
    /// claimed by the workers.
    pub locked: i64,
    pub version: i64,
    /// The queued/running job, if any — lets a freshly opened page render the
    /// progress card and the cancel button without waiting for an SSE frame.
    pub active: Option<AnalysisJob>,
}

/// The `track_analysis` row of one track, for `GET /api/tracks/:id/features`.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct TrackFeatures {
    pub track_id: i64,
    pub status: String,
    pub locked: bool,
    pub version: i64,
    pub bpm: Option<f64>,
    pub bpm_confidence: Option<f64>,
    pub musical_key: Option<i64>,
    pub musical_mode: Option<i64>,
    pub key_confidence: Option<f64>,
    pub energy: Option<f64>,
    pub valence: Option<f64>,
    pub danceability: Option<f64>,
    pub acousticness: Option<f64>,
    pub instrumentalness: Option<f64>,
    pub loudness_lufs: Option<f64>,
    /// Sample peak in dBFS (`20·log10(max |sample|)`); null for silence or
    /// rows analyzed before the peak column existed.
    #[serde(default)]
    pub sample_peak_dbfs: Option<f64>,
    pub dynamic_range_db: Option<f64>,
    pub spectral_centroid_hz: Option<f64>,
    pub spectral_flatness: Option<f64>,
    pub onset_rate: Option<f64>,
    pub duration_analyzed_ms: Option<i64>,
    pub genre_family: Option<String>,
    /// JSON array stored as TEXT.
    pub mood_tags: String,
    /// JSON array stored as TEXT.
    pub activity_tags: String,
    pub analyzed_at: Option<String>,
}

/// `PATCH /api/tracks/:id/features`. Every field is optional; absent (or null)
/// means "leave unchanged". `locked=true` protects the values from re-analysis.
#[derive(Debug, Clone, Deserialize)]
pub struct TrackFeaturesPatch {
    pub bpm: Option<f64>,
    pub energy: Option<f64>,
    pub valence: Option<f64>,
    pub danceability: Option<f64>,
    pub acousticness: Option<f64>,
    pub instrumentalness: Option<f64>,
    pub genre_family: Option<String>,
    pub mood_tags: Option<Vec<String>>,
    pub activity_tags: Option<Vec<String>>,
    pub locked: Option<bool>,
}

/// `POST /api/analysis/run` body.
#[derive(Debug, Clone, Deserialize)]
pub struct AnalysisRunRequest {
    /// Empty/absent means "the whole library".
    #[serde(default)]
    pub track_ids: Vec<i64>,
    /// Reset version/attempts so analyzed tracks are re-analyzed (never `locked` ones).
    #[serde(default)]
    pub force: bool,
}

// ---------------------------------------------------------------------------
// Metadata identification
// ---------------------------------------------------------------------------

/// One background identification job row (mirrors [`AnalysisJob`]).
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct IdentificationJob {
    pub id: i64,
    /// `import|backfill|manual|version` — why the job exists.
    pub trigger: String,
    /// `queued|running|done|failed|canceled`.
    pub status: String,
    pub total: i64,
    pub processed: i64,
    pub identified: i64,
    pub review: i64,
    pub no_match: i64,
    pub skipped: i64,
    pub failed: i64,
    pub current_track: Option<String>,
    pub error: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

impl IdentificationJob {
    pub fn is_active(&self) -> bool {
        self.status == "queued" || self.status == "running"
    }
}

/// One SSE frame on the `metadata` channel.
#[derive(Debug, Clone, Serialize)]
pub struct IdentificationEvent {
    pub job: IdentificationJob,
}

/// The merge candidate found by AcoustID (plan §7.1), stored as JSON in
/// `track_identification.candidate` and returned by the API for review.
/// `release_group_mbid` is the Cover Art Archive lookup key — MBIDs here are
/// AcoustID identifiers, the MusicBrainz web API is not contacted.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MetadataCandidate {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub track_no: Option<i32>,
    pub disc_no: Option<i32>,
    pub acoustid_id: Option<String>,
    /// AcoustID release-group identifier; the Cover Art Archive lookup key.
    pub release_group_mbid: Option<String>,
    /// True when a Cover Art Archive image is available for the release.
    #[serde(default)]
    pub cover_available: bool,
}

/// Library-wide identification counters (`GET /api/metadata/status`).
#[derive(Debug, Clone, Serialize)]
pub struct IdentificationStatus {
    /// `idle|running` — driven by the active job, if any.
    pub status: String,
    pub total: i64,
    pub done: i64,
    pub review: i64,
    pub no_match: i64,
    /// Queue the worker can actually claim (`locked` rows excluded).
    pub pending: i64,
    pub failed: i64,
    pub skipped: i64,
    /// Locked rows with `pending`/`running` status: manually managed.
    pub locked: i64,
    pub version: i64,
    pub enabled: bool,
    pub write_tags: bool,
    /// Whether an AcoustID key is configured (DB setting or env). Without it
    /// the UI hides every metadata option except the key field itself.
    pub key_set: bool,
    pub auto_apply_score: f64,
    pub review_score: f64,
    /// `no_key|disabled|no_consent|None`.
    pub disabled_reason: Option<String>,
    /// The queued/running job, if any.
    pub job: Option<IdentificationJob>,
}

/// The `track_identification` row of one track (`GET /api/tracks/:id/identification`).
#[derive(Debug, Clone, Serialize)]
pub struct TrackIdentification {
    pub track_id: i64,
    /// Track/artist names for the review UI; null only if the track was deleted.
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub artist_name: Option<String>,
    pub status: String,
    pub score: Option<f64>,
    pub source: Option<String>,
    pub missing_fields: Vec<String>,
    pub applied_fields: Vec<String>,
    pub locked: bool,
    pub candidate: Option<MetadataCandidate>,
    pub error: Option<String>,
    pub tags_written_at: Option<String>,
    pub tag_error: Option<String>,
}

/// `POST /api/metadata/run` body (plan §10.2).
#[derive(Debug, Clone, Deserialize)]
pub struct MetadataRunRequest {
    /// Empty/absent means "the whole library".
    #[serde(default)]
    pub track_ids: Vec<i64>,
    /// Reset done/review/no_match so identified tracks are re-identified (never `locked`).
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub retry_no_match: bool,
    #[serde(default)]
    pub retry_failed: bool,
}

/// `POST /api/tracks/:id/identification/apply` body (plan §10.4).
#[derive(Debug, Clone, Deserialize)]
pub struct IdentificationApplyRequest {
    /// Absent/empty means "everything the candidate has".
    #[serde(default)]
    pub fields: Vec<String>,
}

/// `POST /api/tracks/:id/identification/lock` body (plan §10.5).
#[derive(Debug, Clone, Deserialize)]
pub struct IdentificationLockRequest {
    pub locked: bool,
}

// ---------------------------------------------------------------------------
// Smart playlists
// ---------------------------------------------------------------------------

/// One card on the `/smart` index page.
#[derive(Debug, Clone, Serialize)]
pub struct SmartPreset {
    pub key: String,
    pub title: String,
    pub description: String,
    pub icon: String,
    pub activities: Vec<String>,
    pub time_buckets: Vec<String>,
    /// Candidates survive the preset's coarse filters.
    pub available: bool,
    pub track_count: i64,
    /// Built from metadata only (analysis not ready yet).
    pub provisional: bool,
}

/// The "right now" pick returned by `GET /api/smart-playlists`.
#[derive(Debug, Clone, Serialize)]
pub struct SmartSuggestion {
    pub key: String,
    pub title: String,
    pub reason: String,
}

/// `GET /api/smart-playlists` response.
#[derive(Debug, Clone, Serialize)]
pub struct SmartIndex {
    pub suggestion: SmartSuggestion,
    pub presets: Vec<SmartPreset>,
    pub analysis: AnalysisStatus,
}

/// The generation context echoed back with a playlist.
#[derive(Debug, Clone, Serialize)]
pub struct SmartContextView {
    pub time_bucket: String,
    pub activity: Option<String>,
    pub local_hour: u8,
    pub weekday: u8,
    pub generated_at: String,
    pub provisional: bool,
}

/// The compact feature block of a smart-track row.
#[derive(Debug, Clone, Serialize)]
pub struct SmartFeatures {
    pub bpm: Option<f64>,
    pub energy: Option<f64>,
    pub valence: Option<f64>,
    pub danceability: Option<f64>,
    pub acousticness: Option<f64>,
    pub instrumentalness: Option<f64>,
    pub genre_family: Option<String>,
    pub mood_tags: Vec<String>,
}

/// A candidate row enriched with why it is here. Flattens onto the regular
/// track columns so the frontend can feed it to the player unchanged.
#[derive(Debug, Clone, Serialize)]
pub struct SmartTrack {
    #[serde(flatten)]
    pub track: TrackView,
    pub match_score: f64,
    pub reasons: Vec<String>,
    pub features: SmartFeatures,
}

/// `GET /api/smart-playlists/:key` response.
#[derive(Debug, Clone, Serialize)]
pub struct SmartPlaylist {
    pub key: String,
    pub title: String,
    pub description: String,
    pub context: SmartContextView,
    pub tracks: Vec<SmartTrack>,
    pub total_candidates: i64,
}
