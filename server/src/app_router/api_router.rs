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
use crate::{error::AppError, models, repo};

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
pub struct LibraryMoveBody {
    pub target: String,
    #[serde(default)]
    pub delete_source: bool,
    #[serde(default)]
    pub verify_hashes: bool,
}

#[derive(Deserialize)]
pub struct LibraryAttachBody {
    pub target: String,
    #[serde(default)]
    pub force: bool,
}

/// `POST /api/library/default` — the same move, but back to `data_dir`.
#[derive(Deserialize)]
pub struct LibraryDefaultBody {
    #[serde(default)]
    pub delete_source: bool,
    #[serde(default)]
    pub verify_hashes: bool,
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
        .route("/tracks/{id}", get(get_track).delete(delete_track))
        .route("/tracks/{id}/played", post(mark_played))
        .route("/tracks/{id}/features", get(get_features).patch(patch_features))
        .route("/analysis/status", get(analysis_status))
        .route("/analysis/run", post(run_analysis))
        .route("/analysis/{id}/cancel", post(cancel_analysis))
        .route("/metadata/status", get(metadata_status))
        .route("/metadata/run", post(run_metadata))
        .route("/metadata/review", get(metadata_review))
        .route("/metadata/jobs/{id}/cancel", post(cancel_metadata_job))
        .route("/metadata/cache/clear", post(clear_metadata_cache))
        .route("/tracks/{id}/identification", get(get_identification))
        .route("/tracks/{id}/identification/apply", post(apply_identification))
        .route("/tracks/{id}/identification/reject", post(reject_identification))
        .route("/tracks/{id}/identification/lock", post(lock_identification))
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
        .route("/library", get(library_status))
        .route("/library/move", post(library_move))
        .route("/library/moves/{id}", get(library_move_status))
        .route("/library/moves/{id}/cancel", post(library_move_cancel))
        .route("/library/attach", post(library_attach))
        .route("/library/default", post(library_default))
        .route("/library/events", get(library_events))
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
    Ok(Json(repo::analysis::status_counts(&state.pool, crate::analysis::ANALYSIS_VERSION).await?))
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

// ---------------------------------------------------------------------------
// Metadata identification (plan §10)
// ---------------------------------------------------------------------------

async fn metadata_status(
    State(state): State<AppState>,
) -> Result<Json<models::IdentificationStatus>, ApiError> {
    let settings = state.identification.settings().await;
    Ok(Json(
        repo::identification::status_counts(
            &state.pool,
            crate::identification::IDENTIFICATION_VERSION,
            &settings,
        )
        .await?,
    ))
}

async fn run_metadata(
    State(state): State<AppState>,
    Json(body): Json<models::MetadataRunRequest>,
) -> Result<(StatusCode, Json<models::IdentificationJob>), ApiError> {
    let options = crate::identification::manager::StartOptions {
        force: body.force,
        retry_no_match: body.retry_no_match,
        retry_failed: body.retry_failed,
    };
    let job = state.identification.start("manual", &body.track_ids, options).await?;
    Ok((StatusCode::ACCEPTED, Json(job)))
}

async fn metadata_review(
    State(state): State<AppState>,
) -> Result<Json<Vec<models::TrackIdentification>>, ApiError> {
    Ok(Json(repo::identification::review_list(&state.pool, 100).await?))
}

async fn cancel_metadata_job(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state.identification.cancel(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Wipes every cached provider response (plan §11.2 "Очистить кэш").
async fn clear_metadata_cache(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    repo::identification::clear_cache(&state.pool).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_identification(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<models::TrackIdentification>, ApiError> {
    repo::identification::get_identification(&state.pool, id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::from(AppError::not_found(format!("трек {id} не найден"))))
}

/// Applies the stored candidate (optionally a subset of fields) and returns the
/// refreshed track + identification rows (plan §10.4).
async fn apply_identification(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<models::IdentificationApplyRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let fields: Vec<crate::identification::merge::MissingField> = body
        .fields
        .iter()
        .map(|s| {
            crate::identification::merge::MissingField::parse(s)
                .ok_or_else(|| ApiError::from(AppError::InvalidInput(format!("поле: {s}"))))
        })
        .collect::<Result<_, _>>()?;

    state.identification.manual_apply(id, &fields).await?;

    let track = repo::library::get_track(&state.pool, id).await?;
    let ident = repo::identification::get_identification(&state.pool, id).await?;
    Ok(Json(serde_json::json!({ "track": track, "identification": ident })))
}

async fn reject_identification(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state.identification.reject(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn lock_identification(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<models::IdentificationLockRequest>,
) -> Result<StatusCode, ApiError> {
    state.identification.set_locked(id, body.locked).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn smart_index(
    State(state): State<AppState>,
    Query(query): Query<SmartQuery>,
) -> Result<Json<models::SmartIndex>, ApiError> {
    Ok(Json(crate::smart::index(&state.pool, query.activity.as_deref()).await?))
}

async fn smart_generate(
    State(state): State<AppState>,
    Path(key): Path<String>,
    Query(query): Query<SmartGenerateQuery>,
) -> Result<Json<models::SmartPlaylist>, ApiError> {
    let playlist = crate::smart::generate(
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
    let preset = crate::smart::presets::by_key(&key)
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
    remove_files(&state, files).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/artists/{id}/cover` — sets the artist's cover from an image file on
/// disk. The desktop picker hands over a local path (exactly like the import
/// flow), the bytes are copied into `covers/artists/` together with a small
/// JPEG preview, the DB updated and the previous image (with its preview)
/// removed.
async fn set_artist_cover(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<ArtistCoverBody>,
) -> Result<StatusCode, ApiError> {
    let source = std::path::Path::new(body.path.trim());
    let ext = source.extension().and_then(|e| e.to_str()).map(str::to_lowercase).filter(|ext| {
        crate::importer::IMAGE_EXTS.iter().any(|known| known.eq_ignore_ascii_case(ext))
    });
    let Some(ext) = ext else {
        return Err(ApiError::from(AppError::invalid(
            "файл не является поддерживаемым изображением",
        )));
    };
    let meta = tokio::fs::metadata(source).await.map_err(|_| {
        ApiError::from(AppError::not_found(format!("файл {} недоступен", body.path.trim())))
    })?;
    if meta.len() > crate::importer::cover_preview::MAX_COVER_BYTES {
        return Err(ApiError::from(AppError::invalid(format!(
            "изображение больше {} МБ",
            crate::importer::cover_preview::MAX_COVER_BYTES / (1024 * 1024)
        ))));
    }
    let bytes = tokio::fs::read(source).await.map_err(|_| {
        ApiError::from(AppError::not_found(format!("файл {} недоступен", body.path.trim())))
    })?;

    // Content-addressed name: the same bytes always map to the same file. The
    // preview is generated from the very same bytes; here a preview failure is
    // an explicit error — the user picked the cover themselves and should see it.
    let name = blake3::hash(&bytes).to_hex().to_string();
    let stored = crate::importer::cover_preview::store_cover_and_preview_strict(
        &state.paths.covers_dir(),
        "artists",
        &name,
        Some(&ext),
        &bytes,
    )
    .map_err(AppError::InvalidInput)?;

    let old = repo::library::set_artist_image(
        &state.pool,
        id,
        &stored.original_rel,
        stored.preview_rel.as_deref().unwrap_or(&stored.original_rel),
    )
    .await?;
    // The old files belonged to nobody else; keep them when the very same bytes
    // were picked again (same hash → same names).
    for old in old {
        let reused =
            old == stored.original_rel || stored.preview_rel.as_deref() == Some(old.as_str());
        if reused {
            continue;
        }
        if let Some(path) = crate::importer::media_path_for(&state.paths, &old) {
            let _ = tokio::fs::remove_file(&path).await;
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/tracks/{id}` — removes a single track from the library:
/// the audio file goes away with it, playlist memberships, play history and
/// analysis/identification rows cascade in the database.
async fn delete_track(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let files = repo::library::delete_track(&state.pool, id).await?;
    remove_files(&state, files).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_album(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let files = repo::library::delete_album(&state.pool, id).await?;
    remove_files(&state, files).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_playlist(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    // Only the playlist's own database rows and its own cover file are removed;
    // the library (artists, albums, tracks and their files) stays untouched.
    let files = repo::playlists::delete(&state.pool, id).await?;
    remove_files(&state, files).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Removes data-dir-relative files whose database rows are already gone; a file
/// that is missing on disk is not an error. Other I/O failures are returned so
/// the API does not report a successful deletion when cleanup failed.
async fn remove_files(state: &AppState, rel_paths: Vec<String>) -> Result<(), AppError> {
    for rel in rel_paths {
        if let Some(path) = crate::importer::media_path_for(&state.paths, &rel) {
            match tokio::fs::remove_file(&path).await {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(AppError::Io(e)),
            }
        }
    }
    Ok(())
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

/// SSE stream of import, analysis and identification progress; one frame per
/// job update. All managers fan out over the same connection as named events.
async fn events(
    State(state): State<AppState>,
) -> axum::response::Sse<
    impl futures_util::stream::Stream<
        Item = Result<axum::response::sse::Event, std::convert::Infallible>,
    >,
> {
    let mut import_rx = state.importer.events().subscribe();
    let mut analysis_rx = state.analysis.events().subscribe();
    let mut metadata_rx = state.identification.events().subscribe();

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
                received = metadata_rx.recv() => {
                    match received {
                        Ok(event) => yield Ok(axum::response::sse::Event::default()
                            .event("metadata")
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

const ACOUSTID_KEY: &str = "metadata.acoustid_key";

/// `GET /api/library` — текущее состояние папки библиотеки (§7.1).
async fn library_status(
    State(state): State<AppState>,
) -> Result<Json<model::models::LibraryStatus>, ApiError> {
    Ok(Json(crate::library::build_status(&state.pool, &state.paths).await?))
}

/// `POST /api/library/move` — запустить перенос; `202` + задание (§7.2).
async fn library_move(
    State(state): State<AppState>,
    Json(body): Json<LibraryMoveBody>,
) -> Result<(StatusCode, Json<models::LibraryMoveJob>), ApiError> {
    let target = body.target.trim();
    if target.is_empty() {
        return Err(ApiError::from(AppError::invalid("не указана папка назначения")));
    }
    let job = state.library.start(target, body.delete_source, body.verify_hashes).await?;
    Ok((StatusCode::ACCEPTED, Json(job)))
}

/// `GET /api/library/moves/:id` — прогресс задания.
async fn library_move_status(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<models::LibraryMoveJob>, ApiError> {
    Ok(Json(crate::library::get_job(&state.pool, id).await?))
}

/// `POST /api/library/moves/:id/cancel` — отмена до фазы `switching` (§6.8).
async fn library_move_cancel(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state.library.cancel(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/library/attach` — подключить существующую библиотеку без
/// копирования (§6.9); при нехватке файлов без `force` — `409 files_missing`.
async fn library_attach(
    State(state): State<AppState>,
    Json(body): Json<LibraryAttachBody>,
) -> Result<Json<model::models::LibraryStatus>, ApiError> {
    let target = body.target.trim();
    if target.is_empty() {
        return Err(ApiError::from(AppError::invalid("не указана папка библиотеки")));
    }
    crate::library::attach(&state.paths, &state.pool, target, body.force).await?;
    Ok(Json(crate::library::build_status(&state.pool, &state.paths).await?))
}

/// `POST /api/library/default` — тот же перенос, но в `data_dir` (§7.2).
async fn library_default(
    State(state): State<AppState>,
    Json(body): Json<LibraryDefaultBody>,
) -> Result<(StatusCode, Json<models::LibraryMoveJob>), ApiError> {
    let target = state.paths.data_dir.display().to_string();
    let job = state.library.start(&target, body.delete_source, body.verify_hashes).await?;
    Ok((StatusCode::ACCEPTED, Json(job)))
}

/// `GET /api/library/events` — SSE переноса; кадры `{ kind: "library_move", job }`
/// отделены от `/api/events`, чтобы не ломать его формат (§7.2).
async fn library_events(
    State(state): State<AppState>,
) -> axum::response::Sse<
    impl futures_util::stream::Stream<
        Item = Result<axum::response::sse::Event, std::convert::Infallible>,
    >,
> {
    let mut rx = state.library.events().subscribe();

    let stream = async_stream::stream! {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    yield Ok(axum::response::sse::Event::default()
                        .json_data(&event)
                        .unwrap_or_else(|_| axum::response::sse::Event::default().data("{}")));
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    };

    axum::response::Sse::new(stream).keep_alive(
        axum::response::sse::KeepAlive::new()
            .text("ping")
            .interval(std::time::Duration::from_secs(15)),
    )
}

/// Keys whose change may make the pipeline available again (plan §7.6/§16).
const GATE_KEYS: &[&str] = &["metadata.enabled", ACOUSTID_KEY, "metadata.consent_at"];

async fn get_settings(
    State(state): State<AppState>,
) -> Result<Json<HashMap<String, String>>, ApiError> {
    let mut values = repo::settings::all(&state.pool).await?;
    // The key is a secret: never sent back in the clear (plan §16).
    if let Some(key) = values.get(ACOUSTID_KEY) {
        let masked = mask_key(key);
        if masked.is_empty() {
            values.remove(ACOUSTID_KEY);
        } else {
            values.insert(ACOUSTID_KEY.to_string(), masked);
        }
    }
    Ok(Json(values))
}

/// `***last4`, or empty for short/empty keys (then the field is omitted).
fn mask_key(key: &str) -> String {
    let tail: String = key.chars().rev().take(4).collect::<String>().chars().rev().collect();
    if key.is_empty() { String::new() } else { format!("***{tail}") }
}

async fn put_settings(
    State(state): State<AppState>,
    Json(values): Json<HashMap<String, String>>,
) -> Result<StatusCode, ApiError> {
    // A masked key coming back from the UI is not a real key — ignore it.
    // An empty AcoustID key deletes the stored secret (the UI's «Очистить»).
    let mut delete_key = false;
    let values: HashMap<String, String> = values
        .into_iter()
        .filter_map(|(k, v)| {
            if k == ACOUSTID_KEY {
                if v.starts_with("***") {
                    return None;
                }
                if v.trim().is_empty() {
                    delete_key = true;
                    return None;
                }
            }
            Some((k, v))
        })
        .collect();

    let touches_gate = delete_key || GATE_KEYS.iter().any(|k| values.contains_key(*k));
    if delete_key {
        repo::settings::delete(&state.pool, ACOUSTID_KEY).await?;
        // The key is gone: stop any collection in flight — the active job is
        // canceled, its running tracks go back to the queue.
        if let Some(job) = repo::identification::active_job(&state.pool).await? {
            state.identification.cancel(job.id).await?;
        }
    }
    repo::settings::set_many(&state.pool, &values).await?;

    // Enabled/key/consent changed: re-queue the `disabled`/`no_key`/`no_consent`
    // skips and wake the workers (plan §7.6, §9.4).
    if touches_gate {
        // The settings cache may hold the pre-change snapshot for up to 5 s.
        state.identification.invalidate_settings().await;
        let settings = state.identification.settings().await;
        if settings.disabled_reason().is_none() {
            repo::identification::requeue_unavailable(&state.pool).await?;
            // The gate may have just opened (e.g. the key was saved): pending
            // tracks from before get their job back.
            state.identification.ensure_backfill().await?;
        }
        state.identification.kick();
    }
    Ok(StatusCode::NO_CONTENT)
}
