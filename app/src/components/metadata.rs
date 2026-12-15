//! Metadata identification UI (plan §11): the settings section, the review
//! list/modal and the per-track identification dialog.
//!
//! Everything here talks to the `MetadataStore` (SSE + counters) and the
//! `/api/metadata/*` + `/api/tracks/:id/identification*` endpoints.

use std::sync::Arc;

use leptos::prelude::*;

use crate::api::{self, MetadataCandidate, MetadataStatus, TrackIdentification};
use crate::i18n::{t_string, use_i18n};
use crate::state::{MetadataStore, ToastStore};

/// The "?" badge shown next to a track title when identification is still
/// pending or the candidate needs review (plan §11.4).
pub fn needs_attention(status: Option<&str>) -> bool {
    matches!(status, Some("pending") | Some("review") | Some("failed"))
}

/// Human label for an identification status.
pub fn status_label(status: &str, i18n: leptos_i18n::I18nContext<crate::i18n::Locale>) -> String {
    match status {
        "pending" => t_string!(i18n, metadata_status_pending).to_string(),
        "running" => t_string!(i18n, metadata_status_running).to_string(),
        "done" => t_string!(i18n, metadata_status_done).to_string(),
        "review" => t_string!(i18n, metadata_status_review).to_string(),
        "no_match" => t_string!(i18n, metadata_status_no_match).to_string(),
        "failed" => t_string!(i18n, metadata_status_failed).to_string(),
        "skipped" => t_string!(i18n, metadata_status_skipped).to_string(),
        _ => status.to_string(),
    }
}

