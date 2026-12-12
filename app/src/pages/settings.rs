//! `/settings` — the app settings page (plan §11.2): the interface style
//! section, the library folder section (план `doc/library-folder-plan.md` §8.1),
//! the metadata identification section plus a pointer to the analysis state.

use std::sync::Arc;

use leptos::prelude::*;

use crate::components::library_settings::LibrarySettingsSection;
use crate::components::metadata::MetadataSection;
use crate::state::{AnalysisStore, LibraryStore, MetadataStore, StyleStore, ToastStore, UiStyle};

#[component]
pub fn SettingsPage(
    toasts: Arc<ToastStore>,
    metadata: Arc<MetadataStore>,
    library: Arc<LibraryStore>,
    style: Arc<StyleStore>,
    #[allow(unused_variables)] analysis: Arc<AnalysisStore>,
) -> impl IntoView {
    view! {
        <div class="mx-auto max-w-3xl">
            <h1 class="mb-6 text-3xl font-bold text-ink">"Настройки"</h1>

            <div class="flex flex-col gap-6">
                <StyleSection style=style />
                <LibrarySettingsSection library=library.clone() toasts=toasts.clone() />
                <MetadataSection metadata=metadata toasts=toasts />
            </div>
        </div>
    }
}

// ---------------------------------------------------------------------------
// Секция «Стиль интерфейса»
// ---------------------------------------------------------------------------

/// Описание варианта стиля: заголовок и подпись под ним.
const STYLE_OPTIONS: [(UiStyle, &str); 2] = [
    (UiStyle::Standard, "Янтарные акценты, привычная палитра"),
    (UiStyle::Neutral, "Приглушённые серые тона вместо янтарного"),
];

#[component]
fn StyleSection(style: Arc<StyleStore>) -> impl IntoView {
    let current = style.style();

    let option = move |value: UiStyle, description: &'static str| {
        let style = style.clone();
        let selected = move || current.get() == value;
        view! {
            <button
                class=move || {
                    if selected() {
                        "rounded-xl border px-4 py-3 text-left transition-colors border-primary bg-primary/10"
                    } else {
                        "rounded-xl border px-4 py-3 text-left transition-colors border-line hover:bg-surface-alt"
                    }
                }
                aria-pressed=selected
                on:click=move |_| style.set(value)
            >
                <span class="flex items-center gap-2 text-sm font-medium text-ink">
                    {value.label()}
                    {move || selected().then(|| view! {
                        <svg class="h-4 w-4 text-primary" viewBox="0 0 24 24" fill="none"
                             stroke="currentColor" stroke-width="2.5" aria-hidden="true">
                            <path d="M4 12.5 9.5 18 20 6.5" stroke-linecap="round" stroke-linejoin="round"/>
                        </svg>
                    })}
                </span>
                <span class="mt-0.5 block text-xs text-ink-muted">{description}</span>
            </button>
        }
    };

    view! {
        <div class="rounded-2xl border border-line bg-surface p-5">
            <h2 class="text-base font-semibold text-ink">"Стиль интерфейса"</h2>
            <p class="mt-1 text-sm text-ink-muted">
                "Действует и в светлой, и в тёмной теме."
            </p>
            <div class="mt-3 grid gap-2 sm:grid-cols-2">
                {STYLE_OPTIONS
                    .into_iter()
                    .map(|(value, description)| option(value, description))
                    .collect_view()}
            </div>
        </div>
    }
}
