use std::net::SocketAddr;
use std::sync::Arc;

use crate::{config::AppPaths, db, importer::ImportManager};
use anyhow::Context;
use leptos::prelude::*;
use tracing::info;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::{EnvFilter, fmt};

use crate::app_router::build_app_router::build_app_router;
use crate::log_bridge::LogBridge;

/// Boots the library database, the import manager and the Axum server, then serves
/// until Ctrl+C / SIGTERM. `addr` overrides the configured site address (used by
/// src-tauri to pin the production port).
pub async fn start_axum_server(addr: Option<SocketAddr>) -> anyhow::Result<()> {
    // Without RUST_LOG the default filter would be ERROR-only, hiding every
    // `info!`/`warn!` line; noisy crates are pinned down instead. AcoustID
    // request/response traces are logged at DEBUG so they stay out of release.
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new(
            "info,sqlx=warn,reqwest=warn,rustls=warn,hyper=warn,hyper_util=warn,tower_http=warn,symphonia=warn,symphonia_core=warn,symphonia_bundle_mp3=warn",
        )
    });
    // `LogBridge` forwards tracing events into the `log` crate, which is what
    // tauri-plugin-log captures in Audify.log (desktop shell). In standalone
    // mode no `log` logger exists and the fmt layer writes to stdout instead.
    let subscriber = tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().with_ansi(true).with_line_number(true))
        .with(LogBridge);
    // Release builds never emit DEBUG/TRACE, even if `RUST_LOG` asks for them.
    #[cfg(debug_assertions)]
    let subscriber = subscriber.with(tracing::level_filters::LevelFilter::TRACE);
    #[cfg(not(debug_assertions))]
    let subscriber = subscriber.with(tracing::level_filters::LevelFilter::INFO);
    let _ = tracing::subscriber::set_global_default(subscriber);

    let mut conf = get_configuration(None).context("not reading leptos configuration")?;
    if let Some(addr) = addr {
        conf.leptos_options.site_addr = addr;
    }
    let addr = conf.leptos_options.site_addr;

    let paths = AppPaths::resolve();
    let pool = db::create_pool(&paths).await.context("open library db")?;

    // Recovery of an interrupted library move and deferred cleanup (§6.8) must
    // finish before anything else touches the database rows.
    let library = crate::library::LibraryMoveManager::new(pool.clone(), paths.clone());
    library.recover().await;

    // Idempotent one-off backfill of cover previews for rows that predate the
    // feature (plan §9). Runs in the background: startup must not wait for it.
    {
        let bg_pool = pool.clone();
        let bg_paths = paths.clone();
        tokio::spawn(async move {
            let updated =
                crate::importer::cover_preview::backfill_cover_previews(&bg_pool, &bg_paths).await;
            if updated > 0 {
                info!(updated, "cover preview backfill complete");
            }
        });
    }

    let analysis = Arc::new(crate::analysis::AnalysisManager::new(pool.clone(), paths.clone()));
    // Background work only makes sense while the library folder is reachable;
    // while it is unavailable the managers stay idle and the UI shows the banner.
    if paths.library_available() {
        analysis.resume().await.context("resume background analysis")?;
    }
    let identification =
        Arc::new(crate::identification::IdentificationManager::new(pool.clone(), paths.clone()));
    if paths.library_available() {
        identification.resume().await.context("resume metadata identification")?;
    }
    let importer =
        ImportManager::new(pool.clone(), paths.clone(), analysis.clone(), identification.clone());

    let app = build_app_router(
        pool,
        paths,
        importer,
        library,
        analysis,
        identification,
        conf.leptos_options,
    )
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
