//! Covers: an image with an initials placeholder fallback and the hover Play overlay.

use std::sync::Arc;

use leptos::prelude::*;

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
///
/// Cache busting: the `<img>` src carries a `?v=` suffix — the in-session upload
/// nonce `cover_v` when set (the picked image is not in the page data yet),
/// otherwise the server-provided `cover_key` (the stored cover path), which
/// changes whenever the cover is replaced. A changed URL is always refetched,
/// even when an older response is still fresh in the browser cache.
#[component]
pub fn Cover(
    kind: &'static str,
    id: i64,
    name: String,
    #[prop(optional)] class: Option<&'static str>,
    #[prop(optional)] on_play: Option<Arc<dyn Fn() + Send + Sync>>,
    #[prop(optional)] cover_v: Option<RwSignal<i64>>,
    #[prop(optional)] cover_key: Option<String>,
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

    // A failed cover stays in the DOM but hidden: the placeholder underneath
    // shows through, and a later src change (a freshly uploaded cover) can
    // still bring the image back.
    let (failed, set_failed) = signal(false);
    let image = view! {
        <img
            src=move || {
                let url = cover_url(kind, id);
                let nonce = cover_v.map(|v| v.get()).unwrap_or(0);
                if nonce > 0 {
                    format!("{url}?v={nonce}")
                } else if let Some(key) = cover_key.as_deref().filter(|key| !key.is_empty()) {
                    format!("{url}?v={key}")
                } else {
                    url
                }
            }
            alt=name.clone()
            loading="lazy"
            class=move || {
                let base = "absolute inset-0 h-full w-full object-cover";
                if failed.get() {
                    format!("{base} invisible")
                } else {
                    base.to_string()
                }
            }
            on:load=move |_| set_failed.set(false)
            on:error=move |_| set_failed.set(true)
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
