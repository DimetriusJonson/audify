//! Artist page: header with cover, album shelf and full track list.

use std::sync::Arc;

use leptos::prelude::*;

use crate::api::{self, ApiError, ArtistDetail};
use crate::components::cards::{AlbumCard, Section};
use crate::components::table::TrackTable;
use crate::components::ui::Spinner;
use crate::i18n::{t_display, t_string, use_i18n};
use crate::pages::{DetailHeader, PageError, id_param};
use crate::state::{PlayerState, QueueSource, ToastStore};

#[component]
pub fn ArtistPage(player: Arc<PlayerState>, toasts: Arc<ToastStore>) -> impl IntoView {
    let i18n = use_i18n();
    let id = id_param();

    let (data, set_data) = signal(Option::<ArtistDetail>::None);
    let (error, set_error) = signal(Option::<ApiError>::None);

    // Cover URL nonce. Starts at the current time (ms) and is refreshed to a
    // fresh timestamp after every upload, so the `?v=` value can never collide
    // with one cached from an earlier session (a repeated `?v=1` would hit the
    // browser cache and show the old cover).
    let cover_v = RwSignal::new(js_sys::Date::now() as i64);

    // After a successful delete the artist is gone: leave the page.
    let navigate = leptos_router::hooks::use_navigate();
    let (deleted, set_deleted) = signal(false);
    Effect::new(move |_| {
        if deleted.get() {
            navigate("/", Default::default());
        }
    });

    Effect::new(move |_| {
        let Some(id) = id.get() else {
            set_error.set(Some(ApiError::Server(
                404,
                Some("artist_not_found".to_string()),
                String::new(),
            )));
            return;
        };
        let (set_data, set_error) = (set_data, set_error);
        wasm_bindgen_futures::spawn_local(async move {
            match api::get_artist(id).await {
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

    view! {
        <div class="fade-in">
            {move || {
                // Re-render the page body on locale switch (see album page).
                let _ = i18n.get_locale();
                if let Some(err) = error.get() {
                    return view! { <PageError text=move || err.localize(i18n) /> }.into_any();
                }
                match data.get() {
                    None => view! { <Spinner /> }.into_any(),
                    Some(detail) => {
                        let on_play: Arc<dyn Fn() + Send + Sync> = {
                            let player = player.clone();
                            let tracks = detail.tracks.clone();
                            let artist_id = detail.artist.id;
                            Arc::new(move || {
                                player.play_context(
                                    tracks.clone(),
                                    0,
                                    true,
                                    QueueSource::Artist(artist_id),
                                )
                            })
                        };

                        // Shuffle trigger: restart the artist's tracks in random
                        // order (play_context shuffles when the flag is on).
                        let on_shuffle: Arc<dyn Fn() + Send + Sync> = {
                            let player = player.clone();
                            let tracks = detail.tracks.clone();
                            let artist_id = detail.artist.id;
                            Arc::new(move || {
                                player.set_shuffle_on();
                                player.play_context(
                                    tracks.clone(),
                                    0,
                                    true,
                                    QueueSource::Artist(artist_id),
                                );
                            })
                        };

                        let meta = vec![
                            t_string!(i18n, metadata_field_artist).to_string(),
                            format!(
                                "{} · {}",
                                crate::count_tracks(detail.artist.track_count as usize, i18n),
                                crate::count_albums(detail.artist.album_count as usize, i18n),
                            ),
                            detail.artist.genre.clone().unwrap_or_default(),
                        ];

                        let albums = detail.albums.clone();
                        let tracks = detail.tracks.clone();

                        let on_delete: Arc<dyn Fn() + Send + Sync> = {
                            let toasts = toasts.clone();
                            let artist_id = detail.artist.id;
                            Arc::new(move || {
                                let toasts = toasts.clone();
                                wasm_bindgen_futures::spawn_local(async move {
                                    match api::delete_artist(artist_id).await {
                                        Ok(()) => {
                                            toasts.success(t_string!(i18n, artist_deleted).to_string());
                                            set_deleted.set(true);
                                        }
                                        Err(err) => toasts.error(err.localize(i18n)),
                                    }
                                });
                            })
                        };

                        // "Выбрать обложку": native image dialog, then the server
                        // copies the file into the library and updates the artist.
                        let on_pick_cover: Arc<dyn Fn() + Send + Sync> = {
                            let toasts = toasts.clone();
                            let artist_id = detail.artist.id;
                            Arc::new(move || {
                                let toasts = toasts.clone();
                                wasm_bindgen_futures::spawn_local(async move {
                                    let Some(path) =
                                        crate::components::import::pick_image().await
                                    else {
                                        return;
                                    };
                                    match api::set_artist_cover(artist_id, &path).await {
                                        Ok(()) => {
                                            toasts.success(t_string!(i18n, artist_cover_updated).to_string());
                                            // Unique `?v=` per upload: the browser must
                                            // refetch instead of reusing a cached cover.
                                            cover_v.set(js_sys::Date::now() as i64);
                                            // Refresh the page data so the new cover path
                                            // is part of the artist detail as well.
                                            if let Ok(fresh) = api::get_artist(artist_id).await {
                                                set_data.set(Some(fresh));
                                            }
                                        }
                                        Err(err) => toasts.error(err.localize(i18n)),
                                    }
                                });
                            })
                        };

                        view! {
                            <DetailHeader
                                kind="artist"
                                id=detail.artist.id
                                name=detail.artist.name.clone()
                                meta=meta
                                description=detail.artist.bio.clone()
                                tracks=detail.tracks.clone()
                                confirm_message=t_string!(
                                    i18n,
                                    artist_delete_confirm,
                                    name = detail.artist.name.clone()
                                )
                                on_play=on_play
                                on_delete=on_delete
                                on_pick_cover=on_pick_cover
                                cover_v=cover_v
                                cover_key=detail.artist.image_path.clone().unwrap_or_default()
                                player=player.clone()
                                on_shuffle=on_shuffle
                            />

                            {(!albums.is_empty()).then(|| {
                                // Collected up front so the component-children
                                // `move` closure does not capture `player` out
                                // of the outer reactive closure.
                                let cards = albums.into_iter()
                                    .map(|album| view! { <AlbumCard album player=player.clone() /> })
                                    .collect_view();
                                view! {
                                    <div class="mb-10">
                                        <Section title=move || t_display!(i18n, nav_albums).to_string()>{cards}</Section>
                                    </div>
                                }
                            })}

                            <TrackTable player=player.clone() toasts=toasts.clone() tracks=tracks show_album=true />
                        }
                        .into_any()
                    }
                }
            }}
        </div>
    }
}

/// Russian plural: one/few/many forms.
pub fn plural<'a>(n: i64, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    let n = n.abs();
    if n % 10 == 1 && n % 100 != 11 {
        one
    } else if matches!(n % 10, 2..=4) && !matches!(n % 100, 12..=14) {
        few
    } else {
        many
    }
}
