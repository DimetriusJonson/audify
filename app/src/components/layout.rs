//! App shell: the amber header with search, import and theme toggle.

use std::sync::Arc;

use leptos::prelude::*;
use leptos_router::components::A;

use crate::api::{SearchResults, TrackView};
use crate::components::language_selector::LanguageSelector;
use crate::i18n::{t_display, t_string, use_i18n};
use crate::state::{theme_label, ImportStore, QueueSource, ThemeMode, ThemeStore, ToastStore};

use crate::components::icons::{
    IconClose, IconImport, IconMoon, IconSearch, IconSettings, IconTheme,
};
use crate::components::import::{is_desktop, pick_and_start_import};
use crate::components::update_icons::{DownloadIcon, NAV_ICON, RefreshIcon};
use crate::update_store::UpdateStore;

/// Header height from the design system. The bar itself spans the full window;
/// its controls live in a `max-w-6xl` column so they line up with the page
/// content (and the card shelves) below.
const HEADER_CLASS: &str = "sticky top-0 z-40 shrink-0 bg-nav shadow-nav";
const HEADER_INNER_CLASS: &str =
    "mx-auto flex h-[68px] w-full max-w-6xl items-center gap-4 px-4 md:px-6";

#[component]
pub fn Header(
    imports: Arc<ImportStore>,
    toasts: Arc<ToastStore>,
    theme: Arc<ThemeStore>,
    update: Arc<UpdateStore>,
) -> impl IntoView {
    let i18n = use_i18n();
    view! {
        <header class=HEADER_CLASS>
            <div class=HEADER_INNER_CLASS>
                <A
                    href="/"
                    attr:class="flex items-center gap-2 text-nav-ink nav-ink-dark"
                    attr:aria-label="Audify"
                >
                    <svg class="h-8 w-8" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                         stroke-width="1.8" aria-hidden="true">
                        <circle cx="12" cy="12" r="9"/>
                        <circle cx="12" cy="12" r="2.6" fill="currentColor" stroke="none"/>
                    </svg>
                    <span class="hidden text-lg font-semibold sm:inline">"Audify"</span>
                </A>

                <div class="min-w-0 flex-1">
                    <SearchBar />
                </div>

                // Import works only in the desktop shell: the folder dialog comes
                // from the Tauri plugin, which has no counterpart in a browser.
                {is_desktop().then(|| view! {
                    <button
                        class="inline-flex items-center gap-2 rounded-lg bg-nav-active px-3 py-2 text-sm font-medium text-nav-ink transition-opacity hover:opacity-90"
                        title=move || t_string!(i18n, nav_import).to_string()
                        on:click=move |_| pick_and_start_import(imports.clone(), toasts.clone(), i18n)
                    >
                        <IconImport class="h-4 w-4"/>
                        <span class="hidden sm:inline">{move || t_display!(i18n, nav_import).to_string()}</span>
                    </button>
                })}

                // Updates are a desktop capability: the browser build has no update path.
                {update.is_supported().then(|| view! { <UpdateCheckButton update=update.clone() /> })}

                <A
                    href="/settings"
                    attr:class="inline-flex h-9 w-9 items-center justify-center rounded-lg text-nav-ink nav-ink-dark transition-opacity hover:opacity-80"
                    attr:aria-label=move || t_string!(i18n, nav_settings).to_string()
                >
                    <IconSettings class="h-5 w-5"/>
                </A>

                <ThemeToggle theme=theme />
                <LanguageSelector />
            </div>
        </header>
    }
}

/// «Check for updates»: spins while a check runs, answers with the release notes banner.
#[component]
fn UpdateCheckButton(update: Arc<UpdateStore>) -> impl IntoView {
    let i18n = use_i18n();
    let state = update.signal();
    let busy = move || state.get().phase.is_busy();
    view! {
        <button
            class="inline-flex h-9 w-9 items-center justify-center rounded-lg text-nav-ink nav-ink-dark transition-opacity hover:opacity-80 disabled:opacity-60"
            title=move || {
                if busy() {
                    t_string!(i18n, update_checking).to_string()
                } else {
                    t_string!(i18n, update_check).to_string()
                }
            }
            aria-label=move || t_string!(i18n, update_check).to_string()
            disabled=busy
            on:click=move |_| update.check(true)
        >
            {move || if busy() {
                view! { <RefreshIcon class=NAV_ICON spinning=true /> }.into_any()
            } else {
                view! { <DownloadIcon class=NAV_ICON /> }.into_any()
            }}
        </button>
    }
}

