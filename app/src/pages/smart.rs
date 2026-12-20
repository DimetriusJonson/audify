//! Smart-playlist pages: the `/smart` index (suggestion + preset grid +
//! analysis progress) and `/smart/:key` (a generated playlist with reasons).

use std::sync::Arc;

use gloo_storage::Storage as _;
use leptos::prelude::*;
use leptos_router::components::A;

use crate::api::{self, ApiError, SmartIndex, SmartPlaylist, SmartTrack, TrackView};
use crate::components::cover::Cover;
use crate::components::menu::TrackMenu;
use crate::components::smart::{
    AnalysisProgress, PresetCard, activity_label, genre_family_label, mood_tag_label,
    play_shuffled_smart, play_smart, preset_description, preset_icon, preset_title,
    secondary_button_class, smart_reason_label, stored_activity, suggestion_reason,
};
use crate::components::ui::{EmptyState, Spinner};
use crate::i18n::{t_string, use_i18n};
use crate::pages::{PageError, PlayPauseButton};
use crate::state::{AnalysisStore, PlayerState, QueueSource, ToastStore};

const ACTIVITY_KEY: &str = "audify.smart.activity";

/// The activity chips on the index page: the backend activity value and its icon.
const ACTIVITY_CHIPS: &[(&str, &str)] = &[
    ("focus", "target"),
    ("workout", "dumbbell"),
    ("commute", "car"),
    ("relax", "moon"),
    ("party", "sparkles"),
    ("sleep", "stars"),
];

fn store_activity(activity: &str) {
    let _ = gloo_storage::LocalStorage::set(ACTIVITY_KEY, activity.to_string());
}

// ---------------------------------------------------------------------------
// /smart
// ---------------------------------------------------------------------------

