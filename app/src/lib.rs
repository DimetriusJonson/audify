#![recursion_limit = "256"]
pub mod api;
pub mod app;
pub mod components;
pub mod pages;
pub mod state;
pub mod tauri_ipc;
// The update types are shared with the desktop shell via the `model` crate.
pub use model::update;
pub mod update_store;

// Generated from `app/locales/*.json` by `build.rs` (plan `doc/i18n-plan.md`).
include!(concat!(env!("OUT_DIR"), "/i18n/mod.rs"));

use leptos_i18n::I18nContext;

use crate::i18n::{Locale, t_string};

/// Russian plural forms (`1 трек / 2 трека / 5 треков`); English only has the
/// two-branch shape, which the locale files encode as one/two/many.
fn plural_form(n: usize) -> usize {
    let ten = n % 10;
    let hundred = n % 100;
    if n == 0 {
        2
    } else if ten == 1 && hundred != 11 {
        0
    } else if (2..=4).contains(&ten) && !(10..=20).contains(&hundred) {
        1
    } else {
        2
    }
}

/// `N` + the localized plural of "track": `3 трека` / `3 tracks`.
pub fn count_tracks(n: usize, i18n: I18nContext<Locale>) -> String {
    let words = match plural_form(n) {
        0 => t_string!(i18n, common_track_1),
        1 => t_string!(i18n, common_track_2),
        _ => t_string!(i18n, common_track_5),
    };
    format!("{n} {words}")
}

/// `N` + the localized plural of "album".
pub fn count_albums(n: usize, i18n: I18nContext<Locale>) -> String {
    let words = match plural_form(n) {
        0 => t_string!(i18n, common_album_1),
        1 => t_string!(i18n, common_album_2),
        _ => t_string!(i18n, common_album_5),
    };
    format!("{n} {words}")
}
