//! Smart-playlist UI pieces: preset glyphs and the analysis progress card.

use std::sync::Arc;

use leptos::prelude::*;
use leptos_i18n::I18nContext;
use leptos_router::components::A;

use crate::api::{SmartReason, SmartRecent, SmartSuggestion};
use crate::components::icons::{IconPause, IconPlay};
use crate::i18n::{t_string, Locale, use_i18n};
use crate::state::{AnalysisStore, PlayerState, QueueSource, ToastStore};

/// Localized title of a preset by its backend key. `t_string!` requires
/// literal keys, hence the match; `None` for unknown keys — callers fall
/// back to the server's (Russian) string.
pub fn preset_title(key: &str, i18n: I18nContext<Locale>) -> Option<String> {
    let title = match key {
        "morning" => t_string!(i18n, preset_morning),
        "focus" => t_string!(i18n, preset_focus),
        "workout" => t_string!(i18n, preset_workout),
        "commute" => t_string!(i18n, preset_commute),
        "evening" => t_string!(i18n, preset_evening),
        "night" => t_string!(i18n, preset_night),
        "party" => t_string!(i18n, preset_party),
        "rainy_day" => t_string!(i18n, preset_rainy_day),
        "rediscover" => t_string!(i18n, preset_rediscover),
        "discover" => t_string!(i18n, preset_discover),
        _ => return None,
    };
    Some(title.to_string())
}

/// Localized description of a preset by its backend key; see [`preset_title`].
pub fn preset_description(key: &str, i18n: I18nContext<Locale>) -> Option<String> {
    let description = match key {
        "morning" => t_string!(i18n, preset_morning_desc),
        "focus" => t_string!(i18n, preset_focus_desc),
        "workout" => t_string!(i18n, preset_workout_desc),
        "commute" => t_string!(i18n, preset_commute_desc),
        "evening" => t_string!(i18n, preset_evening_desc),
        "night" => t_string!(i18n, preset_night_desc),
        "party" => t_string!(i18n, preset_party_desc),
        "rainy_day" => t_string!(i18n, preset_rainy_day_desc),
        "rediscover" => t_string!(i18n, preset_rediscover_desc),
        "discover" => t_string!(i18n, preset_discover_desc),
        _ => return None,
    };
    Some(description.to_string())
}

/// Localized label of an activity value (`focus`, `workout`, …); unknown
/// values pass through as-is instead of being mislabeled as «sleep».
pub fn activity_label(activity: &str, i18n: I18nContext<Locale>) -> String {
    match activity {
        "wake_up" => t_string!(i18n, smart_activity_wake_up).to_string(),
        "focus" => t_string!(i18n, smart_activity_focus).to_string(),
        "workout" => t_string!(i18n, smart_activity_workout).to_string(),
        "commute" => t_string!(i18n, smart_activity_commute).to_string(),
        "relax" => t_string!(i18n, smart_activity_relax).to_string(),
        "party" => t_string!(i18n, smart_activity_party).to_string(),
        "sleep" => t_string!(i18n, smart_activity_sleep).to_string(),
        other => other.to_string(),
    }
}

/// Localizes a suggestion's reason from the structured `kind` the server
/// sends (`activity`, `time`, `fresh`). Anything else — or a missing
/// `activity` — falls back to the server's Russian text so unknown servers
/// degrade gracefully instead of showing an empty line.
pub fn suggestion_reason(
    kind: &str,
    activity: Option<&str>,
    fallback: &str,
    i18n: I18nContext<Locale>,
) -> String {
    match kind {
        "activity" => match activity {
            Some(a) => {
                t_string!(i18n, smart_reason_activity, activity = activity_label(a, i18n)).to_string()
            }
            None => fallback.to_string(),
        }
        "time" => t_string!(i18n, smart_reason_history).to_string(),
        "fresh" => t_string!(i18n, smart_reason_discover).to_string(),
        _ => fallback.to_string(),
    }
}

