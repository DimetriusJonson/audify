use leptos::config::LeptosOptions;
use model::{config::AppPaths, db::DbPool, importer::ImportManager};

/// Everything the request handlers need; cloned into `axum::serve` state.
#[derive(Clone)]
pub struct AppState {
    pub pool: DbPool,
    pub paths: AppPaths,
    pub importer: ImportManager,
    pub leptos_options: LeptosOptions,
}
