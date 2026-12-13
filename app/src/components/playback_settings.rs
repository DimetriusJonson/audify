//! The «Звук» settings section: volume normalization (ReplayGain-style, plan
//! `doc/volume-normalization-plan.md`). On/off toggle, mode select, target
//! level and preamp sliders, clipping protection and a live status line for
//! the current track. All state lives in [`PlayerState`]; this component only
//! renders it.

use std::sync::Arc;

use leptos::prelude::*;
use wasm_bindgen::JsCast;

use crate::state::{NormalizeMode, PlayerState, NORMALIZE_PREAMP_MAX, NORMALIZE_PREAMP_MIN,
                    NORMALIZE_TARGET_MAX, NORMALIZE_TARGET_MIN};

/// Reads a numeric value out of a range-input event.
fn input_value(e: web_sys::Event) -> Option<f64> {
    let target = e.target()?;
    let input = target.dyn_into::<web_sys::HtmlInputElement>().ok()?;
    input.value().parse::<f64>().ok()
}

#[component]
pub fn NormalizationSection(player: Arc<PlayerState>) -> impl IntoView {
    let enabled = player.normalize_enabled;
    let mode = player.normalize_mode;
    let target = player.normalize_target_lufs;
    let preamp = player.normalize_preamp_db;
    let avoid_clipping = player.normalize_avoid_clipping;

    let toggle_player = player.clone();
    let clipping_player = player.clone();
    let mode_player = player.clone();
    let target_player = player.clone();
    let preamp_player = player.clone();

    let on_mode_change = move |e: web_sys::Event| {
        let Some(target) = e.target() else { return };
        let Ok(select) = target.dyn_into::<web_sys::HtmlSelectElement>() else {
            return;
        };
        mode_player.set_normalize_mode(NormalizeMode::parse(&select.value()));
    };
    let on_target = move |e: web_sys::Event| {
        if let Some(lufs) = input_value(e) {
            target_player.set_normalize_target(lufs);
        }
    };
    let on_preamp = move |e: web_sys::Event| {
        if let Some(db) = input_value(e) {
            preamp_player.set_normalize_preamp(db);
        }
    };

    view! {
        <div class="rounded-2xl border border-line bg-surface p-5">
            <div class="flex items-center justify-between gap-4">
                <div>
                    <h2 class="text-base font-semibold text-ink">"Нормализация громкости"</h2>
                    <p class="mt-1 text-sm text-ink-muted">
                        "Выравнивает громкость треков до целевого уровня — как ReplayGain в VLC. Для треков без анализа громкости усиление не применяется."
                    </p>
                </div>
                <label class="flex shrink-0 cursor-pointer items-center gap-2">
                    <input
                        type="checkbox"
                        class="h-4 w-4 accent-primary"
                        prop:checked=move || enabled.get()
                        on:change=move |_| toggle_player.toggle_normalize_enabled()
                    />
                    <span class="text-sm font-medium text-ink">"Включено"</span>
                </label>
            </div>

            <div class="mt-4 flex flex-col gap-5">
                <label class="flex items-center justify-between gap-4">
                    <span class="text-sm text-ink">"Режим"</span>
                    <select
                        class="rounded-lg border border-line bg-surface px-2.5 py-1.5 text-sm text-ink"
                        on:change=on_mode_change
                    >
                        <option
                            value="track"
                            selected=move || mode.get() == NormalizeMode::Track
                        >
                            {"По треку"}
                        </option>
                        <option
                            value="album"
                            selected=move || mode.get() == NormalizeMode::Album
                        >
                            {"По альбому"}
                        </option>
                    </select>
                </label>

                <div class="flex flex-col gap-1">
                    <div class="flex items-center justify-between">
                        <span class="text-sm text-ink">"Целевой уровень"</span>
                        <span class="text-xs tabular-nums text-ink-muted">
                            {move || format!("{:.1} LUFS", target.get())}
                        </span>
                    </div>
                    <input
                        type="range"
                        class="audify-range"
                        min=NORMALIZE_TARGET_MIN
                        max=NORMALIZE_TARGET_MAX
                        step=0.5
                        aria-label="Целевой уровень громкости"
                        prop:value=move || target.get()
                        on:input=on_target
                    />
                    <div class="flex justify-between text-[10px] text-ink-muted">
                        <span>{NORMALIZE_TARGET_MIN}</span>
                        <span>{NORMALIZE_TARGET_MAX}</span>
                    </div>
                </div>

                <div class="flex flex-col gap-1">
                    <div class="flex items-center justify-between">
                        <span class="text-sm text-ink">"Добавочное усиление"</span>
                        <span class="text-xs tabular-nums text-ink-muted">
                            {move || format!("{:+.1} дБ", preamp.get())}
                        </span>
                    </div>
                    <input
                        type="range"
                        class="audify-range"
                        min=NORMALIZE_PREAMP_MIN
                        max=NORMALIZE_PREAMP_MAX
                        step=0.5
                        aria-label="Добавочное усиление нормализации"
                        prop:value=move || preamp.get()
                        on:input=on_preamp
                    />
                    <div class="flex justify-between text-[10px] text-ink-muted">
                        <span>{NORMALIZE_PREAMP_MIN}</span>
                        <span>{format!("+{NORMALIZE_PREAMP_MAX}")}</span>
                    </div>
                </div>

                <label class="flex cursor-pointer items-start gap-2">
                    <input
                        type="checkbox"
                        class="mt-0.5 h-4 w-4 accent-primary"
                        prop:checked=move || avoid_clipping.get()
                        on:change=move |_| clipping_player.toggle_normalize_avoid_clipping()
                    />
                    <span class="text-sm text-ink">
                        "Защита от клиппинга"
                        <span class="block text-xs text-ink-muted">
                            "Лимитер не даст усиленному треку превысить −1 дБFS."
                        </span>
                    </span>
                </label>

                <NormalizationStatus player=player.clone() />
            </div>
        </div>
    }
}

/// The live status line: the current track's measured loudness and the gain
/// the player applies to it right now.
#[component]
fn NormalizationStatus(player: Arc<PlayerState>) -> impl IntoView {
    let gain = player.norm_gain_db;
    let current = player.current();

    view! {
        <p class="text-xs text-ink-muted">
            {move || match current.get() {
                Some(track) => match gain.get() {
                    Some(db) => format!(
                        "Текущий трек: {:.1} LUFS — коррекция {db:+.1} дБ",
                        track.loudness_lufs.unwrap_or_default(),
                    ),
                    None => "Текущий трек: нет данных анализа громкости — без коррекции".to_string(),
                },
                None => "Нормализация применится к следующему треку с анализом громкости.".to_string(),
            }}
        </p>
    }
}