fn field_label(field: &str, i18n: leptos_i18n::I18nContext<crate::i18n::Locale>) -> String {
    match field {
        "title" => t_string!(i18n, metadata_field_title).to_string(),
        "artist" => t_string!(i18n, metadata_field_artist).to_string(),
        "album" => t_string!(i18n, metadata_field_album).to_string(),
        "album_artist" => t_string!(i18n, metadata_field_album_artist).to_string(),
        "year" => t_string!(i18n, metadata_field_year).to_string(),
        "genre" => t_string!(i18n, metadata_field_genre).to_string(),
        "track_no" => t_string!(i18n, metadata_field_track_no).to_string(),
        "disc_no" => t_string!(i18n, metadata_field_disc_no).to_string(),
        "cover" => t_string!(i18n, metadata_field_cover).to_string(),
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Settings section
// ---------------------------------------------------------------------------

/// The "Метаданные" section of `/settings` (plan §11.2): consent toggle, key,
/// score sliders, run buttons and the progress bar with counters.
#[component]
pub fn MetadataSection(metadata: Arc<MetadataStore>, toasts: Arc<ToastStore>) -> impl IntoView {
    let i18n = use_i18n();
    // Local mirror of the raw settings map (the status DTO only carries the
    // derived booleans).
    let (settings, set_settings) =
        signal(Option::<std::collections::HashMap<String, String>>::None);
    let (key_draft, set_key_draft) = signal(String::new());
    let (busy, set_busy) = signal(false);

    // Signals are `Copy`, so `load` itself is a `Copy` closure and can be
    // captured by the async blocks below without moving.
    let load = move || {
        wasm_bindgen_futures::spawn_local(async move {
            if let Ok(map) = api::get_settings().await {
                set_settings.set(Some(map));
            }
            set_key_draft.set(String::new());
        });
    };
    load();

    let status = metadata.status();

    // Clones for the long-lived closures below: `save` moves its own copies,
    // so clone the handles *before* it is defined.
    let metadata_for_save = metadata.clone();
    let toasts_for_save = toasts.clone();

    let save = move |values: std::collections::HashMap<String, String>| {
        let (metadata, toasts) = (metadata_for_save.clone(), toasts_for_save.clone());
        wasm_bindgen_futures::spawn_local(async move {
            match api::put_settings(&values).await {
                Ok(()) => {
                    metadata.refresh_status();
                    load();
                }
                Err(e) => toasts.error(e.localize(i18n)),
            }
        });
    };

    let set_flag = {
        let save = save.clone();
        move |key: &'static str, on: bool| {
            let mut values = std::collections::HashMap::new();
            values.insert(key.to_string(), if on { "true" } else { "false" }.to_string());
            // Turning identification on is the user's consent (plan §7.6).
            if key == "metadata.enabled" && on {
                values.insert(
                    "metadata.consent_at".to_string(),
                    js_sys::Date::new_0().to_iso_string().as_string().unwrap_or_default(),
                );
            }
            save(values);
        }
    };

    let set_number = {
        let save = save.clone();
        move |key: &'static str, value: f64| {
            let mut values = std::collections::HashMap::new();
            values.insert(key.to_string(), format!("{value:.2}"));
            save(values);
        }
    };

    // Key field: the server never sends the clear key back, only `***last4`.
    // Handlers live in `Arc`s: the reactive closure may only *read* its
    // environment, so every call clones the Arc out of it.
    let save_key = Arc::new({
        let (metadata, toasts) = (metadata.clone(), toasts.clone());
        move |key: String| {
            let (metadata, toasts) = (metadata.clone(), toasts.clone());
            set_busy.set(true);
            wasm_bindgen_futures::spawn_local(async move {
                let mut values = std::collections::HashMap::new();
                values.insert("metadata.acoustid_key".to_string(), key);
                match api::put_settings(&values).await {
                    Ok(()) => {
                        toasts.success(t_string!(i18n, metadata_key_saved));
                        metadata.refresh_status();
                        // Reload the settings map: without it the placeholder
                        // keeps «не задан» and «Очистить» stays disabled, so
                        // the key could never be replaced right away.
                        load();
                    }
                    Err(e) => toasts.error(e.localize(i18n)),
                }
                set_busy.set(false);
                set_key_draft.set(String::new());
            });
        }
    });

    // «Очистить»: sends an empty key — the server deletes the stored secret.
    // The clones happen *inside* the closure so it stays `Fn` (an `async move`
    // block may not move the captured handles out of the closure environment).
    let clear_key = Arc::new({
        let (metadata, toasts) = (metadata.clone(), toasts.clone());
        move || {
            let (metadata, toasts) = (metadata.clone(), toasts.clone());
            set_busy.set(true);
            wasm_bindgen_futures::spawn_local(async move {
                let mut values = std::collections::HashMap::new();
                values.insert("metadata.acoustid_key".to_string(), String::new());
                match api::put_settings(&values).await {
                    Ok(()) => {
                        toasts.success(t_string!(i18n, metadata_key_deleted));
                        metadata.refresh_status();
                        load();
                    }
                    Err(e) => toasts.error(e.localize(i18n)),
                }
                set_busy.set(false);
            });
        }
    });

    let stop_run = Arc::new({
        let (metadata, toasts) = (metadata.clone(), toasts.clone());
        move || {
            let job_id = metadata.status().get_untracked().and_then(|s| s.job).map(|j| j.id);
            let Some(job_id) = job_id else { return };
            let (metadata, toasts) = (metadata.clone(), toasts.clone());
            wasm_bindgen_futures::spawn_local(async move {
                match metadata.cancel(job_id).await {
                    Ok(()) => toasts.info(t_string!(i18n, metadata_identify_canceled)),
                    Err(e) => toasts.error(e.localize(i18n)),
                }
            });
        }
    });

    let clear_cache_run = Arc::new({
        let toasts = toasts.clone();
        move || {
            let toasts = toasts.clone();
            wasm_bindgen_futures::spawn_local(async move {
                match api::clear_metadata_cache().await {
                    Ok(()) => toasts.success(t_string!(i18n, metadata_cache_cleared)),
                    Err(e) => toasts.error(e.localize(i18n)),
                }
            });
        }
    });

    // Factory: each button gets its own click closure (the reactive closure
    // must stay `FnMut`, so one non-Copy closure cannot serve two buttons).
    let make_run = Arc::new({
        let (metadata, toasts) = (metadata.clone(), toasts.clone());
        move |force: bool, retry_no_match: bool, retry_failed: bool| {
            let (metadata, toasts) = (metadata.clone(), toasts.clone());
            move |_| {
                set_busy.set(true);
                let (metadata, toasts) = (metadata.clone(), toasts.clone());
                wasm_bindgen_futures::spawn_local(async move {
                    match metadata.run(&[], force, retry_no_match, retry_failed).await {
                        Ok(_) => {
                            toasts.info(t_string!(i18n, metadata_identify_started));
                            set_key_draft.set(String::new());
                        }
                        Err(e) => toasts.error(e.localize(i18n)),
                    }
                    set_busy.set(false);
                });
            }
        }
    });

    view! {
        <section id="metadata" class="rounded-2xl border border-line bg-surface p-5">
            <p class="text-sm text-ink-muted">
                {move || t_string!(i18n, metadata_privacy)}
            </p>

            {move || match status.get() {
                None => view! { <p class="mt-4 text-sm text-ink-muted">{move || t_string!(i18n, common_loading)}</p> }.into_any(),
                Some(s) => view! {
                    <div class="mt-4 flex flex-col gap-4">
                        // Without a key every option except the key field
                        // itself stays unavailable.
                        <ToggleRow
                            label={move || t_string!(i18n, metadata_consent_label).to_string()}
                            hint={move || t_string!(i18n, metadata_consent_hint).to_string()}
                            checked=s.enabled
                            disabled=!s.key_set
                            on_toggle={
                                let set_flag = set_flag.clone();
                                move |on: bool| set_flag("metadata.enabled", on)
                            }
                        />
                        <ToggleRow
                            label={move || t_string!(i18n, metadata_write_tags_label).to_string()}
                            hint={move || t_string!(i18n, metadata_write_tags_hint).to_string()}
                            checked=s.write_tags
                            disabled=!s.key_set
                            on_toggle={
                                let set_flag = set_flag.clone();
                                move |on: bool| set_flag("metadata.write_tags", on)
                            }
                        />
                        <ToggleRow
                            label={move || t_string!(i18n, metadata_download_covers_label).to_string()}
                            hint={move || t_string!(i18n, metadata_download_covers_hint).to_string()}
                            checked=settings.get().and_then(|m| m.get("metadata.download_covers").cloned()).map(|v| v == "true").unwrap_or(true)
                            disabled=!s.key_set
                            on_toggle={
                                let set_flag = set_flag.clone();
                                move |on: bool| set_flag("metadata.download_covers", on)
                            }
                        />

                        <div>
                            <label class="block text-sm font-medium text-ink">{move || t_string!(i18n, metadata_acoustid_key)}</label>
                            <p class="text-xs text-ink-muted">
                                {move || t_string!(i18n, metadata_free_key_prefix)}
                                <a
                                    href="https://acoustid.org/api-key"
                                    target="_blank"
                                    class="text-accent hover:underline"
                                >"acoustid.org"</a>
                            </p>
                            <div class="mt-2 flex gap-2">
                                <input
                                    type="password"
                                    class="w-64 rounded-lg border border-line bg-surface px-3 py-2 text-sm text-ink focus:outline-2 focus:outline-primary"
                                    placeholder=settings.get()
                                        .and_then(|m| m.get("metadata.acoustid_key").cloned())
                                                                            .unwrap_or_else(|| t_string!(i18n, metadata_key_not_set).to_string())
                                    prop:value=move || key_draft.get()
                                    on:input=move |e| set_key_draft.set(event_target_value(&e))
                                />
                                <button
                                    class="rounded-lg border border-line px-3 py-2 text-sm font-medium text-ink transition-colors hover:bg-surface-alt disabled:opacity-50"
                                    disabled=move || key_draft.get().trim().is_empty() || busy.get()
                                    on:click={
                                        let save_key = save_key.clone();
                                        move |_| {
                                            let key = key_draft.get_untracked().trim().to_string();
                                            if key.is_empty() || key.starts_with("***") {
                                                return;
                                            }
                                            save_key(key);
                                        }
                                    }
                                >
                                    {move || t_string!(i18n, common_save)}
                                </button>
                                <button
                                    class="rounded-lg border border-line px-3 py-2 text-sm font-medium text-ink transition-colors hover:bg-surface-alt disabled:opacity-50"
                                    disabled=move || {
                                        settings.get()
                                            .and_then(|m| m.get("metadata.acoustid_key").cloned())
                                            .is_none()
                                            || busy.get()
                                    }
                                    on:click={
                                        let clear_key = clear_key.clone();
                                        move |_| clear_key()
                                    }
                                >
                                    {move || t_string!(i18n, common_clear)}
                                </button>
                            </div>
                        </div>

                        <SliderRow
                            label={move || t_string!(i18n, metadata_auto_apply_from).to_string()}
                            value=s.auto_apply_score
                            min=0.5
                            max=0.95
                            disabled=!s.key_set
                            on_change={
                                let set_number = set_number.clone();
                                move |v: f64| set_number("metadata.auto_apply_score", v)
                            }
                        />
                        <SliderRow
                            label={move || t_string!(i18n, metadata_review_from).to_string()}
                            value=s.review_score
                            min=0.4
                            max=0.85
                            disabled=!s.key_set
                            on_change={
                                let set_number = set_number.clone();
                                move |v: f64| set_number("metadata.review_score", v)
                            }
                        />

                        {s.disabled_reason.clone().map(|reason| view! {
                            <p class="rounded-lg bg-surface-alt px-3 py-2 text-sm text-ink-muted">
                                    {move || match reason.as_str() {
                                        "no_key" => t_string!(i18n, metadata_need_key).to_string(),
                                        "disabled" => t_string!(i18n, metadata_disabled).to_string(),
                                        "no_consent" => t_string!(i18n, metadata_need_consent).to_string(),
                                        _ => reason.to_string(),
                                    }}
                            </p>
                        })}

                        // Progress bar + counters (same shape as the analysis panel).
                        <MetadataProgress status=s.clone() />

                        {
                            // Pre-cloned per closure: `move` closures each take
                            // their own `Rc` copy of the status string.
                            let status_str = std::sync::Arc::new(s.status.clone());
                            let no_key = !s.key_set;
                            view! {
                                <div class="flex flex-wrap gap-2">
                                    <button
                                        class="rounded-lg bg-primary px-4 py-2 text-sm font-medium text-primary-ink transition-colors hover:bg-primary-hover disabled:opacity-50"
                                        disabled={
                                            let status_str = status_str.clone();
                                            move || busy.get() || *status_str == "running" || no_key
                                        }
                                        on:click={
                                            let make_run = make_run.clone();
                                            move |_| make_run(false, false, false)(())
                                        }
                                    >
                                        {move || t_string!(i18n, common_start)}
                                    </button>
                                    <button
                                        class="rounded-lg border border-line px-4 py-2 text-sm font-medium text-ink transition-colors hover:bg-surface-alt disabled:opacity-50"
                                        disabled={
                                            let status_str = status_str.clone();
                                            move || *status_str != "running"
                                        }
                                        on:click={
                                            let stop_run = stop_run.clone();
                                            move |_| stop_run()
                                        }
                                    >
                                        {move || t_string!(i18n, common_stop)}
                                    </button>
                                    <button
                                        class="rounded-lg border border-line px-4 py-2 text-sm font-medium text-ink transition-colors hover:bg-surface-alt disabled:opacity-50"
                                        disabled={
                                            let status_str = status_str.clone();
                                            move || busy.get() || *status_str == "running" || no_key
                                        }
                                        on:click={
                                            let make_run = make_run.clone();
                                            move |_| make_run(false, false, true)(())
                                        }
                                    >
                                        {move || t_string!(i18n, metadata_retry_failed)}
                                    </button>
                                    <button
                                        class="rounded-lg border border-line px-4 py-2 text-sm font-medium text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                                        on:click={
                                            let clear_cache_run = clear_cache_run.clone();
                                            move |_| clear_cache_run()
                                        }
                                    >
                                        {move || t_string!(i18n, metadata_clear_cache)}
                                    </button>
                                </div>
                            }.into_any()
                        }

                        <p class="text-xs text-ink-faint">
                            {move || t_string!(i18n, metadata_sources_prefix)}
                            <a href="https://acoustid.org" target="_blank" class="text-accent hover:underline">"AcoustID"</a>
                            {move || t_string!(i18n, metadata_sources_and)}
                            <a href="https://coverartarchive.org" target="_blank" class="text-accent hover:underline">"Cover Art Archive"</a>
                            {move || t_string!(i18n, metadata_sources_suffix)}
                        </p>
                    </div>
                }
                .into_any(),
            }}
        </section>
    }
}

