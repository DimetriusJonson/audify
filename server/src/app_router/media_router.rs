use axum::{
    body::Body,
    extract::{Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use crate::importer::media_path_for;
use crate::{
    AppState,
    error::{app_error_response, problem},
};

/// Маркер расширения ответа: тело не сжимать — `<audio>` полагается на точный
/// `Content-Length` и `Range`/206 (CODE_REVIEW №5).
#[derive(Clone, Copy, Debug)]
pub struct NoCompression;

/// `GET /api/media/tracks/:id` — audio with `Range` support (206/416), used by the
/// `<audio>` element for seeking.
pub async fn stream_track(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    req: Request,
) -> Response {
    // Библиотека отключена/недоступна — воспроизведение невозможно (§5.4).
    if !state.paths.library_available() {
        return library_unavailable();
    }

    let track = match crate::repo::library::get_track(&state.pool, id).await {
        Ok(track) => track,
        Err(e) => return app_error_response(e),
    };

    // Path-traversal guard: the stored relative path must stay inside the data dir.
    let Some(path) = media_path_for(&state.paths, &track.path) else {
        return problem(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("файл трека {} недоступен", track.path),
        );
    };

    let Ok(metadata) = tokio::fs::metadata(&path).await else {
        return problem(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("файл трека {} отсутствует на диске", path.display()),
        );
    };
    let total = metadata.len() as i64;

    let range =
        req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).and_then(parse_range);

    let (start, end) = match range {
        None => (0, total - 1),
        Some(None) => {
            return problem(
                StatusCode::RANGE_NOT_SATISFIABLE,
                "invalid_range",
                "некорректный заголовок Range",
            );
        }
        Some(Some((start, end))) => {
            if start >= total {
                return problem(
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    "invalid_range",
                    "диапазон вне файла",
                )
                .into_response();
            }
            (start, end.min(total - 1))
        }
    };

    let length = (end - start + 1) as usize;

    let mut file = match tokio::fs::File::open(&path).await {
        Ok(file) => file,
        Err(_) => return problem(StatusCode::NOT_FOUND, "not_found", "файл не читается"),
    };
    if let Err(e) = file.seek(tokio::io::SeekFrom::Start(start as u64)).await {
        return problem(StatusCode::INTERNAL_SERVER_ERROR, "io_error", e.to_string());
    }

    // Stream exactly `length` bytes so Content-Length always matches the body.
    let stream = ReaderStream::new(tokio::io::BufReader::new(file).take(length as u64));
    let body = Body::from_stream(stream);

    let mut builder = Response::builder()
        .status(if range.is_some() { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK })
        .header(header::CONTENT_TYPE, content_type_for(&path))
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "private, max-age=86400")
        .header(header::CONTENT_LENGTH, length);

    if range.is_some() {
        builder = builder.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{total}"));
    }

    let mut response = builder
        .body(body)
        .unwrap_or_else(|_| problem(StatusCode::INTERNAL_SERVER_ERROR, "io_error", "сбой ответа"));
    // CODE_REVIEW №5: глобальный CompressionLayer пропускает этот ответ
    // без сжатия — иначе `Content-Length`/206 перестают совпадать с телом.
    response.extensions_mut().insert(NoCompression);
    response
}

/// Parses `bytes=start-end` (open-ended ranges accepted). Returns:
/// `None` for a malformed header, `Some(None)` for a syntactically valid but
/// unusable range, `Some(Some((start, end)))` on success.
fn parse_range(value: &str) -> Option<Option<(i64, i64)>> {
    let spec = value.strip_prefix("bytes=")?.trim();
    let (start_s, end_s) = spec.split_once('-')?;

    let start: i64 = if start_s.trim().is_empty() { 0 } else { start_s.trim().parse().ok()? };
    let end: i64 = if end_s.trim().is_empty() { i64::MAX } else { end_s.trim().parse().ok()? };

    if start > end {
        return Some(None);
    }
    Some(Some((start, end)))
}

