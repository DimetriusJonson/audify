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

/// The "recent" shelf: albums, artists and playlists by last listen.
#[derive(Debug, Clone, Deserialize)]
pub struct RecentPlayed {
    pub albums: Vec<AlbumWithArtist>,
    pub artists: Vec<ArtistWithCounts>,
    pub playlists: Vec<PlaylistSummary>,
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
async fn send_json_no_content(method: &str, path: &str, body: &impl Serialize) -> Result<(), ApiError> {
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

pub async fn mark_played(track_id: i64, playlist_id: Option<i64>) {
    let path = match playlist_id {
        Some(id) => format!("/tracks/{track_id}/played?playlist_id={id}"),
        None => format!("/tracks/{track_id}/played"),
    };
    let _ = send_empty("POST", &path).await;
}

pub async fn get_settings() -> Result<std::collections::HashMap<String, String>, ApiError> {
    get_json("/settings").await
}

pub async fn put_settings(
    values: &std::collections::HashMap<String, String>,
) -> Result<(), ApiError> {
    send_json::<serde_json::Value>("PUT", "/settings", values).await?;
    Ok(())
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

/// One album gallery image URL.
pub fn album_image_url(id: i64) -> String {
    format!("{API}/media/album-images/{id}")
}

/// Minutes:seconds for a duration in milliseconds.
pub fn format_duration(ms: i64) -> String {
    let total_s = (ms / 1000).max(0);
    format!("{}:{:02}", total_s / 60, total_s % 60)
}
