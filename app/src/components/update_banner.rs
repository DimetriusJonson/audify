//! Update banner under the header: announces the release, drives install and restart.

use std::sync::Arc;

use leptos::prelude::*;
use web_sys::window;

use crate::components::update_icons::{BADGE_ICON, CheckIcon, DownloadIcon, RefreshIcon};
use crate::i18n::{t_display, t_string, use_i18n};
use crate::update::{STARTUP_UPDATE_DELAY_MS, UpdatePhase, is_windows_user_agent};
use crate::update_store::{UpdateStore, state_notes};

const ICON_BADGE: &str = "flex h-8 w-8 shrink-0 items-center justify-center rounded-lg";
const NOTE_TEXT: &str = "w-full pl-11 text-xs leading-relaxed text-ink-muted";
const PRIMARY_BUTTON: &str = "h-8 rounded-lg bg-primary px-4 text-sm font-semibold text-primary-ink
    cursor-pointer transition-all duration-150 hover:bg-primary-hover hover:scale-105 active:scale-95";
const SECONDARY_BUTTON: &str = "h-8 rounded-lg px-3 text-sm font-semibold text-ink-muted
    cursor-pointer transition-all duration-150 hover:bg-row-hover hover:text-ink hover:scale-105
    active:scale-95";

/// Windows hands the install to an external installer that closes the app and relaunches it, so
/// the banner must not offer its own restart there.
fn on_windows() -> bool {
    window()
        .map(|window| window.navigator())
        .and_then(|navigator| navigator.user_agent().ok())
        .is_some_and(|agent| is_windows_user_agent(&agent))
}

#[component]
pub fn UpdateBanner(update: Arc<UpdateStore>) -> impl IntoView {
    let i18n = use_i18n();
    // The startup check waits for the first paint and never announces anything by itself.
    if update.is_supported() {
        let startup = update.clone();
        set_timeout(
            move || startup.check(false),
            std::time::Duration::from_millis(STARTUP_UPDATE_DELAY_MS as u64),
        );
    }

    let state = update.signal();
    let windows = on_windows();

    let phase = move || state.get().phase;
    let available = move || phase() == UpdatePhase::Available;
    let installed = move || phase() == UpdatePhase::Ready;

    let badge_class = move || {
        let classes = ICON_BADGE.to_owned();
        if installed() {
            format!("{classes} bg-primary text-primary-ink")
        } else {
            format!("{classes} bg-surface-alt text-ink-muted")
        }
    };

    let badge_icon = move || {
        if installed() {
            view! { <CheckIcon class=BADGE_ICON /> }.into_any()
        } else if available() {
            view! { <DownloadIcon class=BADGE_ICON /> }.into_any()
        } else {
            view! { <RefreshIcon class=BADGE_ICON spinning=true /> }.into_any()
        }
    };

    // The manifest carries the notes in both languages: the banner follows the release notes
    // and falls back to the manifest's own `notes` when a localized text is missing.
    let notes = move || state_notes(&state.get(), i18n);

    let label = move || {
        let state = state.get();
        let version = state.version.clone().unwrap_or_default();

        match state.phase {
            UpdatePhase::Downloading => {
                t_string!(i18n, update_downloading, version = version, percent = state.percent)
            }
            UpdatePhase::Installing => t_string!(i18n, update_installing, version = version),
            UpdatePhase::Ready => t_string!(i18n, update_installed, version = version),
            _ => t_string!(i18n, update_available, version = version),
        }
    };

    let actions = move || {
        // Each click handler owns its own Arc copy, so the reactive reader stays Fn.
        let update = update.clone();
        let install = update.clone();
        let dismiss = update.clone();
        let restart = update.clone();
        let later = update.clone();
        match phase() {
            UpdatePhase::Available => Some(view! {
                <button type="button" class=PRIMARY_BUTTON on:click=move |_| install.install()>
                    {move || t_display!(i18n, update_install).to_string()}
                </button>
                <button type="button" class=SECONDARY_BUTTON on:click=move |_| dismiss.dismiss()>
                    {move || t_display!(i18n, update_not_now).to_string()}
                </button>
            }
            .into_any()),
            UpdatePhase::Ready => Some(view! {
                <button type="button" class=PRIMARY_BUTTON on:click=move |_| restart.restart()>
                    {move || t_display!(i18n, update_restart).to_string()}
                </button>
                <button type="button" class=SECONDARY_BUTTON on:click=move |_| later.clear()>
                    {move || t_display!(i18n, update_later).to_string()}
                </button>
            }
            .into_any()),
            _ => None,
        }
    };

    view! {
        // A check in progress is carried by the header spinner, so the banner appears only once
        // there is something to act on.
        <Show when=move || !matches!(phase(), UpdatePhase::Idle | UpdatePhase::Checking)>
            <div class="fade-in shrink-0 border-b border-line bg-surface px-5 py-2.5"
                role="status"
                aria-live="polite"
            >
                <div class="mx-auto flex w-full max-w-6xl flex-wrap items-center gap-3">
                    <span class=badge_class>{badge_icon}</span>

                    <span class="min-w-0 flex-1 text-sm font-semibold text-ink">{label}</span>

                    <Show when=move || available() && notes().is_some()>
                        <span class=format!("{NOTE_TEXT} line-clamp-3")>
                            {move || notes().unwrap_or_default()}
                        </span>
                    </Show>

                    <Show when=move || windows && phase() == UpdatePhase::Installing>
                        <span class=NOTE_TEXT>
                            {move || t_display!(i18n, update_installer_note).to_string()}
                        </span>
                    </Show>

                    <Show when=move || installed() && !windows>
                        <span class=NOTE_TEXT>
                            {move || t_display!(i18n, update_restart_note).to_string()}
                        </span>
                    </Show>

                    <Show when=move || phase() == UpdatePhase::Downloading>
                        <div class="h-1 w-full overflow-hidden rounded-full bg-surface-alt"
                            role="progressbar"
                            aria-valuenow=move || state.get().percent.to_string()
                            aria-valuemin="0"
                            aria-valuemax="100"
                        >
                            <div class="h-full rounded-full bg-primary"
                                style:width=move || format!("{}%", state.get().percent)
                            ></div>
                        </div>
                    </Show>

                    {actions()}
                </div>
            </div>
        </Show>
    }
}
