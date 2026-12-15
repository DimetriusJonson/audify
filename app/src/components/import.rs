//! Folder-picker + import progress card.
//!
//! The folder dialog goes through the Tauri dialog plugin when running inside
//! the desktop shell; import is desktop-only, so there is no browser fallback.
//! Progress arrives over the SSE stream handled by `ImportStore`.

use std::sync::Arc;

use leptos::prelude::*;
use leptos_router::components::A;

use leptos_i18n::I18nContext;

use crate::i18n::{t_display, t_string, use_i18n, Locale};
use crate::state::{ImportStore, ToastStore};

/// True when the app runs inside the Tauri desktop shell.
pub fn is_desktop() -> bool {
    web_sys::window().is_some_and(|w| {
        js_sys::Reflect::has(&w.into(), &js_sys::JsString::from("__TAURI_INTERNALS__").into())
            .unwrap_or(false)
    })
}

/// Opens the native folder dialog and starts the import job.
pub fn pick_and_start_import(
    imports: Arc<ImportStore>,
    toasts: Arc<ToastStore>,
    i18n: I18nContext<Locale>,
) {
    wasm_bindgen_futures::spawn_local(async move {
        // Cancelled dialog resolves to null — nothing to import.
        let Some(path) = tauri_pick_folder().await else {
            return;
        };
        match imports.start(&path).await {
            Ok(job) => {
                toasts.info(t_string!(
                    i18n,
                    import_started,
                    path = job.source_path.clone().unwrap_or_else(|| path.clone())
                ));
            }
            Err(err) => toasts.error(err.localize(i18n)),
        }
    });
}

#[wasm_bindgen::prelude::wasm_bindgen(module = "/tauri-ipc.js")]
extern "C" {
    #[wasm_bindgen(js_name = audifyPickFolder)]
    fn audify_pick_folder() -> js_sys::Promise;

    #[wasm_bindgen(js_name = audifyPickImage)]
    fn audify_pick_image() -> js_sys::Promise;
}

async fn tauri_pick_folder() -> Option<String> {
    if !is_desktop() {
        return None;
    }
    let promise = audify_pick_folder();
    let value = wasm_bindgen_futures::JsFuture::from(promise).await.ok()?;
    let text = value.as_string()?.to_string();
    if text.is_empty() { None } else { Some(text) }
}

/// Открыть native-диалог выбора папки (`None` — отмена или не-desktop).
/// Используется и импортом, и выбором папки библиотеки (план §8).
pub async fn pick_folder_dialog() -> Option<String> {
    tauri_pick_folder().await
}

/// Opens the native image file dialog and returns the picked path (`None` when
/// cancelled or not running in the desktop shell).
pub async fn pick_image() -> Option<String> {
    if !is_desktop() {
        return None;
    }
    let promise = audify_pick_image();
    let value = wasm_bindgen_futures::JsFuture::from(promise).await.ok()?;
    let text = value.as_string()?.to_string();
    if text.is_empty() { None } else { Some(text) }
}

/// The progress card: percent, counters and a cancel button. Pinned to the job
/// started from this session — it appears immediately on start and stays
/// visible until the import finishes (then hides a few seconds later).
#[component]
pub fn ImportProgress(imports: Arc<ImportStore>) -> impl IntoView {
    let i18n = use_i18n();
    let panel = imports.panel();
    // Identification state, shown under the finished-import line (plan §11.5).
    let metadata = crate::app::stores().metadata;
    let metadata_status = metadata.status();

    view! {
        {move || panel.get().map(|job| {
            let total = job.total.max(1);
            let percent = (job.processed as f64 / total as f64 * 100.0).round() as i64;
            let active = job.is_active();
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
                        {active.then(|| view! {
                            <div class="h-4 w-4 shrink-0 animate-spin rounded-full border-2 border-line border-t-primary"></div>
                        })}
                        {(!active).then(|| view! {
                            <svg class="h-4 w-4 shrink-0 text-primary" viewBox="0 0 24 24" fill="none"
                                 stroke="currentColor" stroke-width="2" aria-hidden="true">
                                <path d="M5 13l4 4L19 7"/>
                            </svg>
                        })}
                        <p class="truncate text-sm font-medium text-ink">
                            {move || {
                                if active {
                                    job.source_path.clone().unwrap_or_else(|| {
                                        t_string!(i18n, import_title).to_string()
                                    })
                                } else {
                                    t_string!(i18n, import_done).to_string()
                                }
                            }}
                        </p>
                        {active.then(|| view! {
                            <button
                                class="ml-auto shrink-0 text-sm font-medium text-danger hover:underline"
                                on:click=move |_| cancel()
                            >
                                {move || t_display!(i18n, common_cancel).to_string()}
                            </button>
                        })}
                    </div>
                    <div class="h-2 overflow-hidden rounded-full bg-surface-alt">
                        <div class="h-full rounded-full bg-primary transition-all" style=format!("width: {percent}%")></div>
                    </div>
                    <div class="mt-2 flex justify-between text-xs text-ink-muted">
                        <span>{format!("{} / {}", job.processed, job.total)}</span>
                        <span>
                            {t_string!(
                                i18n,
                                import_stats,
                                imported = job.imported,
                                skipped = job.skipped,
                                failed = job.failed
                            )}
                        </span>
                    </div>
                    {job.current_file.as_ref().map(|file| view! {
                        <p class="mt-1 truncate text-xs text-ink-faint" title=file.clone()>{file.clone()}</p>
                    })}
                    {(!active).then(|| view! {
                        // Plan §11.5: after the import finishes, tell the user
                        // whether identification will run or needs to be enabled.
                        {move || match metadata_status.get() {
                            Some(s) if s.enabled && s.disabled_reason.is_none() => view! {
                                <p class="mt-1 text-xs text-ink-muted">{move || t_display!(i18n, import_detecting_metadata).to_string()}</p>
                            }
                            .into_any(),
                            _ => view! {
                                <p class="mt-1 text-xs text-ink-muted">
                                    {move || t_display!(i18n, import_enable_metadata_prefix).to_string()}
                                    <A href="/settings" attr:class="text-accent hover:underline">
                                        {move || t_display!(i18n, import_settings_link).to_string()}
                                    </A>
                                </p>
                            }
                            .into_any(),
                        }}
                    })}
                </div>
            }
        })}
    }
}
