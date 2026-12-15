pub mod album;
pub mod artist;
pub mod artists;
pub mod home;
pub mod library;
pub mod playlist;
pub mod settings;
pub mod smart;

use std::sync::Arc;

use leptos::prelude::*;

use crate::api::TrackView;
use crate::components::cover::Cover;
use crate::components::icons::IconShuffle;
use crate::i18n::{t_string, use_i18n};
use crate::components::menu::ActionsMenu;
use crate::state::PlayerState;

/// Reads the `:id` path param as i64 (None if absent or malformed).
pub fn id_param() -> Memo<Option<i64>> {
    let params = leptos_router::hooks::use_params_map();
    Memo::new(move |_| params.get().get("id").and_then(|s| s.parse().ok()))
}

/// Error body of a page whose fetch failed. Takes a thunk so the text is
/// re-resolved when the locale switches (the thunks read `t_string!`).
#[component]
pub fn PageError(text: impl Fn() -> String + Send + 'static) -> impl IntoView {
    view! { <p class="py-24 text-center text-ink-muted">{move || (text)()}</p> }
}

/// Header block shared by artist/album/playlist pages: cover + title + meta.
/// `aside` renders as an extra block to the right of the title (album gallery).
/// `on_pick_cover` adds a "Выбрать обложку" action to the "⋯" menu; `cover_v`
/// busts the cover image cache when it changes.
/// `player` + `on_shuffle` add the shuffle trigger next to the play button.
#[component]
pub fn DetailHeader(
    kind: &'static str,
    id: i64,
    name: String,
    meta: Vec<String>,
    description: Option<String>,
    tracks: Vec<TrackView>,
    confirm_message: String,
    on_play: Arc<dyn Fn() + Send + Sync>,
    on_delete: Arc<dyn Fn() + Send + Sync>,
    #[prop(optional)] on_pick_cover: Option<Arc<dyn Fn() + Send + Sync>>,
    #[prop(optional)] cover_v: Option<RwSignal<i64>>,
    #[prop(optional)] cover_key: Option<String>,
    #[prop(optional)] aside: Option<AnyView>,
    #[prop(optional)] player: Option<Arc<PlayerState>>,
    #[prop(optional)] on_shuffle: Option<Arc<dyn Fn() + Send + Sync>>,
) -> impl IntoView {
    let i18n = use_i18n();
    // The cover cache buster doubles as a fixed dummy when the page has none.
    let cover_v = cover_v.unwrap_or_else(|| RwSignal::new(0));
    // Leptos cannot pass an optional prop conditionally, so the two menu shapes
    // are built as separate views.
    let menu = if let Some(on_pick_cover) = on_pick_cover {
        view! {
            <ActionsMenu
                confirm_message=confirm_message.clone()
                on_delete=on_delete.clone()
                on_pick_cover=on_pick_cover
            />
        }
        .into_any()
    } else {
        view! {
            <ActionsMenu
                confirm_message=confirm_message.clone()
                on_delete=on_delete.clone()
            />
        }
        .into_any()
    };
    // The shuffle trigger sits next to the play button only when both parts
    // (the player handle and the callback) are provided.
    let shuffle_player = player.clone();
    let shuffle_cb = on_shuffle.clone();
    view! {
        <div class="mb-6 flex flex-col gap-6 sm:flex-row sm:items-end">
            <Cover
                kind=kind
                id=id
                name=name.clone()
                class="h-40 w-40 sm:h-52 sm:w-52"
                cover_v=cover_v
                cover_key=cover_key.clone().unwrap_or_default()
                zoomable=true
            />
            <div class="min-w-0">
                <p class="text-xs font-semibold uppercase tracking-wide text-ink-muted">
                    {meta.first().cloned().unwrap_or_default()}
                </p>
                <h1 class="mt-1 text-3xl font-bold text-ink sm:text-4xl">{name.clone()}</h1>
                {meta.get(1).map(|rest| view! {
                    <p class="mt-1 text-sm text-ink-muted">{rest.clone()}</p>
                })}
                {description.map(|text| view! { <div class="mt-3"><crate::components::clamp::DescriptionClamp text=text /></div> })}
                <div class="mt-4 flex items-center gap-2">
                    {move || if tracks.is_empty() {
                        view! { <span class="text-sm text-ink-muted">{t_string!(i18n, common_no_tracks)}</span> }.into_any()
                    } else {
                        let shuffle_view = match (shuffle_player.clone(), shuffle_cb.clone()) {
                            (Some(player), Some(on_shuffle)) => view! {
                                <ShuffleButton player=player on_shuffle=on_shuffle />
                            }
                            .into_any(),
                            _ => view! { <span></span> }.into_any(),
                        };
                        match shuffle_player.clone() {
                            Some(player) => view! {
                                <PlayPauseButton
                                    player=player
                                    tracks=tracks.clone()
                                    on_play=on_play.clone()
                                />
                                {shuffle_view}
                            }
                            .into_any(),
                            None => {
                                let play = on_play.clone();
                                view! {
                                    <button
                                        class="inline-flex items-center gap-2 rounded-full bg-primary px-5 py-2.5 font-medium text-primary-ink transition-colors hover:bg-primary-hover"
                                        on:click=move |_| play()
                                    >
                                        <svg class="h-5 w-5" viewBox="0 0 24 24" fill="currentColor">
                                            <path d="M8 5.5v13l11-6.5z"/>
                                        </svg>
                                        {t_string!(i18n, common_play_tracks)}
                                    </button>
                                }
                                .into_any()
                            }
                        }
                    }}
                    {menu}
                </div>
            </div>
            {aside}
        </div>
    }
}

