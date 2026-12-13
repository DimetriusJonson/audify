//! HTTP client for the Audify API plus the DTOs the frontend deserializes.
//!
//! The shapes mirror `model::models` one by one; they are redefined here because the
//! frontend crate cannot depend on the model crate (it pulls in sqlx/lofty).

use gloo_net::http::Request;
use serde::{Deserialize, Serialize};

pub const API: &str = "/api";

/// One frame of the `GET /api/events` SSE stream.
#[derive(Debug, Clone, Deserialize)]
pub struct ImportEvent {
    pub job: ImportJob,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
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
}

impl ImportJob {
    pub fn is_active(&self) -> bool {
        self.status == "queued" || self.status == "running"
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Track {
    pub id: i64,
    pub album_id: Option<i64>,
    pub artist_id: i64,
    pub title: String,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Playlist {
    pub id: i64,
    pub title: String,
}

/// A track joined with the names the UI shows next to it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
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
    /// Identification status (`pending|review|failed|…`); null pre-identification.
    #[serde(default)]
    pub metadata_status: Option<String>,
    /// Integrated loudness (EBU R128) in LUFS, measured by the background
    /// analysis; null while the track has no finished analysis. The player turns
    /// it into a gain per `doc/volume-normalization-plan.md`.
    #[serde(default)]
    pub loudness_lufs: Option<f64>,
    /// Sample peak in dBFS; the player caps the normalization boost with it.
    #[serde(default)]
    pub sample_peak_dbfs: Option<f64>,
    /// Mean loudness of the track's album in LUFS — the reference level for
    /// album-mode normalization; null when the album has no finished analysis.
    #[serde(default)]
    pub album_loudness_lufs: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ArtistSummary {
    pub id: i64,
    pub name: String,
    pub genre: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ArtistWithCounts {
    pub id: i64,
    pub name: String,
    pub genre: Option<String>,
    pub bio: Option<String>,
    pub image_path: Option<String>,
    pub track_count: i64,
    pub album_count: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AlbumSummary {
    pub id: i64,
    pub artist_id: i64,
    pub artist_name: String,
    pub title: String,
    pub year: Option<i32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AlbumWithArtist {
    pub id: i64,
    pub artist_id: i64,
    pub artist_name: String,
    pub title: String,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub cover_path: Option<String>,
    pub track_count: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlaylistSummary {
    pub id: i64,
    pub title: String,
    pub genre: Option<String>,
    pub description: Option<String>,
    pub cover_path: Option<String>,
    pub track_count: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SearchResults {
    pub tracks: Vec<TrackView>,
    pub artists: Vec<ArtistSummary>,
    pub albums: Vec<AlbumSummary>,
    pub playlists: Vec<PlaylistSummary>,
}

/// A smart playlist played recently (metadata of the code-side preset).
#[derive(Debug, Clone, Deserialize)]
pub struct SmartRecent {
    pub key: String,
    pub title: String,
    pub description: String,
    pub icon: String,
}

/// One card on the home-page «Недавние» shelf: a smart playlist, album, artist
/// or regular playlist, plus the time it was last played. The shelf lists all
/// items sorted by `played_at`, newest first, regardless of their kind.
#[derive(Debug, Clone, Deserialize)]
pub enum RecentItem {
    Smart { played_at: String, item: SmartRecent },
    Album { played_at: String, item: AlbumWithArtist },
    Artist { played_at: String, item: ArtistWithCounts },
    Playlist { played_at: String, item: PlaylistSummary },
}

/// The "recent" shelf: everything played recently — smart playlists, albums,
/// artists and playlists — as one list sorted by the last listen, newest
/// first. Every listen registers exactly one card: the entity the player was
/// pointed at (smart preset, playlist, artist or album).
#[derive(Debug, Clone, Deserialize)]
pub struct RecentPlayed {
    pub items: Vec<RecentItem>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ArtistDetail {
    pub artist: ArtistWithCounts,
    pub albums: Vec<AlbumWithArtist>,
    pub tracks: Vec<TrackView>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AlbumDetail {
    pub album: AlbumWithArtist,
    pub tracks: Vec<TrackView>,
    /// All images imported from the album folder, in import order.
    pub images: Vec<AlbumImage>,
}

/// One image of an album's gallery (a sidecar from the album folder).
#[derive(Debug, Clone, Deserialize)]
pub struct AlbumImage {
    pub id: i64,
    pub album_id: i64,
    pub path: String,
    pub position: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlaylistDetail {
    pub playlist: PlaylistSummary,
    pub tracks: Vec<TrackView>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TrackPage {
    pub tracks: Vec<TrackView>,
    pub total: i64,
}

// ---------------------------------------------------------------------------
// Audio analysis
// ---------------------------------------------------------------------------

/// One background analysis job row; the whole row travels over SSE.
#[derive(Debug, Clone, Deserialize, PartialEq)]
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
}

impl AnalysisJob {
    pub fn is_active(&self) -> bool {
        self.status == "queued" || self.status == "running"
    }
}

/// One SSE frame on the `analysis` channel.
#[derive(Debug, Clone, Deserialize)]
pub struct AnalysisEvent {
    pub job: AnalysisJob,
}

/// Library-wide analysis counters (`GET /api/analysis/status`).
#[derive(Debug, Clone, Deserialize)]
pub struct AnalysisStatus {
    /// `idle|running` — driven by the active job, if any.
    pub status: String,
    pub total: i64,
    pub done: i64,
    pub pending: i64,
    pub failed: i64,
    pub skipped: i64,
    /// Locked rows with `pending`/`running` status (never claimed by workers).
    pub locked: i64,
    pub version: i64,
    /// The queued/running job, if any — present even when the job was not
    /// started from this session (import, startup backfill).
    pub active: Option<AnalysisJob>,
}

// ---------------------------------------------------------------------------
// Metadata identification
// ---------------------------------------------------------------------------

/// One background identification job row; the whole row travels over SSE.
#[derive(Debug, Clone, Deserialize, PartialEq)]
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
#[derive(Debug, Clone, Deserialize)]
pub struct MetadataEvent {
    pub job: IdentificationJob,
}

/// Library-wide identification counters (`GET /api/metadata/status`).
#[derive(Debug, Clone, Deserialize)]
pub struct MetadataStatus {
    /// `idle|running` — driven by the active job, if any.
    pub status: String,
    pub total: i64,
    pub done: i64,
    pub review: i64,
    pub no_match: i64,
    pub pending: i64,
    pub failed: i64,
    pub skipped: i64,
    pub locked: i64,
    pub version: i64,
    pub enabled: bool,
    pub write_tags: bool,
    /// Whether an AcoustID key is configured; without it the metadata options
    /// in the settings UI are unavailable (only the key field stays active).
    pub key_set: bool,
    pub auto_apply_score: f64,
    pub review_score: f64,
    /// `no_key|disabled|no_consent` or `None` when the pipeline is available.
    pub disabled_reason: Option<String>,
    /// The queued/running job, if any.
    pub job: Option<IdentificationJob>,
}

/// The AcoustID candidate stored for a track (review UI).
#[derive(Debug, Clone, Default, Deserialize)]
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
    #[serde(default)]
    pub cover_available: bool,
}

/// `GET /api/tracks/:id/identification` row (plan §10.3).
#[derive(Debug, Clone, Deserialize)]
pub struct TrackIdentification {
    pub track_id: i64,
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

#[derive(Serialize)]
struct MetadataRunBody {
    track_ids: Vec<i64>,
    force: bool,
    retry_no_match: bool,
    retry_failed: bool,
}

#[derive(Serialize)]
struct MetadataApplyBody {
    fields: Vec<String>,
}

#[derive(Serialize)]
struct MetadataLockBody {
    locked: bool,
}

pub async fn metadata_status() -> Result<MetadataStatus, ApiError> {
    get_json("/metadata/status").await
}

/// Queues an identification run. Empty `track_ids` means the whole library.
pub async fn run_metadata(
    track_ids: &[i64],
    force: bool,
    retry_no_match: bool,
    retry_failed: bool,
) -> Result<IdentificationJob, ApiError> {
    let body =
        MetadataRunBody { track_ids: track_ids.to_vec(), force, retry_no_match, retry_failed };
    send_json("POST", "/metadata/run", &body).await
}

pub async fn metadata_review() -> Result<Vec<TrackIdentification>, ApiError> {
    get_json("/metadata/review").await
}

pub async fn cancel_metadata(job_id: i64) -> Result<(), ApiError> {
    send_empty("POST", &format!("/metadata/jobs/{job_id}/cancel")).await
}

/// Wipes the provider response cache (plan §11.2).
pub async fn clear_metadata_cache() -> Result<(), ApiError> {
    send_empty("POST", "/metadata/cache/clear").await
}

pub async fn get_identification(track_id: i64) -> Result<TrackIdentification, ApiError> {
    get_json(&format!("/tracks/{track_id}/identification")).await
}

/// Applies the stored candidate; empty `fields` = everything applicable.
pub async fn apply_identification(track_id: i64, fields: &[String]) -> Result<(), ApiError> {
    let body = MetadataApplyBody { fields: fields.to_vec() };
    send_json::<serde_json::Value>(
        "POST",
        &format!("/tracks/{track_id}/identification/apply"),
        &body,
    )
    .await?;
    Ok(())
}

pub async fn reject_identification(track_id: i64) -> Result<(), ApiError> {
    send_empty("POST", &format!("/tracks/{track_id}/identification/reject")).await
}

pub async fn lock_identification(track_id: i64, locked: bool) -> Result<(), ApiError> {
    let body = MetadataLockBody { locked };
    send_json_no_content("POST", &format!("/tracks/{track_id}/identification/lock"), &body).await
}

// ---------------------------------------------------------------------------
// Smart playlists
// ---------------------------------------------------------------------------

/// One card on the `/smart` index page.
#[derive(Debug, Clone, Deserialize)]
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
#[derive(Debug, Clone, Deserialize)]
pub struct SmartSuggestion {
    pub key: String,
    pub title: String,
    pub reason: String,
}

/// `GET /api/smart-playlists` response.
#[derive(Debug, Clone, Deserialize)]
pub struct SmartIndex {
    pub suggestion: SmartSuggestion,
    pub presets: Vec<SmartPreset>,
    pub analysis: AnalysisStatus,
}

/// The generation context echoed back with a playlist.
#[derive(Debug, Clone, Deserialize)]
pub struct SmartContextView {
    pub time_bucket: String,
    pub activity: Option<String>,
    pub local_hour: u8,
    pub weekday: u8,
    pub generated_at: String,
    pub provisional: bool,
}

/// The compact feature block of a smart-track row.
#[derive(Debug, Clone, Deserialize)]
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
/// track columns so the player can consume it unchanged.
#[derive(Debug, Clone, Deserialize)]
pub struct SmartTrack {
    #[serde(flatten)]
    pub track: TrackView,
    pub match_score: f64,
    pub reasons: Vec<String>,
    pub features: SmartFeatures,
}

/// `GET /api/smart-playlists/:key` response.
#[derive(Debug, Clone, Deserialize)]
pub struct SmartPlaylist {
    pub key: String,
    pub title: String,
    pub description: String,
    pub context: SmartContextView,
    pub tracks: Vec<SmartTrack>,
    pub total_candidates: i64,
}

// ---------------------------------------------------------------------------
// Request bodies
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct CreatePlaylistBody {
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    genre: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
}

#[derive(Serialize)]
struct UpdatePlaylistBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    genre: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
}

#[derive(Serialize)]
struct AddTrackBody {
    track_id: i64,
}

#[derive(Serialize)]
struct ImportBody {
    path: String,
}

#[derive(Serialize)]
struct ArtistCoverBody {
    path: String,
}

#[derive(Serialize)]
struct ReorderBody {
    track_ids: Vec<i64>,
}

#[derive(Serialize)]
struct AnalysisRunBody {
    track_ids: Vec<i64>,
    force: bool,
}

/// `POST /api/smart-playlists/:key/save` response: the new playlist's id.
#[derive(Debug, Deserialize)]
pub struct SaveSmartResponse {
    pub id: i64,
}

/// A problem+json error from the API.
#[derive(Debug, Deserialize)]
struct Problem {
    message: String,
}

#[derive(Debug)]
pub enum ApiError {
    Network(String),
    Server(u16, String),
}

impl core::fmt::Display for ApiError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ApiError::Network(e) => write!(f, "сеть недоступна: {e}"),
            ApiError::Server(code, msg) => write!(f, "ошибка {code}: {msg}"),
        }
    }
}

impl ApiError {
    pub fn message(&self) -> String {
        self.to_string()
    }
}

async fn problem_message(resp: &gloo_net::http::Response) -> String {
    resp.text()
        .await
        .ok()
        .and_then(|body| serde_json::from_str::<Problem>(&body).map(|p| p.message).ok())
        .unwrap_or_else(|| format!("HTTP {}", resp.status()))
}

macro_rules! check {
    ($resp:expr) => {{
        let resp = $resp.map_err(|e| ApiError::Network(format!("{e:?}")))?;
        if !resp.ok() {
            let message = problem_message(&resp).await;
            return Err(ApiError::Server(resp.status(), message));
        }
        resp
    }};
}

async fn get_json<T: for<'de> Deserialize<'de>>(path: &str) -> Result<T, ApiError> {
    let resp = Request::get(&format!("{API}{path}")).send().await;
    let resp = check!(resp);
    resp.json::<T>().await.map_err(|e| ApiError::Network(format!("некорректный JSON: {e:?}")))
}

async fn send_json<T: for<'de> Deserialize<'de>>(
    method: &str,
    path: &str,
    body: &impl Serialize,
) -> Result<T, ApiError> {
    let resp = send_json_raw(method, path, body).await?;
    resp.json::<T>().await.map_err(|e| ApiError::Network(format!("некорректный JSON: {e:?}")))
}

/// POST/PATCH with a JSON body whose response carries no content (204).
async fn send_json_no_content(
    method: &str,
    path: &str,
    body: &impl Serialize,
) -> Result<(), ApiError> {
    let resp = send_json_raw(method, path, body).await?;
    drop(resp);
    Ok(())
}

async fn send_json_raw(
    method: &str,
    path: &str,
    body: &impl Serialize,
) -> Result<gloo_net::http::Response, ApiError> {
    let req = Request::get(&format!("{API}{path}"))
        .method(method_of(method))
        .header("Content-Type", "application/json")
        .body(serde_json::to_string(body).unwrap_or_default())
        .map_err(|e| ApiError::Network(format!("{e:?}")))?;
    Ok(check!(req.send().await))
}

async fn send_empty(method: &str, path: &str) -> Result<(), ApiError> {
    let req = Request::get(&format!("{API}{path}"))
        .method(method_of(method))
        .body(String::new())
        .map_err(|e| ApiError::Network(format!("{e:?}")))?;
    let resp = check!(req.send().await);
    drop(resp);
    Ok(())
}

fn method_of(method: &str) -> gloo_net::http::Method {
    match method {
        "POST" => gloo_net::http::Method::POST,
        "PUT" => gloo_net::http::Method::PUT,
        "PATCH" => gloo_net::http::Method::PATCH,
        "DELETE" => gloo_net::http::Method::DELETE,
        _ => gloo_net::http::Method::GET,
    }
}

// ---------------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------------

pub async fn search(q: &str, limit: i64) -> Result<SearchResults, ApiError> {
    let q = urlencoding::encode(q);
    get_json(&format!("/search?q={q}&limit={limit}")).await
}

pub async fn recent(limit: i64) -> Result<RecentPlayed, ApiError> {
    get_json(&format!("/recent?limit={limit}")).await
}

pub async fn list_tracks(limit: i64, offset: i64) -> Result<TrackPage, ApiError> {
    get_json(&format!("/tracks?limit={limit}&offset={offset}")).await
}

pub async fn list_artists() -> Result<Vec<ArtistWithCounts>, ApiError> {
    get_json("/artists").await
}

pub async fn get_artist(id: i64) -> Result<ArtistDetail, ApiError> {
    get_json(&format!("/artists/{id}")).await
}

pub async fn delete_artist(id: i64) -> Result<(), ApiError> {
    send_empty("DELETE", &format!("/artists/{id}")).await
}

/// Sets the artist's cover from an image file on disk (the desktop picker's path).
pub async fn set_artist_cover(artist_id: i64, path: &str) -> Result<(), ApiError> {
    let body = ArtistCoverBody { path: path.to_string() };
    send_json_no_content("POST", &format!("/artists/{artist_id}/cover"), &body).await
}

pub async fn get_album(id: i64) -> Result<AlbumDetail, ApiError> {
    get_json(&format!("/albums/{id}")).await
}

pub async fn delete_album(id: i64) -> Result<(), ApiError> {
    send_empty("DELETE", &format!("/albums/{id}")).await
}

pub async fn list_playlists() -> Result<Vec<PlaylistSummary>, ApiError> {
    get_json("/playlists").await
}

pub async fn get_playlist(id: i64) -> Result<PlaylistDetail, ApiError> {
    get_json(&format!("/playlists/{id}")).await
}

pub async fn create_playlist(
    title: &str,
    genre: Option<&str>,
    description: Option<&str>,
) -> Result<PlaylistSummary, ApiError> {
    let body = CreatePlaylistBody {
        title: title.to_string(),
        genre: genre.map(str::to_string),
        description: description.map(str::to_string),
    };
    send_json("POST", "/playlists", &body).await
}

pub async fn update_playlist(
    id: i64,
    title: Option<&str>,
    genre: Option<&str>,
    description: Option<&str>,
) -> Result<PlaylistSummary, ApiError> {
    let body = UpdatePlaylistBody {
        title: title.map(str::to_string),
        genre: genre.map(str::to_string),
        description: description.map(str::to_string),
    };
    send_json("PATCH", &format!("/playlists/{id}"), &body).await
}

pub async fn delete_playlist(id: i64) -> Result<(), ApiError> {
    send_empty("DELETE", &format!("/playlists/{id}")).await
}

pub async fn add_playlist_track(playlist_id: i64, track_id: i64) -> Result<(), ApiError> {
    let body = AddTrackBody { track_id };
    // The server answers 204 No Content: there is no JSON body to parse.
    send_json_no_content("POST", &format!("/playlists/{playlist_id}/tracks"), &body).await
}

pub async fn remove_playlist_track(playlist_id: i64, track_id: i64) -> Result<(), ApiError> {
    send_empty("DELETE", &format!("/playlists/{playlist_id}/tracks/{track_id}")).await
}

pub async fn reorder_playlist(playlist_id: i64, track_ids: &[i64]) -> Result<(), ApiError> {
    let body = ReorderBody { track_ids: track_ids.to_vec() };
    send_json::<serde_json::Value>("POST", &format!("/playlists/{playlist_id}/reorder"), &body)
        .await?;
    Ok(())
}

pub async fn start_import(path: &str) -> Result<ImportJob, ApiError> {
    let body = ImportBody { path: path.to_string() };
    send_json("POST", "/import", &body).await
}

pub async fn cancel_import(job_id: i64) -> Result<(), ApiError> {
    send_empty("POST", &format!("/imports/{job_id}/cancel")).await
}

pub async fn mark_played(
    track_id: i64,
    playlist_id: Option<i64>,
    smart_key: Option<&str>,
    source: Option<&str>,
) {
    let mut path = format!("/tracks/{track_id}/played");
    let mut query: Vec<String> = Vec::new();
    if let Some(id) = playlist_id {
        query.push(format!("playlist_id={id}"));
    }
    if let Some(key) = smart_key {
        query.push(format!("smart_key={}", urlencoding::encode(key)));
    }
    if let Some(source) = source {
        query.push(format!("source={}", urlencoding::encode(source)));
    }
    // The listener's local time rides along so time-of-day personalization
    // follows the user, not the server's TZ (CODE_REVIEW №15).
    let now = js_sys::Date::new_0();
    query.push(format!("local_hour={}", now.get_hours() as u8));
    // JS weekday: 0 = Sun … 6 = Sat → 0 = Mon … 6 = Sun.
    query.push(format!("local_weekday={}", (now.get_day() + 6) % 7));
    if !query.is_empty() {
        path.push('?');
        path.push_str(&query.join("&"));
    }
    let _ = send_empty("POST", &path).await;
}

// ---------------------------------------------------------------------------
// Library folder (план §7, §8.5)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub struct LibraryStatus {
    pub current: String,
    #[serde(default)]
    pub default: String,
    #[serde(default)]
    pub is_default: bool,
    pub available: bool,
    pub problem: Option<String>,
    pub library_id: Option<String>,
    #[serde(default)]
    pub track_count: i64,
    #[serde(default)]
    pub total_bytes: u64,
    #[serde(default)]
    pub free_bytes: u64,
    #[serde(default)]
    pub active_move: Option<LibraryMoveJob>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LibraryMoveJob {
    pub id: i64,
    pub from_path: String,
    pub to_path: String,
    pub phase: String,
    #[serde(default)]
    pub total_files: i64,
    #[serde(default)]
    pub copied_files: i64,
    #[serde(default)]
    pub total_bytes: i64,
    #[serde(default)]
    pub copied_bytes: i64,
    pub current_path: Option<String>,
    #[serde(default)]
    pub delete_source: bool,
    #[serde(default)]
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

/// Один кадр `GET /api/library/events`; `kind` отделён от `/api/events`.
#[derive(Debug, Clone, Deserialize)]
pub struct LibraryMoveEvent {
    #[allow(dead_code)]
    pub kind: String,
    pub job: LibraryMoveJob,
}

#[derive(Serialize)]
struct LibraryMoveBody {
    target: String,
    delete_source: bool,
    verify_hashes: bool,
}

#[derive(Serialize)]
struct LibraryAttachBody {
    target: String,
    force: bool,
}

pub async fn library_status() -> Result<LibraryStatus, ApiError> {
    get_json("/library").await
}

/// Запускает перенос; `202 Accepted`, job приходит сразу.
pub async fn start_library_move(
    target: &str,
    delete_source: bool,
    verify_hashes: bool,
) -> Result<LibraryMoveJob, ApiError> {
    let body = LibraryMoveBody { target: target.to_string(), delete_source, verify_hashes };
    send_json("POST", "/library/move", &body).await
}

pub async fn library_move_status(id: i64) -> Result<LibraryMoveJob, ApiError> {
    get_json(&format!("/library/moves/{id}")).await
}

pub async fn cancel_library_move(id: i64) -> Result<(), ApiError> {
    send_empty("POST", &format!("/library/moves/{id}/cancel")).await
}

/// Подключает существующую библиотеку без копирования (§6.9).
pub async fn attach_library(target: &str, force: bool) -> Result<LibraryStatus, ApiError> {
    let body = LibraryAttachBody { target: target.to_string(), force };
    send_json("POST", "/library/attach", &body).await
}

/// Тот же перенос, но в папку по умолчанию (`data_dir`).
pub async fn move_library_default(
    delete_source: bool,
    verify_hashes: bool,
) -> Result<LibraryMoveJob, ApiError> {
    let body =
        serde_json::json!({ "delete_source": delete_source, "verify_hashes": verify_hashes });
    // `target` сервером не используется, но поле структуры обязательно.
    send_json("POST", "/library/default", &body).await
}

pub async fn get_settings() -> Result<std::collections::HashMap<String, String>, ApiError> {
    get_json("/settings").await
}

// ---------------------------------------------------------------------------
// Analysis & smart playlists
// ---------------------------------------------------------------------------

pub async fn analysis_status() -> Result<AnalysisStatus, ApiError> {
    get_json("/analysis/status").await
}

/// Queues a (re)analysis. Empty `track_ids` means the whole library; `force`
/// resets analyzed tracks (never the `locked` ones).
pub async fn run_analysis(track_ids: &[i64], force: bool) -> Result<AnalysisJob, ApiError> {
    let body = AnalysisRunBody { track_ids: track_ids.to_vec(), force };
    send_json("POST", "/analysis/run", &body).await
}

pub async fn cancel_analysis(job_id: i64) -> Result<(), ApiError> {
    send_empty("POST", &format!("/analysis/{job_id}/cancel")).await
}

pub async fn smart_index(activity: Option<&str>) -> Result<SmartIndex, ApiError> {
    let path = match activity {
        Some(a) => format!("/smart-playlists?activity={}", urlencoding::encode(a)),
        None => "/smart-playlists".to_string(),
    };
    get_json(&path).await
}

pub async fn smart_generate(
    key: &str,
    activity: Option<&str>,
    seed: Option<u64>,
    limit: Option<usize>,
) -> Result<SmartPlaylist, ApiError> {
    let mut query: Vec<String> = Vec::new();
    if let Some(a) = activity {
        query.push(format!("activity={}", urlencoding::encode(a)));
    }
    if let Some(seed) = seed {
        query.push(format!("seed={seed}"));
    }
    if let Some(limit) = limit {
        query.push(format!("limit={limit}"));
    }
    let path = if query.is_empty() {
        format!("/smart-playlists/{key}")
    } else {
        format!("/smart-playlists/{key}?{}", query.join("&"))
    };
    get_json(&path).await
}

/// Materializes the generated order as a regular playlist; returns its id.
pub async fn save_smart(key: &str, track_ids: &[i64]) -> Result<i64, ApiError> {
    let body = ReorderBody { track_ids: track_ids.to_vec() };
    let resp: SaveSmartResponse =
        send_json("POST", &format!("/smart-playlists/{key}/save"), &body).await?;
    Ok(resp.id)
}

pub async fn put_settings(
    values: &std::collections::HashMap<String, String>,
) -> Result<(), ApiError> {
    send_json_no_content("PUT", "/settings", values).await
}

// ---------------------------------------------------------------------------
// Media URLs
// ---------------------------------------------------------------------------

pub fn track_media_url(track_id: i64) -> String {
    format!("{API}/media/tracks/{track_id}")
}

/// Cover URL; a 404 makes the UI fall back to the initials placeholder.
pub fn cover_url(kind: &str, id: i64) -> String {
    format!("{API}/media/covers/{kind}/{id}")
}

/// The same cover at full size — the lightbox requests it only when opened.
pub fn cover_full_url(kind: &str, id: i64) -> String {
    format!("{API}/media/covers/{kind}/{id}?size=full")
}

/// One album gallery image URL (the slider: the server serves the preview by
/// default, falling back to the original).
pub fn album_image_url(id: i64) -> String {
    format!("{API}/media/album-images/{id}")
}

/// The same image at full size — the lightbox requests it only when opened.
pub fn album_image_full_url(id: i64) -> String {
    format!("{API}/media/album-images/{id}?size=full")
}

/// Minutes:seconds for a duration in milliseconds.
pub fn format_duration(ms: i64) -> String {
    let total_s = (ms / 1000).max(0);
    format!("{}:{:02}", total_s / 60, total_s % 60)
}
