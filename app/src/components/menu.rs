//! Kebab ("⋯") actions menu: a round button next to the Play button that opens a
//! small dropdown with the page actions. Destructive actions are guarded by an
//! in-app confirmation dialog — the native `window.confirm` is unreliable in the
//! Tauri webview, so the app never uses it.

use std::sync::Arc;

use leptos::prelude::*;

use crate::components::icons::IconTrash;

#[component]
pub fn ActionsMenu(
    confirm_message: String,
    on_delete: Arc<dyn Fn() + Send + Sync>,
) -> impl IntoView {
    let (open, set_open) = signal(false);
    let (confirming, set_confirming) = signal(false);

    view! {
        <div class="relative inline-block">
            <button
                class="inline-flex h-10 w-10 items-center justify-center rounded-full border border-line text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                title="Другие действия"
                aria-label="Другие действия"
                on:click=move |e| {
                    e.stop_propagation();
                    set_open.update(|open| *open = !*open);
                }
            >
                <svg class="h-5 w-5" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                    <circle cx="5" cy="12" r="1.8"/>
                    <circle cx="12" cy="12" r="1.8"/>
                    <circle cx="19" cy="12" r="1.8"/>
                </svg>
            </button>
            {move || {
                if !open.get() {
                    return Option::<AnyView>::None;
                }
                Some(view! {
                    <>
                        // A transparent backdrop: any click outside closes the menu.
                        <div class="fixed inset-0 z-40" on:click=move |_| set_open.set(false)></div>
                        <div class="fade-in absolute right-0 top-full z-50 mt-2 w-44 overflow-hidden rounded-xl border border-line bg-surface py-1 shadow-panel">
                            <button
                                class="flex w-full items-center gap-2 px-3 py-2 text-left text-sm text-danger transition-colors hover:bg-danger-bg"
                                on:click=move |_| {
                                    set_open.set(false);
                                    set_confirming.set(true);
                                }
                            >
                                <IconTrash class="h-4 w-4"/>
                                "Удалить"
                            </button>
                        </div>
                    </>
                }
                .into_any())
            }}
            {move || {
                let on_delete = on_delete.clone();
                if !confirming.get() {
                    return Option::<AnyView>::None;
                }
                let message = confirm_message.clone();
                Some(view! {
                    // Confirmation overlay: the delete only runs after an explicit click.
                    <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4"
                         on:click=move |_| set_confirming.set(false)>
                        <div
                            class="fade-in w-full max-w-sm rounded-2xl border border-line bg-surface p-5 shadow-panel"
                            on:click=move |e| e.stop_propagation()
                        >
                            <p class="text-base font-semibold text-ink">"Удалить?"</p>
                            <p class="mt-2 text-sm text-ink-muted">{message}</p>
                            <div class="mt-5 flex justify-end gap-2">
                                <button
                                    class="rounded-lg border border-line px-4 py-2 text-sm text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                                    on:click=move |_| set_confirming.set(false)
                                >
                                    "Отмена"
                                </button>
                                <button
                                    class="inline-flex items-center gap-1.5 rounded-lg bg-danger px-4 py-2 text-sm font-medium text-white transition-colors hover:opacity-90"
                                    on:click=move |_| {
                                        set_confirming.set(false);
                                        on_delete();
                                    }
                                >
                                    <IconTrash class="h-4 w-4"/>
                                    "Удалить"
                                </button>
                            </div>
                        </div>
                    </div>
                }
                .into_any())
            }}
        </div>
    }
}
