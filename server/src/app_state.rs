use std::sync::Arc;

use leptos::config::LeptosOptions;
use model::{config::AppPaths, db::DbPool, importer::ImportManager};

/// Everything the request handlers need; cloned into `axum::serve` state.
#[derive(Clone)]
pub struct AppState {
    pub pool: DbPool,
    pub paths: AppPaths,
    pub importer: ImportManager,
    pub analysis: Arc<model::analysis::AnalysisManager>,
    pub identification: Arc<model::identification::IdentificationManager>,
    pub leptos_options: LeptosOptions,
}