#[component]
fn ToggleRow(
    label: impl Fn() -> String + Copy + Send + Sync + 'static,
    hint: impl Fn() -> String + Copy + Send + Sync + 'static,
    checked: bool,
    disabled: bool,
    on_toggle: impl Fn(bool) + Send + Sync + 'static,
) -> impl IntoView {
    view! {
        <label class=if disabled {
            "flex cursor-not-allowed items-start gap-3 opacity-50"
        } else {
            "flex cursor-pointer items-start gap-3"
        }>
            <input
                type="checkbox"
                class="mt-0.5 h-4 w-4 accent-primary"
                prop:checked=checked
                disabled=disabled
                on:change=move |e| on_toggle(event_target_checked(&e))
            />
            <span>
                <span class="block text-sm font-medium text-ink">{move || label()}</span>
                <span class="block text-xs text-ink-muted">{move || hint()}</span>
            </span>
        </label>
    }
}

#[component]
fn SliderRow(
    label: impl Fn() -> String + Copy + Send + Sync + 'static,
    value: f64,
    min: f64,
    max: f64,
    disabled: bool,
    on_change: impl Fn(f64) + Send + Sync + 'static,
) -> impl IntoView {
    view! {
        <div class=if disabled { "opacity-50" } else { "" }>
            <div class="flex items-center justify-between">
                    <label class="text-sm font-medium text-ink">{move || label()}</label>
                <span class="text-sm tabular-nums text-ink-muted">{format!("{value:.2}")}</span>
            </div>
            <input
                type="range"
                class="mt-1 w-full accent-primary"
                prop:min=min
                prop:max=max
                prop:step=0.05
                prop:value=value
                disabled=disabled
                on:input=move |e| {
                    if let Ok(v) = event_target_value(&e).parse::<f64>() {
                        on_change(v);
                    }
                }
            />
        </div>
    }
}

