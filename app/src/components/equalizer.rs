//! The Winamp-style 10-band equalizer shown in the extended player mode:
//! on/off toggle, preset select, reset, preamp and one vertical slider per
//! band. All state lives in [`PlayerState`]; this component only renders it.

use std::sync::Arc;

use leptos::prelude::*;
use wasm_bindgen::JsCast;

use crate::i18n::{t_display, t_string, use_i18n};
use crate::state::{EQ_CUSTOM_ID, EQ_PRESETS, PlayerState};

/// Frequency captions under the sliders (compact for the top bands).
const BAND_LABELS: [&str; 10] = ["60", "170", "310", "600", "1K", "3K", "6K", "12K", "14K", "16K"];

#[component]
pub fn EqualizerPanel(player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    let enabled = player.eq_enabled;
    let preset = player.eq_preset;

    let toggle_player = player.clone();
    let reset_player = player.clone();

    let on_preset_change = {
        let preset_player = player.clone();
        move |e: web_sys::Event| {
            let Some(target) = e.target() else { return };
            let Ok(select) = target.dyn_into::<web_sys::HtmlSelectElement>() else {
                return;
            };
            // Selecting "Custom" by hand only keeps the current values.
            preset_player.set_eq_preset(&select.value());
        }
    };

    view! {
        <div class="mt-3 border-t border-line-soft pt-3">
            // Top row: on/off, preset select, reset.
            <div class="mb-2 flex items-center gap-2">
                <button
                    class=move || {
                        if enabled.get() {
                            "rounded-lg bg-primary px-2.5 py-1 text-xs font-semibold text-primary-ink transition-colors hover:bg-primary-hover"
                        } else {
                            "rounded-lg border border-line px-2.5 py-1 text-xs font-semibold text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                        }
                    }
                    title=move || t_string!(i18n, eq_onoff).to_string()
                    aria-label=move || t_string!(i18n, eq_onoff).to_string()
                    on:click=move |_| toggle_player.toggle_eq_enabled()
                >
                    "EQ"
                </button>
                <select
                    class="min-w-0 flex-1 rounded-lg border border-line px-2 py-1 text-xs"
                    aria-label=move || t_string!(i18n, eq_preset).to_string()
                    prop:value=preset
                    on:change=on_preset_change
                >
                    {EQ_PRESETS
                        .iter()
                        .map(|p| {
                            let id = p.id;
                            view! {
                                <option value=id selected=move || preset.get() == id>
                                    {p.name}
                                </option>
                            }
                        })
                        .collect_view()}
                    <option
                        value=EQ_CUSTOM_ID
                        selected=move || preset.get() == EQ_CUSTOM_ID
                    >
                        {move || t_string!(i18n, eq_custom).to_string()}
                    </option>
                </select>
                <button
                    class="rounded-lg border border-line px-2.5 py-1 text-xs font-medium text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                    title=move || t_string!(i18n, eq_reset_title).to_string()
                    on:click=move |_| reset_player.reset_eq()
                >
                    {move || t_display!(i18n, eq_reset).to_string()}
                </button>
            </div>
            // Body: preamp + one slider per band.
            <div class="flex items-start justify-between gap-1">
                <EqPreampSlider player=player.clone() />
                {BAND_LABELS
                    .iter()
                    .enumerate()
                    .map(|(index, label)| {
                        view! { <EqBandSlider player=player.clone() index=index label=label /> }
                    })
                    .collect_view()}
            </div>
        </div>
    }
}

#[component]
fn EqPreampSlider(player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    let preamp = player.eq_preamp_db;
    let on_input = move |e: web_sys::Event| {
        let Some(target) = e.target() else { return };
        let Ok(input) = target.dyn_into::<web_sys::HtmlInputElement>() else {
            return;
        };
        if let Ok(db) = input.value().parse::<f64>() {
            player.set_eq_preamp(db);
        }
    };
    let aria_label = move || t_string!(i18n, eq_preamp).to_string();
    view! {
        <div class="flex flex-col items-center gap-1">
            <input
                type="range"
                class="audify-range audify-range-vertical"
                min="-12"
                max="12"
                step="0.5"
                aria-label=aria_label
                title=aria_label
                prop:value=move || preamp.get()
                on:input=on_input
            />
            <span class="select-none text-[10px] font-medium text-ink-muted">PRE</span>
        </div>
    }
}

#[component]
fn EqBandSlider(player: Arc<PlayerState>, index: usize, label: &'static str) -> impl IntoView {
    let i18n = use_i18n();
    let gains = player.eq_gains_db;
    let on_input = move |e: web_sys::Event| {
        let Some(target) = e.target() else { return };
        let Ok(input) = target.dyn_into::<web_sys::HtmlInputElement>() else {
            return;
        };
        if let Ok(db) = input.value().parse::<f64>() {
            player.set_eq_band(index, db);
        }
    };
    let aria_label = move || t_string!(i18n, eq_band, label = label).to_string();
    view! {
        <div class="flex flex-col items-center gap-1">
            <input
                type="range"
                class="audify-range audify-range-vertical"
                min="-12"
                max="12"
                step="0.5"
                aria-label=aria_label
                prop:value=move || gains.get()[index]
                on:input=on_input
            />
            <span class="select-none text-[10px] text-ink-faint">{label}</span>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::BAND_LABELS;
    use crate::state::EQ_BANDS_HZ;

    #[test]
    fn band_labels_match_the_audio_frequencies() {
        let expected = EQ_BANDS_HZ
            .map(|hz| if hz >= 1_000 { format!("{}K", hz / 1_000) } else { hz.to_string() });
        assert_eq!(BAND_LABELS.map(str::to_string), expected);
    }
}
