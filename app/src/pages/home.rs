//! Home page: the recent-played shelf plus shelves of artists and playlists.

use std::sync::Arc;

use send_wrapper::SendWrapper;

use leptos::prelude::*;

use crate::api::{self, ArtistWithCounts, PlaylistSummary, RecentPlayed, SmartIndex};
use crate::components::cards::{AlbumCard, ArtistCard, PagedShelf, PlaylistCard, Section};
use crate::components::smart::{PresetCard, play_smart, preset_icon, stored_activity};
use crate::components::ui::{EmptyState, Spinner};
use crate::state::{ImportStore, PlayerState, ToastStore};

/// The home-page shelf: the "right now" suggestion plus a few preset cards.
/// Hidden entirely when the smart index cannot be fetched (empty library).
#[component]
fn SmartShelf(player: Arc<PlayerState>, toasts: Arc<ToastStore>) -> impl IntoView {
    let (index, set_index) = signal(Option::<SmartIndex>::None);

    Effect::new(move |_| {
        let set_index = set_index;
        // Personalize the shelf with the stored activity (CODE_REVIEW №23).
        let activity = stored_activity();
        wasm_bindgen_futures::spawn_local(async move {
            if let Ok(index) = api::smart_index(activity.as_deref()).await {
                set_index.set(Some(index));
            }
        });
    });

    view! {
        {move || index.get().map(|index| {
            // "Сейчас" + up to three popular presets.
            let mut picks: Vec<_> = index.presets.iter()
                .filter(|p| matches!(p.key.as_str(), "focus" | "workout" | "evening"))
                .cloned()
                .collect();
            picks.sort_by_key(|p| match p.key.as_str() {
                "focus" => 0,
                "workout" => 1,
                _ => 2,
            });
            let suggestion = index.suggestion.clone();
            let shelf_player = player.clone();
            let shelf_toasts = toasts.clone();
            let cards: Vec<_> = picks.into_iter().map(|preset| view! {
                <PresetCard
                    player=shelf_player.clone()
                    toasts=shelf_toasts.clone()
                    key=preset.key
                    title=preset.title
                    description=preset.description
                    icon=preset.icon
                    track_count=preset.track_count
                    available=preset.available
                    provisional=preset.provisional
                />
            }.into_any()).collect();
            // The «Сейчас» tile plus the preset cards: the section header is
            // fitted to exactly this many cards.
            let card_count = 1 + cards.len();

            view! {
                <Section title="Умные плейлисты" title_href="/smart" href="/smart" fit_cards=card_count>
                    // Карточка «Сейчас» — первой, с кнопкой мгновенного запуска.
                    <div class="flex w-44 shrink-0 snap-start flex-col gap-1 rounded-xl border border-line bg-surface p-4">
                        <span class="text-primary">{preset_icon("sparkles", "h-7 w-7")}</span>
                        <span class="truncate font-semibold text-ink">{suggestion.title.clone()}</span>
                        <span class="line-clamp-2 text-xs text-ink-muted">{suggestion.reason.clone()}</span>
                        <button
                            class="mt-auto self-start rounded-full bg-primary px-3 py-1.5 text-xs font-medium text-primary-ink transition-colors hover:bg-primary-hover"
                            on:click={
                                let shelf_player = shelf_player.clone();
                                let shelf_toasts = shelf_toasts.clone();
                                let suggestion_key = suggestion.key.clone();
                                move |_| {
                                    let activity = stored_activity();
                                    play_smart(
                                        shelf_player.clone(),
                                        shelf_toasts.clone(),
                                        suggestion_key.clone(),
                                        activity,
                                    );
                                }
                            }
                        >
                            "Играть"
                        </button>
                    </div>
                    {cards}
                </Section>
            }
        })}
    }
}

