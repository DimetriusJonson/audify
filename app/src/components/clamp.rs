//! Description with a "Развернуть" toggle after three lines.

use leptos::prelude::*;

#[component]
pub fn DescriptionClamp(text: String) -> impl IntoView {
    let expanded = text.chars().count() > 180;
    let (open, set_open) = signal(false);
    let body = text.clone();

    let button = move || {
        view! {
            <button
                class="mt-1 text-sm font-medium text-primary hover:text-primary-hover"
                on:click=move |_| set_open.update(|v| *v = !*v)
            >
                {move || if open.get() { "Свернуть" } else { "Развернуть" }}
            </button>
        }
    };

    view! {
        <div class="max-w-2xl text-sm text-ink-muted">
            <p class=move || if open.get() || !expanded { "" } else { "clamp-3" }>
                {body}
            </p>
            {if expanded { Some(button()) } else { None }}
        </div>
    }
}
