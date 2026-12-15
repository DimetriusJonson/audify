//! The dedicated "Артисты" page: the same card shelf as the artists block on
//! the home page — the paged grid of `ArtistCard`s with the ‹ / › buttons.

use std::sync::Arc;

use send_wrapper::SendWrapper;

use leptos::prelude::*;

use crate::api::{self, ArtistWithCounts};
use crate::components::cards::{ArtistCard, PagedShelf};
use crate::components::ui::{EmptyState, Spinner};
use crate::i18n::{t_display, use_i18n};
use crate::state::PlayerState;

#[component]
pub fn ArtistsPage(player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    let (artists, set_artists) = signal(Option::<Vec<ArtistWithCounts>>::None);
    // Same retry pattern as the home page: a failed fetch turns the spinner
    // into a prompt instead of an endless spinner; bumping `reload` re-runs
    // the effect below.
    let (error, set_error) = signal(false);
    let (reload, set_reload) = signal(0u32);

    // Also depends on `imports.finished()`: a completed import bumps it, so
    // the shelf refreshes right after the import settles.
    let import_store = crate::app::stores().imports;
    Effect::new(move |_| {
        let (set_artists, set_error) = (set_artists, set_error);
        let _ = reload.get();
        let _ = import_store.finished().get();
        wasm_bindgen_futures::spawn_local(async move {
            match api::list_artists().await {
                Ok(list) => set_artists.set(Some(list)),
                Err(_) => set_error.set(true),
            }
        });
    });

    view! {
        // Page header: the title. The "Назад" button above the content is
        // rendered globally by `BackUnlessHome` in app.rs. The description
        // lives in the shelf's header row, next to the paging arrows, so no
        // empty strip is left between the two.
        <div class="mb-4">
            <h1 class="text-3xl font-bold text-ink">
                {move || t_display!(i18n, nav_artists).to_string()}
            </h1>
        </div>
        {move || match artists.get() {
            None if error.get() => view! {
                <div class="py-16 text-center text-sm text-ink-soft">
                    {move || t_display!(i18n, artists_load_failed).to_string()}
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
                    title=move || t_display!(i18n, artists_empty_title).to_string()
                    hint=move || t_display!(i18n, artists_empty_hint).to_string()
                />
            }
                .into_any(),
            Some(list) => {
                // Three rows of artist cards, paged with ‹ / ›; each builder
                // gets its own owned handle of the player and of the list —
                // the same cards as the home-page artists block. The shelf has
                // no title of its own: the page header above says «Артисты»,
                // and the description shares the shelf's header row with the
                // arrows.
                let total = list.len();
                let player = player.clone();
                let item: SendWrapper<Arc<dyn Fn(usize) -> AnyView>> = SendWrapper::new(
                    Arc::new(move |i| {
                        view! {
                            <ArtistCard artist=list[i].clone() player=player.clone() />
                        }
                        .into_any()
                    }),
                );
                view! {
                    <PagedShelf total item card_width=176 rows=3 storage_key="audify.shelf.page.artists".to_string()>
                        <p class="max-w-2xl text-sm text-ink-muted">
                            {move || t_display!(i18n, artists_intro).to_string()}
                        </p>
                    </PagedShelf>
                }.into_any()
            }
        }}
    }
}
