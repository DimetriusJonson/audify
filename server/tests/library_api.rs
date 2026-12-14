//! Интеграционные тесты `/api/library/*` (план §7, §12): перенос, откат при
//! ошибке валидации, подключение существующей библиотеки.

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

async fn post(
    state: server::AppState,
    uri: &str,
    body: serde_json::Value,
) -> axum::response::Response {
    server::app_router::api_router::build_api_router()
        .with_state(state)
        .oneshot(
            Request::post(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

fn temp(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "audify-lib-test-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ))
}

/// Ждёт терминальной фазы задания и возвращает его последний статус.
async fn wait_job(state: &server::AppState, id: i64) -> serde_json::Value {
    for _ in 0..400 {
        let resp = get(state.clone(), &format!("/library/moves/{id}")).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let job: serde_json::Value = body_json(resp).await;
        let phase = job["phase"].as_str().unwrap_or("");
        if matches!(phase, "done" | "failed" | "canceled") {
            return job;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("задание {id} не достигло терминальной фазы");
}

#[tokio::test]
async fn library_status_reports_default_layout() {
    let (state, dir) = env("lib-status").await;
    let resp = get(state.clone(), "/library").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = body_json(resp).await;
    assert_eq!(body["available"], true);
    assert_eq!(body["is_default"], true);
    assert_eq!(body["problem"], serde_json::Value::Null);
    assert_eq!(body["active_move"], serde_json::Value::Null);
    assert_eq!(std::path::Path::new(body["current"].as_str().unwrap()), dir);
}

#[tokio::test]
async fn move_copies_media_and_writes_pointer() {
    let (state, dir) = env("lib-move").await;
    let target = temp("move-target");
    std::fs::create_dir_all(dir.join("media")).unwrap();
    std::fs::write(dir.join("media/track.mp3"), b"fake-audio").unwrap();

    let resp = post(
        state.clone(),
        "/library/move",
        json!({"target": target.display().to_string(), "delete_source": true, "verify_hashes": true}),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    let job: serde_json::Value = body_json(resp).await;
    let id = job["id"].as_i64().unwrap();
    assert_eq!(job["phase"], "queued");

    let done = wait_job(&state, id).await;
    assert_eq!(done["phase"], "done", "ошибка переноса: {}", done["error"]);

    // Файлы скопированы в цель, указатель записан, старые media удалены.
    assert!(target.join("media/track.mp3").is_file());
    assert!(dir.join("library.json").exists());
    assert!(!dir.join("media").exists());

    let pointer: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("library.json")).unwrap()).unwrap();
    assert_eq!(std::path::Path::new(pointer["library_dir"].as_str().unwrap()), target);

    // Статус отражает новый корень.
    let resp = get(state, "/library").await;
    let body: serde_json::Value = body_json(resp).await;
    assert_eq!(body["available"], true);
    assert_eq!(body["is_default"], false);
    assert_eq!(std::path::Path::new(body["current"].as_str().unwrap()), target);

    let _ = std::fs::remove_dir_all(&target);
}

#[tokio::test]
async fn move_rejects_foreign_files_in_target() {
    let (state, _dir) = env("lib-move-busy").await;
    let target = temp("move-busy");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("чужой.txt"), b"x").unwrap();

    let resp = post(state, "/library/move", json!({"target": target.display().to_string()})).await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(resp.headers().get("content-type").unwrap(), "application/json");
    let problem: serde_json::Value = body_json(resp).await;
    assert_eq!(problem["code"], "target_not_empty");
    let _ = std::fs::remove_dir_all(&target);
}

#[tokio::test]
async fn attach_links_existing_library_without_copying() {
    let (state, dir) = env("lib-attach").await;
    let target = temp("attach");
    std::fs::create_dir_all(&target).unwrap();
    server::config::write_marker_atomic(
        &target,
        &server::config::LibraryMarker::new("id-existing"),
    )
    .unwrap();

    let resp =
        post(state.clone(), "/library/attach", json!({"target": target.display().to_string()}))
            .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = body_json(resp).await;
    assert_eq!(body["available"], true);
    assert_eq!(body["is_default"], false);

    // Указатель указывает на цель; данные не копировались.
    let pointer: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("library.json")).unwrap()).unwrap();
    assert_eq!(std::path::Path::new(pointer["library_dir"].as_str().unwrap()), target);

    let _ = std::fs::remove_dir_all(&target);
}

#[tokio::test]
async fn move_cancel_during_preparing_reaches_terminal_phase() {
    let (state, dir) = env("lib-cancel-prep").await;
    let target = temp("move-cancel-target");

    // Много файлов — скан «подготовки» идёт пачками с записью прогресса,
    // поэтому отмена, отправленная сразу после запуска, застанет задание
    // на фазе «preparing» (или на «copying» — отмена работает и там).
    std::fs::create_dir_all(dir.join("media")).unwrap();
    for i in 0..20_000 {
        std::fs::write(dir.join("media").join(format!("track-{i}.mp3")), b"x").unwrap();
    }

    let resp = post(
        state.clone(),
        "/library/move",
        json!({"target": target.display().to_string(), "delete_source": true, "verify_hashes": false}),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    let job: serde_json::Value = body_json(resp).await;
    let id = job["id"].as_i64().unwrap();

    let resp = post(state.clone(), &format!("/library/moves/{id}/cancel"), json!({})).await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    // Ключевая проверка: задание доводится до терминальной фазы `canceled`,
    // карточка прогресса на фронте скрывается, а не зависает на «Подготовка…».
    let done = wait_job(&state, id).await;
    assert_eq!(done["phase"], "canceled", "{}", done["error"]);

    // staging удалён, исходная библиотека не тронута.
    let staging = target.join(format!(".audify-staging-{id}"));
    assert!(!staging.exists(), "staging не удалён: {}", staging.display());
    assert_eq!(std::fs::read_dir(dir.join("media")).unwrap().count(), 20_000);

    let _ = std::fs::remove_dir_all(&target);
    for entry in std::fs::read_dir(dir.join("media")).unwrap() {
        let _ = std::fs::remove_file(entry.unwrap().path());
    }
    let _ = std::fs::remove_dir_all(dir.join("media"));
}

#[tokio::test]
async fn attach_without_marker_is_marker_mismatch() {
    let (state, _dir) = env("lib-attach-bad").await;
    let target = temp("attach-bad");
    std::fs::create_dir_all(&target).unwrap();

    let resp =
        post(state, "/library/attach", json!({"target": target.display().to_string()})).await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let problem: serde_json::Value = body_json(resp).await;
    assert_eq!(problem["code"], "marker_mismatch");
    let _ = std::fs::remove_dir_all(&target);
}

/// CODE_REVIEW №3: «вернуть по умолчанию» не должно падать с
/// `target_not_empty` — `ensure_default_root` при старте всегда создаёт
/// `data_dir/media`, и возврат в `data_dir` с существующими media/covers
/// штатно уводит их в `.audify-old-*`.
#[tokio::test]
async fn move_back_to_default_dir_succeeds_with_existing_media() {
    let (state, dir) = env("lib-move-back").await;
    std::fs::write(dir.join("media/track.mp3"), b"fake-audio").unwrap();

    let target = temp("move-back-target");
    std::fs::create_dir_all(&target).unwrap();
    let resp = post(
        state.clone(),
        "/library/move",
        json!({"target": target.display().to_string(), "delete_source": false, "verify_hashes": false}),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    let job: serde_json::Value = body_json(resp).await;
    let done = wait_job(&state, job["id"].as_i64().unwrap()).await;
    assert_eq!(done["phase"], "done", "прямой перенос: {}", done["error"]);
    assert!(target.join("media/track.mp3").is_file());

    // `dir/media` всё ещё на месте (источник не удаляли) — возврат в
    // `data_dir` раньше отклонялся на П.1.
    assert!(dir.join("media").is_dir());
    let resp = post(
        state.clone(),
        "/library/default",
        json!({"delete_source": false, "verify_hashes": false}),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    let job: serde_json::Value = body_json(resp).await;
    let done = wait_job(&state, job["id"].as_i64().unwrap()).await;
    assert_eq!(done["phase"], "done", "возврат в data_dir: {}", done["error"]);

    // Файлы вернулись в `data_dir/media`, временные `.audify-old-*` убраны.
    assert!(dir.join("media/track.mp3").is_file());
    let leftovers: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".audify-old-"))
        .collect();
    assert!(leftovers.is_empty(), "остались .audify-old-*: {leftovers:?}");
    let _ = std::fs::remove_dir_all(&target);
}

/// CODE_REVIEW №4: `data_dir`, заданный симлинком, не должен ломать
/// сравнение с канонизированной целью — «вернуть по умолчанию» работает.
#[cfg(unix)]
#[tokio::test]
async fn default_move_with_symlinked_data_dir_succeeds() {
    let uniq = format!("{}-{}", std::process::id(), std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let real = std::env::temp_dir().join(format!("audify-symlink-real-{uniq}"));
    let link = std::env::temp_dir().join(format!("audify-symlink-link-{uniq}"));
    std::fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();

    let lib = temp("symlink-lib");
    std::fs::create_dir_all(lib.join("media")).unwrap();
    std::fs::write(lib.join("media/track.mp3"), b"fake-audio").unwrap();

    let paths = server::config::AppPaths::build_with_library(link.clone(), lib.clone());
    let pool = server::db::create_pool(&paths).await.unwrap();
    let analysis =
        std::sync::Arc::new(server::analysis::AnalysisManager::new(pool.clone(), paths.clone()));
    let identification = std::sync::Arc::new(server::identification::IdentificationManager::new(
        pool.clone(),
        paths.clone(),
    ));
    let library = server::library::LibraryMoveManager::new(pool.clone(), paths.clone());
    let importer = server::importer::ImportManager::new(
        pool.clone(),
        paths.clone(),
        analysis.clone(),
        identification.clone(),
    );
    let state = server::AppState {
        pool,
        paths,
        importer,
        library,
        analysis,
        identification,
        leptos_options: leptos::config::LeptosOptions::builder().output_name("test").build(),
    };

    let resp = post(
        state.clone(),
        "/library/default",
        json!({"delete_source": false, "verify_hashes": false}),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    let job: serde_json::Value = body_json(resp).await;
    let done = wait_job(&state, job["id"].as_i64().unwrap()).await;
    assert_eq!(done["phase"], "done", "перенос через симлинк: {}", done["error"]);

    // Файлы легли в настоящий `data_dir` (через симлинк).
    assert!(real.join("media/track.mp3").is_file());
    let _ = std::fs::remove_dir_all(&real);
    let _ = std::fs::remove_dir(&link);
    let _ = std::fs::remove_dir_all(&lib);
}

/// CODE_REVIEW №6: attach во время активного переноса отклоняется (409).
#[tokio::test]
async fn attach_during_active_move_is_rejected() {
    let (state, dir) = env("lib-attach-busy").await;
    sqlx::query(
        "INSERT INTO library_move_jobs (from_path, to_path, delete_source, verify_hashes) \
         VALUES (?, ?, 0, 0)",
    )
    .bind(dir.display().to_string())
    .bind("/nonexistent-target")
    .execute(&state.pool)
    .await
    .unwrap();

    let target = temp("attach-busy-target");
    std::fs::create_dir_all(&target).unwrap();
    server::config::write_marker_atomic(&target, &server::config::LibraryMarker::new("id-x")).unwrap();

    let resp = post(state, "/library/attach", json!({"target": target.display().to_string()})).await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let problem: serde_json::Value = body_json(resp).await;
    assert_eq!(problem["code"], "library_busy");
    let _ = std::fs::remove_dir_all(&target);
}

/// CODE_REVIEW №6: attach на текущую папку библиотеки и на её `media/`
/// отклоняется (те же правила, что у переноса).
#[tokio::test]
async fn attach_rejects_overlapping_targets() {
    let (state, dir) = env("lib-attach-overlap").await;

    // Текущая библиотека — это `data_dir`.
    let resp = post(state.clone(), "/library/attach", json!({"target": dir.display().to_string()})).await;
    assert!(resp.status().is_client_error(), "attach(current) -> {}", resp.status());
    let problem: serde_json::Value = body_json(resp).await;
    assert_eq!(problem["code"], "same_location");

    // `data_dir/media` — вложена в текущую библиотеку.
    let resp = post(state, "/library/attach", json!({"target": dir.join("media").display().to_string()})).await;
    assert!(resp.status().is_client_error(), "attach(current/media) -> {}", resp.status());
    let problem: serde_json::Value = body_json(resp).await;
    assert_eq!(problem["code"], "same_location");
}

/// CODE_REVIEW №6: attach сохраняет `pending_cleanup` старого указателя.
#[tokio::test]
async fn attach_preserves_pending_cleanup() {
    let (state, dir) = env("lib-attach-cleanup").await;
    let target = temp("attach-cleanup-target");
    std::fs::create_dir_all(&target).unwrap();
    server::config::write_marker_atomic(&target, &server::config::LibraryMarker::new("id-keep")).unwrap();

    // Старый указатель с отложенной очисткой и тем же library_id.
    let pointer = server::config::LibraryPointer {
        version: 1,
        library_id: "id-keep".to_string(),
        library_dir: dir.display().to_string(),
        updated_at: server::models::now_rfc3339(),
        pending_cleanup: vec!["covers/old.png".to_string()],
    };
    server::config::write_pointer_atomic(&dir, &pointer).unwrap();

    let resp = post(state, "/library/attach", json!({"target": target.display().to_string()})).await;
    assert_eq!(resp.status(), StatusCode::OK);

    let saved: server::config::LibraryPointer = serde_json::from_str(
        &std::fs::read_to_string(dir.join("library.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved.pending_cleanup, vec!["covers/old.png".to_string()]);
    let _ = std::fs::remove_dir_all(&target);
}

/// CODE_REVIEW №7: статус перепроверяет корень — вернувшаяся папка снова
/// `available` без перезапуска приложения.
#[tokio::test]
async fn status_revalidates_unavailable_root() {
    let uniq = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    );
    let data_dir = std::env::temp_dir().join(format!("audify-revalidate-data-{uniq}"));
    let lib = std::env::temp_dir().join(format!("audify-revalidate-lib-{uniq}"));
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(lib.join("media")).unwrap();
    server::config::write_marker_atomic(&lib, &server::config::LibraryMarker::new("id-reval")).unwrap();

    let paths = server::config::AppPaths::build_with_library(data_dir.clone(), lib.clone());
    let pool = server::db::create_pool(&paths).await.unwrap();
    let analysis =
        std::sync::Arc::new(server::analysis::AnalysisManager::new(pool.clone(), paths.clone()));
    let identification = std::sync::Arc::new(server::identification::IdentificationManager::new(
        pool.clone(),
        paths.clone(),
    ));
    let library = server::library::LibraryMoveManager::new(pool.clone(), paths.clone());
    let importer = server::importer::ImportManager::new(
        pool.clone(),
        paths.clone(),
        analysis.clone(),
        identification.clone(),
    );
    let state = server::AppState {
        pool,
        paths,
        importer,
        library,
        analysis,
        identification,
        leptos_options: leptos::config::LeptosOptions::builder().output_name("test").build(),
    };

    // Корень помечен недоступным (диск отмонтовали) и его папки на диске нет.
    std::fs::remove_dir_all(&lib).ok();
    state.paths.switch_library(server::config::LibraryRoot::unavailable(
        lib.clone(),
        server::config::LibraryProblem::NotFound,
    ));
    let resp = get(state.clone(), "/library").await;
    let body: serde_json::Value = body_json(resp).await;
    assert_eq!(body["available"], false);
    assert_eq!(body["problem"].as_str(), Some("not_found"));

    // Папка (с маркером) появилась снова.
    std::fs::create_dir_all(lib.join("media")).unwrap();
    server::config::write_marker_atomic(&lib, &server::config::LibraryMarker::new("id-reval")).unwrap();

    let resp = get(state.clone(), "/library").await;
    let body: serde_json::Value = body_json(resp).await;
    assert_eq!(body["available"], true, "вернувшийся корень должен снова стать available");
    assert_eq!(body["problem"], serde_json::Value::Null);

    std::fs::remove_dir_all(&data_dir).ok();
    std::fs::remove_dir_all(&lib).ok();
}
