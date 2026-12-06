//! Folder-picker + import progress card.
//!
//! The folder dialog goes through the Tauri dialog plugin when running inside
//! the desktop shell; import is desktop-only, so there is no browser fallback.
//! Progress arrives over the SSE stream handled by `ImportStore`.

use std::sync::Arc;

use leptos::prelude::*;

use crate::state::{ImportStore, ToastStore};

/// True when the app runs inside the Tauri desktop shell.
pub fn is_desktop() -> bool {
    web_sys::window().is_some_and(|w| {
        js_sys::Reflect::has(
            &w.into(),
            &js_sys::JsString::from("__TAURI_INTERNALS__").into(),
        )
        .unwrap_or(false)
    })
}

/// Opens the native folder dialog and starts the import job.
pub fn pick_and_start_import(imports: Arc<ImportStore>, toasts: Arc<ToastStore>) {
    wasm_bindgen_futures::spawn_local(async move {
        // Cancelled dialog resolves to null — nothing to import.
        let Some(path) = tauri_pick_folder().await else {
            return;
        };
        match imports.start(&path).await {
            Ok(job) => {
                toasts.info(format!(
                    "Импорт начат: {}",
                    job.source_path.unwrap_or_else(|| path.clone())
                ));
            }
            Err(err) => toasts.error(err),
        }
    });
}

#[wasm_bindgen::prelude::wasm_bindgen(module = "/tauri-ipc.js")]
extern "C" {
    #[wasm_bindgen(js_name = audifyPickFolder)]
    fn audify_pick_folder() -> js_sys::Promise;
}

async fn tauri_pick_folder() -> Option<String> {
    if !is_desktop() {
        return None;
    }
    let promise = audify_pick_folder();
    let value = wasm_bindgen_futures::JsFuture::from(promise).await.ok()?;
    let text = value.as_string()?.to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// The progress card: percent, counters and a cancel button, visible while an
/// import is running.
#[component]
pub fn ImportProgress(imports: Arc<ImportStore>) -> impl IntoView {
    let active = imports.active();

    view! {
        {move || active.get().map(|job| {
            let total = job.total.max(1);
            let percent = (job.processed as f64 / total as f64 * 100.0).round() as i64;
            let job_id = job.id;
            let cancel = {
                let imports = imports.clone();
                move || {
                    let imports = imports.clone();
                    wasm_bindgen_futures::spawn_local(async move {
                        let _ = imports.cancel(job_id).await;
                    });
                }
            };

            view! {
                <div class="fade-in fixed bottom-4 left-4 z-50 w-[min(92vw,340px)] rounded-2xl border border-line bg-surface p-4 shadow-panel">
                    <div class="mb-2 flex items-center gap-2">
                        <div class="h-4 w-4 shrink-0 animate-spin rounded-full border-2 border-line border-t-primary"></div>
                        <p class="truncate text-sm font-medium text-ink">
                            {job.source_path.clone().unwrap_or_else(|| "Импорт".to_string())}
                        </p>
                        <button
                            class="ml-auto shrink-0 text-sm font-medium text-danger hover:underline"
                            on:click=move |_| cancel()
                        >
                            "Отмена"
                        </button>
                    </div>
                    <div class="h-2 overflow-hidden rounded-full bg-surface-alt">
                        <div class="h-full rounded-full bg-primary transition-all" style=format!("width: {percent}%")></div>
                    </div>
                    <div class="mt-2 flex justify-between text-xs text-ink-muted">
                        <span>{format!("{} / {}", job.processed, job.total)}</span>
                        <span>
                            {format!("{} добавлено · {} пропущено · {} ошибок", job.imported, job.skipped, job.failed)}
                        </span>
                    </div>
                    {job.current_file.as_ref().map(|file| view! {
                        <p class="mt-1 truncate text-xs text-ink-faint" title=file.clone()>{file.clone()}</p>
                    })}
                </div>
            }
        })}
    }
}