#[component]
fn ThemeToggle(theme: Arc<ThemeStore>) -> impl IntoView {
    let i18n = use_i18n();
    let mode = theme.mode();
    let title_theme = theme.clone();
    let toggle_theme = theme.clone();
    view! {
        <button
            class="inline-flex h-9 w-9 items-center justify-center rounded-lg text-nav-ink nav-ink-dark transition-opacity hover:opacity-80"
            title=move || {
                t_string!(
                    i18n,
                    settings_theme_toggle_title,
                    mode = theme_label(title_theme.mode().get(), i18n)
                )
            }
            aria-label=move || t_string!(i18n, settings_theme_toggle).to_string()
            on:click=move |_| toggle_theme.toggle()
        >
            {move || match mode.get() {
                ThemeMode::Light => view! { <IconMoon class="h-5 w-5"/> }.into_any(),
                ThemeMode::Dark => view! { <IconTheme class="h-5 w-5"/> }.into_any(),
                ThemeMode::System => view! {
                    <svg class="h-5 w-5" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                         stroke-width="2" aria-hidden="true">
                        <rect x="3" y="5" width="18" height="12" rx="2"/>
                        <path d="M8 21h8M12 17v4"/>
                    </svg>
                }
                .into_any(),
            }}
        </button>
    }
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

#[component]
fn SearchBar() -> impl IntoView {
    let i18n = use_i18n();
    let navigate = leptos_router::hooks::use_navigate();
    let (query, set_query) = signal(String::new());
    let (results, set_results) = signal(Option::<SearchResults>::None);
    let (open, set_open) = signal(false);

    // Debounced search: 250 ms after the last keystroke.
    Effect::new(move |_| {
        let q = query.get();
        set_results.set(None);
        if q.trim().len() < 2 {
            set_open.set(false);
            return;
        }
        wasm_bindgen_futures::spawn_local(async move {
            gloo_timers::future::TimeoutFuture::new(250).await;
            // Drop stale answers: a newer keystroke may have arrived meanwhile.
            if query.get_untracked() != q {
                return;
            }
            match crate::api::search(&q, 5).await {
                Ok(results) => {
                    set_results.set(Some(results));
                    set_open.set(true);
                }
                Err(_) => set_results.set(None),
            }
        });
    });

    // Enter (CODE_REVIEW №31): plays the first matching track instead of
    // navigating to its album, so the listener hears the result right away.
    // If the debounced request is still in flight (`results` is None) the
    // query is fetched on demand — Enter must not lose the request.
    let go_first = move || {
        let q = query.get_untracked();
        if q.trim().len() < 2 {
            return;
        }
        let player = crate::app::stores().player;
        let (set_results, set_open) = (set_results, set_open);
        let navigate = navigate.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let results = match results.get_untracked() {
                Some(r) => r,
                None => match crate::api::search(&q, 5).await {
                    Ok(r) => r,
                    Err(_) => return,
                },
            };
            if !results.tracks.is_empty() {
                player.play_context(results.tracks.clone(), 0, true, QueueSource::Plain);
                set_results.set(Some(results));
                set_open.set(false);
                return;
            }
            // Nothing playable: fall back to the best entity page.
            if let Some(artist) = results.artists.first() {
                navigate(&format!("/artists/{}", artist.id), Default::default());
                return;
            }
            if let Some(album) = results.albums.first() {
                navigate(&format!("/albums/{}", album.id), Default::default());
                return;
            }
            if let Some(playlist) = results.playlists.first() {
                navigate(&format!("/playlists/{}", playlist.id), Default::default());
            }
        });
        // The bar clears once the action is in flight.
        set_query.set(String::new());
        set_results.set(None);
    };

    let close = move || {
        set_open.set(false);
        set_query.set(String::new());
        set_results.set(None);
    };

    view! {
        // Full width of the header column: the field spans the same width as the
        // card shelves under it instead of a narrow centred box.
        <div class="relative w-full">
            <div class="relative">
                <span class="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-nav-ink/70">
                    <IconSearch class="h-4 w-4"/>
                </span>
                <input
                    type="search"
                    class="w-full rounded-lg border-0 bg-nav-active/40 py-2 pl-9 pr-8 text-sm text-nav-ink placeholder:text-nav-ink/60 focus:outline-2 focus:outline-white/40"
                    placeholder=move || t_string!(i18n, nav_search_placeholder).to_string()
                    prop:value=move || query.get()
                    on:input=move |e| set_query.set(event_target_value(&e))
                    on:keydown=move |e: web_sys::KeyboardEvent| {
                        if e.key() == "Enter" {
                            e.prevent_default();
                            go_first();
                        }
                    }
                    on:focus=move |_| {
                        if results.get().is_some() { set_open.set(true); }
                    }
                />
                <button
                    class="absolute right-2 top-1/2 -translate-y-1/2 text-nav-ink/70 hover:text-nav-ink"
                    aria-label=move || t_string!(i18n, common_clear).to_string()
                    on:click=move |_| close()
                >
                    <IconClose class="h-4 w-4"/>
                </button>
            </div>

            {move || if open.get() { results.get().map(|results| view! { <SearchDropdown results=results on_select=close /> }) } else { None }}
        </div>
    }
}

