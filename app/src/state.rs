//! Global reactive state: theme, toasts, the audio player and the import progress.
//!
//! Every store is a plain struct of `RwSignal`s held in an `Arc`, so components,
//! pages and JS event closures can all hold their own handle. The player owns the
//! single `<audio>` element; the import store owns the SSE subscription to
//! `/api/events`. DOM handles that are not `Send` are wrapped in `SendWrapper`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use gloo_storage::{LocalStorage, Storage};
use leptos::prelude::*;
use send_wrapper::SendWrapper;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{EventSource, HtmlAudioElement};

use crate::api::{
    self, AnalysisEvent, AnalysisJob, AnalysisStatus, ApiError, IdentificationJob, ImportEvent,
    ImportJob, LibraryMoveEvent, LibraryMoveJob, LibraryStatus, MetadataEvent, MetadataStatus,
    TrackView,
};
use crate::i18n::{Locale, t_string};
use leptos_i18n::I18nContext;

// ---------------------------------------------------------------------------
// Theme
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Light,
    Dark,
    System,
}

impl ThemeMode {
    fn stored(self) -> &'static str {
        match self {
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
            ThemeMode::System => "system",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "light" => ThemeMode::Light,
            "dark" => ThemeMode::Dark,
            _ => ThemeMode::System,
        }
    }

    pub fn cycle(self) -> Self {
        match self {
            ThemeMode::Light => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::System,
            ThemeMode::System => ThemeMode::Light,
        }
    }
}

/// Localized name of a theme mode (see [`ThemeMode`]).
pub fn theme_label(mode: ThemeMode, i18n: I18nContext<Locale>) -> String {
    match mode {
        ThemeMode::Light => t_string!(i18n, settings_theme_light).to_string(),
        ThemeMode::Dark => t_string!(i18n, settings_theme_dark).to_string(),
        ThemeMode::System => t_string!(i18n, settings_theme_system).to_string(),
    }
}

const THEME_KEY: &str = "audify.theme";

pub struct ThemeStore {
    mode: RwSignal<ThemeMode>,
}

impl ThemeStore {
    pub fn new() -> Self {
        let stored = LocalStorage::get(THEME_KEY).unwrap_or_else(|_| "system".to_string());
        let mode = RwSignal::new(ThemeMode::parse(&stored));

        // The server shell already applied the theme before first paint; keep the DOM
        // in sync with the signal so a toggle updates it immediately.
        Effect::new(move || {
            let mode = mode.get();
            let dark = match mode {
                ThemeMode::Dark => true,
                ThemeMode::Light => false,
                ThemeMode::System => web_sys::window()
                    .and_then(|w| w.match_media("(prefers-color-scheme: dark)").ok())
                    .flatten()
                    .map(|m| m.matches())
                    .unwrap_or(true),
            };
            if let Some(document) = web_sys::window().and_then(|w| w.document())
                && let Some(html) = document.document_element()
            {
                // classList add/remove, never set_class_name: other classes on
                // <html> (added by the server or a script) must survive the
                // first theme toggle (CODE_REVIEW №32).
                let list = html.class_list();
                let _ = if dark { list.add_1("dark") } else { list.remove_1("dark") };
                let _ = html.set_attribute("data-theme", if dark { "dark" } else { "light" });
            }
            let _ = LocalStorage::set(THEME_KEY, mode.stored());
        });

        ThemeStore { mode }
    }

    pub fn mode(&self) -> RwSignal<ThemeMode> {
        self.mode
    }

    pub fn toggle(&self) {
        self.mode.set(self.mode.get().cycle());
    }
}

impl Default for ThemeStore {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Interface style
// ---------------------------------------------------------------------------

/// The colour scheme on top of the light/dark theme: the standard amber palette
/// or a muted indigo one. Orthogonal to [`ThemeMode`]: every style has
/// both a light and a dark palette (see `style/tailwind.css`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiStyle {
    #[default]
    Standard,
    Neutral,
}

impl UiStyle {
    fn stored(self) -> &'static str {
        match self {
            UiStyle::Standard => "standard",
            UiStyle::Neutral => "neutral",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "neutral" => UiStyle::Neutral,
            _ => UiStyle::Standard,
        }
    }
}

/// Localized name of an interface style (see [`UiStyle`]).
pub fn style_label(style: UiStyle, i18n: I18nContext<Locale>) -> String {
    match style {
        UiStyle::Standard => t_string!(i18n, settings_style_standard).to_string(),
        UiStyle::Neutral => t_string!(i18n, settings_style_neutral).to_string(),
    }
}

const STYLE_KEY: &str = "audify.style";

pub struct StyleStore {
    style: RwSignal<UiStyle>,
}

impl StyleStore {
    pub fn new() -> Self {
        let stored = LocalStorage::get(STYLE_KEY).unwrap_or_else(|_| "standard".to_string());
        let style = RwSignal::new(UiStyle::parse(&stored));

        // Like the theme, the server shell applies `data-style` before the first
        // paint; the signal keeps the DOM attribute and localStorage in sync.
        // classList is never touched here — other classes on <html> survive
        // (CODE_REVIEW №32).
        Effect::new(move || {
            let style = style.get();
            if let Some(html) = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.document_element())
            {
                let _ = html.set_attribute("data-style", style.stored());
            }
            let _ = LocalStorage::set(STYLE_KEY, style.stored());
        });

        StyleStore { style }
    }

    pub fn style(&self) -> RwSignal<UiStyle> {
        self.style
    }

    pub fn set(&self, style: UiStyle) {
        self.style.set(style);
    }
}

impl Default for StyleStore {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Toasts
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub id: u32,
    pub kind: ToastKind,
    pub text: String,
}

pub struct ToastStore {
    toasts: RwSignal<Vec<Toast>>,
    next_id: AtomicU32,
}

impl ToastStore {
    pub fn new() -> Self {
        ToastStore { toasts: RwSignal::new(Vec::new()), next_id: AtomicU32::new(1) }
    }

    pub fn toasts(&self) -> RwSignal<Vec<Toast>> {
        self.toasts
    }

    pub fn info(&self, text: impl Into<String>) {
        self.push(ToastKind::Info, text);
    }

    pub fn success(&self, text: impl Into<String>) {
        self.push(ToastKind::Success, text);
    }

    pub fn error(&self, text: impl Into<String>) {
        self.push(ToastKind::Error, text);
    }

    pub fn push(&self, kind: ToastKind, text: impl Into<String>) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.toasts.update(|list| list.push(Toast { id, kind, text: text.into() }));

        let toasts = self.toasts;
        wasm_bindgen_futures::spawn_local(async move {
            // Ошибки висят дольше: текст обычно длинный и его нужно успеть прочитать.
            let timeout = match kind {
                ToastKind::Error => 30_000,
                _ => 4_000,
            };
            gloo_timers::future::TimeoutFuture::new(timeout).await;
            toasts.update(|list| list.retain(|t| t.id != id));
        });
    }

    pub fn dismiss(&self, id: u32) {
        self.toasts.update(|list| list.retain(|t| t.id != id));
    }
}

impl Default for ToastStore {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Player
// ---------------------------------------------------------------------------

/// Where the current queue came from. Rides along with every `played` report so
/// listens can be attributed to playlists, smart presets and listening context.
/// The `source` values are the plan's vocabulary: `album|artist|playlist|smart|
/// library|home` (SMART_PLAYLISTS_PLAN §play_history, CODE_REVIEW №33).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum QueueSource {
    #[default]
    /// The whole library (library page search results).
    Plain,
    Playlist(i64),
    Smart(String),
    /// The whole queue is one artist's tracks (artist page / artist card).
    Artist(i64),
    /// The whole queue is one album's tracks (album page / album card).
    Album(i64),
    /// The queue came from the home page shelves.
    Home,
}

impl QueueSource {
    /// The `source` query value for `mark_played`.
    pub fn source(&self) -> &'static str {
        match self {
            QueueSource::Plain => "library",
            QueueSource::Artist(_) => "artist",
            QueueSource::Album(_) => "album",
            QueueSource::Home => "home",
            QueueSource::Playlist(_) => "playlist",
            QueueSource::Smart(_) => "smart",
        }
    }

    pub fn playlist_id(&self) -> Option<i64> {
        match self {
            QueueSource::Playlist(id) => Some(*id),
            _ => None,
        }
    }

    pub fn smart_key(&self) -> Option<&str> {
        match self {
            QueueSource::Smart(key) => Some(key),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

impl RepeatMode {
    fn stored(self) -> &'static str {
        match self {
            RepeatMode::Off => "off",
            RepeatMode::All => "all",
            RepeatMode::One => "one",
        }
    }
}

const VOLUME_KEY: &str = "audify.player.volume";
const SHUFFLE_KEY: &str = "audify.player.shuffle";
const REPEAT_KEY: &str = "audify.player.repeat";
const PANEL_POS_KEY: &str = "audify.player.panel";
const PANEL_VISIBLE_KEY: &str = "audify.player.panelVisible";

/// CODE_REVIEW №12: окно дебаунса записи настроек на сервер. Перетаскивание
/// ползунка громкости/эквалайзера больше не делает `PUT /settings` на каждый
/// шаг — запрос уходит один раз после паузы в `PERSIST_DEBAUNCE_MS`.
const PERSIST_DEBAUNCE_MS: u32 = 300;

/// Generation counter of the debounced `persist`: устаревшие отложенные
/// запросы сравнивают своё поколение с текущим и отменяются (last-value-wins).
static PERSIST_GENERATION: AtomicU32 = AtomicU32::new(0);

// ---------------------------------------------------------------------------
// Equalizer
// ---------------------------------------------------------------------------

const EQ_EXPANDED_KEY: &str = "audify.player.eq.expanded";
const EQ_ENABLED_KEY: &str = "audify.player.eq.enabled";
const EQ_PRESET_KEY: &str = "audify.player.eq.preset";
const EQ_PREAMP_KEY: &str = "audify.player.eq.preamp";
const EQ_BANDS_KEY: &str = "audify.player.eq.bands";

/// The ten equalizer band frequencies (Hz), Winamp-style.
pub const EQ_BANDS_HZ: [u32; 10] = [60, 170, 310, 600, 1000, 3000, 6000, 12000, 14000, 16000];

/// Slider range for every band and the preamp, in dB.
pub const EQ_MIN_DB: f64 = -12.0;
pub const EQ_MAX_DB: f64 = 12.0;

/// A named collection of band gains + preamp. `custom` is not a preset: the
/// UI selects it when the user edits a slider by hand.
#[derive(Debug, Clone, Copy)]
pub struct EqPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub gains_db: [f64; 10],
    pub preamp_db: f64,
}

pub const EQ_PRESETS: &[EqPreset] = &[
    EqPreset { id: "flat", name: "Flat", gains_db: [0.0; 10], preamp_db: 0.0 },
    EqPreset {
        id: "rock",
        name: "Rock",
        gains_db: [5.0, 3.0, 0.0, -2.0, -2.0, 0.0, 3.0, 4.0, 4.0, 4.0],
        preamp_db: 0.0,
    },
    EqPreset {
        id: "pop",
        name: "Pop",
        gains_db: [-1.0, 2.0, 4.0, 5.0, 3.0, 0.0, -1.0, 1.0, 2.0, 2.0],
        preamp_db: 0.0,
    },
    EqPreset {
        id: "jazz",
        name: "Jazz",
        gains_db: [2.0, 1.0, 0.0, 1.0, -1.0, 0.0, 1.0, 2.0, 3.0, 3.0],
        preamp_db: 0.0,
    },
    EqPreset {
        id: "classical",
        name: "Classical",
        gains_db: [3.0, 3.0, 2.0, 0.0, -1.0, 0.0, 2.0, 3.0, 3.0, 3.0],
        preamp_db: 0.0,
    },
    EqPreset {
        id: "dance",
        name: "Dance",
        gains_db: [6.0, 4.0, 1.0, 0.0, -1.0, 1.0, 2.0, 3.0, 4.0, 4.0],
        preamp_db: 0.0,
    },
    EqPreset {
        id: "electronic",
        name: "Electronic",
        gains_db: [4.0, 3.0, 0.0, 1.0, -2.0, 0.0, 3.0, 4.0, 4.0, 4.0],
        preamp_db: 0.0,
    },
    EqPreset {
        id: "hip-hop",
        name: "Hip-Hop",
        gains_db: [6.0, 5.0, 1.0, 0.0, 0.0, -2.0, -2.0, 0.0, 1.0, 2.0],
        preamp_db: 0.0,
    },
    EqPreset {
        id: "metal",
        name: "Metal",
        gains_db: [5.0, 3.0, -2.0, -3.0, -1.0, 2.0, 4.0, 5.0, 4.0, 4.0],
        preamp_db: -1.0,
    },
    EqPreset {
        id: "acoustic",
        name: "Acoustic",
        gains_db: [3.0, 2.0, 1.0, 1.0, 0.0, 1.0, 2.0, 3.0, 4.0, 4.0],
        preamp_db: 0.0,
    },
    EqPreset {
        id: "bass-boost",
        name: "Bass Boost",
        gains_db: [7.0, 5.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        preamp_db: -2.0,
    },
    EqPreset {
        id: "treble-boost",
        name: "Treble Boost",
        gains_db: [0.0, 0.0, 0.0, 0.0, 1.0, 3.0, 5.0, 6.0, 6.0, 6.0],
        preamp_db: -1.0,
    },
    EqPreset {
        id: "vocal",
        name: "Vocal",
        gains_db: [-1.0, -1.0, 0.0, 3.0, 4.0, 3.0, 1.0, 0.0, 0.0, 0.0],
        preamp_db: 0.0,
    },
];

/// The id the UI selects after a manual slider edit.
pub const EQ_CUSTOM_ID: &str = "custom";

fn clamp_eq_db(db: f64) -> f64 {
    if db.is_finite() { db.clamp(EQ_MIN_DB, EQ_MAX_DB) } else { 0.0 }
}

fn eq_preset(id: &str) -> Option<&'static EqPreset> {
    EQ_PRESETS.iter().find(|p| p.id == id)
}

