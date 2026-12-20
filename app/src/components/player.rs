//! The floating player panel: draggable, persisted, always on top.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use gloo_storage::Storage as _;
use leptos::prelude::*;
use leptos_router::components::A;
use wasm_bindgen::JsCast;

use crate::api::TrackView;
use crate::components::cover::Cover;
use crate::components::equalizer::EqualizerPanel;
use crate::components::icons::{
    IconClose, IconEq, IconFullscreen, IconMusic, IconNext, IconNormalize, IconPause, IconPlay,
    IconPrev, IconRepeat, IconRepeatOne, IconShuffle, IconVolume, IconVolumeMute,
};
use crate::components::ui::IconButton;
use crate::i18n::{t_string, use_i18n};
use crate::state::{PlayerState, RepeatMode};

/// Drag handle: pointer capture keeps the move events coming even when the
/// cursor leaves the panel.
fn drag_panel(player: Arc<PlayerState>) -> Arc<dyn Fn(web_sys::PointerEvent) + Send + Sync> {
    let start_x = AtomicI32::new(0);
    let start_y = AtomicI32::new(0);
    let base_x = AtomicI32::new(0);
    let base_y = AtomicI32::new(0);
    let dragging = AtomicBool::new(false);

    // The panel is anchored to the right/bottom edges, so dragging right or up
    // shrinks the offsets.
    Arc::new(move |e: web_sys::PointerEvent| match e.type_().as_str() {
        "pointerdown" => {
            dragging.store(true, Ordering::Relaxed);
            start_x.store(e.client_x(), Ordering::Relaxed);
            start_y.store(e.client_y(), Ordering::Relaxed);
            base_x.store(player.panel_x.get_untracked(), Ordering::Relaxed);
            base_y.store(player.panel_y.get_untracked(), Ordering::Relaxed);
            let _ =
                e.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()).map(|el| {
                    let _ = el.set_pointer_capture(e.pointer_id());
                });
            e.prevent_default();
        }
        "pointermove" if dragging.load(Ordering::Relaxed) => {
            let dx = e.client_x() - start_x.load(Ordering::Relaxed);
            let dy = e.client_y() - start_y.load(Ordering::Relaxed);
            let (vw, vh) = viewport();
            let x = (base_x.load(Ordering::Relaxed) - dx).clamp(8, (vw - 120).max(8));
            let y = (base_y.load(Ordering::Relaxed) - dy).clamp(8, (vh - 60).max(8));
            player.panel_x.set(x);
            player.panel_y.set(y);
        }
        "pointerup" | "pointercancel" if dragging.load(Ordering::Relaxed) => {
            dragging.store(false, Ordering::Relaxed);
            // Persist the final position.
            let _ = gloo_storage::LocalStorage::set(
                "audify.player.panel",
                (player.panel_x.get(), player.panel_y.get()),
            );
        }
        _ => {}
    })
}

fn viewport() -> (i32, i32) {
    let window = web_sys::window();
    let w = window
        .as_ref()
        .and_then(|w| w.inner_width().ok())
        .and_then(|v| v.as_f64())
        .unwrap_or(1280.0);
    let h = window
        .as_ref()
        .and_then(|w| w.inner_height().ok())
        .and_then(|v| v.as_f64())
        .unwrap_or(800.0);
    (w as i32, h as i32)
}

#[component]
pub fn PlayerPanel(player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    let visible = player.panel_visible;
    let current = player.current();

    let on_drag = drag_panel(player.clone());
    let drag_down = on_drag.clone();
    let drag_move = on_drag.clone();
    let drag_up = on_drag.clone();
    let drag_cancel = on_drag.clone();

    let eq_expanded = player.eq_expanded;

    let style_player = player.clone();
    let close_player = player.clone();

    let panel = view! {
        <div
            class=move || format!(
                "group fixed z-50 rounded-2xl border border-line bg-surface p-4 shadow-panel {} {}",
                if eq_expanded.get() { "w-[min(96vw,760px)]" } else { "w-[min(92vw,380px)]" },
                if visible.get() { "fade-in" } else { "hidden" }
            )
            style=move || format!(
                "right: {}px; bottom: {}px;",
                style_player.panel_x.get(),
                style_player.panel_y.get()
            )
        >
            // Drag handle row: track info + close.
            <div class="player-drag-handle mb-3 flex items-center gap-3 select-none"
                 on:pointerdown=move |e| drag_down(e)
                 on:pointermove=move |e| drag_move(e)
                 on:pointerup=move |e| drag_up(e)
                 on:pointercancel=move |e| drag_cancel(e)
            >
                <TrackBadge current=current />
                <button
                    class="ml-auto shrink-0 rounded-full p-1.5 text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                    title=move || t_string!(i18n, player_close_panel).to_string()
                    aria-label=move || t_string!(i18n, player_close_panel).to_string()
                    on:pointerdown=move |e| e.stop_propagation()
                    on:click=move |_| close_player.close_panel()
                >
                    <IconClose class="h-4 w-4"/>
                </button>
            </div>

            <PlayerControls player=player.clone() show_fullscreen_button=true />
        </div>
    };

    panel
}