fn go_to_track(navigate: &impl Fn(&str, leptos_router::NavigateOptions), track: &TrackView) {
    match track.album_id {
        Some(album_id) => navigate(&format!("/albums/{album_id}"), Default::default()),
        None => navigate(&format!("/artists/{}", track.artist_id), Default::default()),
    }
}

#[component]
fn SearchDropdown(results: SearchResults, on_select: impl Fn() + Copy + 'static) -> impl IntoView {
    let i18n = use_i18n();
    let navigate = leptos_router::hooks::use_navigate();

    // Group headers take a ready view so the label can be a reactive closure.
    let group = move |title: AnyView| view! { <p class="px-3 pb-1 pt-2 text-xs font-semibold uppercase tracking-wide text-ink-faint">{title}</p> };

    let track_row = |t: TrackView| {
        let navigate = navigate.clone();
        view! {
            <button
                class="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm text-ink hover:bg-surface-alt"
                on:click=move |_| { go_to_track(&navigate, &t); on_select(); }
            >
                <span class="truncate">{t.title.clone()}</span>
                <span class="ml-auto shrink-0 text-xs text-ink-muted">{t.artist_name.clone()}</span>
            </button>
        }
    };

    let artist_row = |a: crate::api::ArtistSummary| {
        let navigate = navigate.clone();
        view! {
            <button
                class="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm text-ink hover:bg-surface-alt"
                on:click=move |_| { navigate(&format!("/artists/{}", a.id), Default::default()); on_select(); }
            >
                <span class="truncate">{a.name.clone()}</span>
                <span class="ml-auto shrink-0 text-xs text-ink-muted">{move || t_display!(i18n, nav_search_artist).to_string()}</span>
            </button>
        }
    };

    let album_row = |a: crate::api::AlbumSummary| {
        let navigate = navigate.clone();
        view! {
            <button
                class="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm text-ink hover:bg-surface-alt"
                on:click=move |_| { navigate(&format!("/albums/{}", a.id), Default::default()); on_select(); }
            >
                <span class="truncate">{a.title.clone()}</span>
                <span class="ml-auto shrink-0 text-xs text-ink-muted">{move || t_display!(i18n, nav_search_album).to_string()}</span>
            </button>
        }
    };

    let playlist_row = |p: crate::api::PlaylistSummary| {
        let navigate = navigate.clone();
        view! {
            <button
                class="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm text-ink hover:bg-surface-alt"
                on:click=move |_| { navigate(&format!("/playlists/{}", p.id), Default::default()); on_select(); }
            >
                <span class="truncate">{p.title.clone()}</span>
                <span class="ml-auto shrink-0 text-xs text-ink-muted">{move || t_display!(i18n, nav_search_playlist).to_string()}</span>
            </button>
        }
    };

    view! {
        <div class="fade-in absolute left-0 right-0 top-full z-50 mt-2 max-h-96 overflow-y-auto rounded-xl border border-line bg-surface py-1 shadow-panel">
            {(!results.tracks.is_empty()).then(|| view! { <>{group(view! { <p class="px-3 pb-1 pt-2 text-xs font-semibold uppercase tracking-wide text-ink-faint">{move || t_display!(i18n, nav_search_tracks).to_string()}</p> }.into_any())}{results.tracks.iter().cloned().map(track_row).collect_view()}</> })}
            {(!results.artists.is_empty()).then(|| view! { <>{group(view! { <p class="px-3 pb-1 pt-2 text-xs font-semibold uppercase tracking-wide text-ink-faint">{move || t_display!(i18n, nav_search_artists).to_string()}</p> }.into_any())}{results.artists.iter().cloned().map(artist_row).collect_view()}</> })}
            {(!results.albums.is_empty()).then(|| view! { <>{group(view! { <p class="px-3 pb-1 pt-2 text-xs font-semibold uppercase tracking-wide text-ink-faint">{move || t_display!(i18n, nav_search_albums).to_string()}</p> }.into_any())}{results.albums.iter().cloned().map(album_row).collect_view()}</> })}
            {(!results.playlists.is_empty()).then(|| view! { <>{group(view! { <p class="px-3 pb-1 pt-2 text-xs font-semibold uppercase tracking-wide text-ink-faint">{move || t_display!(i18n, nav_search_playlists).to_string()}</p> }.into_any())}{results.playlists.iter().cloned().map(playlist_row).collect_view()}</> })}
            {(results.tracks.is_empty() && results.artists.is_empty() && results.albums.is_empty() && results.playlists.is_empty())
                .then(|| view! { <p class="px-3 py-3 text-sm text-ink-muted">{move || t_display!(i18n, common_nothing_found).to_string()}</p> })}
        </div>
    }
}