#[component]
pub fn SmartIndexPage(
    player: Arc<PlayerState>,
    toasts: Arc<ToastStore>,
    analysis: Arc<AnalysisStore>,
) -> impl IntoView {
    let i18n = use_i18n();
    let (data, set_data) = signal(Option::<SmartIndex>::None);
    let (error, set_error) = signal(Option::<ApiError>::None);

    // Refetch when the activity changes *and* whenever an analysis job
    // settles — otherwise preset counts/availability stay frozen at whatever
    // the library looked like when the page was opened.
    let finished = analysis.finished();
    Effect::new(move |_| {
        let _settle = finished.get();
        let set_data = set_data;
        let set_error = set_error;
        // The selected activity personalizes suggestions and counters (№23).
        let activity = stored_activity();
        wasm_bindgen_futures::spawn_local(async move {
            match api::smart_index(activity.as_deref()).await {
                Ok(index) => {
                    set_data.set(Some(index));
                    set_error.set(None);
                }
                Err(err) => set_error.set(Some(err)),
            }
        });
    });

    let now_player = player.clone();
    let now_toasts = toasts.clone();
    // Copyable signal handle for the live analysis banner (re-renders on its own).
    let now_status = analysis.status();

    view! {
        <div class="fade-in flex flex-col gap-8">
            <div>
                <h1 class="text-3xl font-bold text-ink">{move || t_string!(i18n, smart_title).to_string()}</h1>
                <p class="mt-1 text-sm text-ink-muted">
                    {move || t_string!(i18n, smart_subtitle).to_string()}
                </p>
            </div>

            {move || {
                // Re-render on locale switch (see SmartPlaylistPage).
                let _ = i18n.get_locale();
                if let Some(err) = error.get() {
                    return view! { <PageError text=move || err.localize(i18n) /> }.into_any();
                }
                match data.get() {
                    None => view! { <Spinner /> }.into_any(),
                    Some(index) => {
                        let suggestion = index.suggestion.clone();
                        let presets = index.presets.clone();

                        // Chips занятий: сохраняют выбор и ведут на пресет.
                        let chips: Vec<_> = ACTIVITY_CHIPS
                            .iter()
                            .map(|(activity, icon)| {
                                let (activity, icon) = (*activity, *icon);
                                let href = format!("/smart/{}", preset_for_activity(activity));
                                view! {
                                    <A
                                        href=href
                                        attr:class="inline-flex items-center gap-1.5 rounded-full border border-line px-4 py-2 text-sm font-medium text-ink-muted transition-colors hover:border-primary hover:text-primary"
                                        on:click=move |_| store_activity(activity)
                                    >
                                        <span class="text-primary">{preset_icon(icon, "h-4 w-4")}</span>
                                        {move || activity_label(activity, i18n)}
                                    </A>
                                }
                            })
                            .collect();

                        let cards: Vec<_> = presets
                            .iter()
                            .cloned()
                            .map(|preset| {
                                view! {
                                    <PresetCard
                                        player=player.clone()
                                        toasts=toasts.clone()
                                        key=preset.key
                                        title=preset.title
                                        description=preset.description
                                        icon=preset.icon
                                        track_count=preset.track_count
                                        available=preset.available
                                        provisional=preset.provisional
                                    />
                                }
                                .into_any()
                            })
                            .collect();

                        view! {
                            <>
                                // Карточка «Сейчас».
                                <div class="flex flex-col gap-3 rounded-2xl border border-line bg-surface p-5 sm:flex-row sm:items-center">
                                    <span class="text-primary">{preset_icon("sparkles", "h-8 w-8")}</span>
                                    <div class="min-w-0 flex-1">
                                        <p class="text-xs font-semibold uppercase tracking-wide text-ink-muted">{move || t_string!(i18n, smart_now).to_string()}</p>
                                        {
                                            let sug_key = suggestion.key.clone();
                                            let sug_title = suggestion.title.clone();
                                            let sug_reason = suggestion.reason.clone();
                                            let sug_kind = suggestion.kind.clone();
                                            let sug_activity = suggestion.activity.clone();
                                            view! {
                                                <h2 class="text-xl font-semibold text-ink">
                                                    {move || preset_title(&sug_key, i18n).unwrap_or_else(|| sug_title.clone())}
                                                </h2>
                                                <p class="text-sm text-ink-muted">
                                                    {move || suggestion_reason(&sug_kind, sug_activity.as_deref(), &sug_reason, i18n)}
                                                </p>
                                            }
                                        }
                                    </div>
                                    <div class="flex items-center gap-2">
                                        <A
                                            href=format!("/smart/{}", suggestion.key)
                                            attr:class="rounded-full border border-line px-5 py-2.5 text-sm font-medium text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                                        >
                                            {t_string!(i18n, smart_open)}
                                        </A>
                                        {
                                            let now_player = now_player.clone();
                                            let now_toasts = now_toasts.clone();
                                            view! {
                                                <button
                                                    class="inline-flex items-center gap-2 rounded-full bg-primary px-5 py-2.5 font-medium text-primary-ink transition-colors hover:bg-primary-hover"
                                                    on:click={
                                                        move |_| {
                                                            let activity = stored_activity();
                                                            play_smart(
                                                                now_player.clone(),
                                                                now_toasts.clone(),
                                                                suggestion.key.clone(),
                                                                activity,
                                                                i18n,
                                                            );
                                                        }
                                                    }
                                                >
                                                    <svg class="h-5 w-5" viewBox="0 0 24 24" fill="currentColor">
                                                        <path d="M8 5.5v13l11-6.5z"/>
                                                    </svg>
                                                    {t_string!(i18n, common_play)}
                                                </button>
                                            }
                                        }
                                    </div>
                                </div>

                                // Chips занятий.
                                <div class="flex flex-wrap gap-2">{chips}</div>

                                // Сетка пресетов: те же фиксированные карточки,
                                // что и на полках главной, — все одинакового размера.
                                <div class="flex flex-wrap gap-4">
                                    {cards}
                                </div>

                                // Прогресс анализа.
                                <AnalysisProgress analysis=analysis.clone() toasts=toasts.clone() />

                                // Баннер «идёт анализ» — подборки предварительные.
                                // Live counters, not the page-load snapshot: the
                                // banner has to disappear when analysis settles.
                                {move || {
                                    let s = now_status.get()?;
                                    (s.pending > 0 && s.done < 20).then(|| view! {
                                        <p class="rounded-xl border border-line bg-surface-alt px-4 py-3 text-sm text-ink-muted">
                                            {t_string!(i18n, smart_analysis_banner, done = s.done, total = s.total)}
                                        </p>
                                    })
                                }}
                            </>
                        }
                        .into_any()
                    }
                }
            }}
        </div>
    }
}

