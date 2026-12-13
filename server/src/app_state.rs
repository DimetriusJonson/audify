use std::sync::Arc;

use crate::{config::AppPaths, db::DbPool, importer::ImportManager, library::LibraryMoveManager};
use leptos::config::LeptosOptions;

/// The full set of dependencies the HTTP handlers need.
#[derive(Clone)]
pub struct AppState {
    pub pool: DbPool,
    pub paths: AppPaths,
    pub importer: ImportManager,
    pub library: LibraryMoveManager,
    pub analysis: Arc<crate::analysis::AnalysisManager>,
    pub identification: Arc<crate::identification::IdentificationManager>,
    pub leptos_options: LeptosOptions,
}
