use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use serde::Deserialize;
use std::collections::HashMap;

use crate::AppState;
use crate::error::ApiError;
use model::{error::AppError, models, repo};

#[derive(Deserialize)]
pub struct LimitQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Deserialize)]
pub struct SearchQuery {
    pub q: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Deserialize)]
pub struct PlayedQuery {
    pub playlist_id: Option<i64>,
    /// Which smart playlist the queue came from.
    pub smart_key: Option<String>,
    /// Where the play originated: album|artist|playlist|smart|library|home.
    pub source: Option<String>,
    /// The listener's local hour (0–23) and weekday (0 = Mon), so time-of-day
    /// personalization follows the user, not the server's TZ (CODE_REVIEW №15).
    pub local_hour: Option<u8>,
    pub local_weekday: Option<u8>,
}

#[derive(Deserialize)]
pub struct SmartQuery {
    pub activity: Option<String>,
}

#[derive(Deserialize)]
pub struct SmartGenerateQuery {
    pub activity: Option<String>,
    /// Explicit seed; absent = stable for the current day.
    pub seed: Option<u64>,
    pub limit: Option<usize>,
}

#[derive(Deserialize)]
pub struct CreatePlaylistBody {
    pub title: String,
    pub genre: Option<String>,
    pub description: Option<String>,
}

#[derive(Deserialize)]
pub struct UpdatePlaylistBody {
    pub title: Option<String>,
    pub genre: Option<String>,
    pub description: Option<String>,
}

#[derive(Deserialize)]
pub struct AddTrackBody {
    pub track_id: i64,
}

#[derive(Deserialize)]
pub struct ReorderBody {
    pub track_ids: Vec<i64>,
}

#[derive(Deserialize)]
pub struct ImportBody {
    pub path: String,
}

#[derive(Deserialize)]
struct ArtistCoverBody {
    pub path: String,
}

pub fn build_api_router() -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .route("/search", get(search))
        .route("/recent", get(recent))
        .route("/tracks", get(list_tracks))
        .route("/tracks/{id}", get(get_track))
        .route("/tracks/{id}/played", post(mark_played))
        .route("/tracks/{id}/features", get(get_features).patch(patch_features))
        .route("/analysis/status", get(analysis_status))
        .route("/analysis/run", post(run_analysis))
        .route("/analysis/{id}/cancel", post(cancel_analysis))
        .route("/smart-playlists", get(smart_index))
        .route("/smart-playlists/{key}", get(smart_generate))
        .route("/smart-playlists/{key}/save", post(save_smart_playlist))
        .route("/artists", get(list_artists))
        .route("/artists/{id}", get(get_artist).delete(delete_artist))
        .route("/artists/{id}/cover", post(set_artist_cover))
        .route("/albums/{id}", get(get_album).delete(delete_album))
        .route("/playlists", get(list_playlists).post(create_playlist))
        .route("/playlists/{id}", get(get_playlist).patch(update_playlist).delete(delete_playlist))
        .route("/playlists/{id}/tracks", post(add_playlist_track))
        .route("/playlists/{id}/tracks/{trackId}", axum::routing::delete(remove_playlist_track))
        .route("/playlists/{id}/reorder", post(reorder_playlist))
        .route("/import", post(start_import))
        .route("/imports/{id}", get(get_import))
        .route("/imports/{id}/cancel", post(cancel_import))
        .route("/events", get(events))
        .route("/settings", get(get_settings).put(put_settings))
}

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "ok" }))
}