fn content_type_for(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/ogg; codecs=opus",
        "wav" => "audio/wav",
        "m4a" | "aac" | "mp4" => "audio/mp4",
        "wma" => "audio/x-ms-wma",
        _ => "application/octet-stream",
    }
}

/// `GET /api/media/covers/:kind/:id` — cover image; a 404 makes the UI show a
/// placeholder. `kind` is `album|artist|playlist|track`.
///
/// Query `size`: `preview` (default) serves the small JPEG derivative when one
/// exists, `full` the original; a missing/undecodable preview always falls back
/// to the original (plan `doc/cover-preview-plan.md`).
pub async fn serve_cover(
    State(state): State<AppState>,
    Path((kind, id)): Path<(String, i64)>,
    Query(query): Query<CoverQuery>,
    headers: HeaderMap,
) -> Response {
    // Библиотека недоступна — обложки не раздаём (§5.4).
    if !state.paths.library_available() {
        return library_unavailable();
    }

    let want_full = query.size.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("full"));
    let pair = match kind.as_str() {
        "album" => album_cover_pair(&state, id).await,
        "artist" => artist_cover_pair(&state, id).await,
        "playlist" => playlist_cover_pair(&state, id).await,
        "track" => track_cover_pair(&state, id).await,
        _ => None,
    };

    let pair = match pair {
        Some(pair) => pair,
        None => {
            return problem(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("обложка {kind}/{id} не найдена"),
            );
        }
    };

    // preview → original fallback: any preview that is not (yet) on disk is skipped.
    let rel = pick_preview_or_original(&state, want_full, pair.0.as_deref(), &pair.1);
    serve_image(&state, rel, "обложка", &headers).await
}

/// The preview when one is asked for and exists on disk, the original otherwise.
fn pick_preview_or_original<'a>(
    state: &AppState,
    want_full: bool,
    preview: Option<&'a str>,
    original: &'a str,
) -> &'a str {
    if want_full {
        return original;
    }
    preview
        .filter(|p| media_path_for(&state.paths, p).is_some_and(|path| path.exists()))
        .unwrap_or(original)
}

#[derive(Deserialize)]
pub struct CoverQuery {
    pub size: Option<String>,
}

/// `GET /api/media/album-images/:id` — one gallery image. The slider serves the
/// small preview by default; `size=full` serves the original — the lightbox on
/// the album page requests it only when the image is opened.
pub async fn serve_album_image(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(query): Query<CoverQuery>,
    headers: HeaderMap,
) -> Response {
    // Библиотека недоступна — изображения не раздаём (§5.4).
    if !state.paths.library_available() {
        return library_unavailable();
    }

    let image = match crate::repo::library::album_image(&state.pool, id).await {
        Ok(image) => image,
        Err(e) => return app_error_response(e),
    };
    let want_full = query.size.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("full"));
    let rel =
        pick_preview_or_original(&state, want_full, image.preview_path.as_deref(), &image.path);
    serve_image(&state, rel, "изображение альбома", &headers).await
}

