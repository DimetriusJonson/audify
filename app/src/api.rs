//! HTTP client for the Audify API. The response DTOs are shared with the
//! server through the `model` crate — this module only adds the client, the
//! request bodies, the error type and the media URL helpers.

use gloo_net::http::Request;
use serde::{Deserialize, Serialize};

// The DTOs the frontend consumes live in `model::models`; re-export them (with
// the frontend-side names where they differ) so `crate::api::*` keeps working.
pub use model::models::{
    AlbumDetail, AlbumImage, AlbumSummary, AlbumWithArtist, AnalysisEvent, AnalysisJob,
    AnalysisRunRequest, AnalysisStatus, ArtistDetail, ArtistSummary, ArtistWithCounts,
    IdentificationApplyRequest, IdentificationEvent as MetadataEvent, IdentificationJob,
    IdentificationLockRequest, IdentificationStatus as MetadataStatus, ImportEvent, ImportJob,
    LibraryMoveEvent, LibraryMoveJob, LibraryStatus, MetadataCandidate, MetadataRunRequest,
    Playlist, PlaylistDetail, PlaylistSummary, RecentItem, RecentPlayed, SearchResults,
    SmartContextView, SmartFeatures, SmartIndex, SmartPlaylist, SmartPreset, SmartReason,
    SmartRecent, SmartSuggestion, SmartTrack, Track, TrackIdentification, TrackPage, TrackView,
};

pub const API: &str = "/api";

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
struct ArtistCoverBody {
    path: String,
}

#[derive(Serialize)]
struct ReorderBody {
    track_ids: Vec<i64>,
}

#[derive(Serialize)]
struct ImportBody {
    path: String,
}

/// `POST /api/smart-playlists/:key/save` response: the new playlist's id.
#[derive(Debug, Deserialize)]
pub struct SaveSmartResponse {
    pub id: i64,
}

// ---------------------------------------------------------------------------
// Errors & transport helpers
// ---------------------------------------------------------------------------

/// A problem+json error from the API.
#[derive(Debug, Deserialize)]
struct Problem {
    #[serde(default)]
    code: Option<String>,
    message: String,
}

#[derive(Debug, Clone)]
pub enum ApiError {
    /// The request never got a response (transport failure or unparsable body).
    Network(String),
    /// An error response: HTTP status, the machine-readable problem code and
    /// the server's diagnostic message.
    Server(u16, Option<String>, String),
}

impl core::fmt::Display for ApiError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ApiError::Network(e) => write!(f, "network: {e}"),
            ApiError::Server(status, code, msg) => {
                write!(f, "HTTP {status} {:?}: {msg}", code.as_deref())
            }
        }
    }
}

impl ApiError {
    /// Diagnostics text (code + server message). Toasts go through
    /// [`ApiError::localize`] instead.
    pub fn message(&self) -> String {
        self.to_string()
    }

    /// Localized toast text: maps the machine-readable problem `code` to a
    /// locale key. The server `message` stays diagnostic-only; unknown codes
    /// get the generic string.
    pub fn localize(&self, i18n: leptos_i18n::I18nContext<crate::i18n::Locale>) -> String {
        use leptos_i18n::t_string;
        match self {
            ApiError::Network(_) => t_string!(i18n, error_network).to_string(),
            ApiError::Server(_, code, _) => match code.as_deref() {
                Some("not_found") => t_string!(i18n, error_not_found).to_string(),
                Some("album_not_found") => t_string!(i18n, album_not_found).to_string(),
                Some("artist_not_found") => t_string!(i18n, artist_not_found).to_string(),
                Some("invalid_input") => t_string!(i18n, error_invalid_input).to_string(),
                Some("media_error") => t_string!(i18n, error_media).to_string(),
                Some("network_error") => t_string!(i18n, error_network).to_string(),
                Some("provider_error") => t_string!(i18n, error_provider).to_string(),
                Some("library_busy") => t_string!(i18n, error_library_busy).to_string(),
                Some("files_missing") => t_string!(i18n, error_files_missing).to_string(),
                Some("not_enough_space") => t_string!(i18n, error_not_enough_space).to_string(),
                Some("target_not_writable") => {
                    t_string!(i18n, error_target_not_writable).to_string()
                }
                Some("target_not_empty") => t_string!(i18n, error_target_not_empty).to_string(),
                Some("marker_mismatch") => t_string!(i18n, error_marker_mismatch).to_string(),
                // DB/I/O faults and unknown codes: one generic string.
                _ => t_string!(i18n, error_generic).to_string(),
            },
        }
    }
}