fn eq_preset_known(id: &str) -> bool {
    id == EQ_CUSTOM_ID || eq_preset(id).is_some()
}

/// Parses a persisted/settings-mirrored band array. Anything that is not
/// exactly one value per band is discarded; valid values are clamped.
fn parse_eq_bands(raw: &str) -> Option<[f64; 10]> {
    let bands: Vec<f64> = serde_json::from_str(raw).ok()?;
    let bands: [f64; 10] = bands.try_into().ok()?;
    Some(bands.map(clamp_eq_db))
}

/// Parses a persisted/settings-mirrored preamp value, rejecting non-finite
/// strings (`NaN`/`inf` parse as `f64` but are invalid for `AudioParam`).
fn parse_eq_preamp(raw: &str) -> Option<f64> {
    let db = raw.parse::<f64>().ok()?;
    db.is_finite().then(|| clamp_eq_db(db))
}

fn db_to_linear(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// Sets the normalization gain node's gain, crossfading over
/// [`NORM_GAIN_RAMP_S`] so changes made during playback (settings, track
/// switches) do not click. Without an `AudioContext`, or when `smooth` is
/// false (first samples of a track), the value is set immediately.
fn set_norm_gain(
    gain: &web_sys::GainNode,
    target: f32,
    smooth: bool,
    ctx: Option<&web_sys::AudioContext>,
) {
    let Some(ctx) = ctx.filter(|_| smooth) else {
        gain.gain().set_value(target);
        return;
    };
    let param = gain.gain();
    let now = ctx.current_time();
    let ramped = param.cancel_scheduled_values(now).is_ok()
        && param.set_value_at_time(param.value(), now).is_ok()
        && param.linear_ramp_to_value_at_time(target, now + NORM_GAIN_RAMP_S as f64).is_ok();
    if !ramped {
        param.set_value(target);
    }
}

// ---------------------------------------------------------------------------
// Volume normalization (Spotify-style, ITU-R BS.1770 / EBU R128, plan
// `doc/spotify-normalization-plan.md`)
// ---------------------------------------------------------------------------

const NORMALIZE_ENABLED_KEY: &str = "audify.player.normalize.enabled";
const NORMALIZE_TARGET_KEY: &str = "audify.player.normalize.target";
const NORMALIZE_PREAMP_KEY: &str = "audify.player.normalize.preamp";
const NORMALIZE_AVOID_CLIPPING_KEY: &str = "audify.player.normalize.avoidClipping";

/// The normalization reference level: Spotify «Normal» (plan §5.3). Users who
/// persisted an older target keep their value — this only seeds new installs.
pub const NORMALIZE_TARGET_LUFS: f64 = -14.0;
/// Slider range for the target level, in LUFS.
pub const NORMALIZE_TARGET_MIN: f64 = -23.0;
pub const NORMALIZE_TARGET_MAX: f64 = -14.0;
/// Slider range for the preamp («коэффициент»), in dB.
pub const NORMALIZE_PREAMP_MIN: f64 = -12.0;
pub const NORMALIZE_PREAMP_MAX: f64 = 12.0;
/// True-peak ceiling the boost may not cross, in dBTP (plan «Цель»).
pub const TRUE_PEAK_CEILING_DBTP: f64 = -1.0;
/// Fuse against extreme computed gains, in dB.
pub const GAIN_MAX_DB: f64 = 24.0;
pub const GAIN_MIN_DB: f64 = -24.0;
/// Crossfade for normalization-gain changes made during playback (plan §6).
const NORM_GAIN_RAMP_S: f32 = 0.02;

/// Which loudness the correction is computed from. The mode is not a setting:
/// it follows what the user launched (plan §10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NormalizeMode {
    /// The track's own `integrated_lufs` / `true_peak_dbtp`.
    #[default]
    Track,
    /// The album's mean — the same correction for every track of an album.
    Album,
}

/// Localized name for the UI status line (plan §10.6, see [`NormalizeMode`]).
pub fn normalize_label(mode: NormalizeMode, i18n: I18nContext<Locale>) -> String {
    match mode {
        NormalizeMode::Track => t_string!(i18n, settings_normalize_track).to_string(),
        NormalizeMode::Album => t_string!(i18n, settings_normalize_album).to_string(),
    }
}

/// The mode normalization applies to a launch
/// (`doc/playlist-track-normalization-plan.md`): only an album is corrected as a
/// whole; playlists, smart playlists, library tables, the home shelves and an
/// artist are normalized track by track.
pub fn effective_mode(source: &QueueSource) -> NormalizeMode {
    match source {
        QueueSource::Album(_) => NormalizeMode::Album,
        QueueSource::Playlist(_)
        | QueueSource::Smart(_)
        | QueueSource::Plain
        | QueueSource::Artist(_)
        | QueueSource::Home => NormalizeMode::Track,
    }
}

fn clamp_normalize_target(lufs: f64) -> f64 {
    if lufs.is_finite() {
        lufs.clamp(NORMALIZE_TARGET_MIN, NORMALIZE_TARGET_MAX)
    } else {
        NORMALIZE_TARGET_LUFS
    }
}

fn clamp_normalize_preamp(db: f64) -> f64 {
    if db.is_finite() { db.clamp(NORMALIZE_PREAMP_MIN, NORMALIZE_PREAMP_MAX) } else { 0.0 }
}

/// Parses a persisted/settings-mirrored target level; rejects non-finite
/// values (same contract as [`parse_eq_preamp`]).
fn parse_normalize_target(raw: &str) -> Option<f64> {
    let v = raw.parse::<f64>().ok()?;
    v.is_finite().then(|| clamp_normalize_target(v))
}

/// Parses a persisted/settings-mirrored preamp value, in dB.
fn parse_normalize_preamp(raw: &str) -> Option<f64> {
    let v = raw.parse::<f64>().ok()?;
    v.is_finite().then(|| clamp_normalize_preamp(v))
}

/// The loudness the normalization corrects *towards*
/// (`doc/playlist-track-normalization-plan.md` §2): the album mean (falling back
/// to the track itself when the album was not measured), or the track's own
/// whole-track `integrated_lufs`. Pure and unit-testable.
pub fn reference_lufs(
    mode: NormalizeMode,
    track_lufs: Option<f64>,
    album_lufs: Option<f64>,
) -> Option<f64> {
    match mode {
        NormalizeMode::Track => track_lufs,
        NormalizeMode::Album => album_lufs.or(track_lufs),
    }
}

/// The linear normalization gain (in dB) for one track, or `None` when the
/// track has no measured loudness — the player then leaves it untouched.
///
/// Spotify «Normal» maths (plan §5.1): `raw = target − reference + preamp`;
/// a loud track (`raw ≤ 0`) is attenuated in full, while a quiet track's boost
/// is capped at the headroom to [`TRUE_PEAK_CEILING_DBTP`] when clip
/// protection is on (`min(raw, −1 − true_peak_dbtp)`). An unknown true peak
/// blocks the boost entirely rather than risking clipping; the result is fused
/// to ±`GAIN_MAX_DB`. Pure so it can be unit-tested without a browser.
pub fn spotify_gain_db(
    target_lufs: f64,
    reference_lufs: Option<f64>,
    preamp_db: f64,
    true_peak_dbtp: Option<f64>,
    avoid_clipping: bool,
) -> Option<f64> {
    let reference = reference_lufs.filter(|v| v.is_finite())?;
    let target = if target_lufs.is_finite() { target_lufs } else { NORMALIZE_TARGET_LUFS };
    let preamp = if preamp_db.is_finite() { preamp_db } else { 0.0 };

    let raw = target - reference + preamp;
    let gain = if raw > 0.0 {
        if avoid_clipping {
            let headroom = true_peak_dbtp
                .filter(|v| v.is_finite())
                .map(|tp| TRUE_PEAK_CEILING_DBTP - tp);
            match headroom {
                // No measured true peak — do not risk the boost (plan §5.1).
                None => 0.0,
                // Already above the ceiling: no boost, but never attenuate here.
                Some(h) => raw.min(h.max(0.0)),
            }
        } else {
            raw
        }
    } else {
        // Louder than the target: attenuate in full, the ceiling is irrelevant.
        raw
    };
    Some(gain.clamp(GAIN_MIN_DB, GAIN_MAX_DB))
}

pub struct PlayerState {
    pub queue: RwSignal<Vec<TrackView>>,
    /// The queue in its natural order, kept so shuffle can be turned off again.
    original_queue: RwSignal<Vec<TrackView>>,
    /// Where the current queue came from (playlist / smart / plain) — rides
    /// along with every `played` report.
    context_source: RwSignal<QueueSource>,
    pub index: RwSignal<Option<usize>>,
    pub is_playing: RwSignal<bool>,
    pub volume: RwSignal<f64>,
    pub muted: RwSignal<bool>,
    pub shuffle: RwSignal<bool>,
    pub repeat: RwSignal<RepeatMode>,
    pub position_ms: RwSignal<u64>,
    pub duration_ms: RwSignal<u64>,
    pub panel_visible: RwSignal<bool>,
    pub panel_x: RwSignal<i32>,
    pub panel_y: RwSignal<i32>,
    /// The fullscreen player modal (plan `doc/fullscreen-player-plan.md`):
    /// opened by the player's fullscreen button, closed by its X / `Escape` /
    /// `close_panel`. Never persisted — a fresh start is always closed.
    pub fullscreen_open: RwSignal<bool>,
    /// The extended player mode shows the equalizer block.
    pub eq_expanded: RwSignal<bool>,
    pub eq_enabled: RwSignal<bool>,
    pub eq_preset: RwSignal<String>,
    pub eq_preamp_db: RwSignal<f64>,
    pub eq_gains_db: RwSignal<[f64; 10]>,
    /// Volume normalization (plan `doc/spotify-normalization-plan.md`): off
    /// by default; when on, every track is corrected towards the target level
    /// using its whole-track `integrated_lufs` measurement.
    pub normalize_enabled: RwSignal<bool>,
    pub normalize_target_lufs: RwSignal<f64>,
    pub normalize_preamp_db: RwSignal<f64>,
    pub normalize_avoid_clipping: RwSignal<bool>,
    /// The gain currently applied to the playing track, in dB (`None` when
    /// normalization is off, unavailable, or there is no analysis yet) — for
    /// the settings UI status line.
    pub norm_gain_db: RwSignal<Option<f64>>,
    /// The Web Audio graph, built lazily exactly once (a
    /// `MediaElementAudioSourceNode` can only be created per element). All
    /// `None` when Web Audio is unavailable — the element then plays directly.
    audio_ctx: OnceLock<SendWrapper<web_sys::AudioContext>>,
    eq_source: OnceLock<SendWrapper<web_sys::MediaElementAudioSourceNode>>,
    eq_preamp: OnceLock<SendWrapper<web_sys::GainNode>>,
    eq_filters: OnceLock<SendWrapper<Vec<web_sys::BiquadFilterNode>>>,
    /// Normalization nodes, ahead of the EQ ones in the chain:
    /// `source -> norm_gain -> norm_limiter -> eq_preamp -> filters -> destination`.
    norm_gain: OnceLock<SendWrapper<web_sys::GainNode>>,
    norm_limiter: OnceLock<SendWrapper<web_sys::DynamicsCompressorNode>>,
    /// Bumped every time a `played` report reaches the server, so pages showing
    /// play-history-derived data (e.g. the home «Недавние» shelf) can refresh
    /// without a manual reload.
    pub history_version: RwSignal<u32>,
    audio: OnceLock<SendWrapper<HtmlAudioElement>>,
    /// Self handle installed by [`PlayerState::install`], captured by the event
    /// closures so they can drive the player after it is behind a reference.
    me: OnceLock<Arc<PlayerState>>,
    /// The one shared "current track" memo (CODE_REVIEW №29). Every caller used
    /// to build its own `Memo::new`, so a shelf of cards held dozens of
    /// subscriptions to `queue`/`index` that were rebuilt on every re-render.
    /// Created in [`PlayerState::new`] — which runs inside `App`'s render, so
    /// the memo is owned by the app-root owner that lives for the whole session.
    /// A lazily created memo bound to whichever page happened to call
    /// [`Self::current`] first, and was then disposed by page navigation: the
    /// stale handle survived in this `Arc<PlayerState>` and any later access
    /// from the audio event closures or another page's render panicked with
    /// "Tried to access a reactive value that has already been disposed."
    current_memo: Memo<Option<TrackView>>,
    /// Toasts for player-side errors, wired by [`PlayerState::install`].
    toasts: OnceLock<Arc<ToastStore>>,
    /// Active locale context, wired by [`PlayerState::install`] so the audio
    /// event closures can build localized error toasts.
    i18n: OnceLock<I18nContext<Locale>>,
}

