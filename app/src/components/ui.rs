//! Small shared UI pieces: buttons, spinner, empty state.

use std::sync::Arc;

use leptos::prelude::*;

use crate::i18n::{t_display, t_string, use_i18n};

#[component]
pub fn IconButton(
    label: impl Fn() -> String + Send + Sync + 'static + Copy,
    on_click: Arc<dyn Fn() + Send + Sync>,
    children: Children,
) -> impl IntoView {
    view! {
        <button
            class="inline-flex h-9 w-9 items-center justify-center rounded-full text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
            title=label
            aria-label=label
            on:click=move |_| on_click()
        >
            {children()}
        </button>
    }
}

/// "Назад" button for the pages: steps back through the browser history. In-app
/// navigations push history entries, so one click returns to the previous page.
#[component]
pub fn BackButton() -> impl IntoView {
    let i18n = use_i18n();
    let on_click = move |_| {
        if let Some(window) = web_sys::window()
            && let Ok(history) = window.history()
        {
            let _ = history.back();
        }
    };
    view! {
        <button
            class="mb-4 inline-flex items-center gap-1.5 rounded-lg border border-line px-3 py-1.5 text-sm font-medium text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
            aria-label=move || t_string!(i18n, common_back).to_string()
            on:click=on_click
        >
            <svg class="h-4 w-4" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                 stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M19 12H5"/>
                <path d="M12 19l-7-7 7-7"/>
            </svg>
            {move || t_display!(i18n, common_back).to_string()}
        </button>
    }
}

#[component]
pub fn Spinner() -> impl IntoView {
    view! {
        <div class="flex items-center justify-center py-16">
            <div class="h-8 w-8 animate-spin rounded-full border-4 border-line border-t-primary"></div>
        </div>
    }
}

/// Centered empty-state block. `title`/`hint` are label callbacks so callers
/// can feed them localized (reactive) content.
#[component]
pub fn EmptyState(
    title: impl Fn() -> String + Copy + Send + Sync + 'static,
    #[prop(optional)] hint: Option<impl Fn() -> String + Copy + Send + Sync + 'static>,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    view! {
        <div class="flex flex-col items-center justify-center gap-4 py-24 text-center">
            <div class="flex h-16 w-16 items-center justify-center rounded-2xl bg-surface-alt text-ink-muted">
                <svg class="h-8 w-8" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                     stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
                    <path d="M9 18V5l12-2v13"/>
                    <circle cx="6" cy="18" r="3"/>
                    <circle cx="18" cy="16" r="3"/>
                </svg>
            </div>
            <p class="text-lg font-medium text-ink">{move || title()}</p>
            {hint.map(|h| view! { <p class="max-w-md text-sm text-ink-muted">{move || h()}</p> })}
            {children.map(|c| view! { <div class="mt-2">{c()}</div> })}
        </div>
    }
}

#[component]
pub fn SectionTitle(children: Children) -> impl IntoView {
    view! {
        <h2 class="mb-4 text-xl font-semibold text-ink">{children()}</h2>
    }
}