//! Album page: cover header and the track list.

use std::sync::Arc;

use leptos::prelude::*;
use leptos_router::components::A;

use crate::api::{self, AlbumDetail};
use crate::components::gallery::AlbumGallery;
use crate::components::table::TrackTable;
use crate::components::ui::Spinner;
use crate::pages::{DetailHeader, PageError, id_param};
use crate::state::{PlayerState, QueueSource, ToastStore};

#[component]
pub fn AlbumPage(player: Arc<PlayerState>, toasts: Arc<ToastStore>) -> impl IntoView {
    let id = id_param();

    let (data, set_data) = signal(Option::<AlbumDetail>::None);
    let (error, set_error) = signal(Option::<String>::None);

    // After a successful delete the album is gone: `history.back()` would
    // leave the app entirely when the page was opened directly or by a link,
    // so navigate to the library instead (CODE_REVIEW №30).
    let (deleted, set_deleted) = signal(false);
    let navigate = leptos_router::hooks::use_navigate();
    Effect::new(move |_| {
        if !deleted.get() {
            return;
        }
        navigate("/library", Default::default());
    });

    Effect::new(move |_| {
        let Some(id) = id.get() else {
            set_error.set(Some("Альбом не найден".to_string()));
            return;
        };
        let (set_data, set_error) = (set_data, set_error);
        wasm_bindgen_futures::spawn_local(async move {
            match api::get_album(id).await {
                Ok(detail) => {
                    set_error.set(None);
                    set_data.set(Some(detail));
                }
                Err(err) => {
                    set_data.set(None);
                    set_error.set(Some(err.message()));
                }
            }
        });
    });

    view! {
        <div class="fade-in">
            {move || {
                if let Some(err) = error.get() {
                    return view! { <PageError text=err /> }.into_any();
                }
                match data.get() {
                    None => view! { <Spinner /> }.into_any(),
                    Some(detail) => {
                        let on_play: Arc<dyn Fn() + Send + Sync> = {
                            let player = player.clone();
                            let tracks = detail.tracks.clone();
                            let album_id = detail.album.id;
                            Arc::new(move || {
                                player.play_context(tracks.clone(), 0, true, QueueSource::Album(album_id))
                            })
                        };

                        // Shuffle trigger: restart the album's tracks in random
                        // order (play_context shuffles when the flag is on).
                        let on_shuffle: Arc<dyn Fn() + Send + Sync> = {
                            let player = player.clone();
                            let tracks = detail.tracks.clone();
                            let album_id = detail.album.id;
                            Arc::new(move || {
                                player.set_shuffle_on();
                                player.play_context(tracks.clone(), 0, true, QueueSource::Album(album_id));
                            })
                        };

                        let album = detail.album;
                        let year = album.year.map(|y| y.to_string()).unwrap_or_default();
                        let meta = vec![
                            "Альбом".to_string(),
                            format!(
                                "{} {}",
                                album.track_count,
                                crate::pages::artist::plural(
                                    album.track_count,
                                    "трек",
                                    "трека",
                                    "треков"
                                ),
                            ),
                            album.genre.clone().unwrap_or_default(),
                        ];
                        let tracks = detail.tracks.clone();

                        let on_delete: Arc<dyn Fn() + Send + Sync> = {
                            let toasts = toasts.clone();
                            let album_id = album.id;
                            Arc::new(move || {
                                let toasts = toasts.clone();
                                wasm_bindgen_futures::spawn_local(async move {
                                    match api::delete_album(album_id).await {
                                        Ok(()) => {
                                            toasts.success("Альбом удалён");
                                            set_deleted.set(true);
                                        }
                                        Err(err) => toasts.error(err.message()),
                                    }
                                });
                            })
                        };

                        // The gallery shows every imported image except the main
                        // cover, which already sits on the left of the header.
                        let cover_path = album.cover_path.clone();
                        let gallery: Vec<_> = detail
                            .images
                            .into_iter()
                            .filter(|image| cover_path.as_deref() != Some(image.path.as_str()))
                            .collect();
                        let aside = if gallery.is_empty() {
                            view! { <span></span> }.into_any()
                        } else {
                            view! { <AlbumGallery images=gallery /> }.into_any()
                        };

                        view! {
                            <DetailHeader
                                kind="album"
                                id=album.id
                                name=album.title.clone()
                                meta=meta
                                description=None
                                tracks=detail.tracks.clone()
                                confirm_message=format!(
                                    "Альбом «{}» и все его треки будут удалены безвозвратно.",
                                    album.title
                                )
                                on_play=on_play
                                on_delete=on_delete
                                aside=aside
                                player=player.clone()
                                on_shuffle=on_shuffle
                            />
                            <p class="-mt-3 mb-6 text-sm text-ink-muted">
                                <A
                                    href=format!("/artists/{}", album.artist_id)
                                    attr:class="hover:text-primary hover:underline"
                                >
                                    {album.artist_name.clone()}
                                </A>
                                {(!year.is_empty()).then(|| view! { <span class="ml-2">{format!("· {year}")}</span> })}
                            </p>

                            <h2 class="text-2xl font-bold tracking-tight text-ink">
                                <A
                                    href=format!("/albums/{}", album.id)
                                    attr:class="transition-colors hover:text-primary"
                                >
                                    {album.title.clone()}
                                </A>
                            </h2>

                            <TrackTable player=player.clone() toasts=toasts.clone() tracks=tracks show_album=false />
                        }
                        .into_any()
                    }
                }
            }}
        </div>
    }
}
