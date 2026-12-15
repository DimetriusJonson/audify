//! Description with a "Развернуть" toggle after three lines.

use leptos::prelude::*;

use crate::i18n::{t_string, use_i18n};

#[component]
pub fn DescriptionClamp(text: String) -> impl IntoView {
    let i18n = use_i18n();
    let expanded = text.chars().count() > 180;
    let (open, set_open) = signal(false);
    let body = text.clone();

    let button = move || {
        view! {
            <button
                class="mt-1 text-sm font-medium text-primary hover:text-primary-hover"
                on:click=move |_| set_open.update(|v| *v = !*v)
            >
                {move || if open.get() { t_string!(i18n, common_collapse) } else { t_string!(i18n, common_expand) }}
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
