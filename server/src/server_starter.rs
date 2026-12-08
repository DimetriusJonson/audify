use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Context;
use leptos::prelude::*;
use model::{config::AppPaths, db, importer::ImportManager};
use tracing::info;
use tracing_subscriber::{EnvFilter, FmtSubscriber};

use crate::app_router::build_app_router::build_app_router;

/// Boots the library database, the import manager and the Axum server, then serves
/// until Ctrl+C / SIGTERM. `addr` overrides the configured site address (used by
/// src-tauri to pin the production port).
pub async fn start_axum_server(addr: Option<SocketAddr>) -> anyhow::Result<()> {
    // `.env` from the working dir (repo root under `just`, the app dir for the
    // desktop shell); existing env vars win — dotenvy never overwrites them.
    match dotenvy::dotenv() {
        Ok(path) => info!("loaded env from {}", path.display()),
        Err(dotenvy::Error::Io(_)) => {}
        Err(e) => tracing::warn!(".env not loaded: {e}"),
    }

    let subscriber = FmtSubscriber::builder()
        .with_ansi(true)
        .with_line_number(true)
        .with_env_filter(EnvFilter::from_default_env())
        .finish();
    let _ = tracing::subscriber::set_global_default(subscriber);

    let mut conf = get_configuration(None).context("not reading leptos configuration")?;
    if let Some(addr) = addr {
        conf.leptos_options.site_addr = addr;
    }
    let addr = conf.leptos_options.site_addr;

    let paths = AppPaths::resolve();
    let pool = db::create_pool(&paths).await.context("open library db")?;
    let analysis = Arc::new(model::analysis::AnalysisManager::new(pool.clone(), paths.clone()));
    analysis.resume().await.context("resume background analysis")?;
    let identification =
        Arc::new(model::identification::IdentificationManager::new(pool.clone(), paths.clone()));
    identification
        .resume()
        .await
        .context("resume metadata identification")?;
    let importer =
        ImportManager::new(pool.clone(), paths.clone(), analysis.clone(), identification.clone());

    let app =
        build_app_router(pool, paths, importer, analysis, identification, conf.leptos_options)
            .await;

    info!("Audify listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;

    axum::serve(listener, app).with_graceful_shutdown(shutdown_signal()).await?;

    info!("shutdown complete");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await.ok();
    };

    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut sig) = signal(SignalKind::terminate()) {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
