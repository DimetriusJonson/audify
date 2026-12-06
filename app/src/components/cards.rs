//! Horizontal-scroll card shelves used on the home page and detail pages.

use leptos::prelude::*;
use leptos_router::components::A;

use crate::api::{AlbumWithArtist, ArtistWithCounts, PlaylistSummary};
use crate::components::cover::Cover;

#[component]
pub fn AlbumCard(album: AlbumWithArtist) -> impl IntoView {
    let title = album.title.clone();
    let title_cover = album.title.clone();
    view! {
        <div class="w-44 shrink-0 snap-start">
            <A href=format!("/albums/{}", album.id) attr:class="block group">
                <Cover
                    kind="album"
                    id=album.id
                    name=title_cover
                    class="w-full"
                />
            </A>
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
pub fn ArtistCard(artist: ArtistWithCounts) -> impl IntoView {
    view! {
        <a href=format!("/artists/{}", artist.id) class="w-36 shrink-0 snap-start text-center">
            <Cover
                kind="artist"
                id=artist.id
                name=artist.name.clone()
                class="w-full rounded-full"
            />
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
pub fn PlaylistCard(playlist: PlaylistSummary) -> impl IntoView {
    view! {
        <a href=format!("/playlists/{}", playlist.id) class="w-44 shrink-0 snap-start">
            <Cover
                kind="playlist"
                id=playlist.id
                name=playlist.title.clone()
                class="w-full"
            />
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
pub fn CardShelf(children: Children) -> impl IntoView {
    view! {
        <div class="-mx-1 flex snap-x gap-4 overflow-x-auto px-1 pb-2">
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