impl PlayerState {
    pub fn new() -> Self {
        let volume: f64 = LocalStorage::get(VOLUME_KEY).unwrap_or(0.8);
        let shuffle: bool = LocalStorage::get(SHUFFLE_KEY).unwrap_or(false);
        let repeat: RepeatMode = match LocalStorage::get::<String>(REPEAT_KEY).ok().as_deref() {
            Some("all") => RepeatMode::All,
            Some("one") => RepeatMode::One,
            _ => RepeatMode::Off,
        };
        // Offsets from the right/bottom edges, so the default lands in the
        // bottom-right corner of the viewport.
        let (panel_x, panel_y): (i32, i32) = LocalStorage::get(PANEL_POS_KEY).unwrap_or((24, 24));
        // Equalizer settings, validated: gains are clamped into the slider range.
        let eq_expanded: bool = LocalStorage::get(EQ_EXPANDED_KEY).unwrap_or(false);
        let eq_enabled: bool = LocalStorage::get(EQ_ENABLED_KEY).unwrap_or(false);
        let eq_preset: String = LocalStorage::get::<String>(EQ_PRESET_KEY)
            .ok()
            .filter(|id| eq_preset_known(id))
            .unwrap_or_else(|| "flat".to_string());
        let eq_preamp_db: f64 = LocalStorage::get(EQ_PREAMP_KEY).map(clamp_eq_db).unwrap_or(0.0);
        let eq_gains_db: [f64; 10] =
            LocalStorage::get(EQ_BANDS_KEY).unwrap_or([0.0; 10]).map(clamp_eq_db);
        // Normalization settings, validated like the EQ ones.
        let normalize_enabled: bool = LocalStorage::get(NORMALIZE_ENABLED_KEY).unwrap_or(false);
        let normalize_target_lufs: f64 = LocalStorage::get(NORMALIZE_TARGET_KEY)
            .map(clamp_normalize_target)
            .unwrap_or(NORMALIZE_TARGET_LUFS);
        let normalize_preamp_db: f64 =
            LocalStorage::get(NORMALIZE_PREAMP_KEY).map(clamp_normalize_preamp).unwrap_or(0.0);
        let normalize_avoid_clipping: bool =
            LocalStorage::get(NORMALIZE_AVOID_CLIPPING_KEY).unwrap_or(true);

        let queue: RwSignal<Vec<TrackView>> = RwSignal::new(Vec::new());
        let index: RwSignal<Option<usize>> = RwSignal::new(None);
        // Created here, not on the first `current()` call: this runs during
        // `App`'s render, so the memo is bound to the app-root owner and never
        // disposed by page navigation (see `current_memo` field docs).
        let current_memo = Memo::new(move |_| {
            let index = index.get()?;
            queue.get().get(index).cloned()
        });

        PlayerState {
            queue,
            original_queue: RwSignal::new(Vec::new()),
            context_source: RwSignal::new(QueueSource::Plain),
            index,
            is_playing: RwSignal::new(false),
            volume: RwSignal::new(volume.clamp(0.0, 1.0)),
            muted: RwSignal::new(false),
            shuffle: RwSignal::new(shuffle),
            repeat: RwSignal::new(repeat),
            position_ms: RwSignal::new(0),
            duration_ms: RwSignal::new(0),
            panel_visible: RwSignal::new(false),
            panel_x: RwSignal::new(panel_x),
            panel_y: RwSignal::new(panel_y),
            fullscreen_open: RwSignal::new(false),
            eq_expanded: RwSignal::new(eq_expanded),
            eq_enabled: RwSignal::new(eq_enabled),
            eq_preset: RwSignal::new(eq_preset),
            eq_preamp_db: RwSignal::new(eq_preamp_db),
            eq_gains_db: RwSignal::new(eq_gains_db),
            normalize_enabled: RwSignal::new(normalize_enabled),
            normalize_target_lufs: RwSignal::new(normalize_target_lufs),
            normalize_preamp_db: RwSignal::new(normalize_preamp_db),
            normalize_avoid_clipping: RwSignal::new(normalize_avoid_clipping),
            norm_gain_db: RwSignal::new(None),
            audio_ctx: OnceLock::new(),
            eq_source: OnceLock::new(),
            eq_preamp: OnceLock::new(),
            eq_filters: OnceLock::new(),
            norm_gain: OnceLock::new(),
            norm_limiter: OnceLock::new(),
            history_version: RwSignal::new(0),
            audio: OnceLock::new(),
            me: OnceLock::new(),
            current_memo,
            toasts: OnceLock::new(),
            i18n: OnceLock::new(),
        }
    }

