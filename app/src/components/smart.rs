//! Smart-playlist UI pieces: preset glyphs and the analysis progress card.

use std::sync::Arc;

use leptos::prelude::*;
use leptos_router::components::A;

use crate::api::SmartRecent;
use crate::components::icons::{IconPause, IconPlay};
use crate::state::{AnalysisStore, PlayerState, QueueSource, ToastStore};

/// The activity currently selected on the smart pages (chips store it); rides
/// along with `smart_generate` so presets are personalized (CODE_REVIEW №23).
pub fn stored_activity() -> Option<String> {
    use gloo_storage::Storage as _;
    gloo_storage::LocalStorage::get("audify.smart.activity").ok()
}

/// The glyph a preset card shows. Presets name their icon in the backend
/// (lucide names); the frontend maps the known names to inline SVGs — emoji
/// render as tofu boxes on systems without an emoji font.
pub fn preset_icon(icon: &str, class: &'static str) -> AnyView {
    // One shared <svg> wrapper; only the inner paths change per key.
    let paths: AnyView = match icon {
        "sunrise" => view! {
            <path d="M12 2v8"/>
            <path d="m4.93 10.93 1.41 1.41"/>
            <path d="M2 18h2"/>
            <path d="M20 18h2"/>
            <path d="m19.07 10.93-1.41 1.41"/>
            <path d="M22 22H2"/>
            <path d="m8 6 4-4 4 4"/>
            <path d="M16 18a4 4 0 0 0-8 0"/>
        }
        .into_any(),
        "target" => view! {
            <circle cx="12" cy="12" r="10"/>
            <circle cx="12" cy="12" r="6"/>
            <circle cx="12" cy="12" r="2"/>
        }
        .into_any(),
        "dumbbell" => view! {
            <path d="m6.5 6.5 11 11"/>
            <path d="m21 21-1-1"/>
            <path d="m3 3 1 1"/>
            <path d="m18 22 4-4"/>
            <path d="m2 6 4-4"/>
            <path d="m3 10 7-7"/>
            <path d="m14 21 7-7"/>
        }
        .into_any(),
        "car" => view! {
            <path d="M19 17h2c.6 0 1-.4 1-1v-3c0-.9-.7-1.7-1.5-1.9C18.7 10.6 16 10 16 10s-1.3-1.4-2.2-2.3c-.5-.4-1.1-.7-1.8-.7H5c-.6 0-1.1.4-1.4.9l-1.4 2.9A3.7 3.7 0 0 0 2 12v4c0 .6.4 1 1 1h2"/>
            <circle cx="7" cy="17" r="2"/>
            <path d="M9 17h6"/>
            <circle cx="17" cy="17" r="2"/>
        }
        .into_any(),
        "moon" => view! { <path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/> }.into_any(),
        "stars" => view! {
            <path d="M11.5 2.3a.55.55 0 0 1 1 0l2.3 4.7a2.1 2.1 0 0 0 1.6 1.2l5.2.8a.55.55 0 0 1 .3.9l-3.7 3.6a2.1 2.1 0 0 0-.6 1.9l.9 5.1a.55.55 0 0 1-.8.6l-4.6-2.4a2.1 2.1 0 0 0-2 0l-4.6 2.4a.55.55 0 0 1-.8-.6l.9-5.1a2.1 2.1 0 0 0-.6-1.9L2.2 9.9a.55.55 0 0 1 .3-.9l5.2-.8a2.1 2.1 0 0 0 1.6-1.2z"/>
        }
        .into_any(),
        "sparkles" => view! {
            <path d="M9.9 15.5a2 2 0 0 0-1.4-1.4L2.4 12.5a.5.5 0 0 1 0-1L8.5 9.9a2 2 0 0 0 1.4-1.4l1.6-6.1a.5.5 0 0 1 1 0l1.6 6.1a2 2 0 0 0 1.4 1.4l6.1 1.6a.5.5 0 0 1 0 1l-6.1 1.6a2 2 0 0 0-1.4 1.4l-1.6 6.1a.5.5 0 0 1-1 0z"/>
            <path d="M20 3v4"/>
            <path d="M22 5h-4"/>
            <path d="M4 17v2"/>
            <path d="M5 18H3"/>
        }
        .into_any(),
        "cloud-rain" => view! {
            <path d="M4 14.9A7 7 0 1 1 15.7 8h1.8a4.5 4.5 0 0 1 2.5 8.2"/>
            <path d="M16 14v6"/>
            <path d="M8 14v6"/>
            <path d="M12 16v6"/>
        }
        .into_any(),
        "rotate-ccw" => view! {
            <path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/>
            <path d="M3 3v5h5"/>
        }
        .into_any(),
        "sprout" => view! {
            <path d="M7 20h10"/>
            <path d="M10 20c5.5-2.5.8-6.4 3-10"/>
            <path d="M9.5 9.4c1.1.8 1.8 2.2 2.3 3.7-2 .4-3.5.4-4.8-.3-1.2-.6-2.3-1.9-3-4.2 2.8-.5 4.4 0 5.5.8z"/>
            <path d="M14.1 6a7 7 0 0 0-1.1 4c1.9-.1 3.3-.6 4.3-1.4 1-1 1.6-2.3 1.7-4.6-3.7.3-4.9 1.4-4.9 2z"/>
        }
        .into_any(),
        _ => view! {
            <path d="M9 18V5l12-2v13"/>
            <circle cx="6" cy="18" r="3"/>
            <circle cx="18" cy="16" r="3"/>
        }
        .into_any(),
    };

    view! {
        <svg
            class=class
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="1.8"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
        >
            {paths}
        </svg>
    }
    .into_any()
}

