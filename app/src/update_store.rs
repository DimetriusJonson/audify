//! Update lifecycle shared by the header button and the banner: check, download,
//! install, restart. Failures land in the toast stack.

use std::cell::Cell;
use std::sync::Arc;

use gloo_storage::{LocalStorage, Storage};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::i18n::{Locale, t_string};
use crate::state::ToastStore;
use crate::tauri_ipc;
use crate::update::{
    DISMISSED_VERSION_KEY, UpdateFailure, UpdateNotes, UpdatePhase, UpdateProgress,
    classify_update_failure, download_percent, is_dismissed_version, update_failure_message,
};
use leptos_i18n::I18nContext;

/// What the header button and the banner show, mirrored from the desktop shell.
#[derive(Clone)]
pub struct UpdateState {
    pub phase: UpdatePhase,
    /// Version announced by the update endpoint, `None` while nothing is known.
    pub version: Option<String>,
    /// Manifest `notes`, the fallback of every locale.
    pub notes: Option<String>,
    /// Localized notes of `latest.json > notes_i18n`.
    pub notes_i18n: Option<UpdateNotes>,
    /// Download progress in percent; 0 until the endpoint reports a content length.
    pub percent: u64,
}

impl UpdateState {
    fn idle() -> Self {
        Self { phase: UpdatePhase::Idle, version: None, notes: None, notes_i18n: None, percent: 0 }
    }
}

/// Localized release notes of the announced version: the current locale first,
/// then the other one, then the manifest fallback.
pub fn state_notes(state: &UpdateState, i18n: I18nContext<Locale>) -> Option<String> {
    let trimmed = |text: &str| (!text.trim().is_empty()).then_some(text.trim().to_owned());
    // Tracked read: the caller renders this inside a reactive closure, so a
    // locale switch must re-pick the notes language (i18n-review §6).
    let current = i18n.get_locale().to_string();
    let other = if current == "ru" { "en" } else { "ru" };
    if let Some(notes) = &state.notes_i18n {
        for lang in [current.as_str(), other] {
            if let Some(text) = notes.get(lang).map(|s| s.as_str()).and_then(trimmed) {
                return Some(text);
            }
        }
    }
    state.notes.as_deref().and_then(trimmed)
}

#[derive(Clone)]
pub struct UpdateStore {
    state: RwSignal<UpdateState>,
    toasts: Arc<ToastStore>,
    i18n: I18nContext<Locale>,
}

impl UpdateStore {
    pub fn new(toasts: Arc<ToastStore>, i18n: I18nContext<Locale>) -> Self {
        Self { state: RwSignal::new(UpdateState::idle()), toasts, i18n }
    }

    /// Updates are a desktop capability: the browser build has no signed artifacts to install.
    pub fn is_supported(&self) -> bool {
        tauri_ipc::is_tauri_runtime()
    }

    /// Reactive lifecycle, read by the banner and by the header button.
    pub fn signal(&self) -> RwSignal<UpdateState> {
        self.state
    }

    /// Reads the configured endpoint. Startup checks stay silent: they only raise the
    /// banner when the announced version was not dismissed, while a manual check always answers.
    pub fn check(&self, manual: bool) {
        if !self.is_supported() {
            return;
        }

        let phase = self.state.get().phase;
        if phase.is_busy() || phase == UpdatePhase::Ready {
            return;
        }

        self.state.set(UpdateState { phase: UpdatePhase::Checking, ..UpdateState::idle() });

        let store = self.clone();
        spawn_local(async move {
            match tauri_ipc::check_update().await {
                Ok(check) => {
                    let Some(update) = check.update else {
                        store.state.set(UpdateState::idle());
                        if manual {
                            store.toasts.info(t_string!(
                                store.i18n,
                                update_up_to_date,
                                version = check.current_version
                            ));
                        }
                        return;
                    };

                    let dismissed: String =
                        LocalStorage::get(DISMISSED_VERSION_KEY).unwrap_or_default();
                    if !manual && is_dismissed_version(Some(&dismissed), &update.version) {
                        store.state.set(UpdateState::idle());
                        return;
                    }

                    store.state.update(|state| {
                        state.phase = UpdatePhase::Available;
                        state.version = Some(update.version);
                        state.notes = update.notes;
                        state.notes_i18n = update.notes_i18n;
                        state.percent = 0;
                    });
                }
                Err(err) => store.handle_failure(err, manual),
            }
        });
    }

