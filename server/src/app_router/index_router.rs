use std::ops::Deref;
use std::sync::{LazyLock, RwLock};

use axum::{
    body::Body,
    extract::State,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use leptos::{
    config::LeptosOptions,
    hydration::{AutoReload, HydrationScripts},
    prelude::*,
};

use crate::AppState;

/// Applies the stored theme and interface style before the first paint, so the
/// loading shell and the app never flash the opposite palette. Mirrors
/// `app::state::{ThemeStore, StyleStore}`.
const THEME_SCRIPT: &str = r#"
(function () {
    var dark = true;
    var style = "standard";
    try {
        style = localStorage.getItem("audify.style") === "neutral" ? "neutral" : "standard";
        var mode = localStorage.getItem("audify.theme") || "system";
        dark = mode === "dark" || (mode === "system"
            && window.matchMedia("(prefers-color-scheme: dark)").matches);
    } catch (e) {
        dark = true;
        style = "standard";
    }
    document.documentElement.classList.toggle("dark", dark);
    document.documentElement.dataset.theme = dark ? "dark" : "light";
    document.documentElement.dataset.style = style;
})();
"#;

fn shell(options: LeptosOptions) -> String {
    view! {
        <!DOCTYPE html>
        <html lang="ru">
            <head>
                <meta charset="utf-8"/>
                <meta name="viewport" content="width=device-width, initial-scale=1"/>
                <title>"Audify"</title>
                <AutoReload options=options.clone() />
                <HydrationScripts options/>
                <script inner_html=THEME_SCRIPT.to_owned()></script>
                <link rel="manifest" href="/manifest.json"/>
                <link rel="icon" href="/favicon.svg" type="image/svg+xml"/>
                <link rel="stylesheet" href="/pkg/audify.css"/>
            </head>
            <body class="bg-surface text-ink antialiased">
                <div class="flex flex-col items-center justify-center min-h-screen w-full gap-4">
                    <div class="h-10 w-10 animate-spin rounded-full border-4 border-line border-t-primary"></div>
                    <p class="text-sm text-ink-muted animate-pulse">"…"</p>
                </div>
            </body>
        </html>
    }
    .to_html()
}

static INDEX_HTML: LazyLock<RwLock<String>> = LazyLock::new(|| RwLock::new(String::new()));

/// The CSR shell. Rendered once, then served from the cache; `AutoReload` keeps the
/// dev websocket alive so `cargo leptos watch` can push refreshes. The response is
/// `no-store`: on Windows the WebView2 disk cache survives restarts, and a stale
/// shell would keep pointing at (fixed-name) stale `/pkg` assets after an update.
pub async fn index_handler(State(state): State<AppState>) -> Response {
    if let Ok(html) = INDEX_HTML.read() {
        let html = html.deref();
        if !html.is_empty() {
            return (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                Body::from(html.clone()),
            )
                .into_response();
        }
    }

    let html = shell(state.leptos_options.clone());
    if let Ok(mut cached) = INDEX_HTML.write() {
        *cached = html.clone();
    }

    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Body::from(html),
    )
        .into_response()
}
