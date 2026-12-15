//! Full-size image viewer shared by the album gallery and the main cover.
//! The `src` URL is only mounted while the lightbox is open, so the browser
//! fetches the original file on demand — never on page load.

use leptos::prelude::*;

use crate::i18n::{t_string, use_i18n};

/// Full-screen image overlay: closes on backdrop click or the ✕ button.
#[component]
pub fn Lightbox(src: String, alt: String, on_close: Callback<()>) -> impl IntoView {
    let i18n = use_i18n();
    view! {
        <div
            class="fade-in fixed inset-0 z-[60] flex items-center justify-center bg-black/70 p-4"
            on:click=move |_| on_close.run(())
        >
            <div class="relative max-h-full" on:click=move |e| e.stop_propagation()>
                <img
                    src=src
                    alt=alt
                    class="max-h-[85vh] max-w-[90vw] rounded-xl object-contain shadow-panel"
                />
                <button
                    class="absolute -top-3 -right-3 flex h-8 w-8 items-center justify-center rounded-full border border-line bg-surface text-ink shadow-panel transition-colors hover:bg-surface-alt"
                    title=move || t_string!(i18n, common_close).to_string()
                    aria-label=move || t_string!(i18n, common_close).to_string()
                    on:click=move |_| on_close.run(())
                >
                    <svg class="h-4 w-4" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                         stroke-width="2" stroke-linecap="round" aria-hidden="true">
                        <path d="M6 6l12 12M18 6L6 18"/>
                    </svg>
                </button>
            </div>
        </div>
    }
}
