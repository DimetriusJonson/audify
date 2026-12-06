//! Small shared UI pieces: buttons, spinner, empty state.

use std::sync::Arc;

use leptos::prelude::*;

#[component]
pub fn IconButton(
    label: &'static str,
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

#[component]
pub fn Spinner() -> impl IntoView {
    view! {
        <div class="flex items-center justify-center py-16">
            <div class="h-8 w-8 animate-spin rounded-full border-4 border-line border-t-primary"></div>
        </div>
    }
}

#[component]
pub fn EmptyState(
    title: &'static str,
    #[prop(optional)] hint: &'static str,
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
            <p class="text-lg font-medium text-ink">{title}</p>
            <p class="max-w-md text-sm text-ink-muted">{hint}</p>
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