    /// Wires the signals to the DOM: the position ticker, keyboard shortcuts and
    /// the player-settings mirror from the `settings` table.
    pub fn install(self: Arc<Self>, toasts: Arc<ToastStore>, i18n: I18nContext<Locale>) {
        if self.me.set(self.clone()).is_err() {
            return;
        }
        let _ = self.toasts.set(toasts);
        let _ = self.i18n.set(i18n);

        // Re-apply the normalization gain whenever the current track *or the
        // launch context* changes: an album launch corrects towards the album
        // mean, everything else towards the track's own level
        // (doc/playlist-track-normalization-plan.md §3.6). The two reads below
        // are what keeps the effect re-running.
        {
            let st = Arc::clone(&self);
            Effect::new(move |_| {
                let _ = st.current().get();
                let _ = st.context_source.get();
                st.apply_normalization();
            });
        }

        // Position ticker: 4 Hz while the element exists; cheap and independent of
        // element event timing. (CODE_REVIEW №26: without the timeout argument the
        // call is `setInterval(cb)` — a 1 ms timer that restarted the seekbar
        // closures a thousand times per second.)
        if let Some(window) = web_sys::window() {
            let st = Arc::clone(&self);
            let cb = Closure::wrap(Box::new(move || {
                if let Some(audio) = st.audio.get() {
                    st.position_ms.set((audio.current_time() * 1000.0).max(0.0) as u64);
                }
            }) as Box<dyn FnMut()>);
            let _ = window.set_interval_with_callback_and_timeout_and_arguments_0(
                cb.as_ref().unchecked_ref(),
                250,
            );
            cb.forget();
        }

        // Keyboard: Escape closes the fullscreen modal, Space toggles playback,
        // arrows seek ±5 s (never inside an input).
        if let Some(window) = web_sys::window() {
            let st = Arc::clone(&self);
            let cb = Closure::wrap(Box::new(move |e: web_sys::KeyboardEvent| {
                // Escape is checked before the input guard: the fullscreen modal
                // hosts range sliders, and its close must work with them focused.
                if e.key() == "Escape" && st.fullscreen_open.get_untracked() {
                    e.prevent_default();
                    st.close_fullscreen();
                    return;
                }
                let in_field = e
                    .target()
                    .and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok())
                    .map(|el| matches!(el.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT"))
                    .unwrap_or(false);
                if in_field {
                    return;
                }
                match e.key().as_str() {
                    " " => {
                        e.prevent_default();
                        st.toggle_play();
                    }
                    "ArrowLeft" => st.seek_by(-5_000),
                    "ArrowRight" => st.seek_by(5_000),
                    _ => {}
                }
            }) as Box<dyn FnMut(web_sys::KeyboardEvent)>);
            let _ = window.add_event_listener_with_callback("keydown", cb.as_ref().unchecked_ref());
            cb.forget();
        }

        // Player settings mirror from the `settings` table (fire and forget).
        let st = Arc::clone(&self);
        wasm_bindgen_futures::spawn_local(async move {
            if let Ok(map) = api::get_settings().await {
                if let Some(v) = map.get("player.volume").and_then(|v| v.parse::<f64>().ok()) {
                    st.volume.set(v.clamp(0.0, 1.0));
                    apply_volume(&st);
                }
                if map.get("player.shuffle").map(String::as_str) == Some("1") {
                    st.shuffle.set(true);
                }
                if let Some(mode) = map.get("player.repeat") {
                    st.repeat.set(match mode.as_str() {
                        "all" => RepeatMode::All,
                        "one" => RepeatMode::One,
                        _ => RepeatMode::Off,
                    });
                }
                // Equalizer mirror: applied over the localStorage values; a
                // missing key simply keeps what the last session stored.
                if let Some(enabled) = map.get("player.eq.enabled") {
                    st.eq_enabled.set(enabled == "1");
                }
                if let Some(id) = map.get("player.eq.preset").filter(|id| eq_preset_known(id)) {
                    st.eq_preset.set(id.clone());
                }
                if let Some(v) = map.get("player.eq.preamp").and_then(|v| parse_eq_preamp(v)) {
                    st.eq_preamp_db.set(v);
                }
                if let Some(bands) = map.get("player.eq.bands").and_then(|b| parse_eq_bands(b)) {
                    st.eq_gains_db.set(bands);
                }
                // Normalization mirror (plan §2): applied over the localStorage
                // values, same contract as the EQ keys above.
                if let Some(enabled) = map.get("player.normalize.enabled") {
                    st.normalize_enabled.set(enabled == "1");
                }
                if let Some(v) =
                    map.get("player.normalize.target").and_then(|v| parse_normalize_target(v))
                {
                    st.normalize_target_lufs.set(v);
                }
                if let Some(v) =
                    map.get("player.normalize.preamp").and_then(|v| parse_normalize_preamp(v))
                {
                    st.normalize_preamp_db.set(v);
                }
                if let Some(v) = map.get("player.normalize.avoid_clipping") {
                    st.normalize_avoid_clipping.set(v == "1");
                }
                // The audio element may already exist (settings load is async):
                // wire the graph now, otherwise normalization/EQ would only
                // start working after the next element creation.
                st.ensure_graph_if_enabled();
                st.resume_audio_ctx();
                st.apply_eq();
            }
        });
    }

    fn persist(&self) {
        // CODE_REVIEW №12: localStorage пишем сразу (это дёшево и синхронно),
        // а сетевой `PUT /settings` — с дебаунсом «последнее значение побеждает»:
        // перетаскивание ползунка больше не шлёт десятки запросов, порядок
        // применения на серверу гарантирован (один запрос на окно дебаунса).
        let _ = LocalStorage::set(VOLUME_KEY, self.volume.get());
        let _ = LocalStorage::set(SHUFFLE_KEY, self.shuffle.get());
        let _ = LocalStorage::set(REPEAT_KEY, self.repeat.get().stored());
        let _ = LocalStorage::set(PANEL_POS_KEY, (self.panel_x.get(), self.panel_y.get()));
        let _ = LocalStorage::set(PANEL_VISIBLE_KEY, self.panel_visible.get());
        let _ = LocalStorage::set(EQ_EXPANDED_KEY, self.eq_expanded.get());
        let _ = LocalStorage::set(EQ_ENABLED_KEY, self.eq_enabled.get());
        let _ = LocalStorage::set(EQ_PRESET_KEY, self.eq_preset.get());
        let _ = LocalStorage::set(EQ_PREAMP_KEY, self.eq_preamp_db.get());
        let _ = LocalStorage::set(EQ_BANDS_KEY, self.eq_gains_db.get());
        let _ = LocalStorage::set(NORMALIZE_ENABLED_KEY, self.normalize_enabled.get());
        let _ = LocalStorage::set(NORMALIZE_TARGET_KEY, self.normalize_target_lufs.get());
        let _ = LocalStorage::set(NORMALIZE_PREAMP_KEY, self.normalize_preamp_db.get());
        let _ = LocalStorage::set(NORMALIZE_AVOID_CLIPPING_KEY, self.normalize_avoid_clipping.get());

        let mut map = HashMap::new();
        map.insert("player.volume".to_string(), format!("{}", self.volume.get()));
        map.insert(
            "player.shuffle".to_string(),
            if self.shuffle.get() { "1" } else { "0" }.to_string(),
        );
        map.insert("player.repeat".to_string(), self.repeat.get().stored().to_string());
        map.insert(
            "player.eq.enabled".to_string(),
            if self.eq_enabled.get() { "1" } else { "0" }.to_string(),
        );
        map.insert("player.eq.preset".to_string(), self.eq_preset.get());
        map.insert("player.eq.preamp".to_string(), format!("{}", self.eq_preamp_db.get()));
        map.insert(
            "player.eq.bands".to_string(),
            serde_json::to_string(&self.eq_gains_db.get()).unwrap_or_else(|_| "[]".to_string()),
        );
        map.insert(
            "player.normalize.enabled".to_string(),
            if self.normalize_enabled.get() { "1" } else { "0" }.to_string(),
        );
        map.insert(
            "player.normalize.target".to_string(),
            format!("{}", self.normalize_target_lufs.get()),
        );
        map.insert(
            "player.normalize.preamp".to_string(),
            format!("{}", self.normalize_preamp_db.get()),
        );
        map.insert(
            "player.normalize.avoid_clipping".to_string(),
            if self.normalize_avoid_clipping.get() { "1" } else { "0" }.to_string(),
        );
        // CODE_REVIEW №12: «последнее значение побеждает» — каждый вызов
        // обновляет окно; запрос уходит один раз, если с момента вызова
        // прошло не меньше `PERSIST_DEBAUNCE_MS` и никто не вызвал
        // `persist` позже. Устаревшие ожидания ничего не отправляют.
        let generation = PERSIST_GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
        wasm_bindgen_futures::spawn_local(async move {
            gloo_timers::future::TimeoutFuture::new(PERSIST_DEBAUNCE_MS).await;
            if PERSIST_GENERATION.load(Ordering::Relaxed) != generation {
                return;
            }
            let _ = api::put_settings(&map).await;
        });
    }

    // -- signals -------------------------------------------------------------

    pub fn index(&self) -> RwSignal<Option<usize>> {
        self.index
    }

    pub fn is_playing(&self) -> RwSignal<bool> {
        self.is_playing
    }

    pub fn volume(&self) -> RwSignal<f64> {
        self.volume
    }

    pub fn muted(&self) -> RwSignal<bool> {
        self.muted
    }

    pub fn shuffle(&self) -> RwSignal<bool> {
        self.shuffle
    }

    pub fn repeat(&self) -> RwSignal<RepeatMode> {
        self.repeat
    }

    /// Where the current queue came from (playlist / smart / plain).
    pub fn context_source(&self) -> RwSignal<QueueSource> {
        self.context_source
    }

    pub fn position_ms(&self) -> RwSignal<u64> {
        self.position_ms
    }

    pub fn duration_ms(&self) -> RwSignal<u64> {
        self.duration_ms
    }

    pub fn panel_visible(&self) -> RwSignal<bool> {
        self.panel_visible
    }

    pub fn panel_x(&self) -> RwSignal<i32> {
        self.panel_x
    }

    pub fn panel_y(&self) -> RwSignal<i32> {
        self.panel_y
    }

    /// The track currently on the decks. The one memo shared by every caller,
    /// created in [`PlayerState::new`] under the app-root owner (CODE_REVIEW №29).
    pub fn current(&self) -> Memo<Option<TrackView>> {
        self.current_memo
    }

    /// Opens the fullscreen player modal (plan `doc/fullscreen-player-plan.md`).
    pub fn open_fullscreen(&self) {
        self.fullscreen_open.set(true);
    }

    /// Closes the fullscreen modal without touching playback — unlike
    /// [`Self::close_panel`], the music keeps going.
    pub fn close_fullscreen(&self) {
        self.fullscreen_open.set(false);
    }

    /// Jumps to a concrete queue position (a click on the fullscreen queue
    /// table). The current queue order is kept as-is — no reshuffle happens.
    pub fn play_queue_index(&self, index: usize) {
        if index >= self.queue.get_untracked().len() {
            return;
        }
        self.index.set(Some(index));
        self.load_and_play();
    }

    // -- controls --------------------------------------------------------------

    /// Sets the queue and starts (or stops) at `start`. `source` names where the
    /// queue came from, so listens can be attributed to it. When shuffle is on
    /// the queue is shuffled here (single source of truth), so callers never
    /// have to shuffle it themselves.
    pub fn play_context(
        &self,
        tracks: Vec<TrackView>,
        start: usize,
        autoplay: bool,
        source: QueueSource,
    ) {
        if tracks.is_empty() {
            return;
        }
        let original = tracks;
        let mut start = start.min(original.len() - 1);
        let mut queue = original.clone();
        // Command path (event handlers, SSE callbacks): the read is never part
        // of a reactive graph, so read it untracked to keep the console quiet.
        if self.shuffle.get_untracked() {
            // Shuffle, but keep the requested track first.
            let first = queue.swap_remove(start);
            shuffle_in_place(&mut queue);
            queue.insert(0, first);
            start = 0;
        }
        self.original_queue.set(original);
        self.queue.set(queue);
        self.context_source.set(source);
        self.index.set(Some(start));
        self.position_ms.set(0);
        if autoplay {
            self.load_and_play();
        }
    }

    pub fn toggle_play(&self) {
        let Some(audio) = self.audio.get() else {
            // Nothing loaded yet: start the whole queue from the top.
            if !self.queue.get_untracked().is_empty() {
                self.index.set(Some(0));
                self.load_and_play();
            }
            return;
        };

        if self.is_playing.get_untracked() {
            let _ = audio.pause();
        } else {
            // An element that hit a media error stays broken: `play()` on it
            // just rejects, so the button looks dead. Reload instead — the
            // current track, or the queue from the top if the errors drained
            // it (`index` ends up `None`).
            if audio.error().is_some() {
                if self.current().get_untracked().is_none()
                    && !self.queue.get_untracked().is_empty()
                {
                    self.index.set(Some(0));
                }
                self.load_and_play();
                return;
            }
            // Resuming while the panel is closed brings it back.
            if !self.panel_visible.get_untracked() {
                self.panel_visible.set(true);
                let _ = LocalStorage::set(PANEL_VISIBLE_KEY, true);
            }
            // The AudioContext may be suspended until a user gesture.
            self.ensure_graph_if_enabled();
            self.resume_audio_ctx();
            self.play_promise(audio.play());
        }
    }

    pub fn next(&self) {
        let len = self.queue.get_untracked().len();
        if len == 0 {
            return;
        }
        let current = self.index.get_untracked().unwrap_or(0);
        let next_index = if current + 1 < len {
            current + 1
        } else {
            match self.repeat.get_untracked() {
                RepeatMode::All => 0,
                _ => {
                    self.index.set(None);
                    if let Some(audio) = self.audio.get() {
                        let _ = audio.pause();
                    }
                    return;
                }
            }
        };
        self.index.set(Some(next_index));
        self.load_and_play();
    }

    pub fn prev(&self) {
        // Past 3 seconds: restart the current track instead of going back.
        if self.position_ms.get_untracked() > 3_000 {
            self.seek(0);
            return;
        }
        match self.index.get_untracked() {
            // CODE_REVIEW №13: на первом треке «назад» перезапускает его же
            // (перемотка в 0), а на пустом плеере не делает ничего —
            // `seek` там no-op, а семантически это не «перемотка».
            Some(0) => self.seek(0),
            None => {}
            Some(i) => {
                self.index.set(Some(i - 1));
                self.load_and_play();
            }
        }
    }

    pub fn set_volume(&self, value: f64) {
        let value = value.clamp(0.0, 1.0);
        self.volume.set(value);
        if value > 0.0 {
            self.muted.set(false);
        }
        apply_volume(self);
        self.persist();
    }

    pub fn toggle_mute(&self) {
        self.muted.set(!self.muted.get());
        apply_volume(self);
        self.persist();
    }

    /// Enables shuffle mode (idempotent) and persists it — for the «Случайно»
    /// buttons that then call `play_context`, which shuffles the queue itself.
    pub fn set_shuffle_on(&self) {
        if !self.shuffle.get() {
            self.shuffle.set(true);
            self.persist();
        }
    }

    /// Fisher–Yates shuffle keeping the current track first; toggling off restores
    /// the original order.
    pub fn toggle_shuffle(&self) {
        let on = !self.shuffle.get();
        self.shuffle.set(on);

        if on {
            let queue = self.queue.get_untracked();
            let current = self.index.get_untracked();
            let mut rest: Vec<TrackView> = queue
                .iter()
                .enumerate()
                .filter(|(i, _)| Some(*i) != current)
                .map(|(_, t)| t.clone())
                .collect();
            shuffle_in_place(&mut rest);

            let mut shuffled = match current {
                Some(i) => vec![queue[i].clone()],
                None => Vec::new(),
            };
            shuffled.extend(rest);
            self.queue.set(shuffled);
            self.index.set(current.map(|_| 0));
        } else {
            let original = self.original_queue.get_untracked();
            let current_id = self.current().get_untracked().map(|t| t.id);
            self.queue.set(original.clone());
            self.index.set(current_id.and_then(|id| original.iter().position(|t| t.id == id)));
        }
        self.persist();
    }

    pub fn cycle_repeat(&self) {
        let next = match self.repeat.get() {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        };
        self.repeat.set(next);
        self.persist();
    }

    pub fn seek(&self, ms: u64) {
        if let Some(audio) = self.audio.get() {
            audio.set_current_time(ms as f64 / 1000.0);
            self.position_ms.set(ms);
        }
    }

    pub fn seek_by(&self, delta_ms: i64) {
        let now = self.position_ms.get_untracked() as i64;
        let next = (now + delta_ms).max(0) as u64;
        self.seek(next);
    }

    pub fn close_panel(&self) {
        self.panel_visible.set(false);
        let _ = LocalStorage::set(PANEL_VISIBLE_KEY, false);
        // The fullscreen modal belongs to the panel: closing the panel closes it too.
        self.close_fullscreen();
        // Closing the panel stops the music, not just hides the controls.
        if let Some(audio) = self.audio.get() {
            let _ = audio.pause();
        }
        self.is_playing.set(false);
    }

    /// Явная пауза перед переносом библиотеки (план §8.2): `<audio>` не должен
    /// удерживать файл, пока перенос копирует или удаляет старые файлы.
    /// Сигнал `is_playing` обновится штатно — слушателем события `pause`.
    pub fn pause(&self) {
        if let Some(audio) = self.audio.get() {
            let _ = audio.pause();
        }
    }

    // -- equalizer --------------------------------------------------------------

    /// Shows/hides the extended player mode with the equalizer block.
    pub fn toggle_eq_expanded(&self) {
        let on = !self.eq_expanded.get();
        self.eq_expanded.set(on);
        let _ = LocalStorage::set(EQ_EXPANDED_KEY, on);
    }

    pub fn toggle_eq_enabled(&self) {
        let on = !self.eq_enabled.get();
        self.eq_enabled.set(on);
        if on {
            self.ensure_graph_if_enabled();
            self.resume_audio_ctx();
        }
        self.apply_eq();
        self.persist();
    }

    /// Applies a named preset. `custom` only marks the current values as
    /// user-edited and keeps the gains untouched.
    pub fn set_eq_preset(&self, id: &str) {
        let Some(preset) = eq_preset(id) else {
            if id == EQ_CUSTOM_ID {
                self.eq_preset.set(EQ_CUSTOM_ID.to_string());
                self.persist();
            }
            return;
        };
        self.eq_gains_db.set(preset.gains_db);
        self.eq_preamp_db.set(preset.preamp_db);
        self.eq_preset.set(preset.id.to_string());
        self.apply_eq();
        self.persist();
    }

    pub fn set_eq_band(&self, index: usize, db: f64) {
        self.eq_gains_db.update(|gains| {
            if let Some(slot) = gains.get_mut(index) {
                *slot = clamp_eq_db(db);
            }
        });
        self.eq_preset.set(EQ_CUSTOM_ID.to_string());
        self.apply_eq();
        self.persist();
    }

    pub fn set_eq_preamp(&self, db: f64) {
        self.eq_preamp_db.set(clamp_eq_db(db));
        self.eq_preset.set(EQ_CUSTOM_ID.to_string());
        self.apply_eq();
        self.persist();
    }

    pub fn reset_eq(&self) {
        self.set_eq_preset("flat");
    }

    // -- volume normalization (plan `doc/volume-normalization-plan.md`) ----

    /// Toggles normalization; turning it on wires the graph and re-applies the
    /// gain to the current track right away, so playback picks it up without
    /// a restart.
    pub fn toggle_normalize_enabled(&self) {
        let on = !self.normalize_enabled.get();
        self.normalize_enabled.set(on);
        if on {
            self.ensure_graph_if_enabled();
            self.resume_audio_ctx();
        }
        self.apply_normalization();
        self.persist();
    }

    pub fn set_normalize_target(&self, lufs: f64) {
        self.normalize_target_lufs.set(clamp_normalize_target(lufs));
        self.apply_normalization();
        self.persist();
    }

    pub fn set_normalize_preamp(&self, db: f64) {
        self.normalize_preamp_db.set(clamp_normalize_preamp(db));
        self.apply_normalization();
        self.persist();
    }

    pub fn toggle_normalize_avoid_clipping(&self) {
        let on = !self.normalize_avoid_clipping.get();
        self.normalize_avoid_clipping.set(on);
        self.apply_normalization();
        self.persist();
    }

    /// The mode normalization is applying right now — derived from what the
    /// user launched, never from a setting (plan §10.6).
    pub fn normalize_effective_mode(&self) -> NormalizeMode {
        effective_mode(&self.context_source.get())
    }

    /// The loudness the current track is corrected towards
    /// (`doc/playlist-track-normalization-plan.md` §3.3): the album mean or the
    /// track's own level. For the settings status line; `None` when nothing has
    /// been measured yet.
    pub fn normalize_reference_lufs(&self) -> Option<f64> {
        let track = self.current().get();
        let (track_lufs, album_lufs) = match &track {
            Some(t) => (t.integrated_lufs, t.album_integrated_lufs),
            None => (None, None),
        };
        reference_lufs(self.normalize_effective_mode(), track_lufs, album_lufs)
    }

    /// The true-peak ceiling the current track is bounded by, in dBTP: the album
    /// maximum in album mode so one correction never clips a louder track, the
    /// track's own peak otherwise. `None` when the peak is unknown — the boost
    /// is then withheld entirely.
    pub fn normalize_true_peak_dbtp(&self) -> Option<f64> {
        let track = self.current().get();
        let t = track.as_ref()?;
        match self.normalize_effective_mode() {
            NormalizeMode::Album => t.album_true_peak_dbtp.or(t.true_peak_dbtp),
            NormalizeMode::Track => t.true_peak_dbtp,
        }
    }

    /// Builds the Web Audio graph on a playback gesture / setting change when
    /// EQ or normalization is enabled but the graph was not wired earlier
    /// (e.g. settings arrived after the element existed).
    fn ensure_graph_if_enabled(&self) {
        if !self.eq_enabled.get_untracked() && !self.normalize_enabled.get_untracked() {
            return;
        }
        self.build_graph();
    }

    /// Builds the Web Audio graph exactly once: `source -> normalization gain
    /// -> limiter -> EQ preamp -> band filters -> speakers`. Without Web Audio
    /// (or if any node fails) the element keeps playing directly, exactly as
    /// before normalization and the EQ existed.
    fn build_graph(&self) {
        if self.audio_ctx.get().is_some() {
            return;
        }
        let Some(audio) = self.audio.get() else {
            return;
        };
        let Ok(ctx) = web_sys::AudioContext::new() else {
            return;
        };
        // Store the context before any node that can capture the element. A
        // `MediaElementAudioSourceNode` may be created only once per element,
        // and the context guard is what keeps that promise even when a later
        // node creation fails.
        if self.audio_ctx.set(SendWrapper::new(ctx.clone())).is_err() {
            return;
        }
        // Normalization nodes, ahead of the EQ ones in the chain.
        let Ok(norm_gain) = ctx.create_gain() else {
            return;
        };
        norm_gain.gain().set_value(1.0);
        let Ok(limiter) = ctx.create_dynamics_compressor() else {
            return;
        };
        // Neutral limiter: normalization here is a bounded linear gain in
        // dBTP (plan §6); the node is kept for the future Loud profile.
        limiter.threshold().set_value(0.0);
        limiter.knee().set_value(0.0);
        limiter.ratio().set_value(1.0);
        limiter.attack().set_value(0.003);
        limiter.release().set_value(0.25);
        let Ok(preamp) = ctx.create_gain() else {
            return;
        };
        let mut filters: Vec<web_sys::BiquadFilterNode> = Vec::with_capacity(EQ_BANDS_HZ.len());
        for hz in EQ_BANDS_HZ {
            let Ok(filter) = ctx.create_biquad_filter() else {
                return;
            };
            filter.set_type(web_sys::BiquadFilterType::Peaking);
            filter.frequency().set_value(hz as f32);
            filter.q().set_value(1.0);
            filter.gain().set_value(0.0);
            filters.push(filter);
        }
        // Create the source last: if an earlier node failed, the element was
        // not captured yet and continues to play directly.
        let Some(media) = audio.dyn_ref::<web_sys::HtmlMediaElement>() else {
            return;
        };
        let Ok(source) = ctx.create_media_element_source(media) else {
            return;
        };

        let destination = ctx.destination();
        let mut nodes: Vec<&web_sys::AudioNode> = Vec::with_capacity(EQ_BANDS_HZ.len() + 5);
        nodes.push(source.unchecked_ref());
        nodes.push(norm_gain.unchecked_ref());
        nodes.push(limiter.unchecked_ref());
        nodes.push(preamp.unchecked_ref());
        for filter in &filters {
            nodes.push(filter.unchecked_ref());
        }
        nodes.push(destination.unchecked_ref());
        let mut linked = true;
        for pair in nodes.windows(2) {
            if pair[0].connect_with_audio_node(pair[1]).is_err() {
                linked = false;
                break;
            }
        }
        if !linked {
            // A partially connected graph is silent. The element is already
            // captured at this point, so at least route it straight to the
            // speakers; normalization and EQ are unavailable, but playback
            // is not.
            let _ = nodes[0].connect_with_audio_node(destination.unchecked_ref());
        }

        let _ = self.norm_gain.set(SendWrapper::new(norm_gain));
        let _ = self.norm_limiter.set(SendWrapper::new(limiter));
        let _ = self.eq_source.set(SendWrapper::new(source));
        let _ = self.eq_preamp.set(SendWrapper::new(preamp));
        let _ = self.eq_filters.set(SendWrapper::new(filters));
        self.apply_eq();
        self.apply_normalization();
    }

    /// Pushes the current signals into the graph. Disabled EQ (or a missing
    /// graph) means neutral values: preamp 1.0 and every band at 0 dB.
    fn apply_eq(&self) {
        let Some(preamp) = self.eq_preamp.get() else {
            return;
        };
        let Some(filters) = self.eq_filters.get() else {
            return;
        };
        let enabled = self.eq_enabled.get_untracked();
        preamp.gain().set_value(if enabled {
            db_to_linear(self.eq_preamp_db.get_untracked()) as f32
        } else {
            1.0
        });
        let gains = self.eq_gains_db.get_untracked();
        for (filter, db) in filters.iter().zip(gains) {
            filter.gain().set_value(if enabled { db as f32 } else { 0.0 });
        }
    }

    /// Pushes the normalization state into the graph, crossfading the gain so
    /// live changes (settings, track switches) do not click.
    fn apply_normalization(&self) {
        self.push_normalization(true);
    }

    /// Same, but hard: the gain must be exact before the first samples of a
    /// track reach the speakers (`load_and_play`).
    fn apply_normalization_immediate(&self) {
        self.push_normalization(false);
    }

    /// Pushes the normalization state into the graph. Off, without analysis,
    /// or without a graph means neutral: gain 1.0.
    ///
    /// The mode follows the launch context
    /// (`doc/playlist-track-normalization-plan.md` §3.5): an album is corrected
    /// towards its own mean, everything else (playlists, smart playlists,
    /// library) towards each track's own level. While clip protection is on,
    /// the measured true peak caps the boost (album mode uses the album
    /// maximum so one correction never clips a single loud track). The
    /// limiter node stays neutral in this mode — the boost is already bounded
    /// in dBTP; it is reserved for the future Loud profile (plan §8.2).
    fn push_normalization(&self, smooth: bool) {
        let Some(gain_node) = self.norm_gain.get() else {
            self.norm_gain_db.set(None);
            return;
        };
        let enabled = self.normalize_enabled.get_untracked();
        let avoid_clipping = self.normalize_avoid_clipping.get_untracked();
        let mode = effective_mode(&self.context_source.get_untracked());
        let gain_db = enabled.then(|| self.current().get_untracked()).flatten().and_then(|track| {
            let (lufs, peak) = match mode {
                NormalizeMode::Album => (
                    reference_lufs(mode, track.integrated_lufs, track.album_integrated_lufs),
                    // The album shares the loudest track's peak as the
                    // ceiling so one correction cannot clip any track of
                    // the album.
                    track.album_true_peak_dbtp.or(track.true_peak_dbtp),
                ),
                NormalizeMode::Track => (track.integrated_lufs, track.true_peak_dbtp),
            };
            spotify_gain_db(
                self.normalize_target_lufs.get_untracked(),
                lufs,
                self.normalize_preamp_db.get_untracked(),
                if avoid_clipping { peak } else { None },
                avoid_clipping,
            )
        });
        let target = gain_db.map_or(1.0, db_to_linear) as f32;
        let ctx: Option<&web_sys::AudioContext> = self.audio_ctx.get().map(|w| &**w);
        set_norm_gain(gain_node, target, smooth, ctx);
        self.norm_gain_db.set(gain_db);
    }

    /// Browsers suspend the `AudioContext` until a user gesture; resume it
    /// before starting playback. Failures are ignored — the play promise
    /// handling is untouched.
    fn resume_audio_ctx(&self) {
        if let Some(ctx) = self.audio_ctx.get() {
            let _ = ctx.resume();
        }
    }

    // -- audio element -----------------------------------------------------------

    fn load_and_play(&self) {
        let Some(track) = self.current().get_untracked() else {
            return;
        };

        let audio = self.ensure_audio();
        audio.set_src(&api::track_media_url(track.id));
        self.position_ms.set(0);
        self.duration_ms.set(0);
        self.panel_visible.set(true);
        let _ = LocalStorage::set(PANEL_VISIBLE_KEY, true);
        // CODE_REVIEW №22: the listen is reported only once `play()` actually
        // resolves — a blocked autoplay or a decode error must not leave a
        // `play_history` row behind. `play_promise` runs the callback on the
        // success branch only.
        let id = track.id;
        let source = self.context_source.get_untracked();
        let me = self.me.get().expect("install before use").clone();
        // The AudioContext may be suspended until a user gesture.
        self.ensure_graph_if_enabled();
        // The gain must be correct before the first samples play: the
        // deferred effect on `current()` may not have run yet.
        self.apply_normalization_immediate();
        self.resume_audio_ctx();
        self.play_promise_with(audio.play(), move || {
            // Every start of playback is reported — including a replay of a
            // track already played this session — so the home «Недавние» shelf
            // moves the played item's card to the front each time. Attributed
            // to the queue's source (playlist / smart / plain).
            wasm_bindgen_futures::spawn_local(async move {
                api::mark_played(
                    id,
                    source.playlist_id(),
                    source.smart_key(),
                    Some(source.source()),
                )
                .await;
                // Notify the pages that show play-history data to refresh.
                me.history_version.update(|v| *v += 1);
            });
        });
    }

    /// Creates the `<audio>` element on first use and wires its events.
    fn ensure_audio(&self) -> SendWrapper<HtmlAudioElement> {
        if let Some(audio) = self.audio.get() {
            return SendWrapper::new(audio.clone().take());
        }

        let document = web_sys::window().and_then(|w| w.document()).expect("no document");
        let element = document.create_element("audio").expect("create audio");
        let audio: HtmlAudioElement = element.dyn_into().expect("audio element");
        audio.set_preload("auto");
        // Keep the element in the document: some WebKitGTK builds never start
        // the media pipeline for an element that was never attached, so the
        // `error`/`play` events simply never fire and the track stays silent.
        if let (Some(body), Some(node)) = (document.body(), audio.dyn_ref::<web_sys::Node>()) {
            let _ = body.append_child(node);
        }

        let st = self.me.get().expect("install before use").clone();
        let ended = Closure::wrap(Box::new(move |_e: web_sys::Event| {
            if st.repeat.get_untracked() == RepeatMode::One {
                if let Some(audio) = st.audio.get() {
                    audio.set_current_time(0.0);
                    st.ensure_graph_if_enabled();
                    st.resume_audio_ctx();
                    st.play_promise(audio.play());
                }
                return;
            }
            st.next();
        }) as Box<dyn FnMut(web_sys::Event)>);
        audio.add_event_listener_with_callback("ended", ended.as_ref().unchecked_ref()).ok();
        ended.forget();

        let st = self.me.get().expect("install before use").clone();
        let play_cb = Closure::wrap(Box::new(move |_e: web_sys::Event| {
            st.is_playing.set(true);
        }) as Box<dyn FnMut(web_sys::Event)>);
        audio.add_event_listener_with_callback("play", play_cb.as_ref().unchecked_ref()).ok();
        play_cb.forget();

        let st = self.me.get().expect("install before use").clone();
        let pause_cb = Closure::wrap(Box::new(move |_e: web_sys::Event| {
            st.is_playing.set(false);
        }) as Box<dyn FnMut(web_sys::Event)>);
        audio.add_event_listener_with_callback("pause", pause_cb.as_ref().unchecked_ref()).ok();
        pause_cb.forget();

        let st = self.me.get().expect("install before use").clone();
        let meta_cb = Closure::wrap(Box::new(move |_e: web_sys::Event| {
            if let Some(audio) = st.audio.get() {
                st.duration_ms.set((audio.duration() * 1000.0).max(0.0) as u64);
            }
        }) as Box<dyn FnMut(web_sys::Event)>);
        audio
            .add_event_listener_with_callback("loadedmetadata", meta_cb.as_ref().unchecked_ref())
            .ok();
        meta_cb.forget();

        // CODE_REVIEW №22: a media error (404 on /api/media, decode failure)
        // used to leave the panel open with `is_playing` false and no feedback.
        // Surface it as a toast and keep the queue moving.
        let st = self.me.get().expect("install before use").clone();
        let i18n = self.i18n.get().copied().expect("install before use");
        let error_cb = Closure::wrap(Box::new(move |_e: web_sys::Event| {
            st.is_playing.set(false);
            // Log the media error details: the code distinguishes a decode
            // failure (3) / src not supported (4, usually a missing GStreamer
            // decoder in WebKitGTK) from a network failure (2), which a plain
            // toast never tells us.
            let detail = st
                .audio
                .get()
                .and_then(|a| a.error())
                .map(|e| {
                    t_string!(
                        i18n,
                        playback_error_detail,
                        code = e.code(),
                        message = e.message(),
                        title = st.current().get_untracked().map(|t| t.title).unwrap_or_default()
                    )
                })
                .unwrap_or_default();
            web_sys::console::error_1(&format!("audio error: {detail}").into());
            if let Some(toasts) = st.toasts.get() {
                if detail.is_empty() {
                    toasts.error(t_string!(i18n, player_playback_failed).to_string());
                } else {
                    toasts.error(t_string!(i18n, player_playback_failed_detail, detail = detail));
                }
            }
            // Skip to the next track so one broken file does not stall the queue.
            st.next();
        }) as Box<dyn FnMut(web_sys::Event)>);
        audio.add_event_listener_with_callback("error", error_cb.as_ref().unchecked_ref()).ok();
        error_cb.forget();

        // Store the element first: `apply_volume` reads it back from the state,
        // so calling it before this point would silently do nothing and the
        // fresh element would play at the default volume of 1.0.
        let _ = self.audio.set(SendWrapper::new(audio.clone()));
        apply_volume(self);
        // Wire the audio graph if EQ or normalization was enabled in a previous
        // session (otherwise the element keeps playing directly).
        self.ensure_graph_if_enabled();
        SendWrapper::new(audio.clone())
    }

    fn play_promise(&self, promise: Result<js_sys::Promise, wasm_bindgen::JsValue>) {
        self.play_promise_with(promise, || {});
    }

    /// Like [`play_promise`](Self::play_promise), but runs `on_success` after
    /// the promise resolves (never on rejection — AbortErrors from interrupted
    /// loads are swallowed here). CODE_REVIEW №22 keys the `played` report off
    /// this success branch.
    fn play_promise_with(
        &self,
        promise: Result<js_sys::Promise, wasm_bindgen::JsValue>,
        on_success: impl FnOnce() + 'static,
    ) {
        if let Ok(promise) = promise {
            wasm_bindgen_futures::spawn_local(async move {
                if wasm_bindgen_futures::JsFuture::from(promise).await.is_ok() {
                    on_success();
                }
            });
        }
    }
}

impl Default for PlayerState {
    fn default() -> Self {
        Self::new()
    }
}

fn apply_volume(state: &PlayerState) {
    if let Some(audio) = state.audio.get() {
        let v = if state.muted.get_untracked() { 0.0 } else { state.volume.get_untracked() };
        audio.set_volume(v);
    }
}

fn js_random_seed() -> u64 {
    js_sys::Math::random().to_bits() as u64
}

/// Fisher–Yates shuffle with a JS-entropy seed.
fn shuffle_in_place<T>(items: &mut [T]) {
    let mut seed = js_random_seed();
    for i in (1..items.len()).rev() {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let j = (seed >> 33) as usize % (i + 1);
        items.swap(i, j);
    }
}

// ---------------------------------------------------------------------------
// Import progress
// ---------------------------------------------------------------------------

/// The single SSE connection to `/api/events` (CODE_REVIEW №25). The server
/// fans out both categories on one stream as named frames (`import`,
/// `analysis`), so one `EventSource` with two listeners replaces the previous
/// two connections — each of which held a receiver on *both* broadcast channels
/// and an open HTTP/1.1 slot.
pub struct SharedEvents {
    source: OnceLock<SendWrapper<EventSource>>,
}

impl SharedEvents {
    pub fn new() -> Self {
        SharedEvents { source: OnceLock::new() }
    }

