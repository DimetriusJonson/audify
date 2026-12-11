//! In-app updater commands the frontend banner drives through `window.__TAURI__`.

use model::update::{UpdateCheck, UpdateInfo, UpdateProgress, normalize_update_notes};
use tauri::ipc::Channel;
use tauri::AppHandle;
use tauri_plugin_updater::UpdaterExt;

/// Reads the announce endpoint. `Ok(None)` means the installed version is already the newest.
#[tauri::command]
pub async fn check_update(app: AppHandle) -> Result<UpdateCheck, String> {
    let update = app
        .updater()
        .map_err(|err| err.to_string())?
        .check()
        .await
        .map_err(|err| err.to_string())?;

    Ok(UpdateCheck {
        current_version: env!("CARGO_PKG_VERSION").to_owned(),
        update: update.map(|update| UpdateInfo {
            version: update.version,
            notes: update.body,
            notes_i18n: normalize_update_notes(update.raw_json.get("notes_i18n")),
        }),
    })
}

/// Downloads and installs the announced release, reporting every chunk through `on_progress`.
/// The version is checked again here: the release host may have moved on since the banner
/// appeared, and installing a package the user never saw would be worse than failing.
#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    version: String,
    on_progress: Channel<UpdateProgress>,
) -> Result<(), String> {
    let Some(update) = app
        .updater()
        .map_err(|err| err.to_string())?
        .check()
        .await
        .map_err(|err| err.to_string())?
    else {
        return Err(format!("No update available for version {version}"));
    };
    if update.version != version {
        return Err(format!(
            "The announced version changed: expected {version}, found {}",
            update.version
        ));
    }

    let mut first_chunk = true;
    update
        .download_and_install(
            |chunk_length, content_length| {
                if first_chunk {
                    first_chunk = false;
                    let _ = on_progress.send(UpdateProgress::Started {
                        total: content_length,
                    });
                }
                let _ = on_progress.send(UpdateProgress::Progress {
                    chunk: chunk_length as u64,
                });
            },
            || {
                let _ = on_progress.send(UpdateProgress::Finished);
            },
        )
        .await
        .map_err(|err| err.to_string())
}

/// Restarts the app so the freshly installed binary runs. On Windows the installer already
/// relaunches the app itself, so the frontend never calls this there.
#[tauri::command]
pub fn restart_app(app: AppHandle) {
    app.request_restart();
}
