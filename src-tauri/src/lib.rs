//! Audify desktop shell: boots the embedded Axum server on a fixed loopback port
//! and points the webview at it. The server also serves the API and the media
//! streams, so a single origin covers everything.

use std::net::SocketAddr;
use std::path::PathBuf;

mod update;

use log::info;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};

/// Fixed production port; the guard middleware allows it explicitly.
const PORT: u16 = 38471;

/// Folder picker exposed to the frontend via the dialog plugin IPC.
#[tauri::command]
async fn pick_folder(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;

    let path = tokio::task::spawn_blocking(move || {
        // Shell string: rendered by the OS before the app locale is known,
        // so it stays language-neutral (English) rather than hardcoded RU.
        app.dialog().file().set_title("Select music folder").blocking_pick_folder()
    })
    .await
    .map_err(|e| e.to_string())?;

    Ok(path.and_then(|pb| pb.into_path().ok()).map(|p| p.display().to_string()))
}

/// Dev builds read the site from the workspace `site/` dir; packaged builds resolve
/// the bundled `site/` resource from the Tauri resource directory.
fn site_dir(app: &AppHandle) -> PathBuf {
    if cfg!(debug_assertions) {
        return PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../site");
    }

    let has_site = |dir: &PathBuf| dir.join("pkg").join("audify.js").is_file();

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(dir) = app.path().resource_dir() {
        candidates.push(dir.join("site"));
        candidates.push(dir.join("_up_").join("site"));
        candidates.push(dir);
    }
    if let Some(exe_dir) =
        std::env::current_exe().ok().and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
    {
        candidates.push(exe_dir.join("site"));
        candidates.push(exe_dir.join("_up_").join("site"));
        candidates.push(exe_dir.join("../lib/Audify/site"));
        candidates.push(exe_dir.join("../share/Audify/site"));
    }

    for candidate in candidates {
        if has_site(&candidate) {
            return candidate;
        }
    }

    // Last resort: resource_dir/site even if incomplete, so logs show the intent.
    app.path().resource_dir().map(|d| d.join("site")).unwrap_or_else(|_| PathBuf::from("site"))
}

/// Restores the main window: un-hide, un-minimize, focus. Used by the tray menu
/// and by the single-instance plugin when a second launch is detected.
fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Tray icon with «Show»/«Quit»; left-click toggles the window. Closing the
/// window hides it instead of quitting, so the embedded server keeps running.
fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "Показать Audify", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Выход", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;

    let mut builder = TrayIconBuilder::new()
        .menu(&menu)
        .tooltip("Audify")
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                if let Some(window) = app.get_webview_window("main") {
                    if window.is_visible().unwrap_or(false) {
                        let _ = window.hide();
                    } else {
                        show_main_window(app);
                    }
                }
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let addr: SocketAddr = format!("127.0.0.1:{PORT}").parse().expect("valid addr");

    let server_url = format!("http://{addr}");

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // Second launch: raise the running instance instead of starting anew.
            show_main_window(app);
        }))
        .plugin(
            tauri_plugin_log::Builder::new()
                // Debug/trace records only in dev builds; release logs INFO and above.
                .level(if cfg!(debug_assertions) {
                    log::LevelFilter::Trace
                } else {
                    log::LevelFilter::Info
                })
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            pick_folder,
            update::check_update,
            update::install_update,
            update::restart_app
        ])
        .on_window_event(|window, event| {
            // «Close» hides to the tray; only the tray's «Quit» really exits.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .setup(move |app| {
            let handle: AppHandle = app.handle().clone();
            let url: String = server_url.clone();
            let site_dir = site_dir(&handle);
            info!("site dir: {}", site_dir.display());

            // The embedded server reads its configuration from the environment.
            unsafe {
                std::env::set_var("LEPTOS_OUTPUT_NAME", "audify");
                std::env::set_var("LEPTOS_SITE_ADDR", addr.to_string());
                std::env::set_var("LEPTOS_SITE_ROOT", site_dir);
            }

            if let Err(err) = build_tray(&handle) {
                log::error!("tray failed: {err}");
            }

            tauri::async_runtime::spawn(async move {
                if let Err(err) = server::server_starter::start_axum_server(Some(addr)).await {
                    log::error!("server failed: {err}");
                }
            });

            // Open the window only once the embedded server is reachable.
            tauri::async_runtime::spawn(async move {
                let mut ready = false;
                for _ in 0..100 {
                    if std::net::TcpStream::connect_timeout(
                        &addr,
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