/// Progress bar + counters for the library-wide identification state.
#[component]
pub fn MetadataProgress(status: MetadataStatus) -> impl IntoView {
    let i18n = use_i18n();
    let total = status.total.max(1);
    let processed = status.done + status.no_match + status.skipped + status.failed;
    // Counters can briefly overshoot `total` (tracks re-queued into an active
    // job), so clamp instead of showing a broken bar.
    let percent = (processed as f64 / total as f64 * 100.0).round().clamp(0.0, 100.0) as i64;
    let active = status.status == "running";

    view! {
        <div>
            <div class="flex items-center gap-2">
                {active.then(|| view! {
                    <div class="h-4 w-4 shrink-0 animate-spin rounded-full border-2 border-line border-t-primary"></div>
                })}
                <p class="text-sm font-medium text-ink">
                    {move || t_string!(i18n, metadata_progress, done = processed, total = status.total)}
                </p>
            </div>
            <div class="mt-2 h-2 overflow-hidden rounded-full bg-surface-alt">
                <div
                    class="h-full rounded-full bg-primary transition-all"
                    style=format!("width: {percent}%")
                ></div>
            </div>
            <p class="mt-1 text-xs text-ink-muted">
                {move || t_string!(
                    i18n,
                    metadata_counters,
                    done = status.done,
                    review = status.review,
                    not_found = status.no_match,
                    failed = status.failed,
                    queued = status.pending
                )}
            </p>
        </div>
    }
}

