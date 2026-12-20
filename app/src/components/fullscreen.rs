//! The fullscreen player modal (plan `doc/fullscreen-player-plan.md`): a
//! glassmorphism overlay with «О треке» / «Очередь» tabs, the double-size
//! cover, the extended player controls (no hover collapse) and — on the queue
//! tab — the queue table on the right. Closed by its X, `Escape` or the panel
//! close; playback is never stopped by closing it.

use std::sync::Arc;

use leptos::prelude::*;
use leptos_router::components::A;

use crate::api::{self, TrackView};
use crate::components::cover::{Cover, CoverSize};
use crate::components::icons::{IconClose, IconMusic, IconPause, IconPlay};
use crate::components::player::PlayerControls;
use crate::components::table::clicked_link;
use crate::i18n::{t_string, use_i18n};
use crate::state::PlayerState;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum FullscreenTab {
    #[default]
    About,
    Queue,
}

/// Mounts the modal only while `player.fullscreen_open` is set: while closed
/// the cover is not fetched and the queue DOM is never built.
#[component]
pub fn FullscreenPlayer(player: Arc<PlayerState>) -> impl IntoView {
    move || player.fullscreen_open.get().then(|| view! { <FullscreenModal player=player.clone() /> })
}

#[component]
fn FullscreenModal(player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    let tab = RwSignal::new(FullscreenTab::About);
    let current = player.current();
    let eq_expanded = player.eq_expanded;

    let close_top = player.clone();
    let heading_player = player.clone();
    let queue_player = player.clone();

    // The cover shrinks while the equalizer block is open: the EQ adds ~21rem
    // of sliders below, and without the cap the column would outgrow the
    // viewport and force a vertical scrollbar on the whole modal. Only the
    // cover wrapper is capped — the player controls below keep the full column
    // width. `calc(100vh - 34rem)` is the height budget left for the cover
    // once the top bar, heading, controls and the EQ panel are subtracted; the
    // `max(12rem, …)` floor keeps the cover visible on very short windows
    // (there the modal simply scrolls). `.cover-wrap` (style/tailwind.css)
    // animates the width change so it matches the equalizer slide-in. Static
    // literals so Tailwind can see them. Both states carry a concrete
    // `max-width` (the wide one far above any column width) because CSS cannot
    // interpolate `max-width: none`.
    let cover_wrap_wide = "cover-wrap w-full max-w-[64rem]";
    let cover_wrap_narrow = "cover-wrap mx-auto w-full max-w-[max(12rem,calc(100vh_-_34rem))]";
    let cover_wrap_class = move || if eq_expanded.get() { cover_wrap_narrow } else { cover_wrap_wide };

    // The cover: `kind=track` — серверная цепочка fallback'ов (своя обложка
    // трека → обложка альбома → картинка артиста), в полном размере, чтобы
    // 2× превью детали оставалось чётким. Не zoomable — лайтбокс конкурировал
    // бы с модалкой за верхние слои.
    let cover = move || match current.get() {
        Some(track) => view! {
            <Cover kind="track" id=track.id name=track.title.clone() class="w-full" size=CoverSize::Full zoomable=false />
        }
        .into_any(),
        None => view! {
            <div
                class="flex aspect-square w-full items-center justify-center rounded-xl border border-line bg-surface-alt text-ink-muted"
                aria-hidden="true"
            >
                <IconMusic class="h-16 w-16"/>
            </div>
        }
        .into_any(),
    };

    // Title and artist under the cover. The links navigate and close the modal
    // so the opened page is actually visible.
    let heading = move || current.get().map(|t| {
        let title_close = heading_player.clone();
        let artist_close = heading_player.clone();
        let title = view! {
            <p class="truncate text-center text-lg font-semibold text-ink">
                {match t.album_id {
                    Some(album_id) => view! {
                        <A
                            href=format!("/albums/{}", album_id)
                            attr:class="hover:text-primary hover:underline"
                            on:click=move |_| title_close.close_fullscreen()
                        >
                            {t.title.clone()}
                        </A>
                    }
                    .into_any(),
                    None => view! { <span>{t.title.clone()}</span> }.into_any(),
                }}
            </p>
        };
        let artist = view! {
            <p class="truncate text-center text-sm text-ink-muted">
                <A
                    href=format!("/artists/{}", t.artist_id)
                    attr:class="hover:text-primary hover:underline"
                    on:click=move |_| artist_close.close_fullscreen()
                >
                    {t.artist_name}
                </A>
            </p>
        };
        view! { <div class="space-y-0.5">{title}{artist}</div> }.into_any()
    });

    view! {
        <div
            class="fullscreen-overlay"
            role="dialog"
            aria-modal="true"
            aria-label=move || t_string!(i18n, player_fullscreen_dialog).to_string()
        >
            // Top bar: tabs on the left, the close button on the right.
            <div class="flex shrink-0 items-center justify-between gap-4 p-5 sm:p-6">
                <FullscreenTabs tab=tab />
                <button
                    class="fullscreen-close"
                    title=move || t_string!(i18n, common_close).to_string()
                    aria-label=move || t_string!(i18n, common_close).to_string()
                    on:click=move |_| close_top.close_fullscreen()
                >
                    <IconClose class="h-5 w-5"/>
                </button>
            </div>

            <div class="min-h-0 flex-1 overflow-y-auto overscroll-contain px-5 pb-6 sm:px-6">
                // On `lg` the cover column stays in the middle of the viewport
                // (second of three columns) and the queue takes the right one;
                // below `lg` everything stacks in a single column.
                <div class="mx-auto grid h-full w-full max-w-7xl grid-cols-1 items-center gap-8 lg:grid-cols-[minmax(0,1fr)_minmax(0,26rem)_minmax(0,1fr)]">
                    <div class="mx-auto flex w-[min(20rem,80vw,50vh)] flex-col items-stretch gap-4 sm:w-[min(26rem,80vw,55vh)] lg:col-start-2 lg:w-full">
                        <div class=cover_wrap_class>
                            {cover}
                        </div>
                        {heading}
                        <PlayerControls
                            player=player.clone()
                            always_expanded=true
                            show_fullscreen_button=false
                        />
                    </div>
                    {move || (tab.get() == FullscreenTab::Queue).then(|| view! {
                        <aside class="glass-panel mx-auto min-h-0 w-full max-w-xl overflow-hidden rounded-2xl lg:col-start-3 lg:mx-0 lg:max-h-full lg:justify-self-end">
                            <QueuePanel player=queue_player.clone() />
                        </aside>
                    })}
                </div>
            </div>
        </div>
    }
}

