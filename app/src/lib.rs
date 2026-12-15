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

#[cfg(test)]
mod tests {
    /// Russian plural rules: 1/21/101 → one, 2–4 (not 12–14) → few, else many.
    #[test]
    fn plural_form_matches_russian_rules() {
        assert_eq!(super::plural_form(1), 0);
        assert_eq!(super::plural_form(21), 0);
        assert_eq!(super::plural_form(101), 0);
        assert_eq!(super::plural_form(2), 1);
        assert_eq!(super::plural_form(4), 1);
        assert_eq!(super::plural_form(24), 1);
        assert_eq!(super::plural_form(0), 2);
        assert_eq!(super::plural_form(5), 2);
        assert_eq!(super::plural_form(11), 2);
        assert_eq!(super::plural_form(14), 2);
        assert_eq!(super::plural_form(112), 2);
    }

    /// ru.json and en.json must stay key-for-key identical, with the same
    /// `{{ placeholder }}` sets, so a missing translation fails loudly here
    /// instead of silently falling back at runtime.
    #[test]
    fn locale_files_have_key_and_placeholder_parity() {
        let ru: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(include_str!("../locales/ru.json")).unwrap();
        let en: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(include_str!("../locales/en.json")).unwrap();

        for (key, ru_value) in &ru {
            let en_value = match en.get(key) {
                Some(v) => v,
                None => panic!("key missing in en.json: {key}"),
            };
            let ru_text = ru_value.as_str().unwrap_or_else(|| panic!("non-string: {key}"));
            let en_text =
                en_value.as_str().unwrap_or_else(|| panic!("non-string: {key}"));
            assert!(
                !ru_text.trim().is_empty() && !en_text.trim().is_empty(),
                "empty translation for {key}"
            );
            let mut ru_ph = placeholders_str(ru_text);
            let mut en_ph = placeholders_str(en_text);
            ru_ph.sort();
            en_ph.sort();
            assert_eq!(ru_ph, en_ph, "placeholder mismatch for {key}");
        }
        for key in en.keys() {
            assert!(ru.contains_key(key), "key missing in ru.json: {key}");
        }
    }

    fn placeholders_str(text: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut rest = text;
        while let Some(start) = rest.find("{{") {
            let Some(end) = rest[start..].find("}}") else { break };
            out.push(rest[start + 2..start + end].trim().to_string());
            rest = &rest[start + end + 2..];
        }
        out
    }
}
