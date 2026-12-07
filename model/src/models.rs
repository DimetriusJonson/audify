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
}

/// Columns shared by every track-view query; kept here so joins cannot drift apart.
pub const TRACK_VIEW_COLUMNS: &str = "t.id AS id, t.title AS title, t.artist_id AS artist_id, \
     ar.name AS artist_name, t.album_id AS album_id, al.title AS album_title, \
     t.duration_ms AS duration_ms, t.track_no AS track_no, t.disc_no AS disc_no, \
     t.play_count AS play_count, t.added_at AS added_at";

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

/// The "recent" shelf on the home page: albums, artists and playlists ordered by
/// the time their tracks were last played.
#[derive(Debug, Clone, Serialize)]
pub struct RecentPlayed {
    pub albums: Vec<AlbumWithArtist>,
    pub artists: Vec<ArtistWithCounts>,
    pub playlists: Vec<PlaylistSummary>,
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
