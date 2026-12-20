//! Language switcher for the header: a `<select>` bound to the active locale,
//! persisted in `localStorage["lang"]`.

use std::str::FromStr;

use gloo_storage::{LocalStorage, Storage};
use leptos::prelude::*;

use crate::i18n::{t_string, Locale, use_i18n};
use leptos_i18n::Locale as LocaleTrait;

/// Endonym of a locale: language names are shown in their own language, so
/// they are not translated.
fn locale_name(locale: Locale) -> &'static str {
    match locale {
        Locale::ru => "Русский",
        Locale::en => "English",
    }
}

#[component]
pub fn LanguageSelector() -> impl IntoView {
    let i18n = use_i18n();

    view! {
        // `appearance-none` + explicit fill: on Linux the native select widget
        // paints itself with the *GTK* theme colours (dark text and background
        // in the dark GTK theme, light ones otherwise), ignoring the page CSS —
        // the nav-ink text then became unreadable. Removing the native
        // appearance lets the page styles win on every platform; the chevron is
        // drawn by the page as well since the native arrow is gone.
        <span class="relative inline-flex items-center">
            <select
                class="h-9 w-full cursor-pointer appearance-none rounded-lg border border-nav-active bg-nav pl-2.5 pr-8 text-sm text-nav-ink nav-ink-dark"
                aria-label=move || t_string!(i18n, common_language).to_string()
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
                        let locale = *locale;
                        let value = locale.to_string();
                        view! { <option value=value>{locale_name(locale)}</option> }.into_any()
                    })
                    .collect_view()}
            </select>
            <svg
                class="pointer-events-none absolute right-2.5 h-3.5 w-3.5 text-nav-ink nav-ink-dark"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                stroke-width="2.5"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
            >
                <path d="m6 9 6 6 6-6"/>
            </svg>
        </span>
    }
}
