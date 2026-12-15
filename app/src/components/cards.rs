//! Horizontal-scroll card shelves used on the home page and detail pages.

use std::sync::Arc;

use gloo_storage::Storage as _;
use leptos::prelude::*;
use leptos_router::components::A;
use send_wrapper::SendWrapper;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

use crate::api::{self, AlbumWithArtist, ArtistWithCounts, PlaylistSummary};
use crate::components::cover::Cover;
use crate::components::icons::{IconPause, IconPlay};
use crate::i18n::{t_string, use_i18n};
use crate::state::{PlayerState, QueueSource};

/// What a card's Play button loads when pressed: the collection's first track.
#[derive(Clone, Copy)]
enum CardQueue {
    Artist(i64),
    Album(i64),
    Playlist(i64),
}

/// The centred Play/Pause button on a card: visible only while the card is
/// hovered, or while its own collection is on the decks — then it shows Pause
/// and stops pulsing; pressing it toggles playback. Otherwise it fetches the
/// collection's tracks, starts the first one — which opens the player panel —
/// and attributes playlist queues. While hidden it takes no clicks, so the
/// cover link underneath stays clickable.
#[component]
fn CardPlayButton(player: Arc<PlayerState>, queue: CardQueue) -> impl IntoView {
    let i18n = use_i18n();
    let is_playing = player.is_playing();
    let context_source = player.context_source();

    // Is this card's collection the one currently loaded? Shared as an Arc so
    // every reactive closure below can hold its own owned, 'static handle.
    //
    // CODE_REVIEW №28: the queue is identified by its context source, never by
    // the current track alone — during *any* track of an artist every album
    // card used to light up and show Pause, and clicking one paused a foreign
    // queue instead of playing this album.
    let is_on_decks: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || match queue {
        CardQueue::Artist(artist_id) => context_source.get() == QueueSource::Artist(artist_id),
        CardQueue::Album(album_id) => context_source.get() == QueueSource::Album(album_id),
        CardQueue::Playlist(playlist_id) => {
            context_source.get() == QueueSource::Playlist(playlist_id)
        }
    });

    let on_click = {
        let is_on_decks = Arc::clone(&is_on_decks);
        move |e: web_sys::MouseEvent| {
            // The card is a link: the button must not navigate away.
            e.stop_propagation();
            e.prevent_default();
            if is_on_decks() {
                player.toggle_play();
                return;
            }
            let player = player.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let loaded = match queue {
                    CardQueue::Artist(id) => {
                        api::get_artist(id).await.ok().map(|d| (d.tracks, QueueSource::Artist(id)))
                    }
                    CardQueue::Album(id) => {
                        api::get_album(id).await.ok().map(|d| (d.tracks, QueueSource::Album(id)))
                    }
                    CardQueue::Playlist(id) => api::get_playlist(id)
                        .await
                        .ok()
                        .map(|d| (d.tracks, QueueSource::Playlist(id))),
                };
                if let Some((tracks, source)) = loaded {
                    player.play_context(tracks, 0, true, source);
                }
            });
        }
    };

    let decks_for_class = Arc::clone(&is_on_decks);
    let decks_for_label = Arc::clone(&is_on_decks);
    let decks_for_icon = Arc::clone(&is_on_decks);

    view! {
        <button
            class=move || {
                let on_decks = decks_for_class();
                let playing = on_decks && is_playing.get();
                format!(
                    "absolute left-1/2 top-1/2 flex h-11 w-11 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full bg-primary text-primary-ink shadow-lg transition-all hover:scale-105 {}{}",
                    // Visible on hover or while this card's collection is on the
                    // decks (then the Pause state must stay visible). While
                    // hidden the button must not eat clicks meant for the cover.
                    if on_decks {
                        ""
                    } else {
                        "opacity-0 pointer-events-none group-hover:opacity-100 group-hover:pointer-events-auto"
                    },
                    if playing { "" } else { " play-pulse" },
                )
            }
            aria-label=move || {
                if decks_for_label() && is_playing.get() {
                    t_string!(i18n, common_pause)
                } else {
                    t_string!(i18n, common_play)
                }
            }
            on:click=on_click
        >
            {move || {
                if decks_for_icon() && is_playing.get() {
                    view! { <IconPause class="h-5 w-5" /> }.into_any()
                } else {
                    view! { <IconPlay class="h-5 w-5" /> }.into_any()
                }
            }}
        </button>
    }
}

/// Fixed height of the text block under a card's cover, so every card on a
/// shelf — album, artist, playlist — ends up exactly the same size regardless
/// of how many metadata lines it has.
const CARD_TEXT_H: &str = "h-14";

#[component]
pub fn AlbumCard(album: AlbumWithArtist, player: Arc<PlayerState>) -> impl IntoView {
    let title = album.title.clone();
    let title_cover = album.title.clone();
    view! {
        <div class="group w-44 shrink-0 snap-start">
            <div class="relative">
                <A href=format!("/albums/{}", album.id) attr:class="block group">
                    <Cover
                        kind="album"
                        id=album.id
                        name=title_cover
                        class="w-full"
                    />
                </A>
                <CardPlayButton player=player queue=CardQueue::Album(album.id) />
            </div>
            <div class={format!("mt-2 overflow-hidden {}", CARD_TEXT_H)}>
                <A href=format!("/albums/{}", album.id) attr:class="block truncate text-sm font-medium text-ink hover:text-primary">
                    {title}
                </A>
                <A href=format!("/artists/{}", album.artist_id) attr:class="block truncate text-xs text-ink-muted hover:text-primary">
                    {album.artist_name.clone()}
                </A>
                {album.year.map(|year| view! { <span class="block truncate text-xs text-ink-faint">{year.to_string()}</span> })}
            </div>
        </div>
    }
}

#[component]
pub fn ArtistCard(artist: ArtistWithCounts, player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    view! {
        <A href=format!("/artists/{}", artist.id) attr:class="group w-44 shrink-0 snap-start text-center">
            <div class="relative">
                <Cover
                    kind="artist"
                    id=artist.id
                    name=artist.name.clone()
                    class="w-full rounded-full"
                />
                <CardPlayButton player=player queue=CardQueue::Artist(artist.id) />
            </div>
            <div class={format!("mt-2 overflow-hidden {}", CARD_TEXT_H)}>
                <span class="block truncate text-sm font-medium text-ink hover:text-primary">
                    {artist.name.clone()}
                </span>
                <span class="block truncate text-xs text-ink-muted">
                    {move || crate::count_tracks(artist.track_count as usize, i18n)}
                </span>
            </div>
        </A>
    }
}

#[component]
pub fn PlaylistCard(playlist: PlaylistSummary, player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    view! {
        <A href=format!("/playlists/{}", playlist.id) attr:class="group w-44 shrink-0 snap-start">
            <div class="relative">
                <Cover
                    kind="playlist"
                    id=playlist.id
                    name=playlist.title.clone()
                    class="w-full"
                />
                <CardPlayButton player=player queue=CardQueue::Playlist(playlist.id) />
            </div>
            <div class={format!("mt-2 overflow-hidden {}", CARD_TEXT_H)}>
                <span class="block truncate text-sm font-medium text-ink hover:text-primary">
                    {playlist.title.clone()}
                </span>
                <span class="block text-xs text-ink-muted">
                    {move || crate::count_tracks(playlist.track_count as usize, i18n)}
                </span>
            </div>
        </A>
    }
}

#[component]
pub fn CardShelf(
    children: Children,
    /// Lay cards out in wrapped rows instead of a horizontal scroller.
    #[prop(optional)]
    wrap: bool,
    /// Ref of the card container, for callers that measure its width.
    #[prop(optional)]
    shelf_ref: Option<NodeRef<leptos::html::Div>>,
) -> impl IntoView {
    let shelf_ref = shelf_ref.unwrap_or_default();
    let class = if wrap {
        "flex flex-wrap gap-4"
    } else {
        "-mx-1 flex snap-x gap-4 overflow-x-auto px-1 pb-2"
    };
    view! {
        <div class=class node_ref=shelf_ref>
            {children()}
        </div>
    }
}

/// Wraps a section: title + shelf.
#[component]
pub fn Section(
    title: impl Fn() -> String + Copy + Send + Sync + 'static,
    /// Turns the section title into a link (rendered before `href`).
    #[prop(optional)]
    title_href: Option<&'static str>,
    /// Fits the title row to this many `w-44` cards + `gap-4` gaps, so the
    /// right-hand controls sit exactly above the last card's right edge
    /// instead of floating past the end of the card grid.
    #[prop(optional)]
    fit_cards: Option<Signal<usize>>,
    /// Ref of the shelf's card container, for callers that measure its width.
    #[prop(optional)]
    shelf_ref: Option<NodeRef<leptos::html::Div>>,
    children: Children,
) -> impl IntoView {
    let shelf_ref = shelf_ref.unwrap_or_default();
    let header_style = move || match fit_cards {
        Some(cards) => {
            let n = cards.get();
            if n > 0 {
                let width = n as f64 * CARD_W_PX + (n as f64 - 1.0) * SHELF_GAP_PX;
                format!("max-width: {width:.0}px")
            } else {
                String::new()
            }
        }
        _ => String::new(),
    };
    view! {
        <section>
            <div class="mb-3 flex items-center justify-between" style=header_style>
                <h2 class="text-xl font-semibold text-ink">
                    {title_href.map(|href| view! {
                        <A href=href attr:class="transition-colors hover:text-primary hover:underline">
                            {move || title()}
                        </A>
                    })}
                </h2>
            </div>
            <CardShelf shelf_ref=shelf_ref>{children()}</CardShelf>
        </section>
    }
}

/// Gap between cards (`gap-4`), in CSS pixels.
const SHELF_GAP_PX: f64 = 16.0;

/// Width of one card (`w-44`), in CSS pixels.
const CARD_W_PX: f64 = 176.0;

/// How many `card_width`-wide cards (plus `gap-4` gaps) fit into `width`
/// pixels — at least one, even on a narrower-than-card shelf.
pub fn cols_for_width(width: f64, card_width: u32) -> usize {
    let cols = ((width + SHELF_GAP_PX) / (card_width as f64 + SHELF_GAP_PX)).floor().max(1.0);
    cols as usize
}

/// Calls `on_width` with the target element's client width right away, on
/// every resize afterwards, and disconnects the observer when the component
/// being built is cleaned up. The observer lives in a slot so `on_cleanup`
/// can reach it (the JS callback stays alive through the observer's own
/// reference).
pub fn observe_width(target: NodeRef<leptos::html::Div>, on_width: impl Fn(f64) + 'static) {
    let on_width = Arc::new(on_width);
    let observer_slot: Arc<std::sync::Mutex<Option<web_sys::ResizeObserver>>> =
        Arc::new(std::sync::Mutex::new(None));
    let slot_for_effect = Arc::clone(&observer_slot);

    Effect::new(move |_| {
        let Some(el) = target.get() else { return };
        // Detach the observer of a previous run first: this effect re-runs
        // whenever the NodeRef's element is replaced, and an orphaned observer
        // would stay alive after the component is cleaned up.
        if let Some(old) = slot_for_effect.lock().unwrap_or_else(|e| e.into_inner()).take() {
            old.disconnect();
        }
        on_width(el.client_width() as f64);
        let cb_on_width = Arc::clone(&on_width);
        // The JS callback captures the element itself, not the NodeRef: a
        // queued resize notification can fire after the component is disposed,
        // and reading a disposed NodeRef signal panics. A detached element
        // measures 0, which every `on_width` caller already ignores.
        let cb_el = el.clone();
        let cb = Closure::wrap(Box::new(move |_entries: js_sys::Array| {
            cb_on_width(cb_el.client_width() as f64);
        }) as Box<dyn FnMut(js_sys::Array)>);
        let Ok(function) = cb.into_js_value().dyn_into::<js_sys::Function>() else {
            return;
        };
        if let Ok(observer) = web_sys::ResizeObserver::new(&function) {
            observer.observe(&el);
            *slot_for_effect.lock().unwrap_or_else(|e| e.into_inner()) = Some(observer);
        }
    });

    let slot_for_cleanup = Arc::clone(&observer_slot);
    on_cleanup(move || {
        if let Some(observer) = slot_for_cleanup.lock().unwrap_or_else(|e| e.into_inner()).take() {
            observer.disconnect();
        }
    });
}

/// A shelf limited to a few rows of cards (2 by default, see `rows`), with
/// "‹" / "›" paging buttons at the right of the title. The page capacity is
/// derived from the shelf's rendered width, so the configured number of rows
/// stays visible at any window width; the arrows page through the remaining
/// cards.
#[component]
pub fn PagedShelf(
    /// Shelf title; `None` hides the title row's text (for pages that render
    /// their own header above the shelf).
    #[prop(optional)]
    title: Option<Arc<dyn Fn() -> String + Send + Sync + 'static>>,
    /// Turns the shelf title into a link to `href` (client-side navigation).
    #[prop(optional)]
    title_href: Option<&'static str>,
    /// Total number of cards on the shelf.
    total: usize,
    /// Builds the card for item `i`; called once per visible card. Wrapped in
    /// a `SendWrapper` because the builders capture the (non-`Sync`) player.
    item: SendWrapper<Arc<dyn Fn(usize) -> AnyView>>,
    /// Width of one card in CSS pixels (`w-44` = 176, `w-36` = 144).
    #[prop(optional)]
    card_width: u32,
    /// Number of card rows kept visible per page.
    #[prop(default = 2)]
    rows: usize,
    /// Remembers the current page across shelf re-creations: when set, the
    /// page is persisted to local storage and restored on mount, so paging
    /// survives navigating to a detail page and back.
    #[prop(optional)]
    storage_key: Option<String>,
    /// Extra content rendered at the left of the header row, next to the
    /// paging arrows (e.g. a page description on a title-less shelf).
    #[prop(optional)]
    children: Option<Children>,
) -> impl IntoView {
    let i18n = use_i18n();
    let card_width = if card_width == 0 { 176 } else { card_width };
    let rows = rows.max(1);
    // Restored page: the shelf is re-created on every navigation, so the page
    // index comes from storage when a key is configured.
    let (page, set_page) = signal(
        storage_key
            .as_deref()
            .and_then(|key| gloo_storage::LocalStorage::get(key).ok())
            .unwrap_or(0),
    );
    // Persist every page change (including the width-measurement clamping).
    if let Some(key) = storage_key.clone() {
        Effect::new(move |_| {
            let _ = gloo_storage::LocalStorage::set(&key, page.get());
        });
    }
    // Provisional until the first measurement below corrects it.
    let (per_page, set_per_page) = signal(10usize);
    // Rendered width of the card grid (full columns only): the title row is
    // capped to it so the paging arrows sit above the last card's right edge.
    let (grid_w, set_grid_w) = signal(0f64);
    let shelf = NodeRef::<leptos::html::Div>::new();

    // How many cards fit into `rows` rows at the shelf's current width.
    observe_width(shelf, move |width| {
        if width <= 0.0 {
            return;
        }
        let cols = cols_for_width(width, card_width);
        let capacity = cols * rows;
        if per_page.get_untracked() != capacity {
            set_per_page.set(capacity);
        }
        let measured_w = cols as f64 * (card_width as f64 + SHELF_GAP_PX) - SHELF_GAP_PX;
        if grid_w.get_untracked() != measured_w {
            set_grid_w.set(measured_w);
        }
        // Keep the current page inside the (now differently sized) pages.
        let pages = total.div_ceil(capacity).max(1);
        if page.get_untracked() >= pages {
            set_page.set(pages - 1);
        }
    });

    // The disabled predicates are built outside `view!` on purpose: a `>`
    // inside an attribute expression (e.g. `>= total`) would terminate the
    // tag early in the RSX parser and leak the rest as text.
    let prev_disabled = move || page.get() == 0;
    let next_disabled = move || {
        let next_start = (page.get() + 1) * per_page.get();
        next_start >= total
    };

    view! {
        <section>
            <div
                class="mb-3 flex items-center justify-between"
                style=move || {
                    // Cap to the measured grid width, so the arrows sit exactly
                    // above the last card's right edge at any window width —
                    // with or without a shelf title.
                    let w = grid_w.get();
                    if w > 0.0 {
                        format!("max-width: {w:.0}px")
                    } else {
                        String::new()
                    }
                }
            >
                {title.map(|title| view! {
                    <h2 class="text-xl font-semibold text-ink">
                        {title_href.map(|href| {
                            let title = title.clone();
                            view! {
                                <A href=href attr:class="transition-colors hover:text-primary hover:underline">
                                    {move || title()}
                                </A>
                            }.into_any()
                        }).unwrap_or_else(|| {
                            let title = title.clone();
                            view! { <span>{move || title()}</span> }.into_any()
                        })}
                    </h2>
                })}
                {children.map(|content| content())}
                <div class="flex items-center gap-1 ml-auto">
                    <button
                        class="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-line text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink disabled:pointer-events-none disabled:opacity-40"
                        title=move || t_string!(i18n, common_prev_page).to_string()
                        aria-label=move || t_string!(i18n, common_prev_page).to_string()
                        disabled=prev_disabled
                        on:click=move |_| set_page.update(|p| *p = p.saturating_sub(1))
                    >
                        <svg class="h-4 w-4" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                             stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                            <path d="M15 18l-6-6 6-6"/>
                        </svg>
                    </button>
                    <button
                        class="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-line text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink disabled:pointer-events-none disabled:opacity-40"
                        title=move || t_string!(i18n, common_next_page).to_string()
                        aria-label=move || t_string!(i18n, common_next_page).to_string()
                        disabled=next_disabled
                        on:click=move |_| set_page.update(|p| *p += 1)
                    >
                        <svg class="h-4 w-4" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                             stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                            <path d="M9 18l6-6-6-6"/>
                        </svg>
                    </button>
                </div>
            </div>
            <div node_ref=shelf class="flex flex-wrap gap-4">
                {move || {
                    let capacity = per_page.get();
                    let start = page.get().saturating_mul(capacity);
                    let end = (start + capacity).min(total);
                    (start..end).map(&**item).collect_view()
                }}
            </div>
        </section>
    }
}
