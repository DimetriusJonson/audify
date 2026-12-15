//! Dialog for creating a new playlist. It mirrors the existing playlist page
//! header — cover on the left, editable title on the right — minus the edit
//! button, the kebab menu and the add-tracks search. When opened from a track's
//! context menu, the dialog shows that track and picks the playlist cover from
//! the track's album or artist, in that order of availability.

use std::sync::Arc;

use leptos::prelude::*;
use wasm_bindgen::JsCast;

use crate::api::{self, PlaylistSummary, TrackView};
use crate::components::icons::IconMusic;
use crate::i18n::{t_display, t_string, use_i18n};
use crate::state::ToastStore;

/// Cover preview for a not-yet-existing playlist: the seed track's album cover,
/// falling back to the artist image, then to an initials placeholder.
#[component]
fn SeedCover(track: TrackView) -> impl IntoView {
    // Candidate image URLs, best first; an `on:error` advances to the next one.
    let mut sources: Vec<String> = Vec::new();
    if let Some(album_id) = track.album_id {
        sources.push(api::cover_url("album", album_id));
    }
    sources.push(api::cover_url("artist", track.artist_id));

    let (stage, set_stage) = signal(0usize);
    let hue = {
        let mut hash: u32 = 2166136261;
        for b in track.artist_name.as_bytes() {
            hash ^= *b as u32;
            hash = hash.wrapping_mul(16777619);
        }
        hash % 360
    };
    let initials: String = track
        .artist_name
        .split_whitespace()
        .filter(|w| !w.is_empty())
        .take(2)
        .map(|w| w.chars().next().unwrap_or(' ').to_uppercase().collect::<String>())
        .collect();

    view! {
        <div class="relative aspect-square w-40 shrink-0 overflow-hidden rounded-xl border border-line bg-surface-alt sm:w-52">
            <div
                class="absolute inset-0 flex items-center justify-center text-2xl font-semibold text-white"
                style=format!(
                    "background: linear-gradient(135deg, hsl({hue} 45% 38%), hsl({} 55% 24%))",
                    (hue + 40) % 360
                )
            >
                {initials}
            </div>
            {move || {
                let stage = stage.get();
                let src = sources.get(stage).cloned()?;
                let set_stage = set_stage;
                let total = sources.len();
                Some(view! {
                    <img
                        src=src
                        alt=""
                        class="absolute inset-0 h-full w-full object-cover"
                        on:error=move |e: web_sys::ErrorEvent| {
                            // Detach the failed image and try the next candidate.
                            let next = stage + 1;
                            if next >= total {
                                if let Some(target) = e.target()
                                    && let Ok(img) = target.dyn_into::<web_sys::HtmlElement>()
                                    && let Some(parent) = img.parent_node()
                                {
                                    let _ = parent.remove_child(&img);
                                }
                                return;
                            }
                            set_stage.set(next);
                        }
                    />
                }
                .into_any())
            }}
        </div>
    }
}

type OnPlaylistCreated = Arc<dyn Fn(PlaylistSummary) + Send + Sync>;

/// App-level state for the create-playlist dialog. The dialog is rendered once
/// at the app root (outside any track table), so clicks inside it can never
/// reach a row's play handler. `show` opens it with an optional seed track and
/// a callback fired with the new playlist; `hide` closes it.
#[derive(Clone)]
pub struct CreatePlaylistStore {
    open: RwSignal<bool>,
    seed: RwSignal<Option<TrackView>>,
    on_created: RwSignal<Option<OnPlaylistCreated>>,
}

impl Default for CreatePlaylistStore {
    fn default() -> Self {
        Self::new()
    }
}

impl CreatePlaylistStore {
    pub fn new() -> Self {
        Self {
            open: RwSignal::new(false),
            seed: RwSignal::new(None),
            on_created: RwSignal::new(None),
        }
    }

    pub fn is_open(&self) -> RwSignal<bool> {
        self.open
    }

    pub fn show(&self, seed: Option<TrackView>, on_created: OnPlaylistCreated) {
        self.seed.set(seed);
        self.on_created.set(Some(on_created));
        self.open.set(true);
    }

    pub fn hide(&self) {
        self.open.set(false);
        self.seed.set(None);
        self.on_created.set(None);
    }
}

/// Renders the dialog at the app root, driven by the store.
#[component]
pub fn CreatePlaylistHost(
    store: Arc<CreatePlaylistStore>,
    toasts: Arc<ToastStore>,
) -> impl IntoView {
    view! {
        {move || {
            if !store.is_open().get() {
                return Option::<AnyView>::None;
            }
            let seed = store.seed.get_untracked();
            let created = store.on_created.get_untracked();
            let (store, toasts) = (store.clone(), toasts.clone());
            let store_created = store.clone();
            let store_close = store.clone();
            Some(view! {
                <CreatePlaylistDialog
                    toasts=toasts
                    seed=seed
                    on_created=Arc::new(move |playlist: PlaylistSummary| {
                        if let Some(cb) = created.clone() {
                            cb(playlist);
                        }
                        store_created.hide();
                    })
                    on_close=Arc::new(move || store_close.hide())
                />
            }
            .into_any())
        }}
    }
}

