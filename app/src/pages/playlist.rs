//! Playlist page: header, description clamp, playable table with remove and
//! reorder actions, plus an add-tracks search box.

use std::sync::Arc;

use leptos::prelude::*;
use leptos_router::components::A;

use crate::api::{self, ApiError, PlaylistDetail, TrackView};
use crate::components::clamp::DescriptionClamp;
use crate::components::cover::Cover;
use crate::components::icons::{IconPencil, IconTrash};
use crate::components::menu::ActionsMenu;
use crate::components::ui::Spinner;
use crate::i18n::{t_string, use_i18n};
use crate::pages::{PageError, PlayPauseButton, ShuffleButton, id_param};
use crate::state::{PlayerState, QueueSource, ToastStore};

#[component]
pub fn PlaylistPage(player: Arc<PlayerState>, toasts: Arc<ToastStore>) -> impl IntoView {
    let i18n = use_i18n();
    let id = id_param();

    let (data, set_data) = signal(Option::<PlaylistDetail>::None);
    let (error, set_error) = signal(Option::<ApiError>::None);

    // After a successful delete the playlist is gone: leave the page.
    let navigate = leptos_router::hooks::use_navigate();
    let (deleted, set_deleted) = signal(false);
    Effect::new(move |_| {
        if deleted.get() {
            navigate("/", Default::default());
        }
    });

    // Re-fetch helper shared by the effect and the mutating actions.
    let reload: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let Some(id) = id.get_untracked() else { return };
        let (set_data, set_error) = (set_data, set_error);
        wasm_bindgen_futures::spawn_local(async move {
            match api::get_playlist(id).await {
                Ok(detail) => {
                    set_error.set(None);
                    set_data.set(Some(detail));
                }
                Err(err) => {
                    set_data.set(None);
                    set_error.set(Some(err));
                }
            }
        });
    });

    let reload_effect = reload.clone();
    Effect::new(move |_| {
        if id.get().is_some() {
            reload_effect();
        }
    });

    view! {
        <div class="fade-in">
            {move || {
                // Re-render the page body on locale switch: reading the locale
                // here registers it as a dependency of this dynamic child.
                let _ = i18n.get_locale();
                if let Some(err) = error.get() {
                    return view! { <PageError text=move || err.localize(i18n) /> }.into_any();
                }
                match data.get() {
                    None => view! { <Spinner /> }.into_any(),
                    Some(detail) => {
                        let playlist = detail.playlist.clone();
                        let on_play: Arc<dyn Fn() + Send + Sync> = {
                            let player = player.clone();
                            let tracks = detail.tracks.clone();
                            Arc::new(move || {
                                player.play_context(tracks.clone(), 0, true, QueueSource::Playlist(playlist.id))
                            })
                        };

                        // Shuffle trigger: restart the playlist in random order
                        // (play_context shuffles when the flag is on).
                        let on_shuffle: Arc<dyn Fn() + Send + Sync> = {
                            let player = player.clone();
                            let tracks = detail.tracks.clone();
                            let playlist_id = playlist.id;
                            Arc::new(move || {
                                player.set_shuffle_on();
                                player.play_context(tracks.clone(), 0, true, QueueSource::Playlist(playlist_id));
                            })
                        };

                        let (rename, remove_playlist) = {
                            let playlist_id = playlist.id;
                            let remove = {
                                let toasts = toasts.clone();
                                move || {
                                    let toasts = toasts.clone();
                                    wasm_bindgen_futures::spawn_local(async move {
                                        match api::delete_playlist(playlist_id).await {
                                            Ok(()) => {
                                                toasts.success(t_string!(i18n, playlist_deleted).to_string());
                                                set_deleted.set(true);
                                            }
                                            Err(err) => toasts.error(err.localize(i18n)),
                                        }
                                    });
                                }
                            };
                            let rename = {
                                let toasts = toasts.clone();
                                let reload = reload.clone();
                                move || {
                                    let toasts = toasts.clone();
                                    let reload = reload.clone();
                                    let title = web_sys::window()
                                        .and_then(|w| {
                                            w.prompt_with_message(t_string!(i18n, playlist_new_name_prompt)).ok()
                                        })
                                        .flatten()
                                        .unwrap_or_default();
                                    let title = title.trim().to_string();
                                    if title.is_empty() {
                                        return;
                                    }
                                    wasm_bindgen_futures::spawn_local(async move {
                                        match api::update_playlist(playlist_id, Some(&title), None, None).await {
                                            Ok(_) => {
                                                toasts.success(t_string!(i18n, playlist_updated).to_string());
                                                reload();
                                            }
                                            Err(err) => toasts.error(err.localize(i18n)),
                                        }
                                    });
                                }
                            };
                            (rename, remove)
                        };

                        let add_form = AddTracksForm {
                            playlist_id: playlist.id,
                            reload: reload.clone(),
                            toasts: toasts.clone(),
                            i18n,
                        };

                        view! {
                            <div class="mb-6 flex flex-col gap-6 sm:flex-row sm:items-end">
                                <Cover
                                    kind="playlist"
                                    id=playlist.id
                                    name=playlist.title.clone()
                                    class="h-40 w-40 sm:h-52 sm:w-52"
                                />
                                <div class="min-w-0">
                                    <p class="text-xs font-semibold uppercase tracking-wide text-ink-muted">
                                        {t_string!(i18n, nav_playlists)}
                                    </p>
                                    <h1 class="mt-1 text-3xl font-bold text-ink sm:text-4xl">
                                        {playlist.title.clone()}
                                    </h1>
                                    <p class="mt-1 text-sm text-ink-muted">
                                        {crate::count_tracks(playlist.track_count as usize, i18n)}
                                    </p>
                                    {playlist.description.as_ref().map(|text| view! {
                                        <div class="mt-3"><DescriptionClamp text=text.clone() /></div>
                                    })}
                                    <div class="mt-4 flex flex-wrap items-center gap-2">
                                        {(!detail.tracks.is_empty()).then(|| view! {
                                            <PlayPauseButton
                                                player=player.clone()
                                                tracks=detail.tracks.clone()
                                                on_play=on_play.clone()
                                            />
                                        })}
                                        {(!detail.tracks.is_empty()).then(|| view! {
                                            <ShuffleButton player=player.clone() on_shuffle=on_shuffle />
                                        })}
                                        <button
                                            class="inline-flex items-center gap-1.5 rounded-lg border border-line px-3 py-2 text-sm text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                                            title=move || t_string!(i18n, playlist_rename).to_string()
                                            on:click=move |_| rename()
                                        >
                                            <IconPencil class="h-4 w-4"/>
                                            {t_string!(i18n, playlist_edit)}
                                        </button>
                                        <ActionsMenu
                                            confirm_message=t_string!(
                                                i18n,
                                                playlist_delete_msg,
                                                name = playlist.title.clone()
                                            )
                                            on_delete=Arc::new(remove_playlist)
                                        />
                                    </div>
                                </div>
                            </div>

                            {add_form.view()}

                            {if detail.tracks.is_empty() {
                                view! {
                                    <p class="py-16 text-center text-sm text-ink-muted">
                                        {t_string!(i18n, playlist_empty)}
                                    </p>
                                }
                                    .into_any()
                            } else {
                                view! {
                                    <PlaylistTracks
                                        player=player.clone()
                                        tracks=detail.tracks.clone()
                                        playlist_id=playlist.id
                                        reload=reload.clone()
                                        toasts=toasts.clone()
                                    />
                                }
                                .into_any()
                            }}
                        }
                        .into_any()
                    }
                }
            }}
        </div>
    }
}

// ---------------------------------------------------------------------------
// Add tracks
// ---------------------------------------------------------------------------

struct AddTracksForm {
    playlist_id: i64,
    reload: Arc<dyn Fn() + Send + Sync>,
    toasts: Arc<ToastStore>,
    i18n: leptos_i18n::I18nContext<crate::i18n::Locale>,
}

impl AddTracksForm {
    fn view(self) -> impl IntoView {
        let (query, set_query) = signal(String::new());
        let (results, set_results) = signal(Option::<Vec<TrackView>>::None);

        Effect::new(move |_| {
            let q = query.get();
            if q.trim().len() < 2 {
                set_results.set(None);
                return;
            }
            let set_results = set_results;
            wasm_bindgen_futures::spawn_local(async move {
                gloo_timers::future::TimeoutFuture::new(250).await;
                if query.get_untracked() != q {
                    return;
                }
                if let Ok(found) = api::search(&q, 8).await {
                    set_results.set(Some(found.tracks));
                }
            });
        });

        let playlist_id = self.playlist_id;
        let reload = self.reload.clone();
        let toasts = self.toasts.clone();
        let i18n = self.i18n;

        view! {
            <div class="mb-6 max-w-xl">
                <div class="relative">
                    <input
                        type="search"
                        class="w-full rounded-lg border border-line bg-surface px-3 py-2 text-sm text-ink placeholder:text-ink-faint focus:outline-2 focus:outline-focus"
                        placeholder=move || t_string!(i18n, playlist_search_placeholder).to_string()
                        prop:value=move || query.get()
                        on:input=move |e| set_query.set(event_target_value(&e))
                    />
                </div>
                {move || results.get().map(|tracks| {
                    if tracks.is_empty() {
                        return view! {
                            <p class="mt-2 text-sm text-ink-muted">{t_string!(i18n, common_nothing_found)}</p>
                        }
                        .into_any();
                    }
                    view! {
                        <div class="fade-in mt-2 max-h-64 overflow-y-auto rounded-xl border border-line bg-surface py-1 shadow-panel">
                            {tracks
                                .into_iter()
                                .map(|t| add_row(playlist_id, reload.clone(), toasts.clone(), i18n, t))
                                .collect_view()}
                        </div>
                    }
                    .into_any()
                })}
            </div>
        }
    }
}

