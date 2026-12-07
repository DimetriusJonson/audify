//! Audify desktop shell: boots the embedded Axum server on a fixed loopback port
//! and points the webview at it. The server also serves the API and the media
//! streams, so a single origin covers everything.

use std::net::SocketAddr;
use std::path::PathBuf;

use log::info;
use tauri::{AppHandle, WebviewUrl, WebviewWindowBuilder};

/// Fixed production port; the guard middleware allows it explicitly.
const PORT: u16 = 38471;

/// Folder picker exposed to the frontend via the dialog plugin IPC.
#[tauri::command]
async fn pick_folder(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;

    let path = tokio::task::spawn_blocking(move || {
        app.dialog().file().set_title("Выберите папку с музыкой").blocking_pick_folder()
    })
    .await
    .map_err(|e| e.to_string())?;

    Ok(path.and_then(|pb| pb.into_path().ok()).map(|p| p.display().to_string()))
}

/// Dev builds read the site from the workspace `site/` dir; packaged builds from
/// the resources bundled next to the executable.
fn site_dir() -> PathBuf {
    if cfg!(debug_assertions) {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../site")
    } else {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("_up_")
            .join("site")
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let site_dir = site_dir();
    let addr: SocketAddr = format!("127.0.0.1:{PORT}").parse().expect("valid addr");

    // The embedded server reads its configuration from the environment.
    unsafe {
        std::env::set_var("LEPTOS_OUTPUT_NAME", "audify");
        std::env::set_var("LEPTOS_SITE_ADDR", addr.to_string());
        std::env::set_var("LEPTOS_SITE_ROOT", site_dir);
    }

    let server_url = format!("http://{addr}");

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|_app, _args, _cwd| {}))
        .plugin(tauri_plugin_log::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![pick_folder])
        .setup(move |app| {
            let url: String = server_url.clone();

            tauri::async_runtime::spawn(async move {
                if let Err(err) = server::server_starter::start_axum_server(Some(addr)).await {
                    log::error!("server failed: {err}");
                }
            });

            // Open the window only once the embedded server is reachable.
            let handle: AppHandle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut ready = false;
                let probe_addr: std::net::SocketAddr =
                    format!("127.0.0.1:{PORT}").parse().expect("valid addr");
                for _ in 0..100 {
                    if std::net::TcpStream::connect_timeout(
                        &probe_addr,
                        std::time::Duration::from_millis(50),
                    )
                    .is_ok()
                    {
                        ready = true;
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
                if !ready {
                    log::error!("embedded server did not start in time");
                }
                match WebviewWindowBuilder::new(
                    &handle,
                    "main",
                    WebviewUrl::External(url.parse().unwrap()),
                )
                .title("Audify")
                .inner_size(1200.0, 800.0)
                .min_inner_size(720.0, 480.0)
                .build()
                {
                    Ok(window) => info!("window {}", window.label()),
                    Err(err) => log::error!("window failed: {err}"),
                }
            });

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Audify");
}