/// Themed tile background of a smart playlist: the palette follows the mood
/// of the preset (sunrise for «Утро», deep indigo for «Ночь»…). Unknown keys
/// get a deterministic gradient derived from the key, so a renamed preset
/// never falls back to a flat grey.
pub fn preset_background(key: &str) -> String {
    let gradient = match key {
        // Soft sunrise: amber → orange → rose.
        "morning" => "linear-gradient(135deg, #f59e0b, #ea580c 50%, #be185d)",
        // Steady, concentrated teal.
        "focus" => "linear-gradient(135deg, #2dd4bf, #0d9488 55%, #134e4a)",
        // Push hard: orange → red.
        "workout" => "linear-gradient(135deg, #f97316, #dc2626 60%, #991b1b)",
        // Daytime road: sky → indigo.
        "commute" => "linear-gradient(135deg, #38bdf8, #3b82f6 55%, #312e81)",
        // Dusk violet.
        "evening" => "linear-gradient(135deg, #a78bfa, #7c3aed 55%, #4c1d95)",
        // Starry midnight indigo.
        "night" => "linear-gradient(135deg, #6366f1, #3730a3 50%, #1e1b4b)",
        // Neon party: magenta → violet.
        "party" => "linear-gradient(135deg, #e879f9, #c026d3 45%, #6d28d9)",
        // Grey rain: warm slate.
        "rainy_day" => "linear-gradient(135deg, #a8a29e, #78716c 50%, #44403c)",
        // Nostalgic bronze.
        "rediscover" => "linear-gradient(135deg, #d97706, #92400e 60%, #57200a)",
        // Fresh sprout green.
        "discover" => "linear-gradient(135deg, #4ade80, #16a34a 55%, #14532d)",
        _ => {
            // FNV-1a over the key picks a hue family, like the cover
            // placeholders do for cover-less albums.
            let mut hash: u32 = 2166136261;
            for b in key.as_bytes() {
                hash ^= *b as u32;
                hash = hash.wrapping_mul(16777619);
            }
            let hue = hash % 360;
            return format!(
                "linear-gradient(135deg, hsl({hue} 55% 42%), hsl({} 60% 26%))",
                (hue + 40) % 360
            );
        }
    };
    gradient.to_string()
}

/// Small secondary action button used across the smart pages.
pub fn secondary_button_class(active: bool) -> &'static str {
    if active {
        "inline-flex items-center gap-2 rounded-full bg-primary px-5 py-2.5 font-medium text-primary-ink transition-colors hover:bg-primary-hover"
    } else {
        "inline-flex items-center gap-2 rounded-full border border-line px-5 py-2.5 font-medium text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
    }
}