/// Splits the problem+json body into its machine-readable `code` and the
/// diagnostic `message`; a non-problem body degrades to the HTTP status.
async fn problem_parts(resp: &gloo_net::http::Response) -> (Option<String>, String) {
    resp.text()
        .await
        .ok()
        .and_then(|body| {
            serde_json::from_str::<Problem>(&body)
                .map(|p| (p.code, p.message))
                .ok()
        })
        .unwrap_or((None, format!("HTTP {}", resp.status())))
}

macro_rules! check {
    ($resp:expr) => {{
        let resp = $resp.map_err(|e| ApiError::Network(format!("{e:?}")))?;
        if !resp.ok() {
            let (code, message) = problem_parts(&resp).await;
            return Err(ApiError::Server(resp.status(), code, message));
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
// Metadata identification
// ---------------------------------------------------------------------------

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
        MetadataRunRequest { track_ids: track_ids.to_vec(), force, retry_no_match, retry_failed };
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
    let body = IdentificationApplyRequest { fields: fields.to_vec() };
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
    let body = IdentificationLockRequest { locked };
    send_json_no_content("POST", &format!("/tracks/{track_id}/identification/lock"), &body).await
}

// ---------------------------------------------------------------------------
// Library folder (план §7, §8.5)
// ---------------------------------------------------------------------------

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
    // `target` не используется на сервере, но поле обязательно.
    send_json("POST", "/library/default", &body).await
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

/// Removes a single track from the library (the server also deletes the audio file).
pub async fn delete_track(id: i64) -> Result<(), ApiError> {
    send_empty("DELETE", &format!("/tracks/{id}")).await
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

pub async fn get_settings() -> Result<std::collections::HashMap<String, String>, ApiError> {
    get_json("/settings").await
}

pub async fn put_settings(
    values: &std::collections::HashMap<String, String>,
) -> Result<(), ApiError> {
    send_json_no_content("PUT", "/settings", values).await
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
    let body = AnalysisRunRequest { track_ids: track_ids.to_vec(), force };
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

// ---------------------------------------------------------------------------
// Media URLs
// ---------------------------------------------------------------------------

pub fn track_media_url(track_id: i64) -> String {
    format!("{API}/media/tracks/{track_id}")
}

/// Cover URL; on 404 the UI falls back to the initials placeholder.
pub fn cover_url(kind: &str, id: i64) -> String {
    format!("{API}/media/covers/{kind}/{id}")
}

/// The same cover at full size — the lightbox only requests this when opened.
pub fn cover_full_url(kind: &str, id: i64) -> String {
    format!("{API}/media/covers/{kind}/{id}?size=full")
}

/// One album gallery image URL (for the slider: the server serves a preview
/// by default, falling back to the original).
pub fn album_image_url(id: i64) -> String {
    format!("{API}/media/album-images/{id}")
}

/// The same image at full size — the lightbox only requests this when opened.
pub fn album_image_full_url(id: i64) -> String {
    format!("{API}/media/album-images/{id}?size=full")
}

/// Milliseconds to minutes:seconds.
pub fn format_duration(ms: i64) -> String {
    let total_s = (ms / 1000).max(0);
    format!("{}:{:02}", total_s / 60, total_s % 60)
}
