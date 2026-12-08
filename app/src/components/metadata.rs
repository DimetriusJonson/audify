//! Metadata identification UI (plan §11): the settings section, the review
//! list/modal and the per-track identification dialog.
//!
//! Everything here talks to the `MetadataStore` (SSE + counters) and the
//! `/api/metadata/*` + `/api/tracks/:id/identification*` endpoints.

use std::sync::Arc;

use leptos::prelude::*;

use crate::api::{self, MetadataCandidate, MetadataStatus, TrackIdentification};
use crate::state::{MetadataStore, ToastStore};

/// The "?" badge shown next to a track title when identification is still
/// pending or the candidate needs review (plan §11.4).
pub fn needs_attention(status: Option<&str>) -> bool {
    matches!(status, Some("pending") | Some("review") | Some("failed"))
}

/// Human label for an identification status.
pub fn status_label(status: &str) -> &str {
    match status {
        "pending" => "В очереди",
        "running" => "Определяется",
        "done" => "Определено",
        "review" => "На проверку",
        "no_match" => "Не найдено",
        "failed" => "Ошибка",
        "skipped" => "Пропущено",
        _ => status,
    }
}

fn field_label(field: &str) -> &str {
    match field {
        "title" => "Название",
        "artist" => "Артист",
        "album" => "Альбом",
        "album_artist" => "Артист альбома",
        "year" => "Год",
        "genre" => "Жанр",
        "track_no" => "Номер трека",
        "disc_no" => "Номер диска",
        "cover" => "Обложка",
        other => other,
    }
}

// ---------------------------------------------------------------------------
// Settings section
// ---------------------------------------------------------------------------