/// The modal. `seed` is the track the playlist is created from (if any): it is
/// displayed in the dialog and added to the new playlist on submit. `on_created`
/// fires with the new playlist so the caller can refresh its lists; `on_close`
/// dismisses the dialog.
#[component]
pub fn CreatePlaylistDialog(
    toasts: Arc<ToastStore>,
    seed: Option<TrackView>,
    on_created: Arc<dyn Fn(PlaylistSummary) + Send + Sync>,
    on_close: Arc<dyn Fn() + Send + Sync>,
) -> impl IntoView {
    let i18n = use_i18n();
    let (title, set_title) = signal(String::new());
    let (creating, set_creating) = signal(false);

    let submit = {
        let seed_for_submit = seed.clone();
        let (toasts, on_created, on_close) = (toasts.clone(), on_created.clone(), on_close.clone());
        move || {
            if creating.get_untracked() {
                return;
            }
            let name = title.get_untracked().trim().to_string();
            if name.is_empty() {
                return;
            }
            set_creating.set(true);
            let (toasts, on_created, on_close, seed) =
                (toasts.clone(), on_created.clone(), on_close.clone(), seed_for_submit.clone());
            wasm_bindgen_futures::spawn_local(async move {
                let result: Result<PlaylistSummary, api::ApiError> = async {
                    let playlist = api::create_playlist(&name, None, None).await?;
                    if let Some(track) = &seed {
                        // Duplicate-proof: the server upserts on the primary key.
                        api::add_playlist_track(playlist.id, track.id).await?;
                    }
                    Ok(playlist)
                }
                .await;
                set_creating.set(false);
                match result {
                    Ok(playlist) => {
                        toasts.success(t_string!(i18n, playlist_created, title = playlist.title.clone()));
                        on_created(playlist);
                        on_close();
                    }
                    Err(err) => toasts.error(err.localize(i18n)),
                }
            });
        }
    };

    let seed_row = seed.clone().map(|track| {
        let title = track.title.clone();
        let artist = track.artist_name.clone();
        let album = track.album_title.clone();
        view! {
            <div class="mt-6 rounded-xl border border-line bg-surface-alt/50 px-4 py-3">
                <p class="mb-2 text-xs font-semibold uppercase tracking-wide text-ink-muted">
                    {move || t_display!(i18n, playlist_track_hint).to_string()}
                </p>
                <div class="flex items-center gap-3 text-sm">
                    <span class="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-surface text-ink-muted">
                        <IconMusic class="h-4 w-4" />
                    </span>
                    <span class="min-w-0 flex-1 truncate font-medium text-ink">{title}</span>
                    <span class="hidden min-w-0 truncate text-ink-muted sm:block">{artist}</span>
                    <span class="hidden min-w-0 max-w-40 truncate text-ink-muted md:block">
                        {album.unwrap_or_default()}
                    </span>
                    <span class="shrink-0 tabular-nums text-ink-muted">
                        {api::format_duration(track.duration_ms)}
                    </span>
                </div>
            </div>
        }
    });

    let backdrop_close = on_close.clone();
    let esc_close = on_close.clone();
    let x_close = on_close.clone();
    let submit_enter = submit.clone();
    let submit_click = submit.clone();

    view! {
        <div
            class="fade-in fixed inset-0 z-[60] flex items-center justify-center bg-black/50 p-4"
            on:click=move |e| {
                // Do not let the click reach the track row underneath (play).
                e.stop_propagation();
                backdrop_close();
            }
            on:keydown=move |e: leptos::ev::KeyboardEvent| {
                if e.key() == "Escape" {
                    esc_close();
                }
            }
        >
            <div
                class="max-h-full w-full max-w-2xl overflow-y-auto rounded-2xl border border-line bg-app p-6 shadow-panel sm:p-8"
                // Clicks inside the dialog must not reach the backdrop handler.
                on:click=move |e| e.stop_propagation()
            >
                <div class="mb-2 flex justify-end">
                    <button
                        class="inline-flex h-8 w-8 items-center justify-center rounded-full text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                        title=move || t_string!(i18n, common_close).to_string()
                        aria-label=move || t_string!(i18n, common_close).to_string()
                        on:click=move |_| x_close()
                    >
                        <svg class="h-5 w-5" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                             stroke-width="2" stroke-linecap="round" aria-hidden="true">
                            <path d="M6 6l12 12M18 6L6 18"/>
                        </svg>
                    </button>
                </div>
                <div class="mb-6 flex flex-col gap-6 sm:flex-row sm:items-end">
                    {seed.clone().map(|track| {
                        view! { <SeedCover track=track /> }.into_any()
                    })}
                    <div class="min-w-0 flex-1">
                        <p class="text-xs font-semibold uppercase tracking-wide text-ink-muted">
                            {move || t_display!(i18n, playlist_word).to_string()}
                        </p>
                        <input
                            type="text"
                            class="mt-1 w-full rounded-lg border border-line bg-surface px-3 py-2 text-2xl font-bold text-ink outline-none transition-colors placeholder:font-normal placeholder:text-ink-faint/70 focus:border-primary sm:text-3xl"
                            placeholder=move || t_string!(i18n, playlist_name_placeholder).to_string()
                            maxlength=120
                            prop:value=move || title.get()
                            on:input=move |e| set_title.set(event_target_value(&e))
                            on:keydown=move |e: leptos::ev::KeyboardEvent| {
                                if e.key() == "Enter" {
                                    submit_enter();
                                }
                            }
                        />
                        <p class="mt-2 text-sm text-ink-muted">
                            {move || t_display!(i18n, playlist_create_hint).to_string()}
                        </p>
                    </div>
                </div>

                {seed_row}

                <div class="mt-8 flex items-center justify-center gap-3">
                    <button
                        class="rounded-full bg-primary px-8 py-2.5 font-medium text-primary-ink transition-opacity hover:opacity-90 disabled:opacity-50"
                        disabled=move || creating.get() || title.get().trim().is_empty()
                        on:click=move |_| submit_click()
                    >
                        {move || if creating.get() { t_string!(i18n, playlist_creating) } else { t_string!(i18n, playlist_create) }}
                    </button>
                </div>
            </div>
        </div>
    }
}
