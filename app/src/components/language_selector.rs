//! Language switcher for the header: a plain `<select>` bound to the active
//! locale, persisted in `localStorage["lang"]`.

use std::str::FromStr;

use gloo_storage::{LocalStorage, Storage};
use leptos::prelude::*;

use crate::i18n::{Locale, use_i18n};
use leptos_i18n::Locale as LocaleTrait;

#[component]
pub fn LanguageSelector() -> impl IntoView {
    let i18n = use_i18n();

    view! {
        <select
            class="h-9 cursor-pointer rounded-lg border border-nav-active bg-transparent px-2 text-sm text-nav-ink nav-ink-dark"
            aria-label="Language"
            prop:value=move || i18n.get_locale().to_string()
            on:change=move |e| {
                let lang = event_target_value(&e);
                let locale = Locale::from_str(&lang).unwrap_or(Locale::ru);
                // Persist first: `LocaleBootstrap` re-applies the saved choice
                // whenever the active locale changes, so storage must already
                // hold the new value by the time that effect re-runs.
                let _ = LocalStorage::set("lang", &lang);
                i18n.set_locale(locale);
            }
        >
            {Locale::get_all()
                .iter()
                .map(|locale| {
                    let code = locale.to_string();
                    let value = code.clone();
                    view! { <option value=value>{code}</option> }.into_any()
                })
                .collect_view()}
        </select>
    }
}