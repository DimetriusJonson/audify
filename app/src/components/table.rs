//! The track table with sticky header and hover play buttons.

use std::sync::Arc;

use leptos::prelude::*;
use leptos_router::components::A;
use wasm_bindgen::JsCast;

use crate::api::TrackView;
use crate::components::cover::Cover;
use crate::components::icons::IconPlay;
use crate::components::menu::TrackMenu;
use crate::i18n::{t_display, t_string, use_i18n};
use crate::state::{PlayerState, QueueSource, ToastStore};

/// Whether the click happened on (or inside) an `<a>`: such clicks belong to
/// the link itself — the router navigates them via its window-level listener,
/// so row handlers must ignore them instead of stopping propagation (which
/// would break the SPA navigation and cause a full page reload).
pub fn clicked_link(e: &web_sys::MouseEvent) -> bool {
    let Some(target) = e.target() else {
        return false;
    };
    let Some(el) = target.dyn_ref::<web_sys::Element>() else {
        return false;
    };
    el.closest("a").ok().flatten().is_some()
}

/// The track list: clicking anywhere plays the track from that row.
///
/// `on_delete` is optional: when provided, the row's "⋯" menu gains a destructive
/// "Удалить" entry (the album page passes it to delete the track from the library).
#[component]
pub fn TrackTable(
    player: Arc<PlayerState>,
    toasts: Arc<ToastStore>,
    tracks: Vec<TrackView>,
    #[prop(optional)] show_album: bool,
    #[prop(optional)] on_delete: Option<Arc<dyn Fn(TrackView) + Send + Sync>>,
) -> impl IntoView {
    let i18n = use_i18n();
    if tracks.is_empty() {
        return view! {
            <p class="py-8 text-center text-sm text-ink-muted">
                {move || t_display!(i18n, common_no_tracks).to_string()}
            </p>
        }
        .into_any();
    }

    // Leptos cannot pass an optional prop conditionally, so the two row shapes
    // (with and without the delete callback) are built as separate views.
    let rows: Vec<_> = match on_delete.clone() {
        Some(on_delete) => tracks
            .iter()
            .cloned()
            .enumerate()
            .map(|(i, track)| {
                view! {
                    <TrackRow
                        player=player.clone()
                        toasts=toasts.clone()
                        track=track
                        all=tracks.clone()
                        index=i
                        show_album=show_album
                        on_delete=on_delete.clone()
                    />
                }
                .into_any()
            })
            .collect(),
        None => tracks
            .iter()
            .cloned()
            .enumerate()
            .map(|(i, track)| {
                view! {
                    <TrackRow
                        player=player.clone()
                        toasts=toasts.clone()
                        track=track
                        all=tracks.clone()
                        index=i
                        show_album=show_album
                    />
                }
                .into_any()
            })
            .collect(),
    };

    view! {
        <div class="overflow-hidden rounded-xl border border-line">
            <div class="max-h-[60vh] overflow-y-auto">
                <table class="w-full border-collapse text-sm">
                    <thead class="sticky top-0 z-10 bg-surface-alt text-left text-xs uppercase tracking-wide text-ink-muted">
                        <tr>
                            <th class="w-10 px-3 py-2 font-medium">#</th>
                            <th class="w-14 px-3 py-2"></th>
                            <th class="px-3 py-2 font-medium">{move || t_display!(i18n, table_title).to_string()}</th>
                            <th class="hidden px-3 py-2 font-medium md:table-cell">{move || t_display!(i18n, table_artist).to_string()}</th>
                            {show_album.then(|| view! {
                                <th class="hidden px-3 py-2 font-medium lg:table-cell">{move || t_display!(i18n, table_album).to_string()}</th>
                            })}
                            <th class="px-3 py-2 text-right font-medium">{move || t_display!(i18n, table_duration).to_string()}</th>
                        </tr>
                    </thead>
                    <tbody>
                        {rows}
                    </tbody>
                </table>
            </div>
        </div>
    }
    .into_any()
}

#[component]
fn TrackRow(
    player: Arc<PlayerState>,
    toasts: Arc<ToastStore>,
    track: TrackView,
    all: Vec<TrackView>,
    index: usize,
    show_album: bool,
    #[prop(optional)] on_delete: Option<Arc<dyn Fn(TrackView) + Send + Sync>>,
) -> impl IntoView {
    let i18n = use_i18n();
    let current = player.current();

    // Row-level delete closure for the "⋯" menu: bound to this row's track.
    let row_delete: Option<Arc<dyn Fn() + Send + Sync>> = on_delete.clone().map(|on_delete| {
        let track = track.clone();
        let callback: Arc<dyn Fn() + Send + Sync> = Arc::new(move || on_delete(track.clone()));
        callback
    });

    // Leptos cannot pass an optional prop conditionally, so the two menu shapes
    // (with and without the delete entry) are built as separate views.
    let menu: AnyView = match row_delete {
        Some(on_delete) => {
            view! { <TrackMenu toasts=toasts.clone() track=track.clone() on_delete=on_delete /> }
                .into_any()
        }
        None => {
            view! { <TrackMenu toasts=toasts.clone() track=track.clone() /> }.into_any()
        }
    };

    let is_current = move || current.get().as_ref().map(|t| t.id == track.id).unwrap_or(false);

    // The play/pause button lives on the cover: same toggle logic as the row
    // click, plus a `playing` signal so the icon reflects the current state.
    let row_id = track.id;
    let playing = Signal::derive(move || {
        current.get().as_ref().map(|t| t.id == row_id).unwrap_or(false)
    });
    let on_cover_play: Arc<dyn Fn() + Send + Sync> = {
        let player = player.clone();
        let all = all.clone();
        Arc::new(move || {
            let is_current = player.current().get().as_ref().map(|t| t.id == row_id).unwrap_or(false);
            if is_current {
                player.toggle_play();
            } else {
                player.play_context(all.clone(), index, true, QueueSource::Plain);
            }
        })
    };

    let on_click = move || {
        if is_current() {
            player.toggle_play();
        } else {
            player.play_context(all.clone(), index, true, QueueSource::Plain);
        }
    };
    let artist_name = track.artist_name.clone();

    view! {
        <tr
            class=move || {
                if is_current() {
                    "group row-active cursor-pointer bg-surface-alt/60"
                } else {
                    "group cursor-pointer hover:bg-row-hover"
                }
            }
            on:click=move |e: web_sys::MouseEvent| {
                // Artist/album links navigate via the router; only plain
                // clicks on the row play the track.
                if clicked_link(&e) {
                    return;
                }
                on_click();
            }
        >
            <td class="px-3 py-2 text-ink-muted">
                {track.track_no.map(|n| n.to_string()).unwrap_or_else(|| (index + 1).to_string())}
            </td>
            <td class="px-3 py-1.5">
                <Cover
                    kind="track"
                    id=track.id
                    name=track.title.clone()
                    class="h-10 w-10"
                    on_play=on_cover_play
                    playing=playing
                    play_plain=true
                    cover_key=track.cover_key.clone().unwrap_or_default()
                />
            </td>
            <td class="max-w-0 px-3 py-2">
                <span class="flex items-center gap-1.5">
                    <span class="block truncate font-medium text-ink">{track.title.clone()}</span>
                    {crate::components::metadata::needs_attention(track.metadata_status.as_deref())
                        .then(|| view! {
                            <span
                                class="shrink-0 rounded-full border border-line px-1.5 text-xs text-ink-muted"
                                title=move || t_string!(i18n, metadata_not_defined).to_string()
                            >
                                "?"
                            </span>
                        })}
                </span>
            </td>
            <td class="hidden px-3 py-2 md:table-cell">
                <A
                    href=format!("/artists/{}", track.artist_id)
                    attr:class="block truncate text-ink-muted hover:text-primary hover:underline"
                >
                    {artist_name}
                </A>
            </td>
            {show_album.then(|| view! {
                <td class="hidden px-3 py-2 lg:table-cell">
                    {track.album_title.clone().map(|title| {
                        let album_id = track.album_id.unwrap_or(0);
                        view! {
                            <A
                                href=format!("/albums/{album_id}")
                                attr:class="block truncate text-ink-muted hover:text-primary hover:underline"
                            >
                                {title}
                            </A>
                        }
                    })}
                </td>
            })}
            <td class="px-3 py-2 text-right">
                <div class="flex items-center justify-end gap-1.5">
                    {/* The wrapper swallows clicks from the "⋯" menu and its dialogs:
                        confirming a delete removes the dialog synchronously, so the
                        card-level stop_propagation may be gone before the click
                        bubbles up to the row — this stable ancestor always stops it
                        before the row's play handler sees it. */}
                    <span
                        class="opacity-0 transition-opacity group-hover:opacity-100"
                        on:click=move |e| e.stop_propagation()
                    >
                        {menu}
                    </span>
                    <span class="tabular-nums text-ink-muted">
                        {crate::api::format_duration(track.duration_ms)}
                    </span>
                </div>
            </td>
        </tr>
    }
}

/// The two headline buttons above a track list: Play and Shuffle-play.
#[component]
pub fn PlayShuffleBar(player: Arc<PlayerState>, tracks: Vec<TrackView>) -> impl IntoView {
    if tracks.is_empty() {
        return ().into_any();
    }

    let play_all = {
        let player = player.clone();
        let tracks = tracks.clone();
        move || player.play_context(tracks.clone(), 0, true, QueueSource::Plain)
    };

    let i18n = use_i18n();
    let play_shuffled = {
        let player = player.clone();
        let tracks = tracks.clone();
        move || {
            let mut shuffled = tracks.clone();
            let mut seed = (js_sys::Math::random() * u32::MAX as f64) as u64;
            for i in (1..shuffled.len()).rev() {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let j = (seed >> 33) as usize % (i + 1);
                shuffled.swap(i, j);
            }
            player.play_context(shuffled, 0, true, QueueSource::Plain);
        }
    };

    view! {
        <div class="mb-4 flex items-center gap-3">
            <button
                class="inline-flex items-center gap-2 rounded-full bg-primary px-5 py-2.5 font-medium text-primary-ink transition-colors hover:bg-primary-hover"
                on:click=move |_| play_all()
            >
                <IconPlay class="h-5 w-5"/>
                {move || t_display!(i18n, common_play_tracks).to_string()}
            </button>
            <button
                class="inline-flex h-11 w-11 items-center justify-center rounded-full border border-line text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                title=move || t_string!(i18n, common_shuffle_play).to_string()
                on:click=move |_| play_shuffled()
            >
                <svg class="h-5 w-5" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                     stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                    <path d="M16 3h5v5"/>
                    <path d="M4 20L21 3"/>
                    <path d="M21 16v5h-5"/>
                    <path d="M15 15l6 6"/>
                    <path d="M4 4l5 5"/>
                </svg>
            </button>
        </div>
    }
    .into_any()
}
