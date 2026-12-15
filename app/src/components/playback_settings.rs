//! The «Звук» settings section: Spotify-style loudness normalization (ITU-R
//! BS.1770 / EBU R128, plan `doc/spotify-normalization-plan.md`). On/off
//! toggle, target level and preamp sliders, true-peak clip protection, a live
//! status line for the current track, and a note on how the mode is chosen
//! (plan §5.2 — it follows what the user launched, so there is no mode select
//! here). All state lives in [`PlayerState`]; this component only renders it.

use std::sync::Arc;

use leptos::prelude::*;
use wasm_bindgen::JsCast;

use crate::i18n::{t_display, t_string, use_i18n};
use crate::state::{normalize_label, PlayerState, NORMALIZE_PREAMP_MAX, NORMALIZE_PREAMP_MIN,
                    NORMALIZE_TARGET_MAX, NORMALIZE_TARGET_MIN};

/// Reads a numeric value out of a range-input event.
fn input_value(e: web_sys::Event) -> Option<f64> {
    let target = e.target()?;
    let input = target.dyn_into::<web_sys::HtmlInputElement>().ok()?;
    input.value().parse::<f64>().ok()
}

#[component]
pub fn NormalizationSection(player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    let enabled = player.normalize_enabled;
    let target = player.normalize_target_lufs;
    let preamp = player.normalize_preamp_db;
    let avoid_clipping = player.normalize_avoid_clipping;

    let toggle_player = player.clone();
    let clipping_player = player.clone();
    let target_player = player.clone();
    let preamp_player = player.clone();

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
                    <h2 class="text-base font-semibold text-ink">{move || t_display!(i18n, settings_normalize_title).to_string()}</h2>
                    <p class="mt-1 text-sm text-ink-muted">
                        {move || t_display!(i18n, settings_normalize_hint).to_string()}
                    </p>
                </div>
                <label class="flex shrink-0 cursor-pointer items-center gap-2">
                    <input
                        type="checkbox"
                        class="h-4 w-4 accent-primary"
                        prop:checked=move || enabled.get()
                        on:change=move |_| toggle_player.toggle_normalize_enabled()
                    />
                    <span class="text-sm font-medium text-ink">{move || t_display!(i18n, settings_enabled).to_string()}</span>
                </label>
            </div>

            <div class="mt-4 flex flex-col gap-5">
                <p class="text-xs text-ink-muted">
                    {move || t_display!(i18n, settings_normalize_auto_hint).to_string()}
                </p>

                <div class="flex flex-col gap-1">
                    <div class="flex items-center justify-between">
                        <span class="text-sm text-ink">{move || t_display!(i18n, settings_target_level).to_string()}</span>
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
                        aria-label=move || t_string!(i18n, settings_target_level_aria).to_string()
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
                        <span class="text-sm text-ink">{move || t_display!(i18n, settings_preamp).to_string()}</span>
                        <span class="text-xs tabular-nums text-ink-muted">
                            {move || t_string!(i18n, settings_preamp_value, value = format!("{:+.1}", preamp.get()))}
                        </span>
                    </div>
                    <input
                        type="range"
                        class="audify-range"
                        min=NORMALIZE_PREAMP_MIN
                        max=NORMALIZE_PREAMP_MAX
                        step=0.5
                        aria-label=move || t_string!(i18n, settings_preamp_aria).to_string()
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
                        {move || t_display!(i18n, settings_limiter).to_string()}
                        <span class="block text-xs text-ink-muted">
                            {move || t_display!(i18n, settings_limiter_hint).to_string()}
                        </span>
                    </span>
                </label>

                <NormalizationStatus player=player.clone() />
            </div>
        </div>
    }
}

/// The live status line: the effective mode (derived from what the user
/// launched, plan §10.6), the reference level the current track is corrected
/// towards, and the gain being applied right now.
#[component]
fn NormalizationStatus(player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    let gain = player.norm_gain_db;

    view! {
        <p class="text-xs text-ink-muted">
            {move || {
                // The reads below keep the line in sync with the current
                // track and the launch context (plan §5.2).
                let mode = player.normalize_effective_mode();
                let reference = player.normalize_reference_lufs();
                let peak = player.normalize_true_peak_dbtp();
                match gain.get() {
                    Some(db) => match reference {
                        Some(lufs) => t_string!(
                            i18n,
                            settings_normalize_status,
                            mode = normalize_label(mode, i18n),
                            lufs = format!("{:.1}", lufs),
                            tp = peak.map(|v| format!("{:.1}", v)).unwrap_or_else(|| "—".into()),
                            gain = format!("{:+.1}", db),
                        ),
                        None => t_string!(i18n, settings_no_loudness_data).to_string(),
                    },
                    None => t_string!(i18n, settings_normalize_next_track).to_string(),
                }
            }}
        </p>
    }
}