    /// Subscribes to one named SSE frame, creating the shared connection on the
    /// first call.
    pub fn on(self: &Arc<Self>, name: &'static str, f: impl Fn(web_sys::MessageEvent) + 'static) {
        let source = self.source.get_or_init(|| {
            let source = EventSource::new("/api/events").expect("/api/events");
            SendWrapper::new(source)
        });
        let cb =
            Closure::wrap(Box::new(move |e: web_sys::MessageEvent| f(e))
                as Box<dyn FnMut(web_sys::MessageEvent)>);
        source.add_event_listener_with_callback(name, cb.as_ref().unchecked_ref()).ok();
        cb.forget();
    }

    /// Runs `f` whenever the stream becomes (or becomes again) open. Frames
    /// published while the connection was down are lost forever, so stores use
    /// this to resync their state from the REST endpoints after a reconnect.
    pub fn on_reconnect(self: &Arc<Self>, f: impl Fn() + 'static) {
        let source = self.source.get_or_init(|| {
            let source = EventSource::new("/api/events").expect("/api/events");
            SendWrapper::new(source)
        });
        let cb = Closure::wrap(
            Box::new(move |_e: web_sys::Event| f()) as Box<dyn FnMut(web_sys::Event)>
        );
        source.add_event_listener_with_callback("open", cb.as_ref().unchecked_ref()).ok();
        cb.forget();
    }
}

impl Default for SharedEvents {
    fn default() -> Self {
        Self::new()
    }
}

pub struct ImportStore {
    jobs: RwSignal<Vec<ImportJob>>,
    /// The job started from this session. The progress panel stays pinned to it
    /// until the import finishes, then hides a few seconds later — it never
    /// disappears while the import is still running.
    pinned: RwSignal<Option<ImportJob>>,
    /// The shared `/api/events` connection (CODE_REVIEW №25).
    events: Arc<SharedEvents>,
    /// Bumped whenever an import job reaches a terminal state, so pages showing
    /// library-derived data (the home shelves) can refresh without a manual
    /// reload. Mirrors [`AnalysisStore::finished`].
    finished: RwSignal<u64>,
}

impl ImportStore {
    /// `events` is the app-wide shared SSE connection (the same handle the
    /// analysis store holds), so only one connection is ever open.
    pub fn new(events: Arc<SharedEvents>) -> Self {
        ImportStore {
            jobs: RwSignal::new(Vec::new()),
            pinned: RwSignal::new(None),
            events,
            finished: RwSignal::new(0),
        }
    }