/// Localizes one «почему этот трек» reason from the structured `kind` the
/// server sends (`bpm`, `energy`, …). Unknown kinds pass through as-is so a
/// newer server never renders an empty line.
pub fn smart_reason_label(reason: &SmartReason, i18n: I18nContext<Locale>) -> String {
    match reason.kind.as_str() {
        "bpm" => {
            let bpm = reason.value.unwrap_or_default().round() as i64;
            t_string!(i18n, smart_reason_bpm, bpm = bpm).to_string()
        }
        "energy" => t_string!(i18n, smart_reason_energy).to_string(),
        "valence" => t_string!(i18n, smart_reason_valence).to_string(),
        "danceability" => t_string!(i18n, smart_reason_danceability).to_string(),
        "acousticness" => t_string!(i18n, smart_reason_acousticness).to_string(),
        "instrumentalness" => t_string!(i18n, smart_reason_instrumentalness).to_string(),
        "high_energy" => t_string!(i18n, smart_reason_high_energy).to_string(),
        "time_bucket" => t_string!(i18n, smart_reason_time_bucket).to_string(),
        other => other.to_string(),
    }
}

/// Localized mood tag (`calm`, `happy`, … — `server/src/analysis/classify.rs`);
/// unknown tags pass through as-is.
pub fn mood_tag_label(tag: &str, i18n: I18nContext<Locale>) -> String {
    match tag {
        "calm" => t_string!(i18n, tag_mood_calm).to_string(),
        "happy" => t_string!(i18n, tag_mood_happy).to_string(),
        "melancholic" => t_string!(i18n, tag_mood_melancholic).to_string(),
        "sad" => t_string!(i18n, tag_mood_sad).to_string(),
        "aggressive" => t_string!(i18n, tag_mood_aggressive).to_string(),
        "dark" => t_string!(i18n, tag_mood_dark).to_string(),
        "uplifting" => t_string!(i18n, tag_mood_uplifting).to_string(),
        "romantic" => t_string!(i18n, tag_mood_romantic).to_string(),
        "focused" => t_string!(i18n, tag_mood_focused).to_string(),
        "party" => t_string!(i18n, tag_mood_party).to_string(),
        other => other.to_string(),
    }
}