// ---------------------------------------------------------------------------
// Review list / modal (plan §11.3)
// ---------------------------------------------------------------------------

/// The compact `/tracks` banner: counters + "Проверить" opening the review modal.
#[component]
pub fn MetadataBanner(metadata: Arc<MetadataStore>, toasts: Arc<ToastStore>) -> impl IntoView {
    let i18n = use_i18n();
    let (review_open, set_review_open) = signal(false);
    let status = metadata.status();
    // Resync the banner whenever a job settles or an identification changes.
    let changed = metadata.changed();
    // The reactive closure below moves its own copy of the store handle.
    let metadata_for_closure = metadata.clone();

    view! {
        <div class="mb-4 rounded-xl border border-line bg-surface px-4 py-3">
            {move || {
                let _ = changed.get();
                match status.get() {
                    None => Option::<AnyView>::None,
                    Some(s) if s.pending + s.review + s.failed == 0 => Option::<AnyView>::None,
                    Some(s) => Some(view! {
                        <div class="flex flex-wrap items-center gap-3">
                            <p class="text-sm text-ink">
                                {t_string!(
                                    i18n,
                                    metadata_banner,
                                    done = s.done + s.no_match + s.skipped + s.failed,
                                    total = s.total,
                                    review = s.review
                                )}
                            </p>
                            {last_error_line(metadata_for_closure.clone())}
                            <button
                                class="ml-auto rounded-lg border border-line px-3 py-1.5 text-sm font-medium text-ink transition-colors hover:bg-surface-alt"
                                on:click=move |_| set_review_open.set(true)
                            >
                                {t_string!(i18n, common_review)}
                            </button>
                        </div>
                    }
                    .into_any())
                }
            }}
            <ReviewModal
                metadata=metadata.clone()
                toasts=toasts.clone()
                open=review_open
                on_close=Arc::new(move || set_review_open.set(false))
            />
        </div>
    }
}

fn last_error_line(metadata: Arc<MetadataStore>) -> AnyView {
    let last_error = metadata.last_error();
    view! {
        {move || last_error.get().map(|e| view! {
            <p class="text-xs text-danger">{e}</p>
        })}
    }
    .into_any()
}

/// Modal listing the `review` tracks: current values ↔ found, score,
/// "Применить" / "Отклонить" / "Не трогать".
#[component]
pub fn ReviewModal(
    metadata: Arc<MetadataStore>,
    toasts: Arc<ToastStore>,
    open: ReadSignal<bool>,
    on_close: Arc<dyn Fn() + Send + Sync>,
) -> impl IntoView {
    let i18n = use_i18n();
    let (rows, set_rows) = signal(Option::<Vec<TrackIdentification>>::None);
    let changed = metadata.changed();

    // (Re)load whenever the modal opens or the identification state changes.
    Effect::new(move |_| {
        if !open.get() {
            return;
        }
        let _ = changed.get();
        wasm_bindgen_futures::spawn_local(async move {
            if let Ok(list) = api::metadata_review().await {
                set_rows.set(Some(list));
            }
        });
    });

    view! {
        {move || {
            // Per-call clones so the inner `move` closures never consume the
            // outer environment (the reactive closure must stay `FnMut`).
            // Reading the locale re-renders the modal on locale switch.
            let _ = i18n.get_locale();
            let (metadata, toasts, on_close) = (metadata.clone(), toasts.clone(), on_close.clone());
            open.get().then(move || view! {
            <div
                class="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4"
                on:click={
                    let on_close = on_close.clone();
                    move |_| { on_close(); set_rows.set(None); }
                }
            >
                <div
                    class="fade-in flex max-h-[85vh] w-full max-w-3xl flex-col overflow-hidden rounded-2xl border border-line bg-surface shadow-panel"
                    on:click=move |e| e.stop_propagation()
                >
                    <div class="flex items-center justify-between border-b border-line px-5 py-3">
                        <h3 class="text-base font-semibold text-ink">{t_string!(i18n, metadata_review_title)}</h3>
                        <button
                            class="text-sm font-medium text-ink-muted hover:text-ink"
                            on:click={
                                let on_close = on_close.clone();
                                move |_| { on_close(); set_rows.set(None); }
                            }
                        >
                            {t_string!(i18n, common_close)}
                        </button>
                    </div>
                    <div class="min-h-0 flex-1 overflow-y-auto px-5 py-3">
                        {move || match rows.get() {
                            None => view! { <p class="py-8 text-center text-sm text-ink-muted">{t_string!(i18n, common_loading)}</p> }.into_any(),
                            Some(list) if list.is_empty() => view! {
                                <p class="py-8 text-center text-sm text-ink-muted">{t_string!(i18n, metadata_no_review_tracks)}</p>
                            }
                            .into_any(),
                            Some(list) => view! {
                                {list.into_iter().map(|row| {
                                    let metadata = metadata.clone();
                                    let toasts = toasts.clone();
                                    view! {
                                        <ReviewCard
                                            row=row
                                            metadata=metadata
                                            toasts=toasts
                                            on_done={
                                                Arc::new(move || {
                                                    // Reload the remaining review rows.
                                                    wasm_bindgen_futures::spawn_local(async move {
                                                        if let Ok(list) = api::metadata_review().await {
                                                            set_rows.set(Some(list));
                                                        }
                                                    });
                                                }) as Arc<dyn Fn() + Send + Sync>
                                            }
                                        />
                                    }
                                })
                                .collect_view()}
                            }
                            .into_any(),
                        }}
                    </div>
                </div>
            </div>
            })
        }}
    }
}

