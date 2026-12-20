//! The App component: shell, router, player panel, toasts and import progress.

use std::sync::Arc;

use gloo_storage::{LocalStorage, Storage};
use leptos::prelude::*;
use leptos_meta::{Stylesheet, Title, provide_meta_context};
use leptos_router::components::{A, Outlet, ParentRoute, Route, Router, Routes};
use leptos_router::path;

use crate::components::create_playlist::{CreatePlaylistHost, CreatePlaylistStore};
use crate::components::fullscreen::FullscreenPlayer;
use crate::components::import::ImportProgress;
use crate::components::layout::Header;
use crate::components::library_settings::{LibraryBanner, LibraryMoveCard};
use crate::components::player::PlayerPanel;
use crate::components::toast::ToastHost;
use crate::components::ui::BackButton;
use crate::components::update_banner::UpdateBanner;
use crate::pages::album::AlbumPage;
use crate::pages::artist::ArtistPage;
use crate::pages::artists::ArtistsPage;
use crate::pages::home::HomePage;
use crate::pages::library::LibraryPage;
use crate::pages::playlist::PlaylistPage;
use crate::pages::settings::SettingsPage;
use crate::pages::smart::{SmartIndexPage, SmartPlaylistPage};
use crate::state::{
    AnalysisStore, ImportStore, LibraryStore, MetadataStore, PlayerState, SharedEvents, StyleStore,
    ThemeStore, ToastStore,
};
use crate::update_store::UpdateStore;
use crate::i18n::{t_display, I18nContextProvider, Locale, use_i18n};

/// Restores the persisted locale (`localStorage["lang"]`). The provider picks
/// the browser language as the initial locale and re-applies it from its own
/// internal effect on the next tick, so this effect subscribes to the active
/// locale and re-applies the saved choice after any such overwrite — otherwise
/// the browser language can win the effect-ordering race and the user's
/// selection is lost on the next start.
#[component]
fn LocaleBootstrap() -> impl IntoView {
    let i18n = use_i18n();
    Effect::new(move |_| {
        let saved: String = LocalStorage::get("lang").unwrap_or_default();
        if let Ok(locale) = saved.parse::<Locale>()
            && locale != i18n.get_locale()
        {
            i18n.set_locale(locale);
        }
    });
}

#[component]
pub fn App() -> impl IntoView {
    provide_meta_context();

    view! {
        <I18nContextProvider>
            <LocaleBootstrap />
            <AppShell />
        </I18nContextProvider>
    }
}

#[component]
fn AppShell() -> impl IntoView {
    let i18n = use_i18n();

    let theme = Arc::new(ThemeStore::new());
    let style = Arc::new(StyleStore::new());
    let toasts = Arc::new(ToastStore::new());
    let player = Arc::new(PlayerState::new());
    // One SSE connection shared by both progress stores (CODE_REVIEW №25).
    let events = Arc::new(SharedEvents::new());
    let imports = Arc::new(ImportStore::new(events.clone()));
    let analysis = Arc::new(AnalysisStore::new(events.clone()));
    let metadata = Arc::new(MetadataStore::new(events));
    let dialog = Arc::new(CreatePlaylistStore::new());
    let update = Arc::new(UpdateStore::new(toasts.clone(), i18n));
    // Папка библиотеки и перенос (план `doc/library-folder-plan.md` §8.5).
    let library = Arc::new(LibraryStore::new());

    // One-time wiring: ticker, shortcuts, settings mirror, SSE subscriptions.
    player.clone().install(toasts.clone(), i18n);
    imports.connect(toasts.clone(), i18n);
    analysis.connect(toasts.clone(), i18n);
    metadata.connect(toasts.clone(), i18n);
    library.connect(toasts.clone(), i18n);
    library.refresh();
    // Route views are plain `fn` items (they must be `Send + Clone`), so the
    // shared stores travel through a thread-local instead of reactive context.
    STORES.with(|cell| {
        *cell.borrow_mut() = Some(Stores {
            player: player.clone(),
            toasts: toasts.clone(),
            dialog: dialog.clone(),
            analysis: analysis.clone(),
            imports: imports.clone(),
            metadata: metadata.clone(),
            library: library.clone(),
            style: style.clone(),
        })
    });

    view! {
        <Stylesheet id="leptos" href="/pkg/audify.css"/>
        <Title text="Audify"/>

        <Router>
            <div class="flex h-screen flex-col bg-app text-ink">
                <Header
                    imports=imports.clone()
                    toasts=toasts.clone()
                    theme=theme
                    update=update.clone()
                />

                <UpdateBanner update=update />

                <LibraryBanner library=library.clone() toasts=toasts.clone() />

                <main class="min-h-0 flex-1 overflow-y-auto">
                    <div class="mx-auto w-full max-w-6xl px-4 py-8 md:px-6">
                        <BackUnlessHome />
                        <Routes fallback=NotFound>
                            <Route path=path!("/") view=HomePageView />
                            <ParentRoute path=path!("/artists") view=Outlet>
                                <Route path=path!("/") view=ArtistsPageView />
                                <Route path=path!(":id") view=ArtistPageView />
                            </ParentRoute>
                            <ParentRoute path=path!("/albums") view=Outlet>
                                <Route path=path!(":id") view=AlbumPageView />
                            </ParentRoute>
                            <ParentRoute path=path!("/playlists") view=Outlet>
                                <Route path=path!(":id") view=PlaylistPageView />
                            </ParentRoute>
                            <ParentRoute path=path!("/smart") view=Outlet>
                                <Route path=path!("/") view=SmartIndexPageView />
                                <Route path=path!(":key") view=SmartPlaylistPageView />
                            </ParentRoute>
                            <Route path=path!("/tracks") view=LibraryPageView />
                            <Route path=path!("/settings") view=SettingsPageView />
                        </Routes>
                    </div>
                </main>

                <PlayerPanel player=player.clone() />
                <FullscreenPlayer player=player.clone() />
                <ImportProgress imports=imports.clone() />
                <LibraryMoveCard library=library.clone() toasts=toasts.clone() />
                <CreatePlaylistHost store=dialog toasts=toasts.clone() />
                <ToastHost toasts=toasts.clone() />
            </div>
        </Router>
    }
}