/// The transport + sound controls shared by the floating panel and the
/// fullscreen modal (plan `doc/fullscreen-player-plan.md`): seekbar, transport,
/// the sound row (volume / normalization / EQ / fullscreen) and the equalizer
/// block in the expanded mode.
///
/// `always_expanded` keeps the sound row visible without hover (fullscreen);
/// `show_fullscreen_button` adds the fullscreen toggle (floating panel only).
#[component]
pub fn PlayerControls(
    player: Arc<PlayerState>,
    #[prop(optional)] always_expanded: bool,
    #[prop(optional)] show_fullscreen_button: bool,
) -> impl IntoView {
    let i18n = use_i18n();
    let is_playing = player.is_playing;
    let eq_expanded = player.eq_expanded;

    let prev_player = player.clone();
    let toggle_player = player.clone();
    let next_player = player.clone();
    let eq_panel_player = player.clone();

    // The floating panel hides the sound row until hover (`.player-sound-row`
    // + `.group:hover`); the fullscreen mode keeps it always open. The
    // grid-rows 0fr ↔ 1fr trick needs the single `overflow-hidden` wrapper
    // below to clip mid-animation.
    let sound_row_class = if always_expanded {
        "player-sound-row player-sound-row-open mt-2"
    } else {
        "player-sound-row mt-2"
    };

    // The equalizer block wrapper: the panel stays mounted, the wrapper slides
    // between `grid-template-rows: 0fr` and `1fr` (see `.eq-collapse`).
    let eq_wrap_class =
        move || if eq_expanded.get() { "eq-collapse eq-collapse-open" } else { "eq-collapse" };

    view! {
        <div class="w-full">
            <Seekbar player=player.clone() />

            <div class="mt-2 flex items-center justify-center gap-1">
                <ShuffleToggle player=player.clone() />
                <IconButton
                    label=move || t_string!(i18n, player_prev).to_string()
                    on_click=Arc::new(move || prev_player.prev())
                >
                    <IconPrev class="h-5 w-5"/>
                </IconButton>
                <button
                    class="inline-flex h-11 w-11 items-center justify-center rounded-full bg-primary text-primary-ink transition-colors hover:bg-primary-hover"
                    title=move || t_string!(i18n, player_playpause).to_string()
                    aria-label=move || t_string!(i18n, player_playpause).to_string()
                    on:click=move |_| toggle_player.toggle_play()
                >
                    {move || if is_playing.get() {
                        view! { <IconPause class="h-6 w-6"/> }.into_any()
                    } else {
                        view! { <IconPlay class="h-6 w-6"/> }.into_any()
                    }}
                </button>
                <IconButton
                    label=move || t_string!(i18n, player_next).to_string()
                    on_click=Arc::new(move || next_player.next())
                >
                    <IconNext class="h-5 w-5"/>
                </IconButton>
                <RepeatToggle player=player.clone() />
            </div>

            // Sound row: volume on the left edge, normalization/equalizer/
            // fullscreen buttons on the right.
            <div class=sound_row_class>
                <div class="overflow-hidden">
                    <div class="flex items-center justify-between gap-2">
                        <div class="flex min-w-0 items-center gap-1.5">
                            <VolumeControl player=player.clone() />
                        </div>
                        <div class="flex items-center gap-1">
                            <NormalizeToggle player=player.clone() />
                            <EqToggle player=player.clone() />
                            {show_fullscreen_button
                                .then(|| view! { <FullscreenToggle player=player.clone() /> })}
                        </div>
                    </div>
                </div>
            </div>

            // Extended mode: the equalizer block. It stays mounted and slides
            // in/out via the `grid-template-rows` trick (see `.eq-collapse` in
            // style/tailwind.css) instead of popping in with a re-mount.
            <div class=eq_wrap_class>
                <div class="overflow-hidden">
                    <EqualizerPanel player=eq_panel_player.clone() />
                </div>
            </div>
        </div>
    }
}