    pub fn jobs(&self) -> RwSignal<Vec<ImportJob>> {
        self.jobs
    }

    /// Bumped when an import job settles — resync trigger for pages whose data
    /// is derived from the library contents (e.g. the home artists shelf).
    pub fn finished(&self) -> RwSignal<u64> {
        self.finished
    }

    /// The job the progress card shows: the one started from this session,
    /// refreshed from the latest SSE frame, kept visible until it finishes.
    pub fn panel(&self) -> Memo<Option<ImportJob>> {
        let jobs = self.jobs;
        let pinned = self.pinned;
        Memo::new(move |_| {
            let pinned = pinned.get()?;
            Some(jobs.get().into_iter().find(|job| job.id == pinned.id).unwrap_or(pinned))
        })
    }

    /// Subscribes to the SSE stream; every frame replaces the job row by id.
    pub fn connect(self: &Arc<Self>, toasts: Arc<ToastStore>, i18n: I18nContext<Locale>) {
        let jobs = self.jobs;
        let pinned = self.pinned;
        let finished_version = self.finished;
        let events = Arc::clone(&self.events);
        events.on("import", move |e: web_sys::MessageEvent| {
            let Some(data) = e.data().as_string() else {
                return;
            };
            let Ok(event) = serde_json::from_str::<ImportEvent>(&data) else {
                return;
            };

            let finished = !event.job.is_active();
            let toast_text = if finished {
                let job = &event.job;
                match job.status.as_str() {
                    "done" => Some(t_string!(
                        i18n,
                        import_done_toast,
                        imported = job.imported,
                        skipped = job.skipped,
                        failed = job.failed
                    )),
                    "failed" => Some(t_string!(
                        i18n,
                        import_failed,
                        error = job.error.clone().unwrap_or_default()
                    )),
                    // The importer spells the status `canceled` (one `l`).
                    "canceled" => Some(t_string!(i18n, import_canceled).to_string()),
                    _ => None,
                }
            } else {
                None
            };

            jobs.update(|list| {
                match list.iter().position(|j| j.id == event.job.id) {
                    Some(i) => list[i] = event.job.clone(),
                    None => list.push(event.job.clone()),
                }
                // Keep the list small: at most the newest 10 jobs.
                if list.len() > 10 {
                    let excess = list.len() - 10;
                    list.drain(..excess);
                }
            });

            if let Some(text) = toast_text {
                toasts.push(ToastKind::Info, text);
            }

            // Let library-derived pages (e.g. the home shelves) refresh. A
            // canceled import counts too: tracks added before the cancel stay
            // in the library.
            if finished {
                finished_version.update(|n| *n += 1);
            }

            // When the pinned job finishes, keep the card with its final state
            // visible for a few seconds, then hide it.
            if finished && pinned.get_untracked().is_some_and(|pinned| pinned.id == event.job.id) {
                let job_id = event.job.id;
                wasm_bindgen_futures::spawn_local(async move {
                    gloo_timers::future::TimeoutFuture::new(5_000).await;
                    if pinned.get_untracked().is_some_and(|pinned| pinned.id == job_id) {
                        pinned.set(None);
                    }
                });
            }
        });
    }

    pub async fn start(&self, path: &str) -> Result<ImportJob, ApiError> {
        let job = api::start_import(path).await?;
        // Pin the panel to the fresh job right away: the SSE stream may take a
        // moment to deliver the first frame, and the card must not hide.
        let id = job.id;
        self.jobs.update(|list| {
            list.retain(|j| j.id != id);
            list.push(job.clone());
        });
        self.pinned.set(Some(job.clone()));
        Ok(job)
    }

    pub async fn cancel(&self, job_id: i64) -> Result<(), ApiError> {
        api::cancel_import(job_id).await
    }
}

impl Default for ImportStore {
    fn default() -> Self {
        Self::new(Arc::new(SharedEvents::new()))
    }
}

// ---------------------------------------------------------------------------
// LibraryStore — состояние папки библиотеки и переноса (план §8.5)
// ---------------------------------------------------------------------------

pub struct LibraryStore {
    status: RwSignal<Option<LibraryStatus>>,
    /// Задание переноса, запущенное из этой сессии (обновляется SSE-кадрами).
    move_job: RwSignal<Option<LibraryMoveJob>>,
    /// Отдельное SSE-соединение: `/api/library/events` отдаёт кадры `{ kind, job }`
    /// и не смешивается с общим `/api/events` (его формат менять нельзя).
    source: OnceLock<SendWrapper<EventSource>>,
}

impl Default for LibraryStore {
    fn default() -> Self {
        Self::new()
    }
}

impl LibraryStore {
    pub fn new() -> Self {
        LibraryStore {
            status: RwSignal::new(None),
            move_job: RwSignal::new(None),
            source: OnceLock::new(),
        }
    }

    pub fn status(&self) -> RwSignal<Option<LibraryStatus>> {
        self.status
    }

    pub fn move_job(&self) -> RwSignal<Option<LibraryMoveJob>> {
        self.move_job
    }

    /// Подписки: SSE переноса; терминальный кадр показывает итог и переполучает
    /// статус из REST (кадры, потерянные во время обрыва, догружаются из REST).
    pub fn connect(self: &Arc<Self>, toasts: Arc<ToastStore>, i18n: I18nContext<Locale>) {
        let source = self.source.get_or_init(|| {
            SendWrapper::new(EventSource::new("/api/library/events").expect("/api/library/events"))
        });

        let job_store = Arc::clone(self);
        let cb = Closure::wrap(Box::new(move |e: web_sys::MessageEvent| {
            let Some(data) = e.data().as_string() else {
                return;
            };
            let Ok(event) = serde_json::from_str::<LibraryMoveEvent>(&data) else {
                return;
            };
            let job = event.job;
            let finished = !job.is_active();
            job_store.move_job.set(Some(job.clone()));
            if finished {
                match job.phase.as_str() {
                    "done" => toasts.info(t_string!(i18n, library_move_done).to_string()),
                    "failed" => toasts.error(t_string!(
                        i18n,
                        library_move_failed,
                        error = job.error.clone().unwrap_or_default()
                    )),
                    "canceled" => toasts.info(t_string!(i18n, library_move_canceled).to_string()),
                    _ => {}
                }
                job_store.refresh();
            }
        }) as Box<dyn FnMut(web_sys::MessageEvent)>);
        source.add_event_listener_with_callback("message", cb.as_ref().unchecked_ref()).ok();
        // Иначе closure роняется вместе с `connect` и каждый кадр SSE падает
        // с «closure invoked recursively or after being dropped».
        cb.forget();

        // Переподключение: статус переполучаем из REST.
        let open_store = Arc::clone(self);
        let open_cb = Closure::wrap(Box::new(move |_e: web_sys::Event| {
            open_store.refresh();
        }) as Box<dyn FnMut(web_sys::Event)>);
        source.add_event_listener_with_callback("open", open_cb.as_ref().unchecked_ref()).ok();
        open_cb.forget();
    }

    /// Переполучает статус из REST (в отдельной задаче). Вызывается при старте,
    /// после переподключения и по терминальному кадру переноса. Заодно
    /// синхронизирует карточку переноса: если активного задания нет, сбрасывает
    /// её — терминальный кадр мог потеряться при разрыве соединения.
    pub fn refresh(&self) {
        let status = self.status;
        let move_job = self.move_job;
        wasm_bindgen_futures::spawn_local(async move {
            if let Ok(s) = api::library_status().await {
                // Активное задание сразу показываем карточкой прогресса.
                move_job.set(s.active_move.clone());
                status.set(Some(s));
            }
        });
    }

    pub async fn start_move(
        &self,
        target: &str,
        delete_source: bool,
        verify_hashes: bool,
    ) -> Result<LibraryMoveJob, ApiError> {
        let job = api::start_library_move(target, delete_source, verify_hashes).await?;
        self.move_job.set(Some(job.clone()));
        Ok(job)
    }

    /// «Вернуть по умолчанию» — тот же перенос в `data_dir` (§7.2).
    pub async fn start_default_move(
        &self,
        delete_source: bool,
        verify_hashes: bool,
    ) -> Result<LibraryMoveJob, ApiError> {
        let job = api::move_library_default(delete_source, verify_hashes).await?;
        self.move_job.set(Some(job.clone()));
        Ok(job)
    }

    pub async fn cancel_move(&self, job_id: i64) -> Result<(), ApiError> {
        api::cancel_library_move(job_id).await
    }

    pub async fn attach(&self, target: &str, force: bool) -> Result<LibraryStatus, ApiError> {
        let status = api::attach_library(target, force).await?;
        self.status.set(Some(status.clone()));
        Ok(status)
    }
}

// ---------------------------------------------------------------------------
// Analysis progress
// ---------------------------------------------------------------------------

/// Owns the SSE subscription to the `analysis` channel and the library-wide
/// analysis counters. Progress frames carry the whole job row, so the UI never
/// has to reconcile deltas.
pub struct AnalysisStore {
    jobs: RwSignal<Vec<AnalysisJob>>,
    /// The job started from this session; pinned until it finishes.
    pinned: RwSignal<Option<AnalysisJob>>,
    /// Library-wide counters, refreshed from the API and from job frames.
    status: RwSignal<Option<AnalysisStatus>>,
    /// The shared `/api/events` connection (CODE_REVIEW №25). Created by the
    /// app and handed to both stores so only one connection is ever open.
    events: Arc<SharedEvents>,
    /// Stamp of the newest [`Self::refresh_status`] request, and the stamp of
    /// the newest response applied to `status`. A slow in-flight response
    /// must never overwrite a newer one — otherwise a refresh fired while
    /// the job was still running can land *after* the done-refresh and pin
    /// the UI at "running" forever (no further frames ever arrive).
    refresh_seq: std::sync::atomic::AtomicU64,
    applied_seq: std::sync::atomic::AtomicU64,
    /// Bumped whenever any job reaches a terminal state, so pages showing
    /// analysis-derived data (the smart index) can resync themselves.
    finished: RwSignal<u64>,
}

impl AnalysisStore {
    pub fn new(events: Arc<SharedEvents>) -> Self {
        AnalysisStore {
            jobs: RwSignal::new(Vec::new()),
            pinned: RwSignal::new(None),
            status: RwSignal::new(None),
            events,
            refresh_seq: std::sync::atomic::AtomicU64::new(0),
            applied_seq: std::sync::atomic::AtomicU64::new(0),
            finished: RwSignal::new(0),
        }
    }