/// Play/pause trigger for detail pages. While the context is on the decks the
/// button turns into a pause button; clicking it pauses, clicking again (or
/// pressing it while another context plays) starts this one from the top.
#[component]
pub fn PlayPauseButton(
    player: Arc<PlayerState>,
    tracks: Vec<TrackView>,
    on_play: Arc<dyn Fn() + Send + Sync>,
) -> impl IntoView {
    let i18n = use_i18n();
    const CLASS: &str = "inline-flex items-center gap-2 rounded-full bg-primary px-5 py-2.5 font-medium text-primary-ink transition-colors hover:bg-primary-hover";

    // "Playing" means this very context: the current track must belong to it,
    // so a queue started elsewhere never shows the pause state here.
    let is_playing = player.is_playing;
    let current = player.current();
    let ids: std::collections::HashSet<i64> = tracks.iter().map(|t| t.id).collect();
    let active =
        Memo::new(move |_| is_playing.get() && current.get().is_some_and(|t| ids.contains(&t.id)));

    let on_click = {
        let player = player.clone();
        move |_| {
            if active.get_untracked() {
                player.toggle_play();
            } else {
                on_play();
            }
        }
    };

    view! {
        <button class=CLASS on:click=on_click>
            {move || if active.get() {
                view! {
                    <svg class="h-5 w-5" viewBox="0 0 24 24" fill="currentColor">
                        <path d="M7 5h4v14H7zm6 0h4v14h-4z"/>
                    </svg>
                    {t_string!(i18n, common_pause)}
                }
                .into_any()
            } else {
                view! {
                    <svg class="h-5 w-5" viewBox="0 0 24 24" fill="currentColor">
                        <path d="M8 5.5v13l11-6.5z"/>
                    </svg>
                    {t_string!(i18n, common_play_tracks)}
                }
                .into_any()
            }}
        </button>
    }
    .into_any()
}

/// Shuffle trigger for detail pages: toggles the shuffle order and starts
/// playback of the whole context (`on_shuffle` does both). Highlighted while
/// shuffle is on, mirroring the player panel's shuffle button.
#[component]
pub fn ShuffleButton(
    player: Arc<PlayerState>,
    on_shuffle: Arc<dyn Fn() + Send + Sync>,
) -> impl IntoView {
    let i18n = use_i18n();
    let shuffle = player.shuffle;
    let class = move || {
        if shuffle.get() {
            "inline-flex items-center gap-2 rounded-full bg-primary px-5 py-2.5 font-medium text-primary-ink transition-colors hover:bg-primary-hover"
        } else {
            "inline-flex items-center gap-2 rounded-full border border-line px-5 py-2.5 font-medium text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
        }
    };
    view! {
        <button
            class=class
            title=move || t_string!(i18n, common_shuffle_play).to_string()
            aria-label=move || t_string!(i18n, common_shuffle_play).to_string()
            on:click=move |_| on_shuffle()
        >
            <IconShuffle class="h-5 w-5"/>
            {t_string!(i18n, common_shuffle)}
        </button>
    }
}