/// «Во весь экран»: opens the fullscreen player modal.
#[component]
fn FullscreenToggle(player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    view! {
        <button
            class="inline-flex h-9 w-9 items-center justify-center rounded-full text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
            title=move || t_string!(i18n, player_fullscreen).to_string()
            aria-label=move || t_string!(i18n, player_fullscreen).to_string()
            on:click=move |_| player.open_fullscreen()
        >
            <IconFullscreen class="h-4 w-4"/>
        </button>
    }
}

#[component]
fn EqToggle(player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    let eq_expanded = player.eq_expanded;
    let class = move || {
        if eq_expanded.get() {
            "inline-flex h-9 w-9 items-center justify-center rounded-full bg-primary text-primary-ink transition-colors hover:bg-primary-hover"
        } else {
            "inline-flex h-9 w-9 items-center justify-center rounded-full text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
        }
    };
    view! {
        <button
            class=class
            title=move || t_string!(i18n, player_eq).to_string()
            aria-label=move || t_string!(i18n, player_eq).to_string()
            on:click=move |_| player.toggle_eq_expanded()
        >
            <IconEq class="h-4 w-4"/>
        </button>
    }
}

/// Small normalization indicator/toggle next to the EQ button: filled while
/// normalization is on, with the applied gain in the tooltip.
#[component]
fn NormalizeToggle(player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    let enabled = player.normalize_enabled;
    let gain_db = player.norm_gain_db;
    let class = move || {
        if enabled.get() {
            "inline-flex h-9 w-9 items-center justify-center rounded-full bg-primary text-primary-ink transition-colors hover:bg-primary-hover"
        } else {
            "inline-flex h-9 w-9 items-center justify-center rounded-full text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
        }
    };
    let title = move || match gain_db.get() {
        Some(db) => t_string!(i18n, player_normalize_gain, gain = format!("{db:+.1}")),
        None => t_string!(i18n, player_normalize).to_string(),
    };
    view! {
        <button
            class=class
            title=title
            aria-label=move || t_string!(i18n, player_normalize).to_string()
            aria-pressed=move || enabled.get()
            on:click=move |_| player.toggle_normalize_enabled()
        >
            <IconNormalize class="h-4 w-4"/>
        </button>
    }
}

#[component]
fn TrackBadge(current: Memo<Option<TrackView>>) -> impl IntoView {
    view! {
        <div class="flex min-w-0 items-center gap-2">
            {move || match current.get() {
                Some(t) => {
                    let id = t.id;
                    let name = t.title.clone();
                    let cover_key = t.cover_key.clone().unwrap_or_default();
                    view! {
                        <Cover kind="track" id=id name=name class="h-10 w-10" cover_key=cover_key />
                    }
                        .into_any()
                }
                None => view! {
                    <div class="flex h-10 w-10 shrink-0 items-center justify-center rounded-lg bg-surface-alt text-ink-muted">
                        <IconMusic class="h-5 w-5"/>
                    </div>
                }
                .into_any(),
            }}
            <div class="min-w-0">
                {move || current.get().map(|t| {
                    let title = view! {
                        <p class="truncate text-sm font-medium text-ink">
                            {match t.album_id {
                                Some(album_id) => view! {
                                    <A
                                        href=format!("/albums/{}", album_id)
                                        attr:class="hover:text-primary hover:underline"
                                        on:pointerdown=move |e: web_sys::PointerEvent| {
                                            e.stop_propagation()
                                        }
                                    >
                                        {t.title.clone()}
                                    </A>
                                }
                                .into_any(),
                                None => view! { <span>{t.title.clone()}</span> }.into_any(),
                            }}
                        </p>
                    };
                    let artist = view! {
                        <p class="truncate text-xs text-ink-muted">
                            <A
                                href=format!("/artists/{}", t.artist_id)
                                attr:class="hover:text-primary hover:underline"
                                on:pointerdown=move |e: web_sys::PointerEvent| {
                                    e.stop_propagation()
                                }
                            >
                                {t.artist_name}
                            </A>
                        </p>
                    };
                    view! { <div>{title}{artist}</div> }.into_any()
                })
                .unwrap_or_else(|| {
                    view! {
                        <div>
                            <p class="truncate text-sm font-medium text-ink">{"—"}</p>
                            <p class="truncate text-xs text-ink-muted"></p>
                        </div>
                    }
                    .into_any()
                })}
            </div>
        </div>
    }
}