    pub fn jobs(&self) -> RwSignal<Vec<AnalysisJob>> {
        self.jobs
    }

    /// The job the progress card shows: the one started from this session,
    /// refreshed from the latest SSE frame.
    pub fn panel(&self) -> Memo<Option<AnalysisJob>> {
        let jobs = self.jobs;
        let pinned = self.pinned;
        Memo::new(move |_| {
            let pinned = pinned.get()?;
            Some(jobs.get().into_iter().find(|job| job.id == pinned.id).unwrap_or(pinned))
        })
    }

    pub fn status(&self) -> RwSignal<Option<AnalysisStatus>> {
        self.status
    }

    /// Bumped when an analysis job settles — resync trigger for pages whose
    /// data is derived from the analysis state.
    pub fn finished(&self) -> RwSignal<u64> {
        self.finished
    }

    /// Fetches the library-wide counters (fire and forget on failure).
    /// Responses are applied monotonically by request stamp, so an older
    /// response arriving late can never overwrite a fresher one.
    pub fn refresh_status(self: &Arc<Self>) {
        use std::sync::atomic::Ordering::Relaxed;
        let me = Arc::clone(self);
        let status = me.status;
        let seq = me.refresh_seq.fetch_add(1, Relaxed) + 1;
        wasm_bindgen_futures::spawn_local(async move {
            if let Ok(counts) = api::analysis_status().await
                && seq >= me.applied_seq.load(Relaxed) {
                    me.applied_seq.store(seq, Relaxed);
                    status.set(Some(counts));
                }
        });
    }

    /// Subscribes to the SSE stream; every frame replaces the job row by id and
    /// refreshes the counters once the job settles.
    pub fn connect(self: &Arc<Self>, toasts: Arc<ToastStore>, i18n: I18nContext<Locale>) {
        let jobs = self.jobs;
        let pinned = self.pinned;
        let me = Arc::clone(self);
        let events = Arc::clone(&self.events);
        // Resync after a dropped stream: frames published while disconnected
        // are lost forever.
        events.on_reconnect({
            let me = Arc::clone(self);
            move || me.refresh_status()
        });
        events.on("analysis", move |e: web_sys::MessageEvent| {
            let Some(data) = e.data().as_string() else {
                return;
            };
            let Ok(event) = serde_json::from_str::<AnalysisEvent>(&data) else {
                return;
            };

            let job = event.job;
            let finished = !job.is_active();
            jobs.update(|list| {
                match list.iter().position(|j| j.id == job.id) {
                    Some(i) => list[i] = job.clone(),
                    None => list.push(job.clone()),
                }
                if list.len() > 10 {
                    let excess = list.len() - 10;
                    list.drain(..excess);
                }
            });

            if finished {
                // Announce the outcome once, then resync the counters.
                match job.status.as_str() {
                    "done" => toasts.push(
                        ToastKind::Info,
                        t_string!(
                            i18n,
                            smart_analysis_done,
                            done = job.analyzed,
                            skipped = job.skipped,
                            failed = job.failed
                        ),
                    ),
                    "failed" => toasts.push(
                        ToastKind::Error,
                        t_string!(
                            i18n,
                            smart_analysis_failed,
                            error = job.error.clone().unwrap_or_default()
                        ),
                    ),
                    // The manager spells the status `canceled` (one `l`).
                    "canceled" => {
                        toasts.push(ToastKind::Info, t_string!(i18n, smart_analysis_canceled).to_string())
                    }
                    _ => {}
                }
                me.refresh_status();
                // Let data-derived pages (e.g. the smart index) resync.
                me.finished.update(|g| *g += 1);
                if pinned.get_untracked().is_some_and(|p| p.id == job.id) {
                    let job_id = job.id;
                    wasm_bindgen_futures::spawn_local(async move {
                        gloo_timers::future::TimeoutFuture::new(5_000).await;
                        if pinned.get_untracked().is_some_and(|p| p.id == job_id) {
                            pinned.set(None);
                        }
                    });
                }
            } else if job.is_active() {
                // While the job runs, keep the counters and the active-job
                // snapshot fresh (frames are throttled server-side, so this
                // is at most a couple of requests per second).
                me.refresh_status();
            }
        });
        self.refresh_status();
    }

    /// Queues a (re)analysis and pins the progress card to the fresh job.
    pub async fn run(&self, track_ids: &[i64], force: bool) -> Result<AnalysisJob, ApiError> {
        let job = api::run_analysis(track_ids, force).await?;
        let id = job.id;
        self.jobs.update(|list| {
            list.retain(|j| j.id != id);
            list.push(job.clone());
        });
        self.pinned.set(Some(job.clone()));
        Ok(job)
    }

    pub async fn cancel(&self, job_id: i64) -> Result<(), ApiError> {
        api::cancel_analysis(job_id).await
    }
}

impl Default for AnalysisStore {
    fn default() -> Self {
        Self::new(Arc::new(SharedEvents::new()))
    }
}

// ---------------------------------------------------------------------------
// Metadata identification progress
// ---------------------------------------------------------------------------

/// Owns the SSE subscription to the `metadata` channel and the library-wide
/// identification counters; mirrors [`AnalysisStore`].
pub struct MetadataStore {
    jobs: RwSignal<Vec<IdentificationJob>>,
    /// The job started from this session; pinned until it finishes.
    pinned: RwSignal<Option<IdentificationJob>>,
    status: RwSignal<Option<MetadataStatus>>,
    last_error: RwSignal<Option<String>>,
    events: Arc<SharedEvents>,
    refresh_seq: std::sync::atomic::AtomicU64,
    applied_seq: std::sync::atomic::AtomicU64,
    /// Bumped when a job settles or an identification is applied/rejected, so
    /// the review list and track badges can resync themselves.
    changed: RwSignal<u64>,
}

impl MetadataStore {
    pub fn new(events: Arc<SharedEvents>) -> Self {
        MetadataStore {
            jobs: RwSignal::new(Vec::new()),
            pinned: RwSignal::new(None),
            status: RwSignal::new(None),
            last_error: RwSignal::new(None),
            events,
            refresh_seq: std::sync::atomic::AtomicU64::new(0),
            applied_seq: std::sync::atomic::AtomicU64::new(0),
            changed: RwSignal::new(0),
        }
    }

    pub fn jobs(&self) -> RwSignal<Vec<IdentificationJob>> {
        self.jobs
    }

    /// The job the progress card shows: the one started from this session,
    /// refreshed from the latest SSE frame.
    pub fn panel(&self) -> Memo<Option<IdentificationJob>> {
        let jobs = self.jobs;
        let pinned = self.pinned;
        Memo::new(move |_| {
            let pinned = pinned.get()?;
            Some(jobs.get().into_iter().find(|job| job.id == pinned.id).unwrap_or(pinned))
        })
    }

    pub fn status(&self) -> RwSignal<Option<MetadataStatus>> {
        self.status
    }

    /// The newest network/server problem (bad key, offline provider, …).
    pub fn last_error(&self) -> RwSignal<Option<String>> {
        self.last_error
    }

    /// Bumped when identification state changes — resync trigger for the
    /// review list and per-track badges.
    pub fn changed(&self) -> RwSignal<u64> {
        self.changed
    }

    /// Fetches the library-wide counters (fire and forget on failure). Same
    /// monotonic request-stamp scheme as [`AnalysisStore::refresh_status`].
    pub fn refresh_status(self: &Arc<Self>) {
        use std::sync::atomic::Ordering::Relaxed;
        let me = Arc::clone(self);
        let status = me.status;
        let last_error = me.last_error;
        let seq = me.refresh_seq.fetch_add(1, Relaxed) + 1;
        wasm_bindgen_futures::spawn_local(async move {
            match api::metadata_status().await {
                Ok(counts) => {
                    if seq >= me.applied_seq.load(Relaxed) {
                        me.applied_seq.store(seq, Relaxed);
                        status.set(Some(counts));
                    }
                }
                Err(e) => last_error.set(Some(e.message())),
            }
        });
    }

    /// Subscribes to the SSE stream; frames replace the job row by id and
    /// refresh the counters when the job settles.
    pub fn connect(self: &Arc<Self>, toasts: Arc<ToastStore>, i18n: I18nContext<Locale>) {
        let jobs = self.jobs;
        let pinned = self.pinned;
        let me = Arc::clone(self);
        let events = Arc::clone(&self.events);
        // Frames published while the stream was down are lost forever, so a
        // dropped connection must trigger a resync from the REST endpoint.
        events.on_reconnect({
            let me = Arc::clone(self);
            move || me.refresh_status()
        });
        events.on("metadata", move |e: web_sys::MessageEvent| {
            let Some(data) = e.data().as_string() else {
                return;
            };
            let Ok(event) = serde_json::from_str::<MetadataEvent>(&data) else {
                return;
            };

            let job = event.job;
            let finished = !job.is_active();
            jobs.update(|list| {
                match list.iter().position(|j| j.id == job.id) {
                    Some(i) => list[i] = job.clone(),
                    None => list.push(job.clone()),
                }
                if list.len() > 10 {
                    let excess = list.len() - 10;
                    list.drain(..excess);
                }
            });

            if finished {
                match job.status.as_str() {
                    "done" => toasts.push(
                        ToastKind::Info,
                        t_string!(
                            i18n,
                            metadata_identified,
                            done = job.identified,
                            review = job.review,
                            not_found = job.no_match
                        ),
                    ),
                    "failed" => toasts.push(
                        ToastKind::Error,
                        t_string!(
                            i18n,
                            metadata_identify_failed,
                            error = job.error.clone().unwrap_or_default()
                        ),
                    ),
                    "canceled" => {
                        toasts.push(ToastKind::Info, t_string!(i18n, metadata_identify_canceled).to_string())
                    }
                    _ => {}
                }
                me.refresh_status();
                me.changed.update(|g| *g += 1);
                if pinned.get_untracked().is_some_and(|p| p.id == job.id) {
                    let job_id = job.id;
                    wasm_bindgen_futures::spawn_local(async move {
                        gloo_timers::future::TimeoutFuture::new(5_000).await;
                        if pinned.get_untracked().is_some_and(|p| p.id == job_id) {
                            pinned.set(None);
                        }
                    });
                }
            } else if job.is_active() {
                me.refresh_status();
            }
        });

        // Watchdog: if the terminal SSE frame is lost (dropped connection,
        // broadcast lag), the pinned card would spin on the last track
        // forever. While the card is pinned to a job that is still active
        // locally, poll the status endpoint; when the server no longer has an
        // active job, settle the card from the library counters.
        let watchdog = Arc::clone(self);
        wasm_bindgen_futures::spawn_local(async move {
            loop {
                gloo_timers::future::TimeoutFuture::new(2_000).await;
                let Some(pinned_job) = pinned.get_untracked() else { continue };
                let still_active =
                    jobs.get_untracked().iter().any(|j| j.id == pinned_job.id && j.is_active());
                if !still_active {
                    continue;
                }
                let Ok(counts) = api::metadata_status().await else { continue };
                if counts.status == "running" {
                    continue;
                }
                let total = pinned_job.total.max(pinned_job.processed);
                let term = IdentificationJob {
                    id: pinned_job.id,
                    trigger: pinned_job.trigger,
                    status: "done".into(),
                    total,
                    processed: total,
                    identified: counts.done,
                    review: counts.review,
                    no_match: counts.no_match,
                    skipped: counts.skipped,
                    failed: counts.failed,
                    current_track: None,
                    error: None,
                    started_at: pinned_job.started_at,
                    finished_at: None,
                };
                jobs.update(|list| match list.iter().position(|j| j.id == term.id) {
                    Some(i) => list[i] = term.clone(),
                    None => list.push(term.clone()),
                });
                watchdog.changed.update(|g| *g += 1);
                let job_id = term.id;
                // Same grace period as the normal terminal-frame path: keep
                // the final state visible for a few seconds, then hide.
                gloo_timers::future::TimeoutFuture::new(5_000).await;
                if pinned.get_untracked().is_some_and(|p| p.id == job_id) {
                    pinned.set(None);
                }
            }
        });

        self.refresh_status();
    }

    /// Queues an identification run and pins the progress card to the job.
    pub async fn run(
        &self,
        track_ids: &[i64],
        force: bool,
        retry_no_match: bool,
        retry_failed: bool,
    ) -> Result<IdentificationJob, ApiError> {
        let job = api::run_metadata(track_ids, force, retry_no_match, retry_failed).await?;
        let id = job.id;
        self.jobs.update(|list| {
            list.retain(|j| j.id != id);
            list.push(job.clone());
        });
        self.pinned.set(Some(job.clone()));
        Ok(job)
    }

