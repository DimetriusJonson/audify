//! Integration tests for the media router: `Range` handling (206/416) and the
//! path-traversal guard.

mod common;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    routing::get,
};
use common::{add_track, body_bytes, env};
use server::app_router::media_router;
use tower::{Service, ServiceExt};

fn router(state: server::AppState) -> Router {
    Router::new().route("/media/tracks/{id}", get(media_router::stream_track)).with_state(state)
}

async fn get_with(
    state: server::AppState,
    uri: &str,
    range: Option<&str>,
) -> axum::response::Response {
    let mut builder = Request::get(uri);
    if let Some(range) = range {
        builder = builder.header(header::RANGE, range);
    }
    router(state).oneshot(builder.body(Body::empty()).unwrap()).await.unwrap()
}

#[tokio::test]
async fn stream_without_range_returns_the_whole_file() {
    let (state, dir) = env("stream-full").await;
    let bytes: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(dir.join("media").join("track.mp3"), &bytes).unwrap();
    let track = add_track(&state.pool, "Трек", "media/track.mp3", false).await;

    let resp = get_with(state, &format!("/media/tracks/{track}"), None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::ACCEPT_RANGES], "bytes");
    assert_eq!(resp.headers()[header::CONTENT_TYPE], "audio/mpeg");
    assert_eq!(body_bytes(resp).await, bytes);
}

#[tokio::test]
async fn range_requests_return_partial_content() {
    let (state, dir) = env("stream-range").await;
    let bytes: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(dir.join("media").join("track.mp3"), &bytes).unwrap();
    let track = add_track(&state.pool, "Трек", "media/track.mp3", false).await;
    let uri = format!("/media/tracks/{track}");

    // Closed range in the middle.
    let resp = get_with(state.clone(), &uri, Some("bytes=100-199")).await;
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(resp.headers()[header::CONTENT_RANGE], "bytes 100-199/1000");
    assert_eq!(body_bytes(resp).await, bytes[100..200]);

    // Open-ended range clamps to EOF.
    let resp = get_with(state.clone(), &uri, Some("bytes=900-")).await;
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(resp.headers()[header::CONTENT_RANGE], "bytes 900-999/1000");
    assert_eq!(body_bytes(resp).await, bytes[900..]);

    // Range past the end is unsatisfiable.
    let resp = get_with(state.clone(), &uri, Some("bytes=5000-6000")).await;
    assert_eq!(resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);

    // Reversed range is invalid syntax → 416 as well.
    let resp = get_with(state, &uri, Some("bytes=500-100")).await;
    assert_eq!(resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);
}

#[tokio::test]
async fn path_traversal_and_missing_files_are_404() {
    let (state, dir) = env("stream-guard").await;

    // A stored path escaping the data dir is rejected before touching disk.
    let evil = add_track(&state.pool, "Злой", "../../../etc/passwd", false).await;
    let resp = get_with(state.clone(), &format!("/media/tracks/{evil}"), None).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // A path inside the data dir but missing on disk is a clean 404 too.
    let ghost = add_track(&state.pool, "Призрак", "media/ghost.mp3", false).await;
    let resp = get_with(state, &format!("/media/tracks/{ghost}"), None).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // Sanity: the data dir really exists (the guard has something to contain).
    assert!(dir.join("media").is_dir());
}