/// The «О треке» / «Очередь» switcher: the active tab gets the `primary` fill.
#[component]
fn FullscreenTabs(tab: RwSignal<FullscreenTab>) -> impl IntoView {
    let i18n = use_i18n();
    const INACTIVE: &str =
        "rounded-full px-4 py-1.5 text-sm font-medium text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink";
    const ACTIVE: &str = "rounded-full px-4 py-1.5 text-sm font-medium bg-primary text-primary-ink";

    let about_class =
        move || if tab.get() == FullscreenTab::About { ACTIVE } else { INACTIVE };
    let queue_class =
        move || if tab.get() == FullscreenTab::Queue { ACTIVE } else { INACTIVE };

    view! {
        <div class="glass-panel inline-flex items-center gap-1 rounded-full p-1" role="tablist">
            <button
                class=about_class
                role="tab"
                aria-selected=move || tab.get() == FullscreenTab::About
                on:click=move |_| tab.set(FullscreenTab::About)
            >
                {move || t_string!(i18n, player_fullscreen_about).to_string()}
            </button>
            <button
                class=queue_class
                role="tab"
                aria-selected=move || tab.get() == FullscreenTab::Queue
                on:click=move |_| tab.set(FullscreenTab::Queue)
            >
                {move || t_string!(i18n, player_fullscreen_queue).to_string()}
            </button>
        </div>
    }
}

/// The queue table: position number, track (title link + artist link under it)
/// and duration — without visible column headers (the `sr-only` `thead` keeps
/// them for screen readers).
#[component]
fn QueuePanel(player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    let queue = player.queue;
    let index = player.index;

    move || {
        // The actual play order: shuffling is visible here immediately.
        let tracks = queue.get();
        if tracks.is_empty() {
            return view! {
                <p class="px-6 py-16 text-center text-sm text-ink-muted">
                    {move || t_string!(i18n, common_no_tracks).to_string()}
                </p>
            }
            .into_any();
        }

        let rows: Vec<_> = tracks
            .into_iter()
            .enumerate()
            .map(|(pos, track)| {
                view! {
                    <QueueRow player=player.clone() index=index track=track pos=pos />
                }
                .into_any()
            })
            .collect();

        view! {
            <div class="max-h-[70vh] overflow-y-auto overscroll-contain lg:max-h-[calc(100vh-10rem)]">
                // `table-fixed`: the number/duration columns get their content
                // widths and the single auto column (the title) takes all the
                // remaining space — the `truncate` divs inside ellipsis it.
                <table class="w-full table-fixed border-collapse text-sm">
                    // Explicit column widths: inline styles, so they survive
                    // any Tailwind purge/refresh quirks — narrow number,
                    // flexible title, fixed duration.
                    <colgroup>
                        <col style="width: 1.75rem" />
                        <col style="width: 2.75rem" />
                        <col />
                        <col style="width: 3.5rem" />
                    </colgroup>
                    <caption class="sr-only">{move || t_string!(i18n, player_fullscreen_queue).to_string()}</caption>
                    <thead class="sr-only">
                        <tr>
                            <th scope="col">{"#"}</th>
                            <th scope="col"></th>
                            <th scope="col">{move || t_string!(i18n, table_title).to_string()}</th>
                            <th scope="col">{move || t_string!(i18n, table_duration).to_string()}</th>
                        </tr>
                    </thead>
                    <tbody>
                        {rows}
                    </tbody>
                </table>
            </div>
        }
        .into_any()
    }
}