/// The preset key an activity chip leads to (chips may share a preset).
fn preset_for_activity(activity: &str) -> &'static str {
    match activity {
        "focus" => "focus",
        "workout" => "workout",
        "commute" => "commute",
        "relax" => "evening",
        "party" => "party",
        "sleep" => "night",
        _ => "discover",
    }
}

// ---------------------------------------------------------------------------
// /smart/:key
// ---------------------------------------------------------------------------

#[component]
pub fn SmartPlaylistPage(
    player: Arc<PlayerState>,
    toasts: Arc<ToastStore>,
    key: Memo<String>,
) -> impl IntoView {
    let i18n = use_i18n();
    let (data, set_data) = signal(Option::<SmartPlaylist>::None);
    let (error, set_error) = signal(Option::<ApiError>::None);
    let (loading, set_loading) = signal(true);
    // Bumped to force a refetch with a fresh random seed («Обновить»).
    let (seed, set_seed) = signal(Option::<u64>::None);

    let activity = stored_activity();

    Effect::new(move |_| {
        // Read inside the effect so «Обновить» (and a key change) re-runs it.
        let seed = seed.get();
        let key = key.get();
        let activity = activity.clone();
        set_loading.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match api::smart_generate(&key, activity.as_deref(), seed, None).await {
                Ok(playlist) => {
                    set_data.set(Some(playlist));
                    set_error.set(None);
                }
                Err(err) => set_error.set(Some(err)),
            }
            set_loading.set(false);
        });
    });

    let refresh = move || set_seed.set(Some((js_sys::Math::random() * u64::MAX as f64) as u64));

    // «Сохранить как плейлист»: материализует текущий порядок и уводит на него.
    let save = {
        let toasts = toasts.clone();
        let navigate = leptos_router::hooks::use_navigate();
        move || {
            let Some(playlist) = data.get_untracked() else {
                return;
            };
            let track_ids: Vec<i64> = playlist.tracks.iter().map(|t| t.track.id).collect();
            let toasts = toasts.clone();
            let navigate = navigate.clone();
            let key = key.get_untracked();
            wasm_bindgen_futures::spawn_local(async move {
                match api::save_smart(&key, &track_ids).await {
                    Ok(id) => {
                        toasts.success(t_string!(i18n, playlist_saved).to_string());
                        navigate(&format!("/playlists/{id}"), Default::default());
                    }
                    Err(err) => toasts.error(err.localize(i18n)),
                }
            });
        }
    };

    view! {
        <div class="fade-in flex flex-col gap-6">
            {move || {
                // Re-render the whole page body on locale switch: reading the
                // locale here registers it as a dependency of this dynamic child.
                let _ = i18n.get_locale();
                if let Some(err) = error.get() {
                    return view! { <PageError text=move || err.localize(i18n) /> }.into_any();
                }
                if loading.get() && data.get().is_none() {
                    return view! { <Spinner /> }.into_any();
                }
                let Some(playlist) = data.get() else {
                    return ().into_any();
                };

                let tracks: Vec<TrackView> = playlist.tracks.iter().map(|t| t.track.clone()).collect();
                // One shared queue handle for all rows instead of a per-row clone
                // (CODE_REVIEW №29).
                let queue_for_rows = Arc::new(tracks.clone());
                let queue_for_play = Arc::new(tracks.clone());
                let queue_for_shuffle = tracks.clone();
                let queue_for_save: Vec<i64> = playlist.tracks.iter().map(|t| t.track.id).collect();
                let key = playlist.key.clone();
                let context = playlist.context.clone();
                // Локализуем по ключу пресета; неизвестный ключ — строка сервера.
                let title_key = key.clone();
                let title_fallback = playlist.title.clone();
                let description_key = key.clone();
                let description_fallback = playlist.description.clone();

                let on_play: Arc<dyn Fn() + Send + Sync> = {
                    let player = player.clone();
                    let key = key.clone();
                    Arc::new(move || {
                        player.play_context(
                            queue_for_play.as_ref().clone(),
                            0,
                            true,
                            QueueSource::Smart(key.clone()),
                        )
                    })
                };

                let on_shuffle: Arc<dyn Fn() + Send + Sync> = {
                    let player = player.clone();
                    let key = key.clone();
                    Arc::new(move || play_shuffled_smart(player.clone(), queue_for_shuffle.clone(), key.clone()))
                };

                let bucket = match context.time_bucket.as_str() {
                    "morning" => t_string!(i18n, smart_time_morning).to_string(),
                    "day" => t_string!(i18n, smart_time_day).to_string(),
                    "evening" => t_string!(i18n, smart_time_evening).to_string(),
                    _ => t_string!(i18n, smart_time_night).to_string(),
                };
                let activity_badge = context.activity.as_deref().map(|a| activity_label(a, i18n));

                let rows: Vec<_> = playlist
                    .tracks
                    .clone()
                    .into_iter()
                    .enumerate()
                    .map(|(i, smart)| {
                        view! { <SmartTrackRow player=player.clone() toasts=toasts.clone() smart=smart all=queue_for_rows.clone() key=key.clone() index=i /> }
                            .into_any()
                    })
                    .collect();

                view! {
                    <>
                        <div class="flex flex-col gap-4">
                            <div>
                                <h1 class="text-3xl font-bold text-ink sm:text-4xl">
                                    {move || preset_title(&title_key, i18n).unwrap_or_else(|| title_fallback.clone())}
                                </h1>
                                <p class="mt-1 text-sm text-ink-muted">
                                    {move || preset_description(&description_key, i18n).unwrap_or_else(|| description_fallback.clone())}
                                </p>
                                <div class="mt-3 flex flex-wrap items-center gap-2">
                                    <span class="rounded-full bg-surface-alt px-3 py-1 text-xs font-medium text-ink-muted">
                                        {t_string!(i18n, smart_now_activity, activity = bucket)}
                                    </span>
                                    {activity_badge.map(|badge| view! {
                                        <span class="rounded-full bg-surface-alt px-3 py-1 text-xs font-medium text-ink-muted">
                                            {badge.to_string()}
                                        </span>
                                    })}
                                    {context.provisional.then(|| view! {
                                        <span class="rounded-full border border-line px-3 py-1 text-xs font-medium text-ink-muted">
                                            {t_string!(i18n, smart_provisional_note)}
                                        </span>
                                    })}
                                </div>
                            </div>

                            <div class="flex flex-wrap items-center gap-2">
                                <PlayPauseButton
                                    player=player.clone()
                                    tracks=queue_for_rows.as_ref().clone()
                                    on_play=on_play.clone()
                                />
                                <button
                                    class=secondary_button_class(false)
                                    title=move || t_string!(i18n, common_shuffle_play).to_string()
                                    on:click=move |_| on_shuffle()
                                >
                                    {t_string!(i18n, common_shuffle)}
                                </button>
                                <button class=secondary_button_class(false) on:click=move |_| refresh()>
                                    {t_string!(i18n, smart_refresh)}
                                </button>
                                <button
                                    class=secondary_button_class(false)
                                    disabled=queue_for_save.is_empty()
                                    on:click={
                                        let save = save.clone();
                                        move |_| save()
                                    }
                                >
                                    {t_string!(i18n, smart_save_as_playlist)}
                                </button>
                                <A
                                    href="/smart"
                                    attr:class="ml-auto text-sm font-medium text-primary hover:text-primary-hover"
                                >
                                    {t_string!(i18n, smart_change_activity)}
                                </A>
                            </div>
                        </div>

                        {if playlist.tracks.is_empty() {
                            view! {
                                <EmptyState
                                    title=move || t_string!(i18n, smart_little_data_title).to_string()
                                    hint=move || t_string!(i18n, smart_little_data_hint).to_string()
                                >
                                    <A
                                        href="/smart"
                                        attr:class="rounded-lg bg-primary px-4 py-2 font-medium text-primary-ink hover:bg-primary-hover"
                                    >
                                        {t_string!(i18n, smart_back)}
                                    </A>
                                </EmptyState>
                            }
                            .into_any()
                        } else {
                            view! {
                                <div class="overflow-hidden rounded-xl border border-line">
                                    <div class="max-h-[60vh] overflow-y-auto">
                                        <table class="w-full border-collapse text-sm">
                                            <thead class="sticky top-0 z-10 bg-surface-alt text-left text-xs uppercase tracking-wide text-ink-muted">
                                                <tr>
                                                    <th class="w-10 px-3 py-2 font-medium">#</th>
                                                    <th class="w-14 px-3 py-2"></th>
                                                    <th class="px-3 py-2 font-medium">{t_string!(i18n, table_title)}</th>
                                                    <th class="hidden px-3 py-2 font-medium md:table-cell">{t_string!(i18n, table_artist)}</th>
                                                    <th class="hidden px-3 py-2 font-medium lg:table-cell">BPM</th>
                                                    <th class="hidden px-3 py-2 font-medium lg:table-cell">{t_string!(i18n, table_energy)}</th>
                                                    <th class="px-3 py-2 text-right font-medium">{t_string!(i18n, table_duration)}</th>
                                                </tr>
                                            </thead>
                                            <tbody>{rows}</tbody>
                                        </table>
                                    </div>
                                </div>
                            }
                            .into_any()
                        }}
                    </>
                }
                .into_any()
            }}
        </div>
    }
}