async fn search(
    State(state): State<AppState>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<models::SearchResults>, ApiError> {
    let q = query.q.as_deref().unwrap_or("").trim();
    let limit = query.limit.unwrap_or(20).clamp(1, 100);
    Ok(Json(repo::library::search(&state.pool, q, limit).await?))
}

async fn recent(
    State(state): State<AppState>,
    Query(query): Query<LimitQuery>,
) -> Result<Json<models::RecentPlayed>, ApiError> {
    let limit = query.limit.unwrap_or(12).clamp(1, 100);
    Ok(Json(repo::library::recent(&state.pool, limit).await?))
}

async fn list_tracks(
    State(state): State<AppState>,
    Query(query): Query<LimitQuery>,
) -> Result<Json<models::TrackPage>, ApiError> {
    let limit = query.limit.unwrap_or(100);
    let offset = query.offset.unwrap_or(0);
    Ok(Json(repo::library::list_tracks(&state.pool, limit, offset).await?))
}

async fn get_track(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<models::Track>, ApiError> {
    Ok(Json(repo::library::get_track(&state.pool, id).await?))
}

async fn mark_played(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(query): Query<PlayedQuery>,
) -> Result<StatusCode, ApiError> {
    let context = repo::history::PlayContext {
        smart_key: query.smart_key.filter(|s| !s.trim().is_empty()),
        source: query.source.filter(|s| !s.trim().is_empty()),
        local_hour: query.local_hour,
        local_weekday: query.local_weekday,
    };
    repo::history::mark_played(&state.pool, id, query.playlist_id, &context).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_features(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<models::TrackFeatures>, ApiError> {
    Ok(Json(
        repo::analysis::get_features(&state.pool, id)
            .await?
            .ok_or_else(|| ApiError::from(AppError::not_found(format!("трек {id}"))))?,
    ))
}

async fn patch_features(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(patch): Json<models::TrackFeaturesPatch>,
) -> Result<Json<models::TrackFeatures>, ApiError> {
    repo::analysis::patch_features(&state.pool, id, &patch).await?;
    get_features(State(state), Path(id)).await
}

async fn analysis_status(
    State(state): State<AppState>,
) -> Result<Json<models::AnalysisStatus>, ApiError> {
    Ok(Json(repo::analysis::status_counts(&state.pool, model::analysis::ANALYSIS_VERSION).await?))
}

async fn run_analysis(
    State(state): State<AppState>,
    Json(body): Json<models::AnalysisRunRequest>,
) -> Result<(StatusCode, Json<models::AnalysisJob>), ApiError> {
    let job = state.analysis.start("manual", &body.track_ids, body.force).await?;
    Ok((StatusCode::ACCEPTED, Json(job)))
}

async fn cancel_analysis(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state.analysis.cancel(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn smart_index(
    State(state): State<AppState>,
    Query(query): Query<SmartQuery>,
) -> Result<Json<models::SmartIndex>, ApiError> {
    Ok(Json(model::smart::index(&state.pool, query.activity.as_deref()).await?))
}

async fn smart_generate(
    State(state): State<AppState>,
    Path(key): Path<String>,
    Query(query): Query<SmartGenerateQuery>,
) -> Result<Json<models::SmartPlaylist>, ApiError> {
    let playlist = model::smart::generate(
        &state.pool,
        &key,
        query.activity,
        query.seed,
        query.limit,
        chrono::Local::now(),
    )
    .await?;
    Ok(Json(playlist))
}

async fn save_smart_playlist(
    State(state): State<AppState>,
    Path(key): Path<String>,
    Json(body): Json<ReorderBody>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    // The client sends the generated order; the playlist is materialized as-is.
    let preset = model::smart::presets::by_key(&key)
        .ok_or_else(|| ApiError::from(AppError::not_found(format!("пресет {key}"))))?;
    let title = format!("{} — {}", preset.title, chrono::Local::now().format("%d.%m.%Y"));
    let id = repo::smart::save_playlist(&state.pool, &title, preset.description, &body.track_ids)
        .await?;
    Ok((StatusCode::CREATED, Json(serde_json::json!({ "id": id }))))
}

async fn list_artists(
    State(state): State<AppState>,
) -> Result<Json<Vec<models::ArtistWithCounts>>, ApiError> {
    Ok(Json(repo::library::list_artists(&state.pool).await?))
}

async fn get_artist(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<models::ArtistDetail>, ApiError> {
    Ok(Json(repo::library::get_artist(&state.pool, id).await?))
}

async fn get_album(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<models::AlbumDetail>, ApiError> {
    Ok(Json(repo::library::get_album(&state.pool, id).await?))
}

async fn list_playlists(
    State(state): State<AppState>,
) -> Result<Json<Vec<models::PlaylistSummary>>, ApiError> {
    Ok(Json(repo::playlists::list(&state.pool).await?))
}

async fn get_playlist(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<models::PlaylistDetail>, ApiError> {
    Ok(Json(repo::playlists::detail(&state.pool, id).await?))
}

async fn create_playlist(
    State(state): State<AppState>,
    Json(body): Json<CreatePlaylistBody>,
) -> Result<(StatusCode, Json<models::PlaylistSummary>), ApiError> {
    let playlist = repo::playlists::create(
        &state.pool,
        &body.title,
        body.genre.as_deref(),
        body.description.as_deref(),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(playlist)))
}

async fn update_playlist(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<UpdatePlaylistBody>,
) -> Result<Json<models::PlaylistSummary>, ApiError> {
    Ok(Json(
        repo::playlists::update(
            &state.pool,
            id,
            body.title.as_deref(),
            body.genre.as_deref(),
            body.description.as_deref(),
        )
        .await?,
    ))
}

async fn delete_artist(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let files = repo::library::delete_artist(&state.pool, id).await?;
    remove_files(&state, files).await;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/artists/{id}/cover` — sets the artist's cover from an image file on
/// disk. The desktop picker hands over a local path (exactly like the import
/// flow), the bytes are copied into `covers/artists/`, the DB updated and the
/// previous image file removed.
async fn set_artist_cover(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<ArtistCoverBody>,
) -> Result<StatusCode, ApiError> {
    let source = std::path::Path::new(body.path.trim());
    let ext = source.extension().and_then(|e| e.to_str()).map(str::to_lowercase).filter(|ext| {
        model::importer::IMAGE_EXTS.iter().any(|known| known.eq_ignore_ascii_case(ext))
    });
    let Some(ext) = ext else {
        return Err(ApiError::from(AppError::invalid(
            "файл не является поддерживаемым изображением",
        )));
    };
    let bytes = tokio::fs::read(source).await.map_err(|_| {
        ApiError::from(AppError::not_found(format!("файл {} недоступен", body.path.trim())))
    })?;

    // Content-addressed name: the same bytes always map to the same file.
    let name = blake3::hash(&bytes).to_hex().to_string();
    let dir = state.paths.covers_dir.join("artists");
    tokio::fs::create_dir_all(&dir).await.map_err(|e| ApiError::from(AppError::Io(e)))?;
    let file = dir.join(format!("{name}.{ext}"));
    tokio::fs::write(&file, &bytes).await.map_err(|e| ApiError::from(AppError::Io(e)))?;
    let rel = format!("covers/artists/{name}.{ext}");

    let old = repo::library::set_artist_image(&state.pool, id, &rel).await?;
    // The old image belonged to nobody else; keep the file when the very same
    // bytes were picked again.
    if let Some(old) = old.filter(|old| *old != rel)
        && let Some(path) = model::importer::media_path_for(&state.paths, &old)
    {
        let _ = tokio::fs::remove_file(&path).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_album(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let files = repo::library::delete_album(&state.pool, id).await?;
    remove_files(&state, files).await;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_playlist(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    // Only the playlist's own database rows and its own cover file are removed;
    // the library (artists, albums, tracks and their files) stays untouched.
    let files = repo::playlists::delete(&state.pool, id).await?;
    remove_files(&state, files).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Removes data-dir-relative files whose database rows are already gone; a file
/// that is missing on disk is not an error.
async fn remove_files(state: &AppState, rel_paths: Vec<String>) {
    for rel in rel_paths {
        if let Some(path) = model::importer::media_path_for(&state.paths, &rel) {
            let _ = tokio::fs::remove_file(&path).await;
        }
    }
}

async fn add_playlist_track(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<AddTrackBody>,
) -> Result<StatusCode, ApiError> {
    repo::playlists::add_track(&state.pool, id, body.track_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_playlist_track(
    State(state): State<AppState>,
    Path((id, track_id)): Path<(i64, i64)>,
) -> Result<StatusCode, ApiError> {
    repo::playlists::remove_track(&state.pool, id, track_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn reorder_playlist(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<ReorderBody>,
) -> Result<Json<models::PlaylistDetail>, ApiError> {
    Ok(Json(repo::playlists::reorder(&state.pool, id, &body.track_ids).await?))
}

async fn start_import(
    State(state): State<AppState>,
    Json(body): Json<ImportBody>,
) -> Result<(StatusCode, Json<models::ImportJob>), ApiError> {
    let path = body.path.trim();
    if path.is_empty() {
        return Err(ApiError::from(AppError::invalid("не указан путь к папке")));
    }
    let job = state.importer.start(path).await?;
    Ok((StatusCode::ACCEPTED, Json(job)))
}

async fn get_import(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<models::ImportJob>, ApiError> {
    Ok(Json(repo::imports::get_job(&state.pool, id).await?))
}

async fn cancel_import(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state.importer.cancel(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// SSE stream of import and analysis progress; one frame per job update.
/// Both managers fan out over the same connection as named events.
async fn events(
    State(state): State<AppState>,
) -> axum::response::Sse<
    impl futures_util::stream::Stream<
        Item = Result<axum::response::sse::Event, std::convert::Infallible>,
    >,
> {
    let mut import_rx = state.importer.events().subscribe();
    let mut analysis_rx = state.analysis.events().subscribe();

    let stream = async_stream::stream! {
        loop {
            tokio::select! {
                received = import_rx.recv() => {
                    match received {
                        Ok(event) => yield Ok(axum::response::sse::Event::default()
                            .event("import")
                            .json_data(&event)
                            .unwrap_or_else(|_| axum::response::sse::Event::default().data("{}"))),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                received = analysis_rx.recv() => {
                    match received {
                        Ok(event) => yield Ok(axum::response::sse::Event::default()
                            .event("analysis")
                            .json_data(&event)
                            .unwrap_or_else(|_| axum::response::sse::Event::default().data("{}"))),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    };

    axum::response::Sse::new(stream).keep_alive(
        axum::response::sse::KeepAlive::new()
            .interval(std::time::Duration::from_secs(15))
            .text("ping"),
    )
}

async fn get_settings(
    State(state): State<AppState>,
) -> Result<Json<HashMap<String, String>>, ApiError> {
    Ok(Json(repo::settings::all(&state.pool).await?))
}

async fn put_settings(
    State(state): State<AppState>,
    Json(values): Json<HashMap<String, String>>,
) -> Result<StatusCode, ApiError> {
    repo::settings::set_many(&state.pool, &values).await?;
    Ok(StatusCode::NO_CONTENT)
}