#[tokio::test]
async fn unknown_track_is_404() {
    let (state, _dir) = env("stream-missing").await;
    let resp = get_with(state, "/media/tracks/999999", None).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------
// Cover serving: preview by default, `size=full` for the original, fallback.
// ---------------------------------------------------------------------------

fn covers_router(state: server::AppState) -> Router {
    Router::new()
        .route("/media/covers/{kind}/{id}", get(media_router::serve_cover))
        .with_state(state)
}

async fn get_cover(state: server::AppState, uri: &str) -> axum::response::Response {
    covers_router(state).oneshot(Request::get(uri).body(Body::empty()).unwrap()).await.unwrap()
}

/// Writes a real PNG into `covers_dir` and registers it as the artist's image.
async fn artist_with_image(state: &server::AppState, dir: &std::path::Path, preview: bool) -> i64 {
    let img = image::ImageBuffer::from_fn(640, 480, |x, y| {
        image::Rgba([(x % 256) as u8, (y % 256) as u8, 200, 255])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let original = dir.join("covers/artists/abc.png");
    std::fs::create_dir_all(original.parent().unwrap()).unwrap();
    std::fs::write(&original, png.into_inner()).unwrap();

    let preview_path = if preview {
        let preview = dir.join("covers/artists/previews/abc.jpg");
        std::fs::create_dir_all(preview.parent().unwrap()).unwrap();
        std::fs::write(&preview, b"preview-bytes").unwrap();
        Some("covers/artists/previews/abc.jpg".to_string())
    } else {
        None
    };
    let artist_id: (i64,) =
        sqlx::query_as("INSERT INTO artists (name, image_path, image_preview_path) VALUES ('Обложка', 'covers/artists/abc.png', ?) RETURNING id")
            .bind(preview_path)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    artist_id.0
}

#[tokio::test]
async fn cover_serves_preview_by_default_and_full_on_request() {
    let (state, dir) = env("cover-preview").await;
    let id = artist_with_image(&state, &dir, true).await;

    // Default: the preview.
    let resp = get_cover(state.clone(), &format!("/media/covers/artist/{id}")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(body_bytes(resp).await, b"preview-bytes");

    // Explicit preview.
    let resp = get_cover(state.clone(), &format!("/media/covers/artist/{id}?size=preview")).await;
    assert_eq!(body_bytes(resp).await, b"preview-bytes");

    // Full: the original file.
    let resp = get_cover(state, &format!("/media/covers/artist/{id}?size=full")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/png");
    let original = std::fs::read(dir.join("covers/artists/abc.png")).unwrap();
    assert_eq!(body_bytes(resp).await, original);
}

#[tokio::test]
async fn cover_falls_back_to_the_original_when_the_preview_is_missing() {
    // The DB references a preview that was never written (or was removed).
    let (state, _dir) = env("cover-fallback").await;
    let id = artist_with_image(&state, &_dir, false).await;
    sqlx::query(
        "UPDATE artists SET image_preview_path = 'covers/artists/previews/ghost.jpg' WHERE id = ?",
    )
    .bind(id)
    .execute(&state.pool)
    .await
    .unwrap();

    let resp = get_cover(state, &format!("/media/covers/artist/{id}")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/png");
}

#[tokio::test]
async fn cover_without_image_is_404() {
    let (state, _dir) = env("cover-none").await;
    let track = add_track(&state.pool, "Трек", "media/track.mp3", false).await;
    let resp = get_cover(state, &format!("/media/covers/artist/{track}")).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------
// Track covers: своя картинка → обложка альбома → картинка артиста.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn track_cover_serves_its_own_preview_by_default() {
    let (state, dir) = env("track-cover").await;
    std::fs::create_dir_all(dir.join("covers/tracks/previews")).unwrap();
    std::fs::write(dir.join("covers/tracks/t1.png"), b"track-original").unwrap();
    std::fs::write(dir.join("covers/tracks/previews/t1.jpg"), b"track-preview").unwrap();
    let track = add_track(&state.pool, "Трек", "media/track.mp3", false).await;
    sqlx::query(
        "UPDATE tracks SET cover_path = 'covers/tracks/t1.png', \
         cover_preview_path = 'covers/tracks/previews/t1.jpg' WHERE id = ?",
    )
    .bind(track)
    .execute(&state.pool)
    .await
    .unwrap();

    // Default: превью трека.
    let resp = get_cover(state.clone(), &format!("/media/covers/track/{track}")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(body_bytes(resp).await, b"track-preview");

    // Full: оригинал трека.
    let resp = get_cover(state, &format!("/media/covers/track/{track}?size=full")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(body_bytes(resp).await, b"track-original");
}

#[tokio::test]
async fn track_cover_falls_back_to_the_album_cover() {
    let (state, dir) = env("track-cover-album").await;
    std::fs::create_dir_all(dir.join("covers/albums/previews")).unwrap();
    std::fs::write(dir.join("covers/albums/a1.png"), b"album-original").unwrap();
    std::fs::write(dir.join("covers/albums/previews/a1.jpg"), b"album-preview").unwrap();

    let artist_id: (i64,) =
        sqlx::query_as("INSERT INTO artists (name) VALUES ('Артист') RETURNING id")
            .fetch_one(&state.pool)
            .await
            .unwrap();
    let album_id: (i64,) = sqlx::query_as(
        "INSERT INTO albums (artist_id, title, cover_path, cover_preview_path, created_at) \
         VALUES (?, 'Album', 'covers/albums/a1.png', 'covers/albums/previews/a1.jpg', ?) \
         RETURNING id",
    )
    .bind(artist_id.0)
    .bind(server::models::now_rfc3339())
    .fetch_one(&state.pool)
    .await
    .unwrap();
    let track = add_track(&state.pool, "Трек", "media/track.mp3", false).await;
    sqlx::query("UPDATE tracks SET album_id = ? WHERE id = ?")
        .bind(album_id.0)
        .bind(track)
        .execute(&state.pool)
        .await
        .unwrap();

    let resp = get_cover(state, &format!("/media/covers/track/{track}")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body_bytes(resp).await, b"album-preview");
}

#[tokio::test]
async fn track_cover_falls_back_to_the_artist_image() {
    let (state, dir) = env("track-cover-artist").await;
    std::fs::create_dir_all(dir.join("covers/artists")).unwrap();
    std::fs::write(dir.join("covers/artists/a1.png"), b"artist-original").unwrap();

    let track = add_track(&state.pool, "Трек", "media/track.mp3", false).await;
    let artist_id: (i64,) =
        sqlx::query_as("SELECT artist_id FROM tracks WHERE id = ?")
            .bind(track)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    sqlx::query("UPDATE artists SET image_path = 'covers/artists/a1.png' WHERE id = ?")
        .bind(artist_id.0)
        .execute(&state.pool)
        .await
        .unwrap();

    let resp = get_cover(state, &format!("/media/covers/track/{track}")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body_bytes(resp).await, b"artist-original");
}

#[tokio::test]
async fn track_cover_without_any_image_is_404() {
    let (state, _dir) = env("track-cover-none").await;
    let track = add_track(&state.pool, "Трек", "media/track.mp3", false).await;
    let resp = get_cover(state, &format!("/media/covers/track/{track}")).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------
// Gallery images: preview by default, `size=full` for the lightbox.
// ---------------------------------------------------------------------------

fn gallery_router(state: server::AppState) -> Router {
    Router::new()
        .route("/media/album-images/{id}", get(media_router::serve_album_image))
        .with_state(state)
}

async fn get_image(state: server::AppState, uri: &str) -> axum::response::Response {
    gallery_router(state).oneshot(Request::get(uri).body(Body::empty()).unwrap()).await.unwrap()
}

/// Creates an album with one gallery image whose `preview_path` points at
/// `covers/albums/previews/g1.jpg`; `on_disk` decides whether that file exists.
/// Returns the gallery image row id.
async fn add_gallery_image(state: &server::AppState, dir: &std::path::Path, on_disk: bool) -> i64 {
    std::fs::create_dir_all(dir.join("covers/albums")).unwrap();
    std::fs::write(dir.join("covers/albums/g1.png"), b"original-bytes").unwrap();
    if on_disk {
        std::fs::create_dir_all(dir.join("covers/albums/previews")).unwrap();
        std::fs::write(dir.join("covers/albums/previews/g1.jpg"), b"preview-bytes").unwrap();
    }

    let artist_id: (i64,) =
        sqlx::query_as("INSERT INTO artists (name) VALUES ('Галерея') RETURNING id")
            .fetch_one(&state.pool)
            .await
            .unwrap();
    let album_id: (i64,) = sqlx::query_as(
        "INSERT INTO albums (artist_id, title, created_at) VALUES (?, 'Album', ?) RETURNING id",
    )
    .bind(artist_id.0)
    .bind(server::models::now_rfc3339())
    .fetch_one(&state.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO album_images (album_id, path, preview_path, position) \
         VALUES (?, 'covers/albums/g1.png', 'covers/albums/previews/g1.jpg', 0)",
    )
    .bind(album_id.0)
    .execute(&state.pool)
    .await
    .unwrap();

    let (id,): (i64,) = sqlx::query_as("SELECT id FROM album_images WHERE album_id = ?")
        .bind(album_id.0)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn album_image_serves_preview_by_default_and_full_on_request() {
    let (state, dir) = env("image-preview").await;
    let id = add_gallery_image(&state, &dir, true).await;

    // Default: the preview.
    let resp = get_image(state.clone(), &format!("/media/album-images/{id}")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(body_bytes(resp).await, b"preview-bytes");

    // Full: the original file.
    let resp = get_image(state, &format!("/media/album-images/{id}?size=full")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(body_bytes(resp).await, b"original-bytes");
}

#[tokio::test]
async fn album_image_falls_back_to_the_original_when_the_preview_is_missing() {
    // The DB references a preview that was never written (or was removed).
    let (state, dir) = env("image-fallback").await;
    let id = add_gallery_image(&state, &dir, false).await;

    let resp = get_image(state, &format!("/media/album-images/{id}")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(body_bytes(resp).await, b"original-bytes");
}

#[tokio::test]
async fn album_image_without_row_is_404() {
    let (state, _dir) = env("image-missing").await;
    let resp = get_image(state, "/media/album-images/999999").await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

/// CODE_REVIEW №5: глобальный compression не ломает стрим трека — нет
/// `Content-Encoding`, точный `Content-Length`, Range по-прежнему 206.
#[tokio::test]
async fn track_stream_survives_compression_layer() {
    let (state, dir) = env("stream-compress").await;
    let bytes: Vec<u8> = (0..8192u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(dir.join("media").join("track.mp3"), &bytes).unwrap();
    let track = add_track(&state.pool, "Трек", "media/track.mp3", false).await;

    let server::AppState { pool, paths, importer, library, analysis, identification, leptos_options } =
        state;
    let app = server::app_router::build_app_router::build_app_router(
        pool,
        paths,
        importer,
        library,
        analysis,
        identification,
        leptos_options,
    )
    .await;

    // Полный ответ: сжатия нет, Content-Length точный.
    let mut app = app;
    let resp = app
        .call(
            Request::get(format!("/api/media/tracks/{track}"))
                .header(header::HOST, "127.0.0.1:3000")
                .header(header::ACCEPT_ENCODING, "gzip")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(resp.headers().get(header::CONTENT_ENCODING).is_none());
    assert_eq!(resp.headers()[header::CONTENT_LENGTH].to_str().unwrap(), "8192");
    assert_eq!(body_bytes(resp).await, bytes);

    // Range: 206 и точные байты, без сжатия.
    let resp = app
        .call(
            Request::get(format!("/api/media/tracks/{track}"))
                .header(header::HOST, "127.0.0.1:3000")
                .header(header::ACCEPT_ENCODING, "gzip")
                .header(header::RANGE, "bytes=10-19")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    assert!(resp.headers().get(header::CONTENT_ENCODING).is_none());
    assert_eq!(body_bytes(resp).await, bytes[10..20]);
}
