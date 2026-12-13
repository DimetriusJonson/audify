//! Shared fixtures for the server integration tests.

#![allow(dead_code)]

use std::sync::Arc;

use leptos::config::LeptosOptions;
use server::AppState;
use server::{config::AppPaths, db};

/// A fresh pool + paths in the temp dir, wired into a full `AppState`.
pub async fn env(tag: &str) -> (AppState, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "audify-server-test-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    let paths = AppPaths::build(dir.clone());
    let pool = db::create_pool(&paths).await.expect("test pool");

    let analysis = Arc::new(server::analysis::AnalysisManager::new(pool.clone(), paths.clone()));
    let identification =
        Arc::new(server::identification::IdentificationManager::new(pool.clone(), paths.clone()));
    let library = server::library::LibraryMoveManager::new(pool.clone(), paths.clone());
    let importer = server::importer::ImportManager::new(
        pool.clone(),
        paths.clone(),
        analysis.clone(),
        identification.clone(),
    );
    let leptos_options = LeptosOptions::builder().output_name("test").build();

    let state =
        AppState { pool, paths, importer, library, analysis, identification, leptos_options };
    (state, dir)
}

/// Inserts an artist + track (and optionally its `track_analysis` row).
pub async fn add_track(pool: &db::DbPool, title: &str, rel_path: &str, analyzed: bool) -> i64 {
    sqlx::query("INSERT OR IGNORE INTO artists (name) VALUES ('Артист')")
        .execute(pool)
        .await
        .unwrap();
    let artist_id: (i64,) = sqlx::query_as("SELECT id FROM artists WHERE name = 'Артист'")
        .fetch_one(pool)
        .await
        .unwrap();
    let track_id: (i64,) = sqlx::query_as(
        "INSERT INTO tracks (artist_id, title, duration_ms, path, file_hash, added_at) \
         VALUES (?, ?, 200000, ?, ?, ?) RETURNING id",
    )
    .bind(artist_id.0)
    .bind(title)
    .bind(rel_path)
    .bind(format!("hash-{title}-{rel_path}"))
    .bind(server::models::now_rfc3339())
    .fetch_one(pool)
    .await
    .unwrap();
    if analyzed {
        sqlx::query(
            "INSERT INTO track_analysis (track_id, status, version) VALUES (?, 'pending', 0)",
        )
        .bind(track_id.0)
        .execute(pool)
        .await
        .unwrap();
    }
    track_id.0
}

/// Reads a response body into bytes.
pub async fn body_bytes(resp: axum::response::Response) -> Vec<u8> {
    axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap().to_vec()
}

/// Reads a response body as JSON.
pub async fn body_json(resp: axum::response::Response) -> serde_json::Value {
    serde_json::from_slice(&body_bytes(resp).await).unwrap()
}
