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
use tower::ServiceExt;

fn router(state: server::AppState) -> Router {
    Router::new()
        .route("/media/tracks/{id}", get(media_router::stream_track))
        .with_state(state)
}

async fn get_with(state: server::AppState, uri: &str, range: Option<&str>) -> axum::response::Response {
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