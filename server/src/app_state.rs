use std::sync::Arc;

use leptos::config::LeptosOptions;
use model::{config::AppPaths, db::DbPool, importer::ImportManager, library::LibraryMoveManager};

/// The full set of dependencies the HTTP handlers need.
#[derive(Clone)]
pub struct AppState {
    pub pool: DbPool,
    pub paths: AppPaths,
    pub importer: ImportManager,
    pub library: LibraryMoveManager,
    pub analysis: Arc<model::analysis::AnalysisManager>,
    pub identification: Arc<model::identification::IdentificationManager>,
    pub leptos_options: LeptosOptions,
}