/// One row of the smart playlist table: play-from-here plus a «?» popover
/// explaining why the track was picked.
#[component]
fn SmartTrackRow(
    player: Arc<PlayerState>,
    toasts: Arc<ToastStore>,
    smart: SmartTrack,
    all: Arc<Vec<TrackView>>,
    key: String,
    index: usize,
) -> impl IntoView {
    let i18n = use_i18n();
    let track = smart.track.clone();
    let current = player.current();
    let is_current = move || current.get().as_ref().map(|t| t.id == track.id).unwrap_or(false);

    // Play/pause поверх обложки: та же логика, что и клик по строке.
    let row_id = track.id;
    let playing = Signal::derive(move || {
        current
            .get()
            .as_ref()
            .map(|t| t.id == row_id)
            .unwrap_or(false)
    });
    let on_cover_play: Arc<dyn Fn() + Send + Sync> = {
        let player = player.clone();
        let all = all.clone();
        let key = key.clone();
        Arc::new(move || {
            let is_current = player
                .current()
                .get()
                .as_ref()
                .map(|t| t.id == row_id)
                .unwrap_or(false);
            if is_current {
                player.toggle_play();
            } else {
                player.play_context(all.as_ref().clone(), index, true, QueueSource::Smart(key.clone()));
            }
        })
    };

    let on_click = move || {
        if is_current() {
            player.toggle_play();
        } else {
            // The row belongs to *this* smart playlist: attribute the listen to
            // it (and its smart_key) regardless of what played before (№24).
            player.play_context(all.as_ref().clone(), index, true, QueueSource::Smart(key.clone()));
        }
    };

    let bpm = smart.features.bpm.map(|b| format!("{} BPM", b.round() as i64));
    let energy_percent = smart.features.energy.map(|e| (e.clamp(0.0, 1.0) * 100.0) as i64);
    let score = (smart.match_score.clamp(0.0, 1.0) * 100.0).round() as i64;
    let artist_name = track.artist_name.clone();

    view! {
        <tr
            class=move || {
                if is_current() {
                    "group row-active cursor-pointer bg-surface-alt/60"
                } else {
                    "group cursor-pointer hover:bg-row-hover"
                }
            }
            on:click=move |e: web_sys::MouseEvent| {
                // Artist links navigate via the router; only plain clicks on
                // the row play the track.
                if crate::components::table::clicked_link(&e) {
                    return;
                }
                on_click();
            }
        >
            <td class="px-3 py-2 text-ink-muted">
                {(index + 1).to_string()}
            </td>
            <td class="px-3 py-1.5">
                <Cover
                    kind="track"
                    id=track.id
                    name=track.title.clone()
                    class="h-10 w-10"
                    on_play=on_cover_play
                    playing=playing
                    play_plain=true
                    cover_key=track.cover_key.clone().unwrap_or_default()
                />
            </td>
            <td class="max-w-0 px-3 py-2">
                <div class="flex items-center gap-2">
                    <span class="block truncate font-medium text-ink">{track.title.clone()}</span>
                    // «?» — почему трек в подборке.
                    <span class="relative shrink-0" on:click=move |e| e.stop_propagation()>
                        <details class="group/why relative">
                            <summary
                                class="flex h-5 w-5 cursor-pointer list-none items-center justify-center rounded-full border border-line text-[10px] text-ink-muted hover:text-primary"
                                title=move || t_string!(i18n, smart_why_title).to_string()
                            >
                                "?"
                            </summary>
                            <div class="absolute left-0 top-full z-20 mt-1 w-64 rounded-xl border border-line bg-surface p-3 text-xs shadow-panel">
                                <p class="mb-1 font-semibold text-ink">{t_string!(i18n, smart_match, score = score)}</p>
                                <ul class="flex flex-col gap-0.5 text-ink-muted">
                                    {move || {
                                        smart.reasons.iter()
                                            .map(|r| view! { <li>{smart_reason_label(r, i18n)}</li> })
                                            .collect_view()
                                    }}
                                </ul>
                                <div class="mt-2 flex flex-wrap gap-1">
                                    {move || {
                                        smart.features.mood_tags.iter().map(|tag| view! {
                                            <span class="rounded-full bg-surface-alt px-2 py-0.5 text-ink-muted">
                                                {mood_tag_label(tag, i18n)}
                                            </span>
                                        }).collect_view()
                                    }}
                                    {move || smart.features.genre_family.as_ref().map(|g| view! {
                                        <span class="rounded-full bg-surface-alt px-2 py-0.5 text-ink-muted">
                                            {genre_family_label(g, i18n)}
                                        </span>
                                    })}
                                </div>
                            </div>
                        </details>
                    </span>
                </div>
            </td>
            <td class="hidden px-3 py-2 md:table-cell">
                <A
                    href=format!("/artists/{}", track.artist_id)
                    attr:class="block truncate text-ink-muted hover:text-primary hover:underline"
                >
                    {artist_name}
                </A>
            </td>
            <td class="hidden px-3 py-2 tabular-nums text-ink-muted lg:table-cell">
                {bpm.unwrap_or_else(|| "—".to_string())}
            </td>
            <td class="hidden px-3 py-2 lg:table-cell">
                {energy_percent.map(|percent| view! {
                    <div class="h-1.5 w-16 overflow-hidden rounded-full bg-surface-alt">
                        <div class="h-full rounded-full bg-primary" style=format!("width: {percent}%")></div>
                    </div>
                })}
            </td>
            <td class="px-3 py-2 text-right">
                <div class="flex items-center justify-end gap-1.5">
                    <span class="opacity-0 transition-opacity group-hover:opacity-100">
                        <TrackMenu toasts=toasts.clone() track=track.clone() />
                    </span>
                    <span class="tabular-nums text-ink-muted">
                        {api::format_duration(track.duration_ms)}
                    </span>
                </div>
            </td>
        </tr>
    }
}
