use leptos::prelude::*;

/// Glyphs shared by the update banner and by the navbar button, so both read as one feature.
/// The paths are the ones the desktop interface uses for the same lifecycle.
const SVG_CLASSES: &str = "fill-none stroke-current";

/// The announced package waiting to be pulled down.
#[component]
pub fn DownloadIcon(class: &'static str) -> impl IntoView {
    view! {
        <svg class=format!("{} {SVG_CLASSES}", class) viewBox="0 0 24 24" stroke-width="2"
            stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"
        >
            <path d="M12 3v12"></path>
            <path d="m7 10 5 5 5-5"></path>
            <path d="M5 21h14"></path>
        </svg>
    }
}

/// A running request; `spinning` keeps it turning while the shell checks or installs.
#[component]
pub fn RefreshIcon(
    class: &'static str,
    #[prop(optional, into)] spinning: Signal<bool>,
) -> impl IntoView {
    // The animation is a class toggle rather than part of the composed class string: the glyph
    // keeps its own classes, and only `animate-spin` follows the request.
    view! {
        <svg class=format!("{} {SVG_CLASSES}", class)
            class:animate-spin=move || spinning.get()
            viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round"
            stroke-linejoin="round" aria-hidden="true"
        >
            <path d="M21 12a9 9 0 1 1-2.64-6.36"></path>
            <path d="M21 3v6h-6"></path>
        </svg>
    }
}

/// The release is installed.
#[component]
pub fn CheckIcon(class: &'static str) -> impl IntoView {
    view! {
        <svg class=format!("{} {SVG_CLASSES}", class) viewBox="0 0 24 24" stroke-width="2.4"
            stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"
        >
            <path d="m5 12 5 5 9-11"></path>
        </svg>
    }
}

/// The size the banner uses inside its badge.
pub const BADGE_ICON: &str = "w-4 h-4";
/// The size the navbar button uses.
pub const NAV_ICON: &str = "w-5 h-5";