    /// Downloads and installs the announced release. On Windows the plugin exits the app to run
    /// the installer, so the promise never resolves there and the banner stays on "installing".
    pub fn install(&self) {
        let state = self.state.get();
        if state.phase.is_busy() {
            return;
        }
        let Some(version) = state.version else {
            return;
        };

        self.state.update(|state| {
            state.phase = UpdatePhase::Downloading;
            state.percent = 0;
        });

        let store = self.clone();
        // Plain counters rather than signals: the callback belongs to the JS channel, which keeps
        // it alive past this scope.
        let received = Cell::new(0_u64);
        let total = Cell::new(0_u64);

        let on_progress = move |progress: UpdateProgress| match progress {
            UpdateProgress::Started { total: size } => {
                total.set(size.unwrap_or(0));
                received.set(0);
                store.state.update(|state| {
                    state.phase = UpdatePhase::Downloading;
                    state.percent = 0;
                });
            }
            UpdateProgress::Progress { chunk } => {
                let done = received.get() + chunk;
                received.set(done);
                let percent = download_percent(done, (total.get() > 0).then_some(total.get()));
                store.state.update(|state| {
                    state.phase = UpdatePhase::Downloading;
                    state.percent = percent;
                });
            }
            UpdateProgress::Finished => store.state.update(|state| {
                state.phase = UpdatePhase::Installing;
                state.percent = 100;
            }),
        };

        spawn_local(async move {
            match tauri_ipc::install_update(&version, on_progress).await {
                Ok(()) => store.state.update(|state| {
                    state.phase = UpdatePhase::Ready;
                    state.percent = 100;
                }),
                Err(err) => store.handle_failure(err, true),
            }
        });
    }

    /// «Не сейчас»: hides exactly this version, so the next release is reported again.
    pub fn dismiss(&self) {
        if let Some(version) = self.state.get().version {
            let _ = LocalStorage::set(DISMISSED_VERSION_KEY, version);
        }
        self.state.set(UpdateState::idle());
    }

    /// Closes the banner without hiding the version: «Позже» after the release is installed.
    pub fn clear(&self) {
        self.state.set(UpdateState::idle());
    }

    /// Restarts the app so the freshly installed binary runs.
    pub fn restart(&self) {
        let store = self.clone();
        spawn_local(async move {
            if let Err(err) = tauri_ipc::restart_app().await {
                store.handle_failure(err, true);
            }
        });
    }

    /// Reports a rejected check or install: startup failures stay silent, and everything the
    /// user has to see goes to the toast stack.
    fn handle_failure(&self, error: String, manual: bool) {
        let fallback = t_string!(self.i18n, common_error).to_string();
        let message = update_failure_message(&error, &fallback);

        // Any failure replaces the announcement, so the banner must leave «available».
        self.state.set(UpdateState::idle());

        if !manual {
            leptos::logging::warn!("Automatic update check failed: {message}");
            return;
        }

        match classify_update_failure(&message) {
            UpdateFailure::Unavailable => {
                self.toasts.error(t_string!(self.i18n, update_auto_unavailable).to_string());
            }
            UpdateFailure::NotFound => {
                self.toasts.info(t_string!(self.i18n, update_no_release).to_string());
            }
            UpdateFailure::Failed => {
                self.toasts.error(t_string!(self.i18n, update_failed, message = message));
            }
        }
    }
}