/// The analysis status block on `/smart`: counters, a progress bar while a job
/// runs, and the "Переанализировать" / "Остановить" actions.
#[component]
pub fn AnalysisProgress(analysis: Arc<AnalysisStore>, toasts: Arc<ToastStore>) -> impl IntoView {
    let status = analysis.status();
    let panel = analysis.panel();

    // The job the card shows: the one pinned this session, or — when nothing is
    // pinned — the job the server considers active (import-triggered, startup
    // backfill, another tab). Without this the freshly opened page had no
    // progress and no cancel button.
    let job =
        Memo::new(move |_| panel.get().or_else(|| status.get().and_then(|s| s.active.clone())));

    // Counters can be stale when the page mounts (the SSE stream only pushes
    // on job updates) — resync once here.
    analysis.refresh_status();

    let reanalyze = {
        let analysis = analysis.clone();
        let toasts = toasts.clone();
        move || {
            let analysis = analysis.clone();
            let toasts = toasts.clone();
            wasm_bindgen_futures::spawn_local(async move {
                match analysis.run(&[], true).await {
                    Ok(job) => toasts.info(format!("Переанализ начат: {} треков", job.total)),
                    Err(err) => toasts.error(err),
                }
            });
        }
    };

    view! {
        <div class="rounded-xl border border-line bg-surface p-4">
            <div class="flex items-center gap-2">
                {move || match (job.get(), status.get()) {
                    (Some(job), _) if job.is_active() => view! {
                        <div class="h-4 w-4 shrink-0 animate-spin rounded-full border-2 border-line border-t-primary"></div>
                    }
                    .into_any(),
                    // A canceled job leaves pending tracks behind — only the
                    // active-job flag means work is actually in flight.
                    (_, Some(s)) if s.status == "running" && s.pending > 0 => view! {
                        <div class="h-4 w-4 shrink-0 animate-spin rounded-full border-2 border-line border-t-primary"></div>
                    }
                    .into_any(),
                    _ => view! {
                        <svg class="h-4 w-4 shrink-0 text-primary" viewBox="0 0 24 24" fill="none"
                             stroke="currentColor" stroke-width="2" aria-hidden="true">
                            <path d="M5 13l4 4L19 7"/>
                        </svg>
                    }
                    .into_any(),
                }}
                <p class="text-sm font-medium text-ink">
                    {move || match (job.get(), status.get()) {
                        (Some(job), _) if job.is_active() => {
                            format!("Анализ: {} / {}", job.processed, job.total)
                        }
                        (_, Some(s)) if s.status == "running" && s.pending > 0 => {
                            format!("Анализ: {} / {}", s.done, s.total)
                        }
                        (_, Some(s)) => format!(
                            "Проанализировано: {} из {} · пропущено: {} · ошибок: {}",
                            s.done, s.total, s.skipped, s.failed
                        ),
                        _ => "Анализ аудио".to_string(),
                    }}
                </p>
                {move || match job.get() {
                    Some(job) if job.is_active() => {
                        let job_id = job.id;
                        Some(view! {
                            <button
                                class="ml-auto shrink-0 text-sm font-medium text-danger hover:underline"
                                on:click={
                                    let analysis = analysis.clone();
                                    let toasts = toasts.clone();
                                    move |_| {
                                        let analysis = analysis.clone();
                                        let toasts = toasts.clone();
                                        wasm_bindgen_futures::spawn_local(async move {
                                            if let Err(err) = analysis.cancel(job_id).await {
                                                toasts.error(err);
                                            }
                                        })
                                    }
                                }
                            >
                                "Остановить"
                            </button>
                        })
                    }
                    _ => None,
                }}
                {move || if job.get().is_none_or(|j| !j.is_active()) {
                    Some(view! {
                        <button
                            class="ml-auto shrink-0 text-sm font-medium text-primary hover:underline"
                            on:click={
                            let reanalyze = reanalyze.clone();
                            move |_| reanalyze()
                        }
                        >
                            "Переанализировать"
                        </button>
                    })
                } else {
                    None
                }}
            </div>
            {move || status.get().map(|s| {
                if s.total == 0 {
                    return view! { <p class="mt-2 text-xs text-ink-muted">"Библиотека пуста — анализировать нечего"</p> }.into_any();
                }
                let percent = (s.done as f64 / s.total as f64 * 100.0).round() as i64;
                view! {
                    <div class="mt-2 h-2 overflow-hidden rounded-full bg-surface-alt">
                        <div class="h-full rounded-full bg-primary transition-all" style=format!("width: {percent}%")></div>
                    </div>
                }
                .into_any()
            })}
        </div>
    }
}