#[component]
fn Seekbar(player: Arc<PlayerState>) -> impl IntoView {
    let position = player.position_ms;
    let duration = player.duration_ms;

    let on_input = move |e: web_sys::Event| {
        let Some(target) = e.target() else { return };
        let Ok(input) = target.dyn_into::<web_sys::HtmlInputElement>() else {
            return;
        };
        if let Ok(value) = input.value().parse::<f64>() {
            // The slider is 0..1000 (per-mille); seek() expects milliseconds.
            let dur = duration.get();
            if dur > 0 {
                player.seek((value / 1000.0 * dur as f64) as u64);
            }
        }
    };

    view! {
        <div class="flex items-center gap-2">
            <span class="w-10 shrink-0 text-right text-xs tabular-nums text-ink-muted">
                {move || crate::api::format_duration(position.get() as i64)}
            </span>
            <input
                type="range"
                class="audify-range min-w-0 flex-1"
                min="0"
                max="1000"
                step="1"
                prop:value=move || {
                    let d = duration.get();
                    if d == 0 {
                        0
                    } else {
                        ((position.get() as f64 / d as f64) * 1000.0).round() as i64
                    }
                }
                on:input=on_input
            />
            <span class="w-10 shrink-0 text-xs tabular-nums text-ink-muted">
                {move || crate::api::format_duration(duration.get() as i64)}
            </span>
        </div>
    }
}

#[component]
fn ShuffleToggle(player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    let shuffle = player.shuffle;
    let class = move || {
        if shuffle.get() {
            "inline-flex h-9 w-9 items-center justify-center rounded-full bg-primary text-primary-ink transition-colors hover:bg-primary-hover"
        } else {
            "inline-flex h-9 w-9 items-center justify-center rounded-full text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
        }
    };
    view! {
        <button
            class=class
            title=move || t_string!(i18n, player_shuffle).to_string()
            aria-label=move || t_string!(i18n, player_shuffle).to_string()
            on:click=move |_| player.toggle_shuffle()
        >
            <IconShuffle class="h-4 w-4"/>
        </button>
    }
}

#[component]
fn RepeatToggle(player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    let repeat = player.repeat;
    let class = move || {
        if repeat.get() != RepeatMode::Off {
            "inline-flex h-9 w-9 items-center justify-center rounded-full bg-primary text-primary-ink transition-colors hover:bg-primary-hover"
        } else {
            "inline-flex h-9 w-9 items-center justify-center rounded-full text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
        }
    };
    let title = move || match repeat.get() {
        RepeatMode::Off => t_string!(i18n, common_repeat_off).to_string(),
        RepeatMode::All => t_string!(i18n, common_repeat_all).to_string(),
        RepeatMode::One => t_string!(i18n, common_repeat_one).to_string(),
    };
    view! {
        <button
            class=class
            title=title
            aria-label=move || t_string!(i18n, player_repeat).to_string()
            on:click=move |_| player.cycle_repeat()
        >
            {move || match repeat.get() {
                RepeatMode::One => view! { <IconRepeatOne class="h-4 w-4"/> }.into_any(),
                _ => view! { <IconRepeat class="h-4 w-4"/> }.into_any(),
            }}
        </button>
    }
}

#[component]
fn VolumeControl(player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    let volume = player.volume;
    let muted = player.muted;

    let on_input = {
        let player = player.clone();
        move |e: web_sys::Event| {
            let Some(target) = e.target() else { return };
            let Ok(input) = target.dyn_into::<web_sys::HtmlInputElement>() else {
                return;
            };
            if let Ok(value) = input.value().parse::<f64>() {
                player.set_volume(value / 100.0);
            }
        }
    };
    let mute_player = player.clone();

    view! {
        <div class="flex min-w-0 items-center gap-1.5">
            <button
                class="shrink-0 rounded-full p-1.5 text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                title=move || t_string!(i18n, player_volume).to_string()
                aria-label=move || t_string!(i18n, player_volume_aria).to_string()
                on:click=move |_| mute_player.toggle_mute()
            >
                {move || if muted.get() || volume.get() == 0.0 {
                    view! { <IconVolumeMute class="h-4 w-4"/> }.into_any()
                } else {
                    view! { <IconVolume class="h-4 w-4"/> }.into_any()
                }}
            </button>
            <input
                type="range"
                class="audify-range w-20 min-w-0"
                min="0"
                max="100"
                step="1"
                prop:value=move || {
                    if muted.get() { 0 } else { (volume.get() * 100.0).round() as i64 }
                }
                on:input=on_input
            />
        </div>
    }
}