/// The "Метаданные" section of `/settings` (plan §11.2): consent toggle, key,
/// score sliders, run buttons and the progress bar with counters.
#[component]
pub fn MetadataSection(metadata: Arc<MetadataStore>, toasts: Arc<ToastStore>) -> impl IntoView {
    // Local mirror of the raw settings map (the status DTO only carries the
    // derived booleans).
    let (settings, set_settings) = signal(Option::<std::collections::HashMap<String, String>>::None);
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
        let load = load.clone();
        wasm_bindgen_futures::spawn_local(async move {
            match api::put_settings(&values).await {
                Ok(()) => {
                    metadata.refresh_status();
                    load();
                }
                Err(e) => toasts.error(e.message()),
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
                    js_sys::Date::new_0()
                        .to_iso_string()
                        .as_string()
                        .unwrap_or_default(),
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
        let load = load.clone();
        move |key: String| {
            let (metadata, toasts) = (metadata.clone(), toasts.clone());
            set_busy.set(true);
            wasm_bindgen_futures::spawn_local(async move {
                let mut values = std::collections::HashMap::new();
                values.insert("metadata.acoustid_key".to_string(), key);
                match api::put_settings(&values).await {
                    Ok(()) => {
                        toasts.success("Ключ AcoustID сохранён");
                        metadata.refresh_status();
                        // Reload the settings map: without it the placeholder
                        // keeps «не задан» and «Очистить» stays disabled, so
                        // the key could never be replaced right away.
                        load();
                    }
                    Err(e) => toasts.error(e.message()),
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
        let load = load.clone();
        move || {
            let (metadata, toasts) = (metadata.clone(), toasts.clone());
            set_busy.set(true);
            wasm_bindgen_futures::spawn_local(async move {
                let mut values = std::collections::HashMap::new();
                values.insert("metadata.acoustid_key".to_string(), String::new());
                match api::put_settings(&values).await {
                    Ok(()) => {
                        toasts.success("Ключ AcoustID удалён");
                        metadata.refresh_status();
                        load();
                    }
                    Err(e) => toasts.error(e.message()),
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
                    Ok(()) => toasts.info("Определение метаданных отменено"),
                    Err(e) => toasts.error(e),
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
                    Ok(()) => toasts.success("Кэш провайдеров очищен"),
                    Err(e) => toasts.error(e.message()),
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
                            toasts.info("Определение метаданных запущено");
                            set_key_draft.set(String::new());
                        }
                        Err(e) => toasts.error(e),
                    }
                    set_busy.set(false);
                });
            }
        }
    });

    view! {
        <section id="metadata" class="rounded-2xl border border-line bg-surface p-5">
            <h2 class="text-lg font-semibold text-ink">"Метаданные"</h2>
            <p class="mt-1 text-sm text-ink-muted">
                "Audify определяет треки по аудиоотпечатку через AcoustID и MusicBrainz "
                "(открытые базы данных). Отправляется только отпечаток и длительность — "
                "имена файлов и путь на диск не покидают компьютер."
            </p>

            {move || match status.get() {
                None => view! { <p class="mt-4 text-sm text-ink-muted">"Загрузка…"</p> }.into_any(),
                Some(s) => view! {
                    <div class="mt-4 flex flex-col gap-4">
                        // Without a key every option except the key field
                        // itself stays unavailable.
                        <ToggleRow
                            label="Определять метаданные по отпечатку"
                            hint="Согласие на запросы к AcoustID и MusicBrainz"
                            checked=s.enabled
                            disabled=!s.key_set
                            on_toggle={
                                let set_flag = set_flag.clone();
                                move |on: bool| set_flag("metadata.enabled", on)
                            }
                        />
                        <ToggleRow
                            label="Записывать найденные теги в файлы"
                            hint="Иначе метаданные хранятся только в библиотеке"
                            checked=s.write_tags
                            disabled=!s.key_set
                            on_toggle={
                                let set_flag = set_flag.clone();
                                move |on: bool| set_flag("metadata.write_tags", on)
                            }
                        />
                        <ToggleRow
                            label="Скачивать обложки"
                            hint="Cover Art Archive; только если обложки нет"
                            checked=settings.get().and_then(|m| m.get("metadata.download_covers").cloned()).map(|v| v == "true").unwrap_or(true)
                            disabled=!s.key_set
                            on_toggle={
                                let set_flag = set_flag.clone();
                                move |on: bool| set_flag("metadata.download_covers", on)
                            }
                        />

                        <div>
                            <label class="block text-sm font-medium text-ink">"Ключ AcoustID"</label>
                            <p class="text-xs text-ink-muted">
                                "Бесплатный ключ на "+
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
                                        .unwrap_or_else(|| "не задан".to_string())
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
                                    "Сохранить"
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
                                    "Очистить"
                                </button>
                            </div>
                        </div>

                        <SliderRow
                            label="Автоприменение от"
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
                            label="Показывать на проверку от"
                            value=s.review_score
                            min=0.4
                            max=0.85
                            disabled=!s.key_set
                            on_change={
                                let set_number = set_number.clone();
                                move |v: f64| set_number("metadata.review_score", v)
                            }
                        />

                        {s.disabled_reason.as_ref().map(|reason| view! {
                            <p class="rounded-lg bg-surface-alt px-3 py-2 text-sm text-ink-muted">
                                {match reason.as_str() {
                                    "no_key" => "Нужен ключ AcoustID — получите бесплатный на acoustid.org.",
                                    "disabled" => "Определение метаданных выключено.",
                                    "no_consent" => "Нужно ваше согласие: включите определение метаданных.",
                                    _ => reason,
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
                                        "Запустить"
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
                                        "Остановить"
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
                                        "Повторить неудачные"
                                    </button>
                                    <button
                                        class="rounded-lg border border-line px-4 py-2 text-sm font-medium text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                                        on:click={
                                            let clear_cache_run = clear_cache_run.clone();
                                            move |_| clear_cache_run()
                                        }
                                    >
                                        "Очистить кэш"
                                    </button>
                                </div>
                            }.into_any()
                        }

                        <p class="text-xs text-ink-faint">
                            "Источники: "+
                            <a href="https://acoustid.org" target="_blank" class="text-accent hover:underline">"AcoustID"</a>
                            +" и "+
                            <a href="https://musicbrainz.org" target="_blank" class="text-accent hover:underline">"MusicBrainz"</a>
                            ". Ответы кэшируются на 30 дней."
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
    label: &'static str,
    hint: &'static str,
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
                <span class="block text-sm font-medium text-ink">{label}</span>
                <span class="block text-xs text-ink-muted">{hint}</span>
            </span>
        </label>
    }
}

#[component]
fn SliderRow(
    label: &'static str,
    value: f64,
    min: f64,
    max: f64,
    disabled: bool,
    on_change: impl Fn(f64) + Send + Sync + 'static,
) -> impl IntoView {
    view! {
        <div class=if disabled { "opacity-50" } else { "" }>
            <div class="flex items-center justify-between">
                <label class="text-sm font-medium text-ink">{label}</label>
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
                    if let Some(v) = event_target_value(&e).parse::<f64>().ok() {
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
    let total = status.total.max(1);
    let processed = status.done + status.no_match + status.skipped + status.failed;
    // Counters can briefly overshoot `total` (tracks re-queued into an active
    // job), so clamp instead of showing a broken bar.
    let percent =
        (processed as f64 / total as f64 * 100.0).round().clamp(0.0, 100.0) as i64;
    let active = status.status == "running";

    view! {
        <div>
            <div class="flex items-center gap-2">
                {active.then(|| view! {
                    <div class="h-4 w-4 shrink-0 animate-spin rounded-full border-2 border-line border-t-primary"></div>
                })}
                <p class="text-sm font-medium text-ink">
                    {format!("Метаданные: {processed} из {}", status.total)}
                </p>
            </div>
            <div class="mt-2 h-2 overflow-hidden rounded-full bg-surface-alt">
                <div
                    class="h-full rounded-full bg-primary transition-all"
                    style=format!("width: {percent}%")
                ></div>
            </div>
            <p class="mt-1 text-xs text-ink-muted">
                {format!(
                    "{} определено · {} на проверку · {} не найдено · {} ошибок · {} в очереди",
                    status.done, status.review, status.no_match, status.failed, status.pending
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
                                {format!(
                                    "Метаданные: {} из {} · {} на проверку",
                                    s.done + s.no_match + s.skipped + s.failed,
                                    s.total,
                                    s.review
                                )}
                            </p>
                            {last_error_line(metadata_for_closure.clone())}
                            <button
                                class="ml-auto rounded-lg border border-line px-3 py-1.5 text-sm font-medium text-ink transition-colors hover:bg-surface-alt"
                                on:click=move |_| set_review_open.set(true)
                            >
                                "Проверить"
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

/// Modal listing the `review` tracks: current values ↔ found, score, links,
/// "Применить" / "Отклонить" / "Не трогать".
#[component]
pub fn ReviewModal(
    metadata: Arc<MetadataStore>,
    toasts: Arc<ToastStore>,
    open: ReadSignal<bool>,
    on_close: Arc<dyn Fn() + Send + Sync>,
) -> impl IntoView {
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
                        <h3 class="text-base font-semibold text-ink">"Метаданные на проверку"</h3>
                        <button
                            class="text-sm font-medium text-ink-muted hover:text-ink"
                            on:click={
                                let on_close = on_close.clone();
                                move |_| { on_close(); set_rows.set(None); }
                            }
                        >
                            "Закрыть"
                        </button>
                    </div>
                    <div class="min-h-0 flex-1 overflow-y-auto px-5 py-3">
                        {move || match rows.get() {
                            None => view! { <p class="py-8 text-center text-sm text-ink-muted">"Загрузка…"</p> }.into_any(),
                            Some(list) if list.is_empty() => view! {
                                <p class="py-8 text-center text-sm text-ink-muted">"Нет треков на проверку"</p>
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
                                                let set_rows = set_rows;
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

/// One review row: current ↔ candidate, score, links and the three actions.
#[component]
fn ReviewCard(
    row: TrackIdentification,
    metadata: Arc<MetadataStore>,
    toasts: Arc<ToastStore>,
    on_done: Arc<dyn Fn()>,
) -> impl IntoView {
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
                        toasts.success("Метаданные применены");
                        metadata.changed().update(|g| *g += 1);
                        on_done();
                    }
                    Err(e) => toasts.error(e.message()),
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
                        toasts.success("Кандидат отклонён");
                        metadata.changed().update(|g| *g += 1);
                        on_done();
                    }
                    Err(e) => toasts.error(e.message()),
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
                        toasts.success("Трек заблокирован от автоматики");
                        metadata.changed().update(|g| *g += 1);
                        on_done();
                    }
                    Err(e) => toasts.error(e.message()),
                }
            });
        }
    };

    view! {
        <div class="mb-3 rounded-xl border border-line p-4">
            <div class="flex flex-wrap items-baseline gap-2">
                <p class="font-medium text-ink">
                    {row.title.clone().unwrap_or_else(|| format!("Трек #{track_id}"))}
                </p>
                {row.artist_name.clone().map(|a| view! {
                    <span class="text-sm text-ink-muted">{a}</span>
                })}
                <span class="ml-auto text-xs tabular-nums text-ink-muted">
                    {format!("совпадение {:.0}%", score * 100.0)}
                </span>
            </div>

            <div class="mt-2 grid gap-x-6 gap-y-1 text-sm sm:grid-cols-2">
                {pair("Название", row.title.clone().unwrap_or_default(), candidate.title.clone())}
                {pair("Артист", row.artist_name.clone().unwrap_or_default(), candidate.artist.clone())}
                {pair("Год", String::new(), candidate.year.map(|y| y.to_string()))}
                {pair("Жанр", String::new(), candidate.genre.clone())}
                {pair("Номер", String::new(), candidate.track_no.map(|n| n.to_string()))}
            </div>

            {row.links.recording.as_ref().map(|url| view! {
                <p class="mt-2 text-xs">
                    <a href=url.clone() target="_blank" class="text-accent hover:underline">"MusicBrainz"</a>
                </p>
            })}
            {row.tag_error.as_ref().map(|e| view! {
                <p class="mt-2 text-xs text-danger" title=e.clone()>{format!("Теги не записаны: {e}")}</p>
            })}

            <div class="mt-3 flex gap-2">
                <button
                    class="rounded-lg bg-primary px-3 py-1.5 text-sm font-medium text-primary-ink transition-colors hover:bg-primary-hover"
                    on:click=apply
                >
                    "Применить"
                </button>
                <button
                    class="rounded-lg border border-line px-3 py-1.5 text-sm font-medium text-ink transition-colors hover:bg-surface-alt"
                    on:click=reject
                >
                    "Отклонить"
                </button>
                <button
                    class="rounded-lg border border-line px-3 py-1.5 text-sm font-medium text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                    on:click=lock
                >
                    "Не трогать"
                </button>
            </div>
        </div>
    }
}

/// Current (left) ↔ found (right) pair; empty current values are placeholders.
fn pair(label: &'static str, current: String, found: Option<String>) -> AnyView {
    let found = found.unwrap_or_default();
    if found.is_empty() && current.is_empty() {
        return view! { <span></span> }.into_any();
    }
    view! {
        <div class="flex gap-2">
            <span class="w-24 shrink-0 text-ink-muted">{label}</span>
            <span class="truncate text-ink-faint line-through decoration-1">{current}</span>
            <span class="text-ink">{"→ "}{found}</span>
        </div>
    }
    .into_any()
}

// ---------------------------------------------------------------------------
// Per-track dialog (plan §11.4, "Метаданные" menu item)
// ---------------------------------------------------------------------------

/// Modal with one track's identification row: status, candidate, links and the
/// apply/reject/lock actions. Opened from the track menu.
#[component]
pub fn IdentificationDialog(
    track_id: i64,
    metadata: Arc<MetadataStore>,
    toasts: Arc<ToastStore>,
    on_close: Arc<dyn Fn() + Send + Sync>,
) -> impl IntoView {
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
                        toasts.success("Метаданные применены");
                        metadata.changed().update(|g| *g += 1);
                        if let Ok(row) = api::get_identification(track_id).await {
                            set_row.set(Some(row));
                        }
                    }
                    Err(e) => toasts.error(e.message()),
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
                        toasts.success("Кандидат отклонён");
                        metadata.changed().update(|g| *g += 1);
                        if let Ok(row) = api::get_identification(track_id).await {
                            set_row.set(Some(row));
                        }
                    }
                    Err(e) => toasts.error(e.message()),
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
                        toasts.success("Трек заблокирован от автоматики");
                        metadata.changed().update(|g| *g += 1);
                        if let Ok(row) = api::get_identification(track_id).await {
                            set_row.set(Some(row));
                        }
                    }
                    Err(e) => toasts.error(e.message()),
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
                    Ok(_) => toasts.info("Поиск метаданных запущен"),
                    Err(e) => toasts.error(e),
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
                    <h3 class="text-base font-semibold text-ink">"Метаданные"</h3>
                    <button
                        class="text-sm font-medium text-ink-muted hover:text-ink"
                        on:click={
                            let on_close = on_close.clone();
                            move |_| on_close()
                        }
                    >
                        "Закрыть"
                    </button>
                </div>

                {move || match row.get() {
                    None => view! { <p class="mt-4 text-sm text-ink-muted">"Загрузка…"</p> }.into_any(),
                    Some(row) => view! {
                        <div class="mt-3 flex flex-col gap-3">
                            <p class="text-sm">
                                <span class="text-ink-muted">"Статус: "</span>
                                <span class="font-medium text-ink">{status_label(&row.status)}</span>
                                {row.score.map(|s| view! {
                                    <span class="text-ink-muted">
                                        {format!(" · совпадение {:.0}%", s * 100.0)}
                                    </span>
                                })}
                                {row.locked.then(|| view! {
                                    <span class="text-ink-muted">" · заблокирован"</span>
                                })}
                            </p>
                            {row.candidate.as_ref().map(|c| candidate_block(c))}
                            {(!row.missing_fields.is_empty()).then(|| view! {
                                <p class="text-xs text-ink-muted">
                                    {format!("Не хватает: {}", row.missing_fields.iter().map(|f| field_label(f)).collect::<Vec<_>>().join(", "))}
                                </p>
                            })}
                            {row.links.recording.as_ref().map(|url| view! {
                                <p class="text-xs">
                                    <a href=url.clone() target="_blank" class="text-accent hover:underline">"Открыть в MusicBrainz"</a>
                                </p>
                            })}
                            {row.error.as_ref().map(|e| view! {
                                <p class="text-xs text-danger">{e.clone()}</p>
                            })}
                            {row.tag_error.as_ref().map(|e| view! {
                                <p class="text-xs text-danger" title=e.clone()>{format!("Теги не записаны: {e}")}</p>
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
                                        "Найти метаданные"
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
                                            "Применить"
                                        </button>
                                        <button
                                            class="rounded-lg border border-line px-3 py-1.5 text-sm font-medium text-ink transition-colors hover:bg-surface-alt"
                                            on:click={
                                                let reject = reject.clone();
                                                move |_| reject(())
                                            }
                                        >
                                            "Отклонить"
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
                                    {if row.locked { "Разблокировать" } else { "Не трогать" }}
                                </button>
                            </div>
                        </div>
                    }
                    .into_any(),
                }}
            </div>
        </div>
    }
}

fn candidate_block(c: &MetadataCandidate) -> AnyView {
    let rows = [
        ("Название", c.title.clone()),
        ("Артист", c.artist.clone()),
        ("Альбом", c.album.clone()),
        ("Год", c.year.map(|y| y.to_string())),
        ("Жанр", c.genre.clone()),
        ("Номер трека", c.track_no.map(|n| n.to_string())),
        ("Номер диска", c.disc_no.map(|n| n.to_string())),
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