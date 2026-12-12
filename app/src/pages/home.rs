//! Home page: the recent-played shelf plus shelves of artists and playlists.

use std::sync::Arc;

use send_wrapper::SendWrapper;

use leptos::prelude::*;

use crate::api::{self, ArtistWithCounts, PlaylistSummary, RecentPlayed, SmartIndex};
use crate::components::cards::{
    AlbumCard, ArtistCard, PagedShelf, PlaylistCard, Section, cols_for_width, observe_width,
};
use crate::components::smart::{PresetCard, SmartCard, play_smart, preset_icon, stored_activity};
use crate::components::ui::{EmptyState, Spinner};
use crate::state::{ImportStore, PlayerState, ToastStore};

/// The home-page shelf: the "right now" suggestion plus preset cards filling
/// one row — the same number of cards as the «Недавние» grid has per row, so
/// the block depends on the window width like the other shelves do.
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

    // Columns of the shelf row: measured from the rendered width, exactly the
    // number of cards «Недавние» fits into one row. Provisional until the
    // first measurement corrects it.
    let (cols, set_cols) = signal(4usize);
    let shelf_ref = NodeRef::<leptos::html::Div>::new();
    observe_width(shelf_ref, move |width| {
        let n = cols_for_width(width, 176);
        if cols.get_untracked() != n {
            set_cols.set(n);
        }
    });

    // The header row is fitted to the cards actually rendered.
    let fit_cards = Signal::derive(move || {
        let slots = cols.get().saturating_sub(1);
        1 + index.get().map(|index| index.presets.len().min(slots)).unwrap_or(0)
    });

    view! {
        {move || index.get().map(|index| {
            // "Сейчас" + preset cards filling the rest of the row. Time-of-day
            // relevant presets come first, the rest keep their server order.
            let mut picks: Vec<_> = index.presets.to_vec();
            picks.sort_by_key(|p| match p.key.as_str() {
                "focus" => 0,
                "workout" => 1,
                "evening" => 2,
                _ => 3,
            });
            picks.truncate(cols.get().saturating_sub(1));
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

            view! {
                <Section title="Умные плейлисты" title_href="/smart" fit_cards=fit_cards shelf_ref=shelf_ref>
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
    let recent_toasts = toasts.clone();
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
                Some(recent) if recent.smart.is_empty() && recent.albums.is_empty()
                    && recent.artists.is_empty() && recent.playlists.is_empty() =>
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
                    // owned handle of the shared player. Smart playlists come
                    // first — they are what was played most recently.
                    let (smart, albums, artists, playlists) = (
                        recent.smart.clone(),
                        recent.albums.clone(),
                        recent.artists.clone(),
                        recent.playlists.clone(),
                    );
                    let total = smart.len() + albums.len() + artists.len() + playlists.len();
                    let shelf_player = recent_player.clone();
                    let shelf_toasts = recent_toasts.clone();
                    let item: SendWrapper<Arc<dyn Fn(usize) -> AnyView>> = SendWrapper::new(
                        Arc::new(move |i| {
                            let player = shelf_player.clone();
                            let toasts = shelf_toasts.clone();
                            if i < smart.len() {
                                view! { <SmartCard smart=smart[i].clone() player toasts /> }
                                    .into_any()
                            } else if i < smart.len() + albums.len() {
                                let album = albums[i - smart.len()].clone();
                                view! { <AlbumCard album player /> }.into_any()
                            } else if i < smart.len() + albums.len() + artists.len() {
                                let artist = artists[i - smart.len() - albums.len()].clone();
                                view! { <ArtistCard artist player /> }.into_any()
                            } else {
                                let playlist =
                                    playlists[i - smart.len() - albums.len() - artists.len()]
                                        .clone();
                                view! { <PlaylistCard playlist player /> }.into_any()
                            }
                        }),
                    );
                    // The arrows line up with the right edge of the last card
                    // in the rendered grid, which depends on the window width.
                    view! { <PagedShelf title="Недавние" total item card_width=176 storage_key="audify.shelf.page.recent".to_string() /> }.into_any()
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
                    view! { <PagedShelf title="Артисты" title_href="/artists" total item card_width=176 storage_key="audify.shelf.page.home-artists".to_string() /> }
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
                Some(view! { <PagedShelf title="Плейлисты" total item card_width=176 storage_key="audify.shelf.page.playlists".to_string() /> })
            }}
        </div>
    }
}