// ---------------------------------------------------------------------------
// Route views
// ---------------------------------------------------------------------------

thread_local! {
    static STORES: std::cell::RefCell<Option<Stores>> = const { std::cell::RefCell::new(None) };
}

pub fn stores() -> Stores {
    STORES.with(|cell| cell.borrow().clone()).expect("stores set by App")
}

/// Shared handles every page needs.
#[derive(Clone)]
pub struct Stores {
    pub player: Arc<PlayerState>,
    pub toasts: Arc<ToastStore>,
    pub dialog: Arc<CreatePlaylistStore>,
    pub analysis: Arc<AnalysisStore>,
    pub imports: Arc<ImportStore>,
    pub metadata: Arc<MetadataStore>,
    pub library: Arc<LibraryStore>,
    pub style: Arc<StyleStore>,
}

#[component]
fn HomePageView() -> impl IntoView {
    let s = stores();
    view! { <HomePage player=s.player toasts=s.toasts imports=s.imports /> }
}

#[component]
fn ArtistsPageView() -> impl IntoView {
    let s = stores();
    view! { <ArtistsPage player=s.player /> }
}

#[component]
fn ArtistPageView() -> impl IntoView {
    let s = stores();
    view! { <ArtistPage player=s.player toasts=s.toasts /> }
}

#[component]
fn AlbumPageView() -> impl IntoView {
    let s = stores();
    view! { <AlbumPage player=s.player toasts=s.toasts /> }
}

#[component]
fn PlaylistPageView() -> impl IntoView {
    let s = stores();
    view! { <PlaylistPage player=s.player toasts=s.toasts /> }
}

#[component]
fn LibraryPageView() -> impl IntoView {
    let s = stores();
    view! { <LibraryPage player=s.player toasts=s.toasts /> }
}

#[component]
fn SettingsPageView() -> impl IntoView {
    let s = stores();
    view! { <SettingsPage toasts=s.toasts library=s.library.clone() metadata=s.metadata analysis=s.analysis style=s.style player=s.player.clone() /> }
}

#[component]
fn SmartIndexPageView() -> impl IntoView {
    let s = stores();
    view! { <SmartIndexPage player=s.player toasts=s.toasts analysis=s.analysis /> }
}

#[component]
fn SmartPlaylistPageView() -> impl IntoView {
    let s = stores();
    let params = leptos_router::hooks::use_params_map();
    // Reactive: re-renders when `:key` changes.
    let key = Memo::new(move |_| params.get().get("key").unwrap_or_default());
    view! { <SmartPlaylistPage player=s.player toasts=s.toasts key=key /> }
}

/// Renders the "Назад" button on every page except the home one, right above
/// the routed content.
#[component]
fn BackUnlessHome() -> impl IntoView {
    let pathname = leptos_router::hooks::use_location().pathname;
    view! {
        {move || (pathname.get() != "/").then(|| view! { <BackButton /> })}
    }
}

#[component]
fn NotFound() -> impl IntoView {
    let i18n = use_i18n();
    view! {
        <div class="flex flex-col items-center gap-4 py-24 text-center">
            <p class="text-5xl font-bold text-ink">404</p>
            <p class="text-ink-muted">{move || t_display!(i18n, not_found_page).to_string()}</p>
            <A
                href="/"
                attr:class="rounded-lg bg-primary px-4 py-2 font-medium text-primary-ink hover:bg-primary-hover"
            >
                {move || t_display!(i18n, home_btn).to_string()}
            </A>
        </div>
    }
}