/// Plays a smart preset right away: fetches the generated playlist and loads it
/// into the player with the smart context attached.
pub fn play_smart(
    player: Arc<PlayerState>,
    toasts: Arc<ToastStore>,
    key: String,
    activity: Option<String>,
) {
    wasm_bindgen_futures::spawn_local(async move {
        match crate::api::smart_generate(&key, activity.as_deref(), None, None).await {
            Ok(playlist) => {
                let tracks: Vec<_> = playlist.tracks.iter().map(|t| t.track.clone()).collect();
                if tracks.is_empty() {
                    toasts
                        .info("В подборке пока нет треков — библиотека анализируется".to_string());
                    return;
                }
                player.play_context(tracks, 0, true, QueueSource::Smart(key.clone()));
            }
            Err(err) => toasts.error(err.message()),
        }
    });
}

/// One preset card: icon, title, description, track count and Play.
#[component]
pub fn PresetCard(
    player: Arc<PlayerState>,
    toasts: Arc<ToastStore>,
    key: String,
    title: String,
    description: String,
    icon: String,
    track_count: i64,
    available: bool,
    provisional: bool,
) -> impl IntoView {
    let play_key = key.clone();
    let on_play = {
        let player = player.clone();
        let toasts = toasts.clone();
        move |e: web_sys::MouseEvent| {
            // The card is a link: the button must not navigate away.
            e.stop_propagation();
            e.prevent_default();
            // The stored activity personalizes the generated playlist (№23).
            let activity = stored_activity();
            play_smart(player.clone(), toasts.clone(), play_key.clone(), activity);
        }
    };

    // Is this preset the one currently loaded? The Play button stays visible
    // while its playlist is on the decks, not only on hover.
    let context_source = player.context_source();
    let decks_key = key.clone();
    let is_on_decks: Arc<dyn Fn() -> bool + Send + Sync> =
        Arc::new(move || context_source.get() == QueueSource::Smart(decks_key.clone()));
    let decks_for_class = Arc::clone(&is_on_decks);

    view! {
        // Fixed `w-44` like every other card in the app, so the shelf and the
        // /smart grid show identically sized cards whatever the text length.
        <A href=format!("/smart/{key}") attr:class="group relative flex w-44 shrink-0 snap-start flex-col gap-2 rounded-xl border border-line bg-surface p-4 transition-colors hover:border-primary">
            // Themed tile: the preset glyph over its mood gradient.
            <span
                class="flex h-14 w-14 items-center justify-center rounded-xl text-white"
                style=format!("background: {}", preset_background(&key))
            >
                {preset_icon(&icon, "h-7 w-7")}
            </span>
            <span class="truncate font-semibold text-ink">{title}</span>
            <span class="line-clamp-2 text-xs text-ink-muted">{description}</span>
            <span class="mt-auto pt-2 text-xs text-ink-faint">
                {if available {
                    format!(
                        "{} {}",
                        track_count,
                        crate::pages::artist::plural(track_count, "трек", "трека", "треков")
                    )
                } else {
                    "Мало треков".to_string()
                }}
                {provisional.then_some(" · предварительно")}
            </span>
            <button
                class=move || {
                    let base = "absolute right-3 top-3 flex h-9 w-9 items-center justify-center rounded-full bg-primary text-primary-ink shadow-lg transition-all hover:scale-105";
                    if decks_for_class() {
                        // On the decks: stay visible even without hover.
                        base.to_string()
                    } else {
                        // Hidden until hover — and not clickable while hidden,
                        // so the card link underneath stays reachable.
                        format!(
                            "{base} opacity-0 pointer-events-none group-hover:opacity-100 group-hover:pointer-events-auto"
                        )
                    }
                }
                aria-label="Играть"
                title="Играть"
                on:click=on_play
            >
                <svg class="h-4 w-4" viewBox="0 0 24 24" fill="currentColor"><path d="M8 5.5v13l11-6.5z"/></svg>
            </button>
        </A>
    }
}

