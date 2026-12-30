//! Integration tests for the JSON API router: real pool, real handlers,
//! requests through `tower::ServiceExt::oneshot`.

mod common;

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use common::{add_track, body_bytes, body_json, env};
use serde_json::json;
use tower::ServiceExt;

macro_rules! router {
    ($state:expr) => {
        server::app_router::api_router::build_api_router().with_state($state)
    };
}

#[derive(Debug, serde::Deserialize)]
struct Problem {
    status: u16,
    code: String,
}

async fn get(state: server::AppState, uri: &str) -> axum::response::Response {
    router!(state).oneshot(Request::get(uri).body(Body::empty()).unwrap()).await.unwrap()
}

async fn post(
    state: server::AppState,
    uri: &str,
    body: serde_json::Value,
) -> axum::response::Response {
    router!(state)
        .oneshot(
            Request::post(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn patch(
    state: server::AppState,
    uri: &str,
    body: serde_json::Value,
) -> axum::response::Response {
    router!(state)
        .oneshot(
            Request::patch(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn health_is_ok() {
    let (state, _dir) = env("health").await;
    let resp = get(state, "/health").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_slice(&body_bytes(resp).await).unwrap();
    assert_eq!(body["status"], "ok");
}

#[tokio::test]
async fn unknown_track_is_404_with_problem_body() {
    let (state, _dir) = env("missing").await;
    let resp = get(state, "/tracks/999999").await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let problem: Problem = serde_json::from_slice(&body_bytes(resp).await).unwrap();
    assert_eq!(problem.code, "not_found");
    assert_eq!(problem.status, 404);
}

#[tokio::test]
async fn playlist_create_get_update_delete_roundtrip() {
    let (state, _dir) = env("playlist").await;

    // Create → 201 with the summary.
    let resp = post(state.clone(), "/playlists", json!({"title": "Мой микс"})).await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    let created: serde_json::Value = body_json(resp).await;
    let id = created["id"].as_i64().unwrap();

    // Get → 200.
    let resp = get(state.clone(), &format!("/playlists/{id}")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let detail: serde_json::Value = body_json(resp).await;
    assert_eq!(detail["playlist"]["title"], "Мой микс");
    assert_eq!(detail["tracks"].as_array().unwrap().len(), 0);

    // Add a track, then reorder.
    let track = add_track(&state.pool, "Трек", "media/x.mp3", false).await;
    let resp =
        post(state.clone(), &format!("/playlists/{id}/tracks"), json!({"track_id": track})).await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let resp =
        post(state.clone(), &format!("/playlists/{id}/reorder"), json!({"track_ids": [track]}))
            .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let detail: serde_json::Value = body_json(resp).await;
    assert_eq!(detail["playlist"]["track_count"], 1);

    // Update the title.
    let resp =
        patch(state.clone(), &format!("/playlists/{id}"), json!({"title": "Новый титул"})).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let updated: serde_json::Value = body_json(resp).await;
    assert_eq!(updated["title"], "Новый титул");

    // Delete → 204, then the playlist is gone.
    let req = router!(state.clone())
        .clone()
        .oneshot(Request::delete(format!("/playlists/{id}")).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(req.status(), StatusCode::NO_CONTENT);
    let resp = get(state, &format!("/playlists/{id}")).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn delete_track_removes_the_track() {
    let (state, _dir) = env("delete_track").await;
    let audio_path = state.paths.media_dir().join("x.mp3");
    tokio::fs::write(&audio_path, b"audio").await.unwrap();
    let track = add_track(&state.pool, "Трек", "media/x.mp3", false).await;
    assert!(audio_path.exists());

    // Delete → 204, then the track and its audio file are gone.
    let req = router!(state.clone())
        .clone()
        .oneshot(Request::delete(format!("/tracks/{track}")).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(req.status(), StatusCode::NO_CONTENT);
    assert!(!audio_path.exists());
    let resp = get(state.clone(), &format!("/tracks/{track}")).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // Repeating the delete is a 404.
    let req = router!(state)
        .clone()
        .oneshot(Request::delete(format!("/tracks/{track}")).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(req.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn delete_track_reports_file_removal_errors() {
    let (state, _dir) = env("delete_track_remove_error").await;
    // A directory cannot be removed by `remove_file`, so this reliably exercises
    // an I/O error rather than the tolerated missing-file case.
    let audio_path = state.paths.media_dir().join("x.mp3");
    tokio::fs::create_dir(&audio_path).await.unwrap();
    let track = add_track(&state.pool, "Трек", "media/x.mp3", false).await;

    let resp = router!(state)
        .oneshot(Request::delete(format!("/tracks/{track}")).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let problem: Problem = serde_json::from_slice(&body_bytes(resp).await).unwrap();
    assert_eq!(problem.status, 500);
    assert_eq!(problem.code, "io_error");
}

#[tokio::test]
async fn mark_played_records_context_and_bumps_counters() {
    let (state, _dir) = env("played").await;
    let track = add_track(&state.pool, "Трек", "media/x.mp3", false).await;

    let resp = post(
        state.clone(),
        &format!(
            "/tracks/{track}/played?smart_key=focus&source=smart&local_hour=3&local_weekday=1"
        ),
        json!({}),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let row: (i64, Option<String>, Option<String>, Option<i64>) = sqlx::query_as(
        "SELECT time_bucket = 'night', smart_key, source, play_count FROM tracks t \
             JOIN play_history h ON h.track_id = t.id WHERE t.id = ?",
    )
    .bind(track)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(row, (1, Some("focus".into()), Some("smart".into()), Some(1)));
}

#[tokio::test]
async fn tracks_listing_respects_limit_and_offset() {
    let (state, _dir) = env("listing").await;
    for i in 0..5 {
        add_track(&state.pool, &format!("Трек {i}"), &format!("media/{i}.mp3"), false).await;
    }
    let resp = get(state.clone(), "/tracks?limit=2&offset=1").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let page: serde_json::Value = body_json(resp).await;
    assert_eq!(page["tracks"].as_array().unwrap().len(), 2);
    assert_eq!(page["total"], 5);

    // The search limit clamp (CODE_REVIEW №12) keeps huge limits sane.
    let resp = get(state, "/search?q=Трек&limit=100000").await;
    assert_eq!(resp.status(), StatusCode::OK);
}

/// `GET /api/tracks` is the player's normalization data source: every row
/// must carry `loudness_lufs`, `sample_peak_dbfs` and the album mean
/// `album_loudness_lufs` (doc/volume-normalization-plan.md §5–6).
#[tokio::test]
async fn tracks_contract_carries_normalization_fields() {
    let (state, _dir) = env("loudness").await;
    sqlx::query("INSERT INTO artists (name) VALUES ('Артист')").execute(&state.pool).await.unwrap();
    let artist_id: (i64,) = sqlx::query_as("SELECT id FROM artists WHERE name = 'Артист'")
        .fetch_one(&state.pool)
        .await
        .unwrap();
    let album_id: (i64,) = sqlx::query_as(
        "INSERT INTO albums (artist_id, title) VALUES (?, 'Контрактный альбом') RETURNING id",
    )
    .bind(artist_id.0)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    let mut ids = Vec::new();
    for (i, lufs) in [(-12.0f64), (-9.0)].into_iter().enumerate() {
        let id: (i64,) = sqlx::query_as(
            "INSERT INTO tracks (artist_id, album_id, title, duration_ms, path, file_hash, added_at) \
             VALUES (?, ?, ?, 200000, ?, ?, ?) RETURNING id",
        )
        .bind(artist_id.0)
        .bind(album_id.0)
        .bind(format!("Альбомный трек {i}"))
        .bind(format!("media/album-{i}.mp3"))
        .bind(format!("hash-loud-{i}"))
        .bind(server::models::now_rfc3339())
        .fetch_one(&state.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO track_analysis (track_id, status, version, loudness_lufs, sample_peak_dbfs) \
             VALUES (?, 'done', 2, ?, -1.5)",
        )
        .bind(id.0)
        .bind(lufs)
        .execute(&state.pool)
        .await
        .unwrap();
        ids.push(id.0);
    }
    assert_eq!(ids.len(), 2);

    let resp = get(state, "/tracks").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let page: serde_json::Value = body_json(resp).await;
    let tracks = page["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 2);
    for track in tracks {
        let lufs = track["loudness_lufs"].as_f64().expect("loudness_lufs");
        assert!(lufs == -12.0 || lufs == -9.0, "unexpected loudness: {track}");
        assert_eq!(track["sample_peak_dbfs"].as_f64().expect("sample_peak_dbfs"), -1.5);
        // The album mean of the two tracks: (-12 + -9) / 2 = -10.5.
        let album = track["album_loudness_lufs"].as_f64().expect("album_loudness_lufs");
        assert!((album + 10.5).abs() < 1e-9, "album mean {album}");
    }
}

#[tokio::test]
async fn features_patch_then_get_roundtrips() {
    let (state, _dir) = env("features").await;
    let track = add_track(&state.pool, "Трек", "media/x.mp3", true).await;

    let resp = patch(
        state.clone(),
        &format!("/tracks/{track}/features"),
        json!({"bpm": 128.0, "energy": 0.9, "locked": true}),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let features: serde_json::Value = body_json(resp).await;
    assert_eq!(features["bpm"], 128.0);
    assert_eq!(features["energy"], 0.9);
    assert_eq!(features["locked"], true);

    // A locked row survives a plain (non-forced) analysis re-queue untouched.
    server::repo::analysis::queue_tracks(&state.pool, &[track], false, 1).await.unwrap();
    let resp = get(state, &format!("/tracks/{track}/features")).await;
    let features: serde_json::Value = body_json(resp).await;
    assert_eq!(features["locked"], true, "manual edit must survive re-queue");
}

#[tokio::test]
async fn analysis_run_and_cancel() {
    let (state, _dir) = env("analysis").await;
    add_track(&state.pool, "Трек", "media/x.mp3", true).await;

    let resp = post(state.clone(), "/analysis/run", json!({"track_ids": [], "force": false})).await;
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    let job: serde_json::Value = body_json(resp).await;
    let id = job["id"].as_i64().unwrap();
    assert_eq!(job["trigger"], "manual");

    // Cancel is idempotent: 204 for an active job and for a finished one.
    let resp = post(state.clone(), &format!("/analysis/{id}/cancel"), json!({})).await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let resp = post(state.clone(), &format!("/analysis/{id}/cancel"), json!({})).await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let resp = get(state, "/analysis/status").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let status: serde_json::Value = body_json(resp).await;
    assert!(status["total"].as_i64().unwrap() >= 1);
}

#[tokio::test]
async fn smart_index_and_generate() {
    let (state, _dir) = env("smart").await;
    for i in 0..25 {
        add_track(&state.pool, &format!("Трек {i}"), &format!("media/{i}.mp3"), i < 20).await;
    }

    let resp = get(state.clone(), "/smart-playlists").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let index: serde_json::Value = body_json(resp).await;
    assert!(!index["presets"].as_array().unwrap().is_empty());

    // Every preset generates without error.
    for card in index["presets"].as_array().unwrap() {
        let key = card["key"].as_str().unwrap();
        let resp = get(state.clone(), &format!("/smart-playlists/{key}?seed=42&limit=20")).await;
        assert_eq!(resp.status(), StatusCode::OK, "preset {key}");
    }

    // An unknown preset is a 404, not a 500.
    let resp = get(state, "/smart-playlists/nope?seed=42").await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn settings_roundtrip() {
    let (state, _dir) = env("settings").await;
    let req = axum::http::Request::put("/settings")
        .header("content-type", "application/json")
        .body(Body::from(json!({"player.volume": "0.25"}).to_string()))
        .unwrap();
    let resp = router!(state.clone()).oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let resp = get(state, "/settings").await;
    let values: serde_json::Value = body_json(resp).await;
    assert_eq!(values["player.volume"], "0.25");
}

#[tokio::test]
async fn settings_acoustid_key_mask_and_clear() {
    let (state, _dir) = env("acoustid-key").await;
    let put = |state: server::AppState, body: serde_json::Value| {
        let router = router!(state);
        router.oneshot(
            Request::put("/settings")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
    };

    // A real key is stored but only ever read back masked.
    let resp = put(state.clone(), json!({"metadata.acoustid_key": "secret1234"})).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let values: serde_json::Value = body_json(get(state.clone(), "/settings").await).await;
    assert_eq!(values["metadata.acoustid_key"], "***1234");

    // A masked value coming back from the UI is ignored, not stored.
    let resp = put(state.clone(), json!({"metadata.acoustid_key": "***1234"})).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let values: serde_json::Value = body_json(get(state.clone(), "/settings").await).await;
    assert_eq!(values["metadata.acoustid_key"], "***1234");

    // An empty value deletes the stored secret.
    let resp = put(state.clone(), json!({"metadata.acoustid_key": ""})).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let values: serde_json::Value = body_json(get(state.clone(), "/settings").await).await;
    assert!(values.get("metadata.acoustid_key").is_none());
}

#[tokio::test]
async fn metadata_key_gates_collection() {
    let (state, _dir) = env("metadata-gate").await;
    let track_id = add_track(&state.pool, "Трек", "net-takogo.mp3", false).await;
    server::repo::identification::enqueue(
        &state.pool,
        track_id,
        &[server::identification::merge::MissingField::Title],
    )
    .await
    .unwrap();

    let put = |state: server::AppState, body: serde_json::Value| {
        let router = router!(state);
        router.oneshot(
            Request::put("/settings")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
    };

    // No key anywhere: startup does not start collection despite the backlog.
    state.identification.resume().await.unwrap();
    assert!(server::repo::identification::active_job(&state.pool).await.unwrap().is_none());

    // Key + consent + enabled: the stranded queue gets its backfill job.
    let resp = put(
        state.clone(),
        json!({
            "metadata.acoustid_key": "key1234567",
            "metadata.enabled": "true",
            "metadata.consent_at": "2026-01-01T00:00:00Z",
        }),
    )
    .await
    .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let jobs: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM identification_jobs")
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(jobs.0, 1);

    // Stop whatever the workers are still doing with the backfill job, so
    // the cancel-on-clear check below is deterministic.
    if let Some(job) = server::repo::identification::active_job(&state.pool).await.unwrap() {
        state.identification.cancel(job.id).await.unwrap();
    }

    // Clearing the key cancels the active job — collection stops at once.
    let job = server::repo::identification::create_job(&state.pool, "manual", 0).await.unwrap();
    let resp = put(state.clone(), json!({"metadata.acoustid_key": ""})).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let job = server::repo::identification::get_job(&state.pool, job.id).await.unwrap();
    assert_eq!(job.status, "canceled");
    assert!(server::repo::identification::active_job(&state.pool).await.unwrap().is_none());
}
#[tokio::test]
async fn set_artist_cover_stores_original_and_preview() {
    let (state, dir) = env("artist-cover").await;
    let artist: (i64,) =
        sqlx::query_as("INSERT INTO artists (name) VALUES ('Обложка') RETURNING id")
            .fetch_one(&state.pool)
            .await
            .unwrap();
    let artist_id = artist.0;

    // A real 640×480 PNG on disk, as the desktop picker would hand over.
    let img = image::ImageBuffer::from_fn(640, 480, |x, y| {
        image::Rgba([(x % 256) as u8, (y % 256) as u8, 90, 255])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let source = dir.join("picked.png");
    std::fs::write(&source, png.into_inner()).unwrap();

    let resp = post(
        state.clone(),
        &format!("/artists/{artist_id}/cover"),
        json!({"path": source.display().to_string()}),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let row: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT image_path, image_preview_path FROM artists WHERE id = ?")
            .bind(artist_id)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    let original = row.0.expect("оригинал записан");
    let preview = row.1.expect("превью записано");
    assert!(original.starts_with("covers/artists/"));
    assert!(original.ends_with(".png"));
    assert_eq!(
        preview,
        format!(
            "covers/artists/previews/{}.jpg",
            original.rsplit('/').next().unwrap().trim_end_matches(".png")
        )
    );
    assert!(dir.join("covers/artists").join(original.rsplit('/').next().unwrap()).exists());
    assert!(dir.join(&preview).exists());

    // The preview really is a downscaled JPEG.
    let bytes = std::fs::read(dir.join(&preview)).unwrap();
    let decoded = image::load_from_memory(&bytes).unwrap();
    assert_eq!(decoded.width(), 320);
    assert_eq!(decoded.height(), 240);

    // A non-image extension is rejected with 400 and changes nothing.
    let txt = dir.join("notes.txt");
    std::fs::write(&txt, b"hello").unwrap();
    let resp = post(
        state.clone(),
        &format!("/artists/{artist_id}/cover"),
        json!({"path": txt.display().to_string()}),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let row: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT image_path, image_preview_path FROM artists WHERE id = ?")
            .bind(artist_id)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!(row.0.as_deref(), Some(original.as_str()));
    assert_eq!(row.1.as_deref(), Some(preview.as_str()));
}

#[tokio::test]
async fn set_artist_cover_replaces_the_old_files() {
    let (state, dir) = env("artist-cover-replace").await;
    let artist: (i64,) =
        sqlx::query_as("INSERT INTO artists (name) VALUES ('Обложка') RETURNING id")
            .fetch_one(&state.pool)
            .await
            .unwrap();
    let artist_id = artist.0;

    let write_png = |path: &std::path::Path, tint: u8| {
        let img =
            image::ImageBuffer::from_fn(400, 400, |x, _y| image::Rgba([x as u8, tint, 30, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png).unwrap();
        std::fs::write(path, out.into_inner()).unwrap();
    };
    let first = dir.join("first.png");
    let second = dir.join("second.png");
    write_png(&first, 10);
    write_png(&second, 200);

    for source in [&first, &second] {
        let resp = post(
            state.clone(),
            &format!("/artists/{artist_id}/cover"),
            json!({"path": source.display().to_string()}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    }

    let row: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT image_path, image_preview_path FROM artists WHERE id = ?")
            .bind(artist_id)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    let original = row.0.unwrap();
    let preview = row.1.unwrap();
    let stem = original.rsplit('/').next().unwrap();

    // The new files are in place; the old ones (different hashes) are gone.
    assert!(dir.join(&preview).exists());
    let previews = std::fs::read_dir(dir.join("covers/artists/previews"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect::<Vec<_>>();
    assert_eq!(previews.len(), 1, "старое превью удалено: {previews:?}");
    let originals = std::fs::read_dir(dir.join("covers/artists"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".png"))
        .collect::<Vec<_>>();
    assert_eq!(originals, vec![stem.to_string()]);
}