#[component]
pub fn HomePage(
    player: Arc<PlayerState>,
    toasts: Arc<ToastStore>,
    imports: Arc<ImportStore>,
) -> impl IntoView {
    let (recent, set_recent) = signal(Option::<RecentPlayed>::None);
    let (artists, set_artists) = signal(Option::<Vec<ArtistWithCounts>>::None);
    let (playlists, set_playlists) = signal(Option::<Vec<PlaylistSummary>>::None);
    // CODE_REVIEW №27: the shelves used to swallow fetch errors and stay on an
    // endless spinner. The flag turns the spinner into a retry prompt instead;
    // bumping `reload` re-runs the effect below.
    let (error, set_error) = signal(false);
    let (reload, set_reload) = signal(0u32);

    // Also depends on `player.history_version`: every reported listen bumps it,
    // so «Недавние» refreshes as soon as a track starts playing — no reload.
    // And on `imports.finished()`: a completed import bumps it, so the artists
    // and playlists shelves refresh right after the import settles.
    let history_player = player.clone();
    let import_store = imports.clone();
    Effect::new(move |_| {
        let (set_recent, set_artists, set_playlists, set_error) =
            (set_recent, set_artists, set_playlists, set_error);
        let _ = reload.get();
        let _ = history_player.history_version.get();
        let _ = import_store.finished().get();
        wasm_bindgen_futures::spawn_local(async move {
            if let Ok(list) = api::recent(12).await {
                set_recent.set(Some(list));
            } else {
                set_error.set(true);
            }
            if let Ok(list) = api::list_artists().await {
                set_artists.set(Some(list));
            }
            if let Ok(list) = api::list_playlists().await {
                set_playlists.set(Some(list));
            }
        });
    });

    // Opens the app-level create-playlist dialog (no seed track here).
    let open_dialog = {
        let dialog = crate::app::stores().dialog.clone();
        move || {
            let on_created: Arc<dyn Fn(PlaylistSummary) + Send + Sync> =
                Arc::new(move |playlist: PlaylistSummary| {
                    set_playlists.update(|list| {
                        if let Some(list) = list {
                            list.push(playlist);
                        }
                    });
                });
            dialog.show(None, on_created);
        }
    };

    // Each shelf renders its cards inside its own view closure, so every closure
    // needs its own handle of the shared player and of the dialog opener.
    let recent_player = player.clone();
    let artists_player = player.clone();
    let playlists_player = player.clone();
    let open_for_recent = open_dialog.clone();
    let open_for_playlists = open_dialog.clone();

    view! {
        <div class="flex flex-col gap-10">
            {move || match recent.get() {
                None if error.get() => view! {
                    <div class="py-16 text-center text-sm text-ink-soft">
                        "Не удалось загрузить главную страницу. "
                        <button
                            class="font-medium text-accent hover:underline"
                            on:click=move |_| set_reload.update(|n| *n += 1)
                        >
                            "Повторить"
                        </button>
                    </div>
                }
                    .into_any(),
                None => view! { <Spinner /> }.into_any(),
                Some(recent) if recent.albums.is_empty() && recent.artists.is_empty()
                    && recent.playlists.is_empty() =>
                {
                    // Nothing played yet: greet an empty library, hide the block
                    // when the library already has content.
                    match artists.get() {
                        Some(list) if list.is_empty() => {
                            // Fresh local per run: the button closure must not move
                            // the captured opener out of this reactive closure.
                            let open = open_for_recent.clone();
                            view! {
                                <EmptyState
                                    title="Библиотека пуста"
                                    hint="Импортируйте музыкальные файлы, чтобы начать. Поддерживаются mp3, flac, ogg, wav, m4a и aac."
                                >
                                    <button
                                        class="rounded-lg bg-primary px-4 py-2 font-medium text-primary-ink hover:bg-primary-hover"
                                        on:click=move |_| open()
                                    >
                                        "Создать первый плейлист"
                                    </button>
                                </EmptyState>
                            }
                            .into_any()
                        }
                        _ => ().into_any(),
                    }
                }
                Some(recent) => {
                    // Cards are built on demand, one per visible slot: the shelf
                    // keeps at most two rows on screen and pages through the
                    // rest with its ‹ / › buttons. Each builder needs its own
                    // owned handle of the shared player.
                    let (albums, artists, playlists) =
                        (recent.albums.clone(), recent.artists.clone(), recent.playlists.clone());
                    let total = albums.len() + artists.len() + playlists.len();
                    let shelf_player = recent_player.clone();
                    let item: SendWrapper<Arc<dyn Fn(usize) -> AnyView>> = SendWrapper::new(
                        Arc::new(move |i| {
                            let player = shelf_player.clone();
                            if i < albums.len() {
                                view! { <AlbumCard album=albums[i].clone() player /> }.into_any()
                            } else if i < albums.len() + artists.len() {
                                let artist = artists[i - albums.len()].clone();
                                view! { <ArtistCard artist player /> }.into_any()
                            } else {
                                let playlist = playlists[i - albums.len() - artists.len()].clone();
                                view! { <PlaylistCard playlist player /> }.into_any()
                            }
                        }),
                    );
                    // The arrows line up with the right edge of the 4th card —
                    // the widest row on the home page (the smart shelf ends there
                    // with its "Показать все").
                    view! { <PagedShelf title="Недавние" total item card_width=176 fit_cards=4 /> }.into_any()
                }
            }}

            <SmartShelf player=player.clone() toasts=toasts.clone() />

            {move || artists.get().and_then(|list| {
                (!list.is_empty()).then(|| {
                    // Two rows of artist cards, paged with ‹ / ›; each builder
                    // gets its own owned handle of the player and of the list.
                    let total = list.len();
                    let player = artists_player.clone();
                    let item: SendWrapper<Arc<dyn Fn(usize) -> AnyView>> = SendWrapper::new(
                        Arc::new(move |i| {
                            view! {
                                <ArtistCard artist=list[i].clone() player=player.clone() />
                            }
                            .into_any()
                        }),
                    );
                    view! { <PagedShelf title="Артисты" total item card_width=176 fit_cards=4 /> }
                })
            })}

            {move || {
                // The "new playlist" tile is always the first card, so it stays
                // on the first page; the shelf closure needs its own owned
                // handles of the player and of the dialog opener.
                let list: Vec<PlaylistSummary> = playlists.get().unwrap_or_default();
                let total = list.len() + 1;
                let open = open_for_playlists.clone();
                let cards_player = playlists_player.clone();
                let item: SendWrapper<Arc<dyn Fn(usize) -> AnyView>> = SendWrapper::new(
                    Arc::new(move |i| {
                        if i == 0 {
                            let open = open.clone();
                            view! {
                                <button
                                    class="flex h-60 w-44 shrink-0 snap-start flex-col items-center justify-center gap-2 rounded-xl border-2 border-dashed border-line text-sm font-medium text-ink-muted transition-colors hover:border-primary hover:text-primary"
                                    on:click=move |_| open()
                                >
                                    <svg class="h-6 w-6" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                                         stroke-width="2" stroke-linecap="round">
                                        <path d="M12 5v14M5 12h14"/>
                                    </svg>
                                    "Новый плейлист"
                                </button>
                            }
                            .into_any()
                        } else {
                            let playlist = list[i - 1].clone();
                            view! { <PlaylistCard playlist player=cards_player.clone() /> }.into_any()
                        }
                    }),
                );
                Some(view! { <PagedShelf title="Плейлисты" total item card_width=176 fit_cards=4 /> })
            }}
        </div>
    }
}