/// Cover-style card of a recently played smart playlist for the «Недавние»
/// shelf: the enlarged preset glyph on its themed tile, with the title and
/// description underneath — the same block album and playlist cards use. The
/// tile and the title link to the playlist page; the centred play button (a
/// sibling of the link, shown on hover and always visible while this playlist
/// is on the decks) (re)generates the playlist and plays it with the smart
/// context; pressing it again toggles playback.
#[component]
pub fn SmartCard(
    smart: SmartRecent,
    player: Arc<PlayerState>,
    toasts: Arc<ToastStore>,
) -> impl IntoView {
    let key = smart.key.clone();
    let is_playing = player.is_playing();
    let context_source = player.context_source();

    // Is this smart playlist the one currently loaded? Shared as an Arc so
    // every reactive closure below holds its own owned, `Send + Sync` handle.
    let decks_key = key.clone();
    let is_on_decks: Arc<dyn Fn() -> bool + Send + Sync> =
        Arc::new(move || context_source.get() == QueueSource::Smart(decks_key.clone()));

    let on_click = {
        let is_on_decks = Arc::clone(&is_on_decks);
        let player = player.clone();
        let toasts = toasts.clone();
        let play_key = key.clone();
        move |e: web_sys::MouseEvent| {
            // Safety net: the button is a sibling of the link now, but keep the
            // event contained so a future layout change can never navigate.
            e.stop_propagation();
            e.prevent_default();
            if is_on_decks() {
                player.toggle_play();
                return;
            }
            // The stored activity personalizes the generated playlist (№23).
            let activity = stored_activity();
            play_smart(player.clone(), toasts.clone(), play_key.clone(), activity);
        }
    };

    let decks_for_class = Arc::clone(&is_on_decks);
    let decks_for_label = Arc::clone(&is_on_decks);
    let decks_for_icon = Arc::clone(&is_on_decks);

    view! {
        // Fixed `w-44` like every other card in the app. The link covers the
        // tile only; the play button sits next to it (outside the anchor), so
        // clicking it can never navigate to the playlist page.
        <div class="group w-44 shrink-0 snap-start">
            <div class="relative">
                <A href=format!("/smart/{key}") attr:class="block">
                    <div
                        class="flex aspect-square w-full items-center justify-center rounded-xl text-white shadow-md"
                        style=format!("background: {}", preset_background(&smart.key))
                    >
                        {preset_icon(&smart.icon, "h-24 w-24")}
                    </div>
                </A>
                <button
                    class=move || {
                        let on_decks = decks_for_class();
                        let playing = on_decks && is_playing.get();
                        format!(
                            "absolute left-1/2 top-1/2 flex h-12 w-12 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full bg-primary text-primary-ink shadow-lg transition-all hover:scale-105 {}{}",
                            // Hidden until hover, unless this playlist is on the
                            // decks — then the Pause state must stay visible.
                            // While hidden the button must not eat clicks meant
                            // for the link underneath it.
                            if on_decks {
                                ""
                            } else {
                                "opacity-0 pointer-events-none group-hover:opacity-100 group-hover:pointer-events-auto"
                            },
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
            </div>
            // Название и описание под тайлом — тот же блок высоты, что у
            // альбомов и плейлистов, чтобы ряды полки не «плавали».
            <div class="mt-2 h-14 overflow-hidden">
                <A href=format!("/smart/{key}") attr:class="block truncate text-sm font-medium text-ink hover:text-primary">
                    {smart.title.clone()}
                </A>
                <span class="block truncate text-xs text-ink-muted">
                    {smart.description.clone()}
                </span>
            </div>
        </div>
    }
}

/// Shuffle helper shared by the smart playlist page: restarts the queue in a
/// random order (toggling shuffle off restores the plain order).
pub fn play_shuffled_smart(
    player: Arc<PlayerState>,
    tracks: Vec<crate::api::TrackView>,
    key: String,
) {
    let mut shuffled = tracks;
    let mut seed = (js_sys::Math::random() * u32::MAX as f64) as u64;
    for i in (1..shuffled.len()).rev() {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let j = (seed >> 33) as usize % (i + 1);
        shuffled.swap(i, j);
    }
    player.play_context(shuffled, 0, true, QueueSource::Smart(key));
}
