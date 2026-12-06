//! Album page: cover header and the track list.

use std::sync::Arc;

use leptos::prelude::*;

use crate::api::{self, AlbumDetail};
use crate::components::table::TrackTable;
use crate::components::ui::Spinner;
use crate::pages::{DetailHeader, PageError, id_param};
use crate::state::{PlayerState, ToastStore};

#[component]
pub fn AlbumPage(player: Arc<PlayerState>, toasts: Arc<ToastStore>) -> impl IntoView {
    let _ = toasts;
    let id = id_param();

    let (data, set_data) = signal(Option::<AlbumDetail>::None);
    let (error, set_error) = signal(Option::<String>::None);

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
                            Arc::new(move || player.play_context(tracks.clone(), 0, true, None))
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

                        view! {
                            <DetailHeader
                                kind="album"
                                id=album.id
                                name=album.title.clone()
                                meta=meta
                                description=None
                                tracks=detail.tracks.clone()
                                on_play=on_play
                            />
                            <p class="-mt-3 mb-6 text-sm text-ink-muted">
                                <a
                                    href=format!("/artists/{}", album.artist_id)
                                    class="hover:text-primary hover:underline"
                                >
                                    {album.artist_name.clone()}
                                </a>
                                {(!year.is_empty()).then(|| view! { <span class="ml-2">{format!("· {year}")}</span> })}
                            </p>

                            <TrackTable player=player.clone() tracks=tracks show_album=false />
                        }
                        .into_any()
                    }
                }
            }}
        </div>
    }
}