/// One review row: current ↔ candidate, score and the three actions.
#[component]
fn ReviewCard(
    row: TrackIdentification,
    metadata: Arc<MetadataStore>,
    toasts: Arc<ToastStore>,
    on_done: Arc<dyn Fn()>,
) -> impl IntoView {
    let i18n = use_i18n();
    let track_id = row.track_id;
    let candidate = row.candidate.clone().unwrap_or_default();
    let score = row.score.unwrap_or_default();

    let apply = {
        let (metadata, toasts, on_done) = (metadata.clone(), toasts.clone(), on_done.clone());
        move |_| {
            let (metadata, toasts) = (metadata.clone(), toasts.clone());
            let on_done = on_done.clone();
            wasm_bindgen_futures::spawn_local(async move {
                match api::apply_identification(track_id, &[]).await {
                    Ok(()) => {
                        toasts.success(t_string!(i18n, metadata_applied));
                        metadata.changed().update(|g| *g += 1);
                        on_done();
                    }
                    Err(e) => toasts.error(e.localize(i18n)),
                }
            });
        }
    };
    let reject = {
        let (metadata, toasts, on_done) = (metadata.clone(), toasts.clone(), on_done.clone());
        move |_| {
            let (metadata, toasts) = (metadata.clone(), toasts.clone());
            let on_done = on_done.clone();
            wasm_bindgen_futures::spawn_local(async move {
                match api::reject_identification(track_id).await {
                    Ok(()) => {
                        toasts.success(t_string!(i18n, metadata_candidate_rejected));
                        metadata.changed().update(|g| *g += 1);
                        on_done();
                    }
                    Err(e) => toasts.error(e.localize(i18n)),
                }
            });
        }
    };
    let lock = {
        let (metadata, toasts, on_done) = (metadata.clone(), toasts.clone(), on_done.clone());
        move |_| {
            let (metadata, toasts) = (metadata.clone(), toasts.clone());
            let on_done = on_done.clone();
            wasm_bindgen_futures::spawn_local(async move {
                match api::lock_identification(track_id, true).await {
                    Ok(()) => {
                        toasts.success(t_string!(i18n, metadata_track_locked));
                        metadata.changed().update(|g| *g += 1);
                        on_done();
                    }
                    Err(e) => toasts.error(e.localize(i18n)),
                }
            });
        }
    };

    view! {
        <div class="mb-3 rounded-xl border border-line p-4">
            <div class="flex flex-wrap items-baseline gap-2">
                <p class="font-medium text-ink">
                    {
                        let row_title = row.title.clone();
                        move || row_title.clone().unwrap_or_else(|| t_string!(i18n, metadata_track_no, id = track_id).to_string())
                    }
                </p>
                {row.artist_name.clone().map(|a| view! {
                    <span class="text-sm text-ink-muted">{a}</span>
                })}
                <span class="ml-auto text-xs tabular-nums text-ink-muted">
                    {move || t_string!(i18n, metadata_match_pct, score = (score * 100.0).round() as i64).to_string()}
                </span>
            </div>

            <div class="mt-2 grid gap-x-6 gap-y-1 text-sm sm:grid-cols-2">
                {pair(move || t_string!(i18n, metadata_field_title).to_string(), row.title.clone().unwrap_or_default(), candidate.title.clone())}
                {pair(move || t_string!(i18n, metadata_field_artist).to_string(), row.artist_name.clone().unwrap_or_default(), candidate.artist.clone())}
                {pair(move || t_string!(i18n, metadata_field_year).to_string(), String::new(), candidate.year.map(|y| y.to_string()))}
                {pair(move || t_string!(i18n, metadata_field_genre).to_string(), String::new(), candidate.genre.clone())}
                {pair(move || t_string!(i18n, metadata_field_track_no).to_string(), String::new(), candidate.track_no.map(|n| n.to_string()))}
            </div>

            {row.tag_error.clone().map(|e| {
                // Clone the title up front: the view macro evaluates children
                // (which move `e` into the closure) before attributes.
                let title = e.clone();
                view! {
                    <p class="mt-2 text-xs text-danger" title=title>{move || t_string!(i18n, metadata_tags_not_written, error = e.clone()).to_string()}</p>
                }
            })}

            <div class="mt-3 flex gap-2">
                <button
                    class="rounded-lg bg-primary px-3 py-1.5 text-sm font-medium text-primary-ink transition-colors hover:bg-primary-hover"
                    on:click=apply
                >
                    {move || t_string!(i18n, common_apply).to_string()}
                </button>
                <button
                    class="rounded-lg border border-line px-3 py-1.5 text-sm font-medium text-ink transition-colors hover:bg-surface-alt"
                    on:click=reject
                >
                    {move || t_string!(i18n, common_reject).to_string()}
                </button>
                <button
                    class="rounded-lg border border-line px-3 py-1.5 text-sm font-medium text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                    on:click=lock
                >
                    {move || t_string!(i18n, common_leave).to_string()}
                </button>
            </div>
        </div>
    }
}