fn add_row(
    playlist_id: i64,
    reload: Arc<dyn Fn() + Send + Sync>,
    toasts: Arc<ToastStore>,
    i18n: leptos_i18n::I18nContext<crate::i18n::Locale>,
    track: TrackView,
) -> impl IntoView {
    view! {
        <button
            class="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm text-ink hover:bg-surface-alt"
            on:click=move |_| {
                let reload = reload.clone();
                let toasts = toasts.clone();
                let track_id = track.id;
                let title = track.title.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    match api::add_playlist_track(playlist_id, track_id).await {
                        Ok(()) => {
                            toasts.success(t_string!(i18n, playlist_track_added, title = title.clone()));
                            reload();
                        }
                        Err(err) => toasts.error(err.localize(i18n)),
                    }
                });
            }
        >
            <span class="truncate">{track.title.clone()}</span>
            <span class="ml-auto shrink-0 text-xs text-ink-muted">{track.artist_name.clone()}</span>
        </button>
    }
}

// ---------------------------------------------------------------------------
// Tracks with remove/reorder
// ---------------------------------------------------------------------------

#[component]
fn PlaylistTracks(
    player: Arc<PlayerState>,
    tracks: Vec<TrackView>,
    playlist_id: i64,
    reload: Arc<dyn Fn() + Send + Sync>,
    toasts: Arc<ToastStore>,
) -> impl IntoView {
    let i18n = use_i18n();
    let current = player.current();

    // Reorder operates on the current order snapshot.
    let order = tracks.clone();
    let move_track: Arc<dyn Fn(usize, i32) + Send + Sync> = {
        let reload = reload.clone();
        let toasts = toasts.clone();
        Arc::new(move |index: usize, delta: i32| {
            let ids: Vec<i64> = order.iter().map(|t| t.id).collect();
            let target = index as i32 + delta;
            if target < 0 || target as usize >= ids.len() {
                return;
            }
            let mut ids = ids;
            ids.swap(index, target as usize);
            let reload = reload.clone();
            let toasts = toasts.clone();
            wasm_bindgen_futures::spawn_local(async move {
                if let Err(err) = api::reorder_playlist(playlist_id, &ids).await {
                    toasts.error(err.localize(i18n));
                }
                reload();
            });
        })
    };

    let rows: Vec<_> = tracks
        .iter()
        .cloned()
        .enumerate()
        .map(|(index, track)| {
            let is_current = move || {
                current
                    .get()
                    .as_ref()
                    .map(|t| t.id == track.id)
                    .unwrap_or(false)
            };
            let remove = {
                let reload = reload.clone();
                let toasts = toasts.clone();
                move |_| {
                    let reload = reload.clone();
                    let toasts = toasts.clone();
                    wasm_bindgen_futures::spawn_local(async move {
                        match api::remove_playlist_track(playlist_id, track.id).await {
                            Ok(()) => {
                                toasts.success(t_string!(i18n, playlist_track_removed).to_string());
                                reload();
                            }
                            Err(err) => toasts.error(err.localize(i18n)),
                        }
                    });
                }
            };
            let up = {
                let move_track = move_track.clone();
                move |_| move_track(index, -1)
            };
            let down = {
                let move_track = move_track.clone();
                move |_| move_track(index, 1)
            };
            let play = {
                let player = player.clone();
                let tracks = tracks.clone();
                move |_| player.play_context(tracks.clone(), index, true, QueueSource::Playlist(playlist_id))
            };
            let artist_name = track.artist_name.clone();

            // Play/pause поверх обложки: та же логика, что и клик по строке.
            let row_id = track.id;
            let playing = Signal::derive(move || {
                current
                    .get()
                    .as_ref()
                    .map(|t| t.id == row_id)
                    .unwrap_or(false)
            });
            let on_cover_play: Arc<dyn Fn() + Send + Sync> = {
                let player = player.clone();
                let tracks = tracks.clone();
                Arc::new(move || {
                    player.play_context(tracks.clone(), index, true, QueueSource::Playlist(playlist_id))
                })
            };

            view! {
                <tr
                    class=move || {
                        if is_current() {
                            "row-active cursor-pointer bg-surface-alt/60"
                        } else {
                            "cursor-pointer hover:bg-row-hover"
                        }
                    }
                    on:click=move |e: web_sys::MouseEvent| {
                        // Artist links navigate via the router; only plain
                        // clicks on the row play the track.
                        if crate::components::table::clicked_link(&e) {
                            return;
                        }
                        play(e);
                    }
                >
                    <td class="px-3 py-2 text-ink-muted">
                        {(index + 1).to_string()}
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
                        <span class="block truncate font-medium text-ink">{track.title.clone()}</span>
                    </td>
                    <td class="hidden px-3 py-2 md:table-cell">
                        <A
                            href=format!("/artists/{}", track.artist_id)
                            attr:class="block truncate text-ink-muted hover:text-primary hover:underline"
                        >
                            {artist_name}
                        </A>
                    </td>
                    <td class="px-3 py-2 text-right tabular-nums text-ink-muted">
                        {crate::api::format_duration(track.duration_ms)}
                    </td>
                    <td class="px-2 py-2">
                        <div class="flex items-center justify-end gap-0.5">
                            <button
                                class="rounded p-1 text-ink-faint hover:bg-surface-alt hover:text-ink disabled:opacity-30"
                                title=move || t_string!(i18n, playlist_move_up).to_string()
                                disabled=index == 0
                                on:click=move |e| { e.stop_propagation(); up(e); }
                            >
                                <svg class="h-3.5 w-3.5" viewBox="0 0 24 24" fill="none"
                                     stroke="currentColor" stroke-width="2.5" stroke-linecap="round">
                                    <path d="M6 15l6-6 6 6"/>
                                </svg>
                            </button>
                            <button
                                class="rounded p-1 text-ink-faint hover:bg-surface-alt hover:text-ink disabled:opacity-30"
                                title=move || t_string!(i18n, playlist_move_down).to_string()
                                disabled=index + 1 == tracks.len()
                                on:click=move |e| { e.stop_propagation(); down(e); }
                            >
                                <svg class="h-3.5 w-3.5" viewBox="0 0 24 24" fill="none"
                                     stroke="currentColor" stroke-width="2.5" stroke-linecap="round">
                                    <path d="M6 9l6 6 6-6"/>
                                </svg>
                            </button>
                            <button
                                class="rounded p-1 text-ink-faint hover:bg-danger-bg hover:text-danger"
                                title=move || t_string!(i18n, playlist_remove).to_string()
                                on:click=move |e| { e.stop_propagation(); remove(e); }
                            >
                                <IconTrash class="h-3.5 w-3.5"/>
                            </button>
                        </div>
                    </td>
                </tr>
            }
            .into_any()
        })
        .collect();

    view! {
        <div class="overflow-hidden rounded-xl border border-line">
            <div class="max-h-[60vh] overflow-y-auto">
                <table class="w-full border-collapse text-sm">
                    <thead class="sticky top-0 z-10 bg-surface-alt text-left text-xs uppercase tracking-wide text-ink-muted">
                        <tr>
                            <th class="w-10 px-3 py-2 font-medium">#</th>
                            <th class="w-14 px-3 py-2"></th>
                            <th class="px-3 py-2 font-medium">{move || t_string!(i18n, table_title).to_string()}</th>
                            <th class="hidden px-3 py-2 font-medium md:table-cell">{move || t_string!(i18n, table_artist).to_string()}</th>
                            <th class="px-3 py-2 text-right font-medium">{move || t_string!(i18n, table_duration).to_string()}</th>
                            <th class="px-2 py-2"></th>
                        </tr>
                    </thead>
                    <tbody>{rows}</tbody>
                </table>
            </div>
        </div>
    }
}
