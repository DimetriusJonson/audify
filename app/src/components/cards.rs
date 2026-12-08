//! Horizontal-scroll card shelves used on the home page and detail pages.

use std::sync::Arc;

use leptos::prelude::*;
use leptos_router::components::A;

use crate::api::{self, AlbumWithArtist, ArtistWithCounts, PlaylistSummary};
use crate::components::cover::Cover;
use crate::components::icons::{IconPause, IconPlay};
use crate::state::{PlayerState, QueueSource};

/// What a card's Play button loads when pressed: the collection's first track.
#[derive(Clone, Copy)]
enum CardQueue {
    Artist(i64),
    Album(i64),
    Playlist(i64),
}

/// The centred Play/Pause button on a card. While the card's own collection is
/// the one on the decks it shows Pause and stops pulsing; pressing it then
/// toggles playback. Otherwise it fetches the collection's tracks, starts the
/// first one — which opens the player panel — and attributes playlist queues.
#[component]
fn CardPlayButton(player: Arc<PlayerState>, queue: CardQueue) -> impl IntoView {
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
                let playing = decks_for_class() && is_playing.get();
                format!(
                    "absolute left-1/2 top-1/2 flex h-11 w-11 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full bg-primary text-primary-ink transition-transform hover:scale-105{}",
                    if playing { "" } else { " play-pulse" },
                )
            }
            aria-label=move || {
                if decks_for_label() && is_playing.get() {
                    "Пауза"
                } else {
                    "Играть"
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

#[component]
pub fn AlbumCard(album: AlbumWithArtist, player: Arc<PlayerState>) -> impl IntoView {
    let title = album.title.clone();
    let title_cover = album.title.clone();
    view! {
        <div class="w-44 shrink-0 snap-start">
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
            <a href=format!("/albums/{}", album.id) class="mt-2 block truncate text-sm font-medium text-ink hover:text-primary">
                {title}
            </a>
            <a href=format!("/artists/{}", album.artist_id) class="block truncate text-xs text-ink-muted hover:text-primary">
                {album.artist_name.clone()}
            </a>
            {album.year.map(|year| view! { <span class="text-xs text-ink-faint">{year.to_string()}</span> })}
        </div>
    }
}

#[component]
pub fn ArtistCard(artist: ArtistWithCounts, player: Arc<PlayerState>) -> impl IntoView {
    view! {
        <a href=format!("/artists/{}", artist.id) class="w-36 shrink-0 snap-start text-center">
            <div class="relative">
                <Cover
                    kind="artist"
                    id=artist.id
                    name=artist.name.clone()
                    class="w-full rounded-full"
                />
                <CardPlayButton player=player queue=CardQueue::Artist(artist.id) />
            </div>
            <span class="mt-2 block truncate text-sm font-medium text-ink hover:text-primary">
                {artist.name.clone()}
            </span>
            <span class="block truncate text-xs text-ink-muted">
                {artist.track_count.to_string()} " тр."
            </span>
        </a>
    }
}

#[component]
pub fn PlaylistCard(playlist: PlaylistSummary, player: Arc<PlayerState>) -> impl IntoView {
    view! {
        <a href=format!("/playlists/{}", playlist.id) class="w-44 shrink-0 snap-start">
            <div class="relative">
                <Cover
                    kind="playlist"
                    id=playlist.id
                    name=playlist.title.clone()
                    class="w-full"
                />
                <CardPlayButton player=player queue=CardQueue::Playlist(playlist.id) />
            </div>
            <span class="mt-2 block truncate text-sm font-medium text-ink hover:text-primary">
                {playlist.title.clone()}
            </span>
            <span class="block text-xs text-ink-muted">
                {playlist.track_count.to_string()} " треков"
            </span>
        </a>
    }
}

#[component]
pub fn CardShelf(
    children: Children,
    /// Lay cards out in wrapped rows instead of a horizontal scroller.
    #[prop(optional)]
    wrap: bool,
) -> impl IntoView {
    let class = if wrap {
        "flex flex-wrap gap-4"
    } else {
        "-mx-1 flex snap-x gap-4 overflow-x-auto px-1 pb-2"
    };
    view! {
        <div class=class>
            {children()}
        </div>
    }
}

/// Wraps a section: title + optional "view all" link + shelf.
#[component]
pub fn Section(
    title: &'static str,
    #[prop(optional)] href: Option<&'static str>,
    children: Children,
) -> impl IntoView {
    view! {
        <section>
            <div class="mb-3 flex items-center justify-between">
                <h2 class="text-xl font-semibold text-ink">{title}</h2>
                {href.map(|href| view! {
                    <a href=href class="text-sm font-medium text-primary hover:text-primary-hover">
                        "Показать все"
                    </a>
                })}
            </div>
            <CardShelf>{children()}</CardShelf>
        </section>
    }
}