    pub async fn cancel(&self, job_id: i64) -> Result<(), ApiError> {
        api::cancel_metadata(job_id).await
    }
}

impl Default for MetadataStore {
    fn default() -> Self {
        Self::new(Arc::new(SharedEvents::new()))
    }
}

#[cfg(test)]
mod eq_tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn eq_db_is_clamped_and_non_finite_is_neutral() {
        assert_eq!(clamp_eq_db(-20.0), EQ_MIN_DB);
        assert_eq!(clamp_eq_db(20.0), EQ_MAX_DB);
        assert_eq!(clamp_eq_db(3.5), 3.5);
        assert_eq!(clamp_eq_db(f64::NAN), 0.0);
        assert_eq!(clamp_eq_db(f64::INFINITY), 0.0);
        assert_eq!(clamp_eq_db(f64::NEG_INFINITY), 0.0);
    }

    #[test]
    fn eq_db_to_linear_matches_amplitude_ratio() {
        assert!((db_to_linear(0.0) - 1.0).abs() < 1e-12);
        assert!((db_to_linear(6.0) - 1.995_262).abs() < 1e-5);
        assert!((db_to_linear(-6.0) - 0.501_187).abs() < 1e-5);
        assert!((db_to_linear(12.0) - 3.981_072).abs() < 1e-5);
    }

    #[test]
    fn presets_have_unique_ids_and_valid_ranges() {
        let mut ids = HashSet::new();
        for preset in EQ_PRESETS {
            assert!(!preset.id.is_empty());
            assert!(ids.insert(preset.id), "duplicate preset id {}", preset.id);
            assert!(eq_preset_known(preset.id));
            assert!(preset.gains_db.iter().all(|db| (EQ_MIN_DB..=EQ_MAX_DB).contains(db)));
            assert!((EQ_MIN_DB..=EQ_MAX_DB).contains(&preset.preamp_db));
        }
        assert!(eq_preset_known(EQ_CUSTOM_ID));
        assert!(!eq_preset_known("not-a-preset"));
        assert!(eq_preset("flat").is_some_and(|p| p.gains_db == [0.0; 10]));
        assert!(eq_preset("flat").is_some_and(|p| p.preamp_db == 0.0));
    }

    #[test]
    fn bands_parse_requires_exact_count_and_clamps() {
        let parsed = parse_eq_bands("[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]").unwrap();
        assert_eq!(parsed, [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0]);
        assert_eq!(parse_eq_bands("[]"), None);
        assert_eq!(parse_eq_bands("[0, 0, 0, 0, 0, 0, 0, 0, 0]"), None);
        assert_eq!(parse_eq_bands("[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]"), None);
        assert_eq!(parse_eq_bands("not json"), None);

        let clamped = parse_eq_bands("[-99, 99, 0, 0, 0, 0, 0, 0, 0, 0]").unwrap();
        assert_eq!(clamped[0], EQ_MIN_DB);
        assert_eq!(clamped[1], EQ_MAX_DB);
    }

    #[test]
    fn preamp_parse_rejects_non_finite_values() {
        assert_eq!(parse_eq_preamp("3.5"), Some(3.5));
        assert_eq!(parse_eq_preamp("-3.5"), Some(-3.5));
        assert_eq!(parse_eq_preamp("99"), Some(EQ_MAX_DB));
        assert_eq!(parse_eq_preamp("NaN"), None);
        assert_eq!(parse_eq_preamp("inf"), None);
        assert_eq!(parse_eq_preamp("nope"), None);
    }
}

#[cfg(test)]
mod normalize_tests {
    use super::*;

    #[test]
    fn quiet_track_is_boosted_loud_track_is_cut() {
        // Quiet track: -25 LUFS → -14 target needs +11 dB (TP has headroom).
        assert_eq!(
            spotify_gain_db(-14.0, Some(-25.0), 0.0, Some(-20.0), true),
            Some(11.0)
        );
        // Loud track: -10 LUFS → -8 dB, applied in full.
        assert_eq!(spotify_gain_db(-14.0, Some(-10.0), 0.0, Some(-6.0), true), Some(-4.0));
        // Already on target: untouched.
        assert_eq!(spotify_gain_db(-14.0, Some(-14.0), 0.0, None, true), Some(0.0));
    }

    #[test]
    fn loud_track_ignores_the_ceiling() {
        // A negative correction is never capped by the true peak: TP above
        // the ceiling only blocks *boosts* (plan §5.1).
        assert_eq!(spotify_gain_db(-14.0, Some(-2.0), 0.0, Some(3.0), true), Some(-12.0));
        assert_eq!(spotify_gain_db(-14.0, Some(-30.0), 0.0, Some(3.0), true), Some(0.0));
    }

    #[test]
    fn true_peak_caps_the_boost() {
        // -25 LUFS wants +11, but TP -6 leaves only +5 dB of headroom.
        assert_eq!(
            spotify_gain_db(-14.0, Some(-25.0), 0.0, Some(-6.0), true),
            Some(TRUE_PEAK_CEILING_DBTP - -6.0)
        );
        // TP already above the ceiling: no boost at all — and no negative gain.
        assert_eq!(spotify_gain_db(-14.0, Some(-25.0), 0.0, Some(0.5), true), Some(0.0));
    }

    #[test]
    fn unknown_true_peak_blocks_the_boost_but_not_the_cut() {
        assert_eq!(spotify_gain_db(-14.0, Some(-25.0), 0.0, None, true), Some(0.0));
        assert_eq!(spotify_gain_db(-14.0, Some(-5.0), 0.0, None, true), Some(-9.0));
    }

    #[test]
    fn preamp_shifts_the_gain_and_is_capped_after_itself() {
        // Positive preamp is part of `raw`, so it also eats into the ceiling.
        assert_eq!(
            spotify_gain_db(-14.0, Some(-25.0), 3.0, Some(-6.0), true),
            Some(TRUE_PEAK_CEILING_DBTP - -6.0)
        );
        assert_eq!(spotify_gain_db(-14.0, Some(-25.0), 3.0, Some(-1.0), true), Some(0.0));
        // Negative preamp shifts a cut down as well.
        assert_eq!(spotify_gain_db(-14.0, Some(-10.0), -3.0, None, true), Some(-7.0));
    }

    #[test]
    fn clip_protection_off_boosts_freely() {
        assert_eq!(spotify_gain_db(-14.0, Some(-25.0), 0.0, Some(-20.0), false), Some(11.0));
        assert_eq!(spotify_gain_db(-14.0, Some(-25.0), 0.0, None, false), Some(11.0));
    }

    #[test]
    fn missing_or_non_finite_analysis_is_neutral() {
        assert_eq!(spotify_gain_db(-14.0, None, 0.0, None, true), None);
        assert_eq!(spotify_gain_db(-14.0, Some(f64::NAN), 0.0, None, true), None);
        assert_eq!(spotify_gain_db(-14.0, Some(f64::INFINITY), 0.0, None, true), None);
    }

    #[test]
    fn gain_is_fused_to_plus_minus_24_db() {
        // A 100 LU below target would ask for +86 dB — the fuse caps it.
        assert_eq!(
            spotify_gain_db(-14.0, Some(-100.0), 0.0, Some(20.0), false),
            Some(GAIN_MAX_DB)
        );
        assert_eq!(spotify_gain_db(-14.0, Some(100.0), 0.0, None, true), Some(GAIN_MIN_DB));
    }

    #[test]
    fn non_finite_target_and_preamp_fall_back_to_defaults() {
        // NaN target → -14; NaN preamp → 0; unknown TP blocks the boost.
        assert_eq!(spotify_gain_db(f64::NAN, Some(-25.0), f64::NAN, None, true), Some(0.0));
        assert_eq!(
            spotify_gain_db(f64::NAN, Some(-25.0), f64::NAN, Some(-2.0), true),
            Some(TRUE_PEAK_CEILING_DBTP - -2.0)
        );
    }

    #[test]
    fn settings_are_clamped_into_the_slider_ranges() {
        assert_eq!(clamp_normalize_target(-100.0), NORMALIZE_TARGET_MIN);
        assert_eq!(clamp_normalize_target(0.0), NORMALIZE_TARGET_MAX);
        assert_eq!(clamp_normalize_target(-18.0), -18.0);
        assert_eq!(clamp_normalize_target(f64::NAN), NORMALIZE_TARGET_LUFS);
        assert_eq!(clamp_normalize_preamp(-99.0), NORMALIZE_PREAMP_MIN);
        assert_eq!(clamp_normalize_preamp(99.0), NORMALIZE_PREAMP_MAX);
        assert_eq!(clamp_normalize_preamp(f64::NAN), 0.0);
        assert_eq!(parse_normalize_target("NaN"), None);
        assert_eq!(parse_normalize_preamp("inf"), None);
        assert_eq!(parse_normalize_target("-16.5"), Some(-16.5));
    }

    #[test]
    fn effective_mode_follows_the_launch_context() {
        // Only an album is a shared correction; every other launch context is
        // normalized track by track.
        assert_eq!(effective_mode(&QueueSource::Album(7)), NormalizeMode::Album);
        assert_eq!(effective_mode(&QueueSource::Playlist(7)), NormalizeMode::Track);
        assert_eq!(effective_mode(&QueueSource::Smart("recent".into())), NormalizeMode::Track);
        assert_eq!(effective_mode(&QueueSource::Plain), NormalizeMode::Track);
        assert_eq!(effective_mode(&QueueSource::Artist(7)), NormalizeMode::Track);
        assert_eq!(effective_mode(&QueueSource::Home), NormalizeMode::Track);
        assert_eq!(effective_mode(&QueueSource::default()), NormalizeMode::Track);
        assert_eq!(NormalizeMode::default(), NormalizeMode::Track);
    }

    #[test]
    fn album_mode_targets_the_album_mean_with_a_track_fallback() {
        // Album mode: the album mean is the reference…
        assert_eq!(reference_lufs(NormalizeMode::Album, Some(-12.0), Some(-9.5)), Some(-9.5));
        // …and the track's own level when the album was not measured.
        assert_eq!(reference_lufs(NormalizeMode::Album, Some(-12.0), None), Some(-12.0));
        assert_eq!(reference_lufs(NormalizeMode::Album, None, None), None);
        // Track mode ignores the album mean entirely.
        assert_eq!(reference_lufs(NormalizeMode::Track, Some(-12.0), Some(-9.5)), Some(-12.0));
    }

    #[test]
    fn playlist_tracks_use_their_own_loudness() {
        // A playlist is normalized per track, so two tracks with different
        // measurements get different gains — no shared queue correction.
        let quiet = reference_lufs(NormalizeMode::Track, Some(-25.0), Some(-9.5));
        let loud = reference_lufs(NormalizeMode::Track, Some(-5.0), Some(-9.5));
        let quiet_gain = spotify_gain_db(-14.0, quiet, 0.0, Some(-6.0), false);
        let loud_gain = spotify_gain_db(-14.0, loud, 0.0, Some(-1.0), false);
        assert_eq!(quiet_gain, Some(11.0));
        assert_eq!(loud_gain, Some(-9.0));
        // An unmeasured track stays neutral and does not affect the others.
        assert_eq!(
            spotify_gain_db(
                -14.0,
                reference_lufs(NormalizeMode::Track, None, None),
                0.0,
                None,
                true
            ),
            None
        );
    }

    #[test]
    fn album_uses_shared_gain_and_track_uses_own_gain() {
        // Same album, two tracks of different loudness: one shared correction.
        let album_lufs = Some(-16.0);
        let album_peak = Some(-2.0);
        let reference = reference_lufs(NormalizeMode::Album, Some(-25.0), album_lufs);
        let gain_a = spotify_gain_db(-14.0, reference, 0.0, album_peak, false);
        let reference_b = reference_lufs(NormalizeMode::Album, Some(-6.0), album_lufs);
        let gain_b = spotify_gain_db(-14.0, reference_b, 0.0, album_peak, false);
        assert_eq!(gain_a, gain_b);
        assert_eq!(gain_a, Some(2.0));
        // Track mode: each of them is corrected by its own level instead.
        let own = |lufs: f64| reference_lufs(NormalizeMode::Track, Some(lufs), album_lufs);
        assert_eq!(spotify_gain_db(-14.0, own(-25.0), 0.0, album_peak, false), Some(11.0));
        assert_eq!(spotify_gain_db(-14.0, own(-6.0), 0.0, album_peak, false), Some(-8.0));
    }

    #[test]
    fn true_peak_ceiling_follows_the_mode() {
        let album = reference_lufs(NormalizeMode::Album, Some(-25.0), Some(-25.0));
        // Album mode: the album maximum (-8 dBTP) bounds the boost.
        assert_eq!(
            spotify_gain_db(-14.0, album, 0.0, Some(-8.0), true),
            Some(TRUE_PEAK_CEILING_DBTP - -8.0)
        );
        // Track mode (playlists included): the track's own peak bounds it.
        let track = reference_lufs(NormalizeMode::Track, Some(-25.0), Some(-25.0));
        assert_eq!(spotify_gain_db(-14.0, track, 0.0, Some(-4.0), true), Some(3.0));
        // An unknown peak blocks the boost, but never the cut.
        assert_eq!(spotify_gain_db(-14.0, track, 0.0, None, true), Some(0.0));
    }

    #[test]
    fn reference_feeds_the_gain_formula() {
        // Track at -20 LUFS inside a -25 LUFS album: album mode corrects the
        // album's offset, not the track's own deviation.
        let lufs = reference_lufs(NormalizeMode::Album, Some(-20.0), Some(-25.0));
        assert_eq!(spotify_gain_db(-14.0, lufs, 0.0, Some(-20.0), true), Some(11.0));
        // Track mode drives the same formula from the track's own level.
        let lufs = reference_lufs(NormalizeMode::Track, Some(-20.0), Some(-25.0));
        assert_eq!(spotify_gain_db(-14.0, lufs, 0.0, Some(-20.0), true), Some(6.0));
    }
}