#[component]
fn QueueRow(player: Arc<PlayerState>, index: RwSignal<Option<usize>>, track: TrackView, pos: usize) -> impl IntoView {
    let is_current = move || index.get() == Some(pos);
    let is_playing = player.is_playing;
    let row_class = move || {
        if is_current() {
            "group row-active cursor-pointer"
        } else {
            "group cursor-pointer border-t border-line-soft hover:bg-row-hover"
        }
    };
    let number_class = move || {
        if is_current() {
            "text-xs tabular-nums transition-opacity opacity-0"
        } else {
            "text-xs tabular-nums transition-opacity group-hover:opacity-0"
        }
    };
    let icon_class = move || {
        if is_current() {
            "absolute inset-0 flex items-center justify-center text-primary"
        } else {
            "absolute inset-0 hidden items-center justify-center text-primary group-hover:flex"
        }
    };

    let row_player = player.clone();
    let title_player = player.clone();
    let artist_player = player.clone();

    // Play/Pause поверх обложки: та же логика, что и клик по строке.
    let playing = Signal::derive(move || index.get() == Some(pos) && is_playing.get());
    let on_cover_play: Arc<dyn Fn() + Send + Sync> = {
        let player = player.clone();
        Arc::new(move || {
            if player.index.get_untracked() == Some(pos) {
                player.toggle_play();
            } else {
                player.play_queue_index(pos);
            }
        })
    };

    view! {
        <tr
            class=row_class
            on:click=move |e: web_sys::MouseEvent| {
                // A click on a link belongs to the link: the router navigates
                // it, the row must not start playback on top of that.
                if clicked_link(&e) {
                    return;
                }
                if row_player.index.get_untracked() == Some(pos) {
                    row_player.toggle_play();
                } else {
                    row_player.play_queue_index(pos);
                }
            }
        >
            <td class="py-2 pr-1 align-middle text-ink-muted">
                // Compact cell without empty space: the position number with
                // the Play/Pause glyph overlaid on it (on hover, and always on
                // the row that is on the decks; the row click toggles playback).
                <span class="relative mx-auto flex h-5 w-5 items-center justify-center">
                    <span class=number_class>{(pos + 1).to_string()}</span>
                    <span class=icon_class>
                        {move || if is_playing.get() {
                            view! { <IconPause class="h-4 w-4"/> }.into_any()
                        } else {
                            view! { <IconPlay class="h-4 w-4"/> }.into_any()
                        }}
                    </span>
                </span>
            </td>
            <td class="py-1.5 pr-1 align-middle">
                <Cover
                    kind="track"
                    id=track.id
                    name=track.title.clone()
                    class="h-9 w-9"
                    on_play=on_cover_play
                    playing=playing
                    play_plain=true
                    cover_key=track.cover_key.clone().unwrap_or_default()
                />
            </td>
            <td class="py-2 align-middle">
                <div class="truncate text-sm font-medium text-ink">
                    {match track.album_id {
                        Some(album_id) => view! {
                            <A
                                href=format!("/albums/{}", album_id)
                                attr:class="hover:text-primary hover:underline"
                                on:click=move |_| title_player.close_fullscreen()
                            >
                                {track.title.clone()}
                            </A>
                        }
                        .into_any(),
                        None => view! { <span>{track.title.clone()}</span> }.into_any(),
                    }}
                </div>
                <div class="truncate text-xs text-ink-muted">
                    <A
                        href=format!("/artists/{}", track.artist_id)
                        attr:class="hover:text-primary hover:underline"
                        on:click=move |_| artist_player.close_fullscreen()
                    >
                        {track.artist_name.clone()}
                    </A>
                </div>
            </td>
            <td class="py-2 pl-1 pr-3 text-right align-middle text-xs whitespace-nowrap tabular-nums text-ink-muted">
                {api::format_duration(track.duration_ms)}
            </td>
        </tr>
    }
}
