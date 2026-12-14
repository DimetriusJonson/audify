//! CODE_REVIEW №2: фоновые менеджеры (импорт/анализ/идентификация) не
//! стартуют, пока активен перенос библиотеки, и перенос не стартует, пока
//! активен импорт. Проверяем оба направления.

#![allow(dead_code)]

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use common::{body_json, env};
use serde_json::json;
use tower::ServiceExt;

mod common;

async fn get(state: server::AppState, uri: &str) -> axum::response::Response {
    server::app_router::api_router::build_api_router()
        .with_state(state)
        .oneshot(Request::get(uri).body(Body::empty()).unwrap())
        .await
        .unwrap()
}

/// Вставляет активное задание переноса напрямую в БД: перенос остаётся
/// активным (фаза `queued`), воркер его не подхватывает.
async fn insert_active_move(state: &server::AppState) {
    sqlx::query(
        "INSERT INTO library_move_jobs (from_path, to_path, delete_source, verify_hashes) \
         VALUES (?, ?, 1, 0)",
    )
    .bind("/nonexistent/from")
    .bind("/nonexistent/to")
    .execute(&state.pool)
    .await
    .expect("insert move job");
}

/// Направление 1: импорт во время активного переноса отклоняется (409).
#[tokio::test]
async fn import_during_move_is_rejected() {
    let (state, root) = env("busy-import").await;
    insert_active_move(&state).await;

    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    let resp = server::app_router::api_router::build_api_router()
        .with_state(state.clone())
        .oneshot(
            Request::post("/import")
                .header("content-type", "application/json")
                .body(Body::from(json!({ "path": src }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let body: serde_json::Value = body_json(resp).await;
    assert_eq!(body["code"].as_str(), Some("library_busy"));
    drop(root);
}

/// Направление 1 (менеджеры напрямую): анализ и идентификация тоже отклоняются.
#[tokio::test]
async fn analysis_and_identification_during_move_are_rejected() {
    let (state, _root) = env("busy-analysis").await;
    insert_active_move(&state).await;

    let err = state.analysis.start("manual", &[], false).await.unwrap_err();
    assert_eq!(err.status_code(), 409);
    let err =
        state.identification.start("manual", &[], Default::default()).await.unwrap_err();
    assert_eq!(err.status_code(), 409);
}

/// Направление 2: перенос во время активного импорта отклоняется (409).
#[tokio::test]
async fn move_during_import_is_rejected() {
    let (state, root) = env("busy-move").await;
    sqlx::query("INSERT INTO import_jobs (source_path, status) VALUES (?, 'running')")
        .bind(root.join("src").to_string_lossy().as_ref())
        .execute(&state.pool)
        .await
        .expect("insert import job");

    let target = root.join("target");
    std::fs::create_dir_all(&target).unwrap();
    let resp = server::app_router::api_router::build_api_router()
        .with_state(state.clone())
        .oneshot(
            Request::post("/library/move")
                .header("content-type", "application/json")
                .body(Body::from(json!({ "target": target }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let body: serde_json::Value = body_json(resp).await;
    assert_eq!(body["code"].as_str(), Some("library_busy"));
    let _ = get(state, "/library/status").await;
}
