//! Covers: an image with an initials placeholder fallback and the hover Play overlay.

use std::sync::Arc;

use leptos::prelude::*;

use crate::api::{cover_full_url, cover_url};
use crate::components::lightbox::Lightbox;
use crate::i18n::{t_string, use_i18n};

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

/// Which cover resolution to request. `Preview` is the small derivative served
/// by default; `Full` is the original (the fullscreen player's big cover).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum CoverSize {
    #[default]
    Preview,
    Full,
}

/// Appends the cache-busting suffix to a cover URL: `?v=` when the URL has no
/// query yet, `&v=` when it already carries one (`?size=full`). A nonce > 0
/// (the in-session upload signal) wins over the stored cover key.
fn with_cache_bust(url: &str, nonce: i64, cover_key: Option<&str>) -> String {
    let sep = if url.contains('?') { "&" } else { "?" };
    if nonce > 0 {
        format!("{url}{sep}v={nonce}")
    } else if let Some(key) = cover_key.filter(|key| !key.is_empty()) {
        format!("{url}{sep}v={key}")
    } else {
        url.to_string()
    }
}

/// A square cover. `kind` is `artist|album|playlist|track`; a missing cover (404) leaves
/// the initials placeholder visible. `on_play` shows the centred Play button on
/// hover and fires with it; `playing` (for the toggle buttons in track tables)
/// swaps the icon to Pause while the track plays. `zoomable` turns the cover
/// into a click target that opens a lightbox with the full-size original.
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
    #[prop(optional)] zoomable: bool,
    #[prop(optional)] size: CoverSize,
    #[prop(optional)] playing: Option<Signal<bool>>,
    /// The centred Play/Pause button without the filled accent background —
    /// just the icon over the cover (track tables).
    #[prop(optional)] play_plain: bool,
) -> impl IntoView {
    let i18n = use_i18n();
    let hue = hue_of(&name);
    let initials = initials_of(&name);
    let wrapper_class = format!(
        "cover-host relative aspect-square shrink-0 overflow-hidden rounded-xl border border-line bg-surface-alt {} {}",
        if zoomable { "cursor-zoom-in" } else { "" },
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
    // still bring the image back. The image and the lightbox each build their
    // own URL, so each gets its own copy of the cache-busting key.
    let (failed, set_failed) = signal(false);
    let image_key = cover_key.clone();
    let image = view! {
        <img
            src=move || {
                let url = match size {
                    CoverSize::Full => cover_full_url(kind, id),
                    CoverSize::Preview => cover_url(kind, id),
                };
                let nonce = cover_v.map(|v| v.get()).unwrap_or(0);
                with_cache_bust(&url, nonce, image_key.as_deref())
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

    let play_btn_class = if play_plain {
        "flex h-12 w-12 items-center justify-center text-white drop-shadow-[0_1px_6px_rgba(0,0,0,0.9)] transition-transform hover:scale-105"
    } else {
        "flex h-12 w-12 items-center justify-center rounded-full bg-primary text-primary-ink shadow-panel transition-transform hover:scale-105"
    };
    let play = on_play.map(|on_play| {
        view! {
            <div class="cover-overlay">
                <button
                    class=play_btn_class
                    aria-label=move || {
                        if playing.map(|p| p.get()).unwrap_or(false) {
                            t_string!(i18n, common_pause).to_string()
                        } else {
                            t_string!(i18n, common_play).to_string()
                        }
                    }
                    on:click=move |e| {
                        e.stop_propagation();
                        on_play();
                    }
                >
                    {move || {
                        if playing.map(|p| p.get()).unwrap_or(false) {
                            view! {
                                <svg class="h-6 w-6" viewBox="0 0 24 24" fill="currentColor">
                                    <path d="M7 5h3.6v14H7zM13.4 5H17v14h-3.6z"/>
                                </svg>
                            }
                        } else {
                            view! {
                                <svg class="h-6 w-6" viewBox="0 0 24 24" fill="currentColor">
                                    <path d="M8 5.5v13l11-6.5z"/>
                                </svg>
                            }
                        }
                    }}
                </button>
            </div>
        }
    });

    // Zoomable covers open the lightbox on click — but never when the cover
    // image itself failed (the placeholder would only lead to a 404).
    let (zoomed, set_zoomed) = signal(false);
    let on_cover_click = move |_| {
        if zoomable && !failed.get() {
            set_zoomed.set(true);
        }
    };

    // The lightbox is a sibling of the cover (not a child): the cover host has
    // `overflow-hidden`, which could clip a `fixed` overlay in some browsers.
    // As a sibling it is always positioned against the viewport.
    view! {
        <>
            <div class=wrapper_class on:click=on_cover_click>
                {placeholder}
                {image}
                {play}
            </div>
            {move || (zoomable && zoomed.get()).then(|| {
                // The lightbox mounts only while open, so the browser fetches
                // the original on demand. The same cache-busting nonce as the
                // preview keeps a freshly uploaded original from being served
                // from the browser cache.
                let src = with_cache_bust(
                    &cover_full_url(kind, id),
                    cover_v.map(|v| v.get()).unwrap_or(0),
                    cover_key.as_deref(),
                );
                view! {
                    <Lightbox src=src alt=name.clone() on_close=Callback::new(move |_| set_zoomed.set(false)) />
                }
            })}
        </>
    }
}
