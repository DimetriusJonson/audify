//! Library page: the full track list with pagination.

use std::sync::Arc;

use leptos::prelude::*;

use crate::api::{self, TrackView};
use crate::components::metadata::MetadataBanner;
use crate::components::table::{PlayShuffleBar, TrackTable};
use crate::components::ui::{EmptyState, Spinner};
use crate::i18n::{t_display, use_i18n};
use crate::state::{PlayerState, ToastStore};

const PAGE_SIZE: i64 = 50;

#[component]
pub fn LibraryPage(player: Arc<PlayerState>, toasts: Arc<ToastStore>) -> impl IntoView {
    let i18n = use_i18n();
    let (tracks, set_tracks) = signal(Option::<Vec<TrackView>>::None);
    let (total, set_total) = signal(0i64);
    let (offset, set_offset) = signal(0i64);
    // CODE_REVIEW №27: an API failure must not render as "library empty".
    // Bumping `reload` re-runs the effect below.
    let (error, set_error) = signal(false);
    let (reload, set_reload) = signal(0u32);

    Effect::new(move |_| {
        let offset = offset.get();
        let _ = reload.get();
        let (set_tracks, set_total, set_error) = (set_tracks, set_total, set_error);
        wasm_bindgen_futures::spawn_local(async move {
            match api::list_tracks(PAGE_SIZE, offset).await {
                Ok(page) => {
                    set_error.set(false);
                    set_total.set(page.total);
                    if offset == 0 {
                        set_tracks.set(Some(page.tracks));
                    } else {
                        set_tracks.update(|list| {
                            if let Some(list) = list {
                                list.extend(page.tracks);
                            }
                        });
                    }
                }
                Err(_) => {
                    set_error.set(true);
                    set_tracks.set(None);
                }
            }
        });
    });

    let has_more = move || {
        let total = total.get();
        offset.get() + PAGE_SIZE < total
    };

    view! {
        <div>
            <h1 class="mb-4 text-2xl font-bold text-ink">
                {move || t_display!(i18n, library_all_tracks).to_string()}
            </h1>
            {move || match tracks.get() {
                None if error.get() => view! {
                    <div class="py-16 text-center text-sm text-ink-soft">
                        {move || t_display!(i18n, library_load_failed).to_string()}
                        <button
                            class="font-medium text-accent hover:underline"
                            on:click=move |_| set_reload.update(|n| *n += 1)
                        >
                            {move || t_display!(i18n, common_retry).to_string()}
                        </button>
                    </div>
                }
                .into_any(),
                None => view! { <Spinner /> }.into_any(),
                Some(list) if list.is_empty() => view! {
                    <EmptyState
                        title=move || t_display!(i18n, library_empty_title).to_string()
                        hint=move || t_display!(i18n, library_empty_hint).to_string()
                    ></EmptyState>
                }
                .into_any(),
                Some(list) => view! {
                    <>
                        <MetadataBanner metadata=crate::app::stores().metadata toasts=toasts.clone() />
                        <PlayShuffleBar player=player.clone() tracks=list.clone() />
                        <TrackTable player=player.clone() toasts=toasts.clone() tracks=list show_album=true />
                        {has_more().then(|| view! {
                            <div class="mt-4 text-center">
                                <button
                                    class="rounded-lg border border-line px-4 py-2 text-sm font-medium text-ink transition-colors hover:bg-surface-alt"
                                    on:click=move |_| set_offset.update(|o| *o += PAGE_SIZE)
                                >
                                    {move || t_display!(i18n, common_show_more).to_string()}
                                </button>
                            </div>
                        })}
                    </>
                }
                .into_any(),
            }}
        </div>
    }
}
