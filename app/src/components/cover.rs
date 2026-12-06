//! Covers: an image with an initials placeholder fallback and the hover Play overlay.

use std::sync::Arc;

use leptos::prelude::*;
use wasm_bindgen::JsCast;

use crate::api::cover_url;

/// Deterministic hue from a name, so the same placeholder colour comes back every
/// time without storing anything.
fn hue_of(name: &str) -> u32 {
    let mut hash: u32 = 2166136261;
    for b in name.as_bytes() {
        hash ^= *b as u32;
        hash = hash.wrapping_mul(16777619);
    }
    hash % 360
}

fn initials_of(name: &str) -> String {
    name.split_whitespace()
        .filter(|w| !w.is_empty())
        .take(2)
        .map(|w| w.chars().next().unwrap_or(' ').to_uppercase().collect::<String>())
        .collect()
}

/// A square cover. `kind` is `artist|album|playlist`; a missing cover (404) leaves
/// the initials placeholder visible. `on_play` shows the centred Play button on
/// hover and fires with it.
#[component]
pub fn Cover(
    kind: &'static str,
    id: i64,
    name: String,
    #[prop(optional)] class: Option<&'static str>,
    #[prop(optional)] on_play: Option<Arc<dyn Fn() + Send + Sync>>,
) -> impl IntoView {
    let hue = hue_of(&name);
    let initials = initials_of(&name);
    let wrapper_class = format!(
        "cover-host relative aspect-square shrink-0 overflow-hidden rounded-xl border border-line bg-surface-alt {}",
        class.unwrap_or("")
    );

    let placeholder = view! {
        <div
            class="absolute inset-0 flex items-center justify-center text-2xl font-semibold text-white"
            style=format!(
                "background: linear-gradient(135deg, hsl({hue} 45% 38%), hsl({} 55% 24%))",
                (hue + 40) % 360
            )
        >
            {initials}
        </div>
    };

    let image = view! {
        <img
            src=cover_url(kind, id)
            alt=name.clone()
            loading="lazy"
            class="absolute inset-0 h-full w-full object-cover"
            on:error=move |e: web_sys::ErrorEvent| {
                // A failed image must not cover the placeholder: detach it.
                if let Some(target) = e.target()
                    && let Ok(img) = target.dyn_into::<web_sys::HtmlElement>()
                    && let Some(parent) = img.parent_node()
                {
                    let _ = parent.remove_child(&img);
                }
            }
        />
    };

    let play = on_play.map(|on_play| {
        view! {
            <div class="cover-overlay">
                <button
                    class="flex h-12 w-12 items-center justify-center rounded-full bg-primary text-primary-ink shadow-panel transition-transform hover:scale-105"
                    aria-label="Играть"
                    on:click=move |e| {
                        e.stop_propagation();
                        on_play();
                    }
                >
                    <svg class="h-6 w-6" viewBox="0 0 24 24" fill="currentColor">
                        <path d="M8 5.5v13l11-6.5z"/>
                    </svg>
                </button>
            </div>
        }
    });

    view! {
        <div class=wrapper_class>
            {placeholder}
            {image}
            {play}
        </div>
    }
}
