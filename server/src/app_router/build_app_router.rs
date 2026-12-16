use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    extract::State,
    http::{HeaderValue, StatusCode, Uri, header},
    middleware,
    response::{IntoResponse, Response},
};
use leptos::config::LeptosOptions;
use tower::ServiceExt;
use tower_http::compression::predicate::{DefaultPredicate, Predicate};
use tower_http::compression::CompressionLayer;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::services::ServeDir;
use tower_http::timeout::TimeoutLayer;

use crate::AppState;
use crate::app_router::api_router::build_api_router;
use crate::app_router::index_router::index_handler;
use crate::app_router::media_router;

const MAX_BODY_BYTES: usize = 1024 * 1024; // 1 MB
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Assembles the whole application: API + media + SSE under `/api`, the CSR shell
/// everywhere else. Security middleware: Host/Origin allow-list, 1 MB body limit,
/// per-request timeout. Compresses responses (br/gzip) per `Accept-Encoding`;
/// tower-http's default predicate skips SSE, images and bodies < 32 bytes.
pub async fn build_app_router(
    pool: crate::db::DbPool,
    paths: crate::config::AppPaths,
    importer: crate::importer::ImportManager,
    library: crate::library::LibraryMoveManager,
    analysis: Arc<crate::analysis::AnalysisManager>,
    identification: Arc<crate::identification::IdentificationManager>,
    leptos_options: LeptosOptions,
) -> Router {
    let state =
        AppState { pool, paths, importer, library, analysis, identification, leptos_options };

    let api = build_api_router()
        .route("/media/tracks/{id}", axum::routing::get(media_router::stream_track))
        .route("/media/covers/{kind}/{id}", axum::routing::get(media_router::serve_cover))
        .route("/media/album-images/{id}", axum::routing::get(media_router::serve_album_image))
        .with_state(state.clone());

    Router::new()
        .nest("/api", api)
        .fallback(file_or_index)
        .with_state(state)
        .layer(middleware::from_fn(crate::app_router::guard::host_origin_guard))
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
        .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, REQUEST_TIMEOUT))
        .layer(
            CompressionLayer::new()
                .br(true)
                .gzip(true)
                // CODE_REVIEW №5: потоковое аудио не сжимаем — `<audio>`
                // полагается на точный Content-Length и Range/206.
                .compress_when(DefaultPredicate::new().and(
                    |_status: StatusCode,
                     _version: http::Version,
                     _headers: &http::HeaderMap,
                     extensions: &http::Extensions| {
                        extensions.get::<media_router::NoCompression>().is_none()
                    },
                )),
        )
}

/// Serves files from the site root (`/pkg/*`, `/favicon.svg`, `/manifest.json`)
/// and falls back to the CSR shell for everything else.
async fn file_or_index(uri: Uri, State(state): State<AppState>) -> Response {
    let root = state.leptos_options.site_root.clone();
    let path = uri.path().to_owned();
    let req = axum::http::Request::builder().uri(uri).body(Body::empty());
    if let Ok(req) = req {
        match ServeDir::new(std::path::Path::new(root.as_ref())).oneshot(req).await {
            Ok(response) => {
                if response.status() != StatusCode::NOT_FOUND {
                    // Имена ассетов фиксированные (`pkg/audify.js`, `.wasm`,
                    // `snippets/…`), а кэш WebView2 на Windows переживает
                    // перезапуск: без `no-store` обновлённый фронтенд отдаётся
                    // из старого HTTP-кэша. Сервер локальный — кэшировать нечего.
                    let mut response = response;
                    response
                        .headers_mut()
                        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                    return response.into_response();
                }
            }
            Err(err) => {
                tracing::error!("static file serving failed: {err}");
            }
        }
    }
    // Don't mask missing static assets with the SPA shell.
    if path.starts_with("/pkg/") || path.rsplit('/').next().is_some_and(|name| name.contains('.')) {
        return (StatusCode::NOT_FOUND, format!("not found: {path}")).into_response();
    }
    index_handler(State(state)).await
}