/// Localized genre family (`pop`, `rock`, … — `server/src/analysis/genre.rs`);
/// unknown families pass through as-is.
pub fn genre_family_label(family: &str, i18n: I18nContext<Locale>) -> String {
    match family {
        "pop" => t_string!(i18n, tag_genre_pop).to_string(),
        "rock" => t_string!(i18n, tag_genre_rock).to_string(),
        "metal" => t_string!(i18n, tag_genre_metal).to_string(),
        "electronic" => t_string!(i18n, tag_genre_electronic).to_string(),
        "hiphop" => t_string!(i18n, tag_genre_hiphop).to_string(),
        "rnb" => t_string!(i18n, tag_genre_rnb).to_string(),
        "jazz" => t_string!(i18n, tag_genre_jazz).to_string(),
        "classical" => t_string!(i18n, tag_genre_classical).to_string(),
        "folk" => t_string!(i18n, tag_genre_folk).to_string(),
        "country" => t_string!(i18n, tag_genre_country).to_string(),
        "latin" => t_string!(i18n, tag_genre_latin).to_string(),
        "blues" => t_string!(i18n, tag_genre_blues).to_string(),
        "soul" => t_string!(i18n, tag_genre_soul).to_string(),
        "ambient" => t_string!(i18n, tag_genre_ambient).to_string(),
        "soundtrack" => t_string!(i18n, tag_genre_soundtrack).to_string(),
        "vocal" => t_string!(i18n, tag_genre_vocal).to_string(),
        "children" => t_string!(i18n, tag_genre_children).to_string(),
        "unknown" => t_string!(i18n, tag_genre_unknown).to_string(),
        other => other.to_string(),
    }
}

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
    let i18n = use_i18n();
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
                    Ok(job) => {
                        toasts.info(crate::count_tracks(job.total as usize, i18n));
                    }
                    Err(err) => toasts.error(err.localize(i18n)),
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
                            t_string!(i18n, smart_analysis_progress, done = job.processed, total = job.total)
                        }
                        (_, Some(s)) if s.status == "running" && s.pending > 0 => {
                            t_string!(i18n, smart_analysis_progress, done = s.done, total = s.total)
                        }
                        (_, Some(s)) => t_string!(
                            i18n,
                            smart_analysis_result,
                            done = s.done,
                            total = s.total,
                            skipped = s.skipped,
                            failed = s.failed
                        ),
                        _ => t_string!(i18n, smart_analysis_audio).to_string(),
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
                                                toasts.error(err.localize(i18n));
                                            }
                                        })
                                    }
                                }
                            >
                                {t_string!(i18n, common_stop)}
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
                            {t_string!(i18n, smart_reanalyze)}
                        </button>
                    })
                } else {
                    None
                }}
            </div>
            {move || status.get().map(|s| {
                if s.total == 0 {
                    return view! { <p class="mt-2 text-xs text-ink-muted">{t_string!(i18n, smart_empty_library)}</p> }.into_any();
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
    i18n: leptos_i18n::I18nContext<crate::i18n::Locale>,
) {
    wasm_bindgen_futures::spawn_local(async move {
        match crate::api::smart_generate(&key, activity.as_deref(), None, None).await {
            Ok(playlist) => {
                let tracks: Vec<_> = playlist.tracks.iter().map(|t| t.track.clone()).collect();
                if tracks.is_empty() {
                    toasts
                        .info(t_string!(i18n, smart_no_tracks_yet).to_string());
                    return;
                }
                player.play_context(tracks, 0, true, QueueSource::Smart(key.clone()));
            }
            Err(err) => toasts.error(err.localize(i18n)),
        }
    });
}

/// Cover-style card of a smart playlist preset, identical everywhere: the
/// enlarged preset glyph on its themed gradient tile, the centred play button
/// (shown on hover, always visible while this playlist is on the decks — then
/// it shows Pause and toggles playback), and title + description underneath,
/// the same block album and playlist cards use. The button is a sibling of the
/// link — never its child — so clicking it can never navigate away. Track
/// count and availability ride along in the tile's `tip` tooltip.
fn smart_preset_card(
    player: Arc<PlayerState>,
    toasts: Arc<ToastStore>,
    key: String,
    title: impl Fn() -> String + Send + Sync + 'static,
    description: impl Fn() -> String + Send + Sync + 'static,
    icon: String,
    tip: impl Fn() -> String + Send + Sync + 'static,
) -> impl IntoView {
    let i18n = use_i18n();
    let is_playing = player.is_playing();
    let context_source = player.context_source();

    // Is this preset the one currently loaded? Shared as an Arc so every
    // reactive closure below holds its own owned, `Send + Sync` handle.
    let decks_key = key.clone();
    let is_on_decks: Arc<dyn Fn() -> bool + Send + Sync> =
        Arc::new(move || context_source.get() == QueueSource::Smart(decks_key.clone()));

    let on_click = {
        let is_on_decks = Arc::clone(&is_on_decks);
        let player = player.clone();
        let toasts = toasts.clone();
        let play_key = key.clone();
        move |e: web_sys::MouseEvent| {
            // Safety net: the button is a sibling of the link, but keep the
            // event contained so a future layout change can never navigate.
            e.stop_propagation();
            e.prevent_default();
            if is_on_decks() {
                player.toggle_play();
                return;
            }
            // The stored activity personalizes the generated playlist (№23).
            let activity = stored_activity();
            play_smart(player.clone(), toasts.clone(), play_key.clone(), activity, i18n);
        }
    };

    let decks_for_class = Arc::clone(&is_on_decks);
    let decks_for_label = Arc::clone(&is_on_decks);
    let decks_for_icon = Arc::clone(&is_on_decks);

    // Precomputed outside the view so the `key` borrows stay simple.
    let href = format!("/smart/{key}");
    let gradient = preset_background(&key);

    view! {
        // Fixed `w-44` like every other card in the app. The link covers the
        // tile only; the play button sits next to it (outside the anchor), so
        // clicking it can never navigate to the playlist page.
        <div class="group w-44 shrink-0 snap-start">
            <div class="relative">
                <A href=href.clone() attr:class="block">
                    <div
                        class="flex aspect-square w-full items-center justify-center rounded-xl text-white shadow-md"
                        style=move || format!("background: {}", gradient)
                        title=tip
                    >
                        {preset_icon(&icon, "h-24 w-24")}
                    </div>
                </A>
                <button
                    class=move || {
                        let on_decks = decks_for_class();
                        let playing = on_decks && is_playing.get();
                        format!(
                            "absolute left-1/2 top-1/2 flex h-12 w-12 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full bg-primary text-primary-ink shadow-lg transition-all hover:scale-105 {}{}",
                            // Visible on hover, unless this playlist is on the
                            // decks — then the Pause state must stay visible.
                            // While hidden the button must not eat clicks meant
                            // for the tile underneath.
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
                            t_string!(i18n, common_pause)
                        } else {
                            t_string!(i18n, common_play)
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
            // альбомов и плейлистов, чтобы ряды не «плавали».
            <div class="mt-2 h-14 overflow-hidden">
                <A href=href.clone() attr:class="block truncate text-sm font-medium text-ink hover:text-primary">
                    {move || title()}
                </A>
                <span class="block truncate text-xs text-ink-muted">
                    {move || description()}
                </span>
            </div>
        </div>
    }
}

/// Preset card for the «Умные плейлисты» shelf and the /smart page: the very
/// same cover-style card as the «Недавние» ones. The track count and
/// availability ride along as a tooltip on the tile.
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
    let i18n = use_i18n();
    // Localized via the preset key, falling back to the server's string for
    // unknown keys; closures keep the labels reactive to locale changes.
    let title_key = key.clone();
    let title_fallback = title.clone();
    let title_fn = move || preset_title(&title_key, i18n).unwrap_or_else(|| title_fallback.clone());
    let description_key = key.clone();
    let description_fn =
        move || preset_description(&description_key, i18n).unwrap_or_else(|| description.clone());
    let tip = move || {
        if available {
            let count = crate::count_tracks(track_count as usize, i18n);
            if provisional {
                t_string!(i18n, smart_provisional_count, count = count)
            } else {
                count
            }
        } else {
            t_string!(i18n, smart_few_tracks).to_string()
        }
    };
    smart_preset_card(player, toasts, key, title_fn, description_fn, icon, tip)
}

/// The "Сейчас уместно" suggestion card on the home shelf: the very same
/// cover-style card as the preset ones — the description is the suggestion's
/// reason and the tooltip says why this card is here.
#[component]
pub fn SuggestionCard(
    player: Arc<PlayerState>,
    toasts: Arc<ToastStore>,
    suggestion: SmartSuggestion,
    icon: String,
) -> impl IntoView {
    let i18n = use_i18n();
    // The server sends titles/reasons in Russian; rebuild them from locale
    // keys when the suggestion maps to a known preset, else pass through.
    let title_key = suggestion.key.clone();
    let title_fallback = suggestion.title.clone();
    let title_fn = move || {
        if let Some(title) = preset_title(&title_key, i18n) {
            // Time-of-day presets are shown as «Сейчас уместно: <preset>»;
            // the discover suggestion keeps its plain preset title.
            if title_key == "discover" {
                title
            } else {
                format!("{}: {}", t_string!(i18n, smart_now_suitable), title)
            }
        } else {
            title_fallback.clone()
        }
    };
    let reason_fn = {
        let kind = suggestion.kind.clone();
        let activity = suggestion.activity.clone();
        let reason = suggestion.reason.clone();
        move || suggestion_reason(&kind, activity.as_deref(), &reason, i18n)
    };
    smart_preset_card(
        player,
        toasts,
        suggestion.key.clone(),
        title_fn,
        reason_fn,
        icon,
        move || t_string!(i18n, smart_now_suitable).to_string(),
    )
}

/// Cover-style card of a recently played smart playlist for the «Недавние»
/// shelf: the very same cover-style card as the preset ones — see
/// [`smart_preset_card`].
#[component]
pub fn SmartCard(
    smart: SmartRecent,
    player: Arc<PlayerState>,
    toasts: Arc<ToastStore>,
) -> impl IntoView {
    let i18n = use_i18n();
    let title_key = smart.key.clone();
    let title_fallback = smart.title.clone();
    let description_key = smart.key.clone();
    let description_fallback = smart.description.clone();
    smart_preset_card(
        player,
        toasts,
        smart.key,
        move || preset_title(&title_key, i18n).unwrap_or_else(|| title_fallback.clone()),
        move || {
            preset_description(&description_key, i18n)
                .unwrap_or_else(|| description_fallback.clone())
        },
        smart.icon,
        String::new,
    )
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
