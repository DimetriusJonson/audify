//! The server-side view of the shared API DTOs plus the pieces that only make
//! sense next to the SQL: the timestamp helper and the shared track-view
//! fragments. The DTOs themselves live in the `model` crate and are re-exported
//! here so server code can keep referring to `crate::models::*`.

pub use model::models::*;

/// UTC timestamp written by the application (`2026-12-06T12:34:56.789Z`).
pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Columns shared by every track view query.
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