/// Serves a data-dir-relative image file with a sane content type and caching.
///
/// Covers are replaceable ("Выбрать обложку"), so responses carry `no-cache`
/// plus a strong ETag (file mtime + size): the browser revalidates on every use
/// and gets a cheap 304 while nothing changed, a fresh body once it did.
async fn serve_image(state: &AppState, rel: &str, what: &str, req: &HeaderMap) -> Response {
    let Some(path) = media_path_for(&state.paths, rel) else {
        return problem(StatusCode::NOT_FOUND, "not_found", format!("{what} недоступно"));
    };

    let etag = match tokio::fs::metadata(&path).await {
        Ok(meta) => {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            HeaderValue::from_str(&format!("\"{mtime:x}-{:x}\"", meta.len())).ok()
        }
        Err(_) => None,
    };

    let unchanged = etag
        .as_ref()
        .is_some_and(|etag| req.get(header::IF_NONE_MATCH).is_some_and(|sent| sent == etag));
    if unchanged {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::CACHE_CONTROL, "private, no-cache")
            .body(Body::empty())
            .unwrap_or_else(|_| {
                problem(StatusCode::INTERNAL_SERVER_ERROR, "io_error", "сбой ответа")
            });
    }

    let Ok(bytes) = tokio::fs::read(&path).await else {
        return problem(StatusCode::NOT_FOUND, "not_found", format!("файл {what} отсутствует"));
    };

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, image_content_type(&path))
        .header(header::CACHE_CONTROL, "private, no-cache");
    if let Some(etag) = etag {
        builder = builder.header(header::ETAG, etag);
    }
    builder
        .body(Body::from(bytes))
        .unwrap_or_else(|_| problem(StatusCode::INTERNAL_SERVER_ERROR, "io_error", "сбой ответа"))
}

/// `(preview_rel, original_rel)` of an album cover.
async fn album_cover_pair(state: &AppState, album_id: i64) -> Option<(Option<String>, String)> {
    let detail = crate::repo::library::get_album(&state.pool, album_id).await.ok()?;
    Some((detail.album.cover_preview_path, detail.album.cover_path?))
}

/// `(preview_rel, original_rel)` of an artist image.
async fn artist_cover_pair(state: &AppState, artist_id: i64) -> Option<(Option<String>, String)> {
    let detail = crate::repo::library::get_artist(&state.pool, artist_id).await.ok()?;
    Some((detail.artist.image_preview_path, detail.artist.image_path?))
}

/// `(preview_rel, original_rel)` of a track cover: the track's own embedded
/// picture, else the album cover, else the artist image (orphaned tracks) —
/// the same fallback chain the fullscreen player used to build client-side.
async fn track_cover_pair(state: &AppState, track_id: i64) -> Option<(Option<String>, String)> {
    let track: (Option<String>, Option<String>, Option<i64>, i64) = sqlx::query_as(
        "SELECT cover_path, cover_preview_path, album_id, artist_id FROM tracks WHERE id = ?",
    )
    .bind(track_id)
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten()?;
    let (cover_path, cover_preview_path, album_id, artist_id) = track;
    if let Some(original) = cover_path {
        return Some((cover_preview_path, original));
    }
    match album_id {
        Some(album_id) => album_cover_pair(state, album_id).await,
        None => artist_cover_pair(state, artist_id).await,
    }
}

/// A playlist has no own cover file: derive one from its tracks — the first
/// album cover among them, else the first artist image, else nothing (the UI
/// shows its placeholder).
async fn playlist_cover_pair(
    state: &AppState,
    playlist_id: i64,
) -> Option<(Option<String>, String)> {
    let tracks = crate::repo::playlists::tracks_of(&state.pool, playlist_id).await.ok()?;
    for track in &tracks {
        if let Some(album_id) = track.album_id
            && let Some(pair) = album_cover_pair(state, album_id).await
        {
            return Some(pair);
        }
    }
    for track in &tracks {
        if let Some(pair) = artist_cover_pair(state, track.artist_id).await {
            return Some(pair);
        }
    }
    None
}

fn image_content_type(path: &std::path::Path) -> HeaderValue {
    let mime =
        match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str()
        {
            "png" => "image/png",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "bmp" => "image/bmp",
            "tif" | "tiff" => "image/tiff",
            _ => "image/jpeg",
        };
    HeaderValue::from_static(mime)
}

/// 503 `library_unavailable` — медиа не раздаётся, пока папка библиотеки
/// недоступна (§5.4). Код совпадает с `AppError::library("library_unavailable")`.
fn library_unavailable() -> Response {
    problem(StatusCode::SERVICE_UNAVAILABLE, "library_unavailable", "папка библиотеки недоступна")
}