/// Current ↔ found pair; empty current values are placeholders. The label is
/// lazy so it re-renders on locale switch.
fn pair(label: impl Fn() -> String + Send + Sync + 'static, current: String, found: Option<String>) -> AnyView {
    let found = found.unwrap_or_default();
    if found.is_empty() && current.is_empty() {
        return view! { <span></span> }.into_any();
    }
    view! {
        <div class="flex gap-2">
            <span class="w-24 shrink-0 text-ink-muted">{move || label()}</span>
            <span class="truncate text-ink-faint line-through decoration-1">{current}</span>
            <span class="text-ink">{"→ "}{found}</span>
        </div>
    }
    .into_any()
}

// ---------------------------------------------------------------------------
// Per-track dialog (plan §11.4, "Метаданные" menu item)
// ---------------------------------------------------------------------------

/// Modal with one track's identification row: status, candidate and the
/// apply/reject/lock actions. Opened from the track menu.
#[component]
pub fn IdentificationDialog(
    track_id: i64,
    metadata: Arc<MetadataStore>,
    toasts: Arc<ToastStore>,
    on_close: Arc<dyn Fn() + Send + Sync>,
) -> impl IntoView {
    let i18n = use_i18n();
    let (row, set_row) = signal(Option::<TrackIdentification>::None);

    Effect::new(move |_| {
        let set_row = set_row;
        wasm_bindgen_futures::spawn_local(async move {
            if let Ok(row) = api::get_identification(track_id).await {
                set_row.set(Some(row));
            }
        });
    });

    let apply = Arc::new({
        let (metadata, toasts) = (metadata.clone(), toasts.clone());
        move |_| {
            let (metadata, toasts) = (metadata.clone(), toasts.clone());
            let set_row = set_row;
            wasm_bindgen_futures::spawn_local(async move {
                match api::apply_identification(track_id, &[]).await {
                    Ok(()) => {
                        toasts.success(t_string!(i18n, metadata_applied));
                        metadata.changed().update(|g| *g += 1);
                        if let Ok(row) = api::get_identification(track_id).await {
                            set_row.set(Some(row));
                        }
                    }
                    Err(e) => toasts.error(e.localize(i18n)),
                }
            });
        }
    });
    let reject = Arc::new({
        let (metadata, toasts) = (metadata.clone(), toasts.clone());
        move |_| {
            let (metadata, toasts) = (metadata.clone(), toasts.clone());
            let set_row = set_row;
            wasm_bindgen_futures::spawn_local(async move {
                match api::reject_identification(track_id).await {
                    Ok(()) => {
                        toasts.success(t_string!(i18n, metadata_candidate_rejected));
                        metadata.changed().update(|g| *g += 1);
                        if let Ok(row) = api::get_identification(track_id).await {
                            set_row.set(Some(row));
                        }
                    }
                    Err(e) => toasts.error(e.localize(i18n)),
                }
            });
        }
    });
    let lock = Arc::new({
        let (metadata, toasts) = (metadata.clone(), toasts.clone());
        move |_| {
            let (metadata, toasts) = (metadata.clone(), toasts.clone());
            let set_row = set_row;
            wasm_bindgen_futures::spawn_local(async move {
                match api::lock_identification(track_id, true).await {
                    Ok(()) => {
                        toasts.success(t_string!(i18n, metadata_track_locked));
                        metadata.changed().update(|g| *g += 1);
                        if let Ok(row) = api::get_identification(track_id).await {
                            set_row.set(Some(row));
                        }
                    }
                    Err(e) => toasts.error(e.localize(i18n)),
                }
            });
        }
    });
    let run_now = Arc::new({
        let metadata = metadata.clone();
        let toasts = toasts.clone();
        move |_| {
            let metadata = metadata.clone();
            let toasts = toasts.clone();
            wasm_bindgen_futures::spawn_local(async move {
                match metadata.run(&[track_id], false, false, false).await {
                    Ok(_) => toasts.info(t_string!(i18n, metadata_search_started)),
                    Err(e) => toasts.error(e.localize(i18n)),
                }
            });
        }
    });

    view! {
        <div
            class="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4"
            on:click={
                let on_close = on_close.clone();
                move |_| on_close()
            }
        >
            <div
                class="fade-in w-full max-w-lg rounded-2xl border border-line bg-surface p-5 shadow-panel"
                on:click=move |e| e.stop_propagation()
            >
                <div class="flex items-center justify-between">
                    <h3 class="text-base font-semibold text-ink">{move || t_string!(i18n, metadata_heading).to_string()}</h3>
                    <button
                        class="text-sm font-medium text-ink-muted hover:text-ink"
                        on:click={
                            let on_close = on_close.clone();
                            move |_| on_close()
                        }
                    >
                        {move || t_string!(i18n, common_close).to_string()}
                    </button>
                </div>

                {move || {
                    // Re-render on locale switch so all labels below re-translate.
                    let _ = i18n.get_locale();
                    match row.get() {
                    None => view! { <p class="mt-4 text-sm text-ink-muted">{t_string!(i18n, common_loading)}</p> }.into_any(),
                    Some(row) => view! {
                        <div class="mt-3 flex flex-col gap-3">
                            <p class="text-sm">
                                <span class="text-ink-muted">{t_string!(i18n, metadata_status_prefix)}</span>
                                <span class="font-medium text-ink">{status_label(&row.status, i18n)}</span>
                                {row.score.map(|s| view! {
                                    <span class="text-ink-muted">
                                        {t_string!(i18n, metadata_match_pct, score = (s * 100.0).round() as i64)}
                                    </span>
                                })}
                                {row.locked.then(|| view! {
                                    <span class="text-ink-muted">{t_string!(i18n, metadata_locked_note)}</span>
                                })}
                            </p>
                            {row.candidate.as_ref().map(|c| candidate_block(c, i18n))}
                            {(!row.missing_fields.is_empty()).then(|| view! {
                                <p class="text-xs text-ink-muted">
                                    {t_string!(i18n, metadata_missing_fields, fields = row.missing_fields.iter().map(|f| field_label(f, i18n)).collect::<Vec<_>>().join(", "))}
                                </p>
                            })}
                            {row.error.as_ref().map(|e| view! {
                                <p class="text-xs text-danger">{e.clone()}</p>
                            })}
                            {row.tag_error.as_ref().map(|e| view! {
                                <p class="text-xs text-danger" title=e.clone()>{t_string!(i18n, metadata_tags_not_written, error = e)}</p>
                            })}
                            <div class="flex flex-wrap gap-2">
                                {(!matches!(row.status.as_str(), "done") && !row.locked).then(|| view! {
                                    <button
                                        class="rounded-lg bg-primary px-3 py-1.5 text-sm font-medium text-primary-ink transition-colors hover:bg-primary-hover"
                                        on:click={
                                            let run_now = run_now.clone();
                                            move |_| run_now(())
                                        }
                                    >
                                        {t_string!(i18n, common_find_metadata)}
                                    </button>
                                })}
                                {(row.candidate.is_some() && !row.locked && row.status != "running").then(|| view! {
                                    <>
                                        <button
                                            class="rounded-lg border border-line px-3 py-1.5 text-sm font-medium text-ink transition-colors hover:bg-surface-alt"
                                            on:click={
                                                let apply = apply.clone();
                                                move |_| apply(())
                                            }
                                        >
                                            {t_string!(i18n, common_apply)}
                                        </button>
                                        <button
                                            class="rounded-lg border border-line px-3 py-1.5 text-sm font-medium text-ink transition-colors hover:bg-surface-alt"
                                            on:click={
                                                let reject = reject.clone();
                                                move |_| reject(())
                                            }
                                        >
                                            {t_string!(i18n, common_reject)}
                                        </button>
                                    </>
                                })}
                                <button
                                    class="rounded-lg border border-line px-3 py-1.5 text-sm font-medium text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                                    on:click={
                                        let lock = lock.clone();
                                        move |_| lock(())
                                    }
                                >
                                    {if row.locked { t_string!(i18n, metadata_unlock) } else { t_string!(i18n, common_leave) }}
                                </button>
                            </div>
                        </div>
                    }
                    .into_any(),
                    }
                }}
            </div>
        </div>
    }
}

fn candidate_block(c: &MetadataCandidate, i18n: leptos_i18n::I18nContext<crate::i18n::Locale>) -> AnyView {
    let rows = [
        (t_string!(i18n, metadata_field_title), c.title.clone()),
        (t_string!(i18n, metadata_field_artist), c.artist.clone()),
        (t_string!(i18n, metadata_field_album), c.album.clone()),
        (t_string!(i18n, metadata_field_year), c.year.map(|y| y.to_string())),
        (t_string!(i18n, metadata_field_genre), c.genre.clone()),
        (t_string!(i18n, metadata_field_track_no), c.track_no.map(|n| n.to_string())),
        (t_string!(i18n, metadata_field_disc_no), c.disc_no.map(|n| n.to_string())),
    ];
    view! {
        <div class="rounded-xl bg-surface-alt p-3 text-sm">
            {rows.into_iter()
                .filter(|(_, v)| v.is_some())
                .map(|(label, value)| view! {
                    <div class="flex gap-2">
                        <span class="w-28 shrink-0 text-ink-muted">{label}</span>
                        <span class="text-ink">{value.unwrap_or_default()}</span>
                    </div>
                })
                .collect_view()}
        </div>
    }
    .into_any()
}
