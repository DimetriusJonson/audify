//! UI папки библиотеки (план §8): секция настроек, диалог подтверждения
//! переноса, карточка прогресса и баннер недоступной библиотеки.
//!
//! Реактивные замыкания держат только сигналы; все обработчики работают с
//! заранее подготовленными клонами `Arc`, поэтому реактивные замыкания
//! остаются `Fn` и переживают перерисовывание (как в `update_banner.rs`).

use std::sync::Arc;

use leptos::prelude::*;

use crate::state::{LibraryStore, ToastStore};

/// Человекочитаемый размер (§8.1).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["Б", "КБ", "МБ", "ГБ", "ТБ"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} Б") } else { format!("{value:.1} {}", UNITS[unit]) }
}

/// Подпись фазы задания (§8.3).
fn phase_label(phase: &str) -> &'static str {
    match phase {
        "queued" | "preparing" => "Подготовка…",
        "copying" => "Копирование…",
        "verifying" => "Проверка…",
        "switching" => "Переключение…",
        "cleanup" => "Очистка…",
        "done" => "Перенос завершён",
        "failed" => "Перенос не удался",
        "canceled" => "Перенос отменён",
        _ => "Перенос…",
    }
}

/// Native-диалог выбора папки; `None` — отмена или не-desktop.
async fn pick_folder() -> Option<String> {
    crate::components::import::pick_folder_dialog().await
}

/// «Подключить существующую» — выбрать папку и подключить её без копирования (§6.9).
fn attach_existing(library: Arc<LibraryStore>, toasts: Arc<ToastStore>) {
    wasm_bindgen_futures::spawn_local(async move {
        let Some(path) = pick_folder().await else {
            return;
        };
        match library.attach(&path, false).await {
            Ok(_) => toasts.info("Библиотека подключена"),
            Err(err) => toasts.error(err),
        }
    });
}

// ---------------------------------------------------------------------------
// Секция «Папка библиотеки» в настройках (§8.1)
// ---------------------------------------------------------------------------

#[component]
pub fn LibrarySettingsSection(
    library: Arc<LibraryStore>,
    toasts: Arc<ToastStore>,
) -> impl IntoView {
    let status = library.status();

    // Диалог подтверждения переноса (§8.2): цель и опции.
    let (move_target, set_move_target) = signal(Option::<String>::None);
    let (delete_source, set_delete_source) = signal(true);
    let (verify_hashes, set_verify_hashes) = signal(false);

    // Отдельный клон Arc на каждое реактивное замыкание: если бы оба брали
    // один и тот же `Arc`, первое замыкание переместило бы его (E0382).
    let library_for_folder = library.clone();
    let toasts_for_folder = toasts.clone();
    let library_for_dialog = library.clone();
    let toasts_for_dialog = toasts.clone();

    // Блок «Изменить папку… / Подключить / Вернуть по умолчанию» + статистика.
    let folder = move || {
        let Some(s) = status.get() else {
            return view! { <p class="text-sm text-ink-muted">"Загрузка…"</p> }.into_any();
        };

        let attach1 = {
            let (library, toasts) = (library_for_folder.clone(), toasts_for_folder.clone());
            move |_| attach_existing(library.clone(), toasts.clone())
        };
        let retry = {
            let library = library_for_folder.clone();
            move |_| library.refresh()
        };
        let choose = {
            let set_move_target = set_move_target;
            move |_| {
                let set_move_target = set_move_target;
                wasm_bindgen_futures::spawn_local(async move {
                    if let Some(path) = pick_folder().await {
                        set_move_target.set(Some(path));
                    }
                });
            }
        };
        let attach = {
            let (library, toasts) = (library_for_folder.clone(), toasts_for_folder.clone());
            move |_| attach_existing(library.clone(), toasts.clone())
        };
        let restore = {
            let (library, toasts) = (library_for_folder.clone(), toasts_for_folder.clone());
            move |_| {
                let (library, toasts) = (library.clone(), toasts.clone());
                wasm_bindgen_futures::spawn_local(async move {
                    if let Err(err) = library.start_default_move(true, false).await {
                        toasts.error(err);
                    }
                });
            }
        };

        view! {
            <>
                <p class="break-all font-mono text-xs text-ink-muted" title=s.current.clone()>
                    {s.current.clone()}
                </p>
                {s.is_default.then(|| view! {
                    <span class="w-fit rounded-full bg-surface-alt px-2 py-0.5 text-xs text-ink-muted">
                        "По умолчанию"
                    </span>
                })}
                <p class="text-sm text-ink-muted">
                    {format!(
                        "Треков: {} · Занято: {} · Свободно на диске: {}",
                        s.track_count,
                        format_bytes(s.total_bytes),
                        format_bytes(s.free_bytes)
                    )}
                </p>

                {(!s.available).then(|| view! {
                    <div class="rounded-xl border border-danger/40 bg-danger/10 p-3">
                        <p class="text-sm font-medium text-danger">"Папка библиотеки недоступна"</p>
                        <p class="mt-1 text-xs text-ink-muted">
                            {s.problem.clone().unwrap_or_else(|| "Нет доступа к каталогу".to_string())}
                        </p>
                        <div class="mt-2 flex gap-2">
                            <button
                                class="rounded-lg bg-primary px-3 py-1.5 text-sm font-medium text-primary-ink transition-colors hover:bg-primary-hover"
                                on:click=attach1
                            >
                                "Подключить существующую"
                            </button>
                            <button
                                class="rounded-lg border border-line px-3 py-1.5 text-sm font-medium text-ink hover:bg-surface-alt"
                                on:click=retry
                            >
                                "Повторить"
                            </button>
                        </div>
                    </div>
                })}

                <div class="flex flex-wrap gap-2">
                    <button
                        class="rounded-lg bg-primary px-3 py-2 text-sm font-medium text-primary-ink transition-colors hover:bg-primary-hover"
                        on:click=choose
                    >
                        "Изменить папку…"
                    </button>
                    <button
                        class="rounded-lg border border-line px-3 py-2 text-sm font-medium text-ink transition-colors hover:bg-surface-alt"
                        on:click=attach
                    >
                        "Подключить существующую"
                    </button>
                    {(!s.is_default).then(|| view! {
                        <button
                            class="rounded-lg border border-line px-3 py-2 text-sm font-medium text-ink transition-colors hover:bg-surface-alt"
                            on:click=restore
                        >
                            "Вернуть по умолчанию"
                        </button>
                    })}
                </div>
            </>
        }
        .into_any()
    };

    // Диалог подтверждения переноса (§8.2).
    let confirm = move || {
        let Some(target) = move_target.get() else {
            return ().into_any();
        };

        // Кнопка «Перенести» держит свой клон Arc и свой клон цели.
        let move_btn = {
            let (library, toasts) = (library_for_dialog.clone(), toasts_for_dialog.clone());
            let target = target.clone();
            move |_| {
                set_move_target.set(None);
                let (library, toasts) = (library.clone(), toasts.clone());
                let target = target.clone();
                let (delete, verify) = (delete_source.get(), verify_hashes.get());
                wasm_bindgen_futures::spawn_local(async move {
                    // Пауза перед переносом: аудио не должно держать файлы (§8.2).
                    crate::app::stores().player.pause();
                    if let Err(err) = library.start_move(&target, delete, verify).await {
                        toasts.error(err);
                    }
                });
            }
        };

        view! {
            <div
                class="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4"
                on:click=move |_| set_move_target.set(None)
            >
                <div
                    class="w-full max-w-md rounded-2xl border border-line bg-surface p-5 shadow-panel"
                    on:click=move |e| e.stop_propagation()
                >
                    <h3 class="text-base font-semibold text-ink">"Перенос библиотеки"</h3>
                    <div class="mt-3 flex flex-col gap-2 text-sm text-ink">
                        {status.get().map(|s| view! {
                            <p class="break-all font-mono text-xs text-ink-muted">
                                "Из: " {s.current.clone()}
                            </p>
                        })}
                        <p class="break-all font-mono text-xs text-ink">"В: " {target.clone()}</p>
                        {status.get().map(|s| view! {
                            <p class="text-ink-muted">
                                "Объём: " {format_bytes(s.total_bytes)} " · треков: " {s.track_count}
                            </p>
                        })}
                        <p class="text-xs text-ink-muted">
                            "Убедитесь, что на целевом диске достаточно места. Воспроизведение будет остановлено."
                        </p>
                        <label class="mt-1 flex items-center gap-2">
                            <input
                                type="checkbox"
                                class="h-4 w-4 accent-primary"
                                prop:checked=delete_source
                                on:change=move |e| set_delete_source.set(event_target_checked(&e))
                            />
                            "Удалить старые файлы после переноса"
                        </label>
                        <label class="flex items-center gap-2">
                            <input
                                type="checkbox"
                                class="h-4 w-4 accent-primary"
                                prop:checked=verify_hashes
                                on:change=move |e| set_verify_hashes.set(event_target_checked(&e))
                            />
                            <span>
                                "Проверять контрольные суммы"
                                <span class="block text-xs text-ink-muted">
                                    "Медленнее, но проверит копию по хешу"
                                </span>
                            </span>
                        </label>
                    </div>
                    <div class="mt-4 flex justify-end gap-2">
                        <button
                            class="rounded-lg border border-line px-3 py-2 text-sm font-medium text-ink hover:bg-surface-alt"
                            on:click=move |_| set_move_target.set(None)
                        >
                            "Отмена"
                        </button>
                        <button
                            class="rounded-lg bg-primary px-3 py-2 text-sm font-medium text-primary-ink transition-colors hover:bg-primary-hover"
                            on:click=move_btn
                        >
                            "Перенести"
                        </button>
                    </div>
                </div>
            </div>
        }
        .into_any()
    };

    view! {
        <div class="rounded-2xl border border-line bg-surface p-5">
            <h2 class="text-base font-semibold text-ink">"Папка библиотеки"</h2>

            <div class="mt-3 flex flex-col gap-3">
                {folder}
                {confirm}
            </div>
        </div>
    }
}

// ---------------------------------------------------------------------------
// Карточка прогресса переноса (§8.3)
// ---------------------------------------------------------------------------

#[component]
pub fn LibraryMoveCard(library: Arc<LibraryStore>, toasts: Arc<ToastStore>) -> impl IntoView {
    let job = library.move_job();

    view! {
        {move || job.get().filter(|job| job.is_active()).map(|job| {
            let percent = if job.total_bytes > 0 {
                ((job.copied_bytes as f64 / job.total_bytes as f64) * 100.0).min(100.0) as i64
            } else {
                0
            };
            // Отмена разрешена до фазы `switching` (§6.8).
            let cancelable =
                matches!(job.phase.as_str(), "queued" | "preparing" | "copying" | "verifying");
            // Фаза «Подготовка…»: итог ещё неизвестен, идёт скан — показываем
            // неопределённый полосатый бар и число найденных файлов.
            let preparing = matches!(job.phase.as_str(), "queued" | "preparing");
            let bar = if preparing {
                view! { <div class="progress-indeterminate"></div> }.into_any()
            } else {
                view! {
                    <div class="h-full rounded-full bg-primary" style=format!("width: {percent}%")></div>
                }
                .into_any()
            };
            let files_meta = if preparing {
                view! { <span>{format!("Найдено: {} файлов", job.total_files)}</span> }.into_any()
            } else {
                view! { <span>{format!("{} / {}", job.copied_files, job.total_files)}</span> }.into_any()
            };
            let bytes_meta = if preparing {
                view! { <span>{format_bytes(job.total_bytes.max(0) as u64)}</span> }.into_any()
            } else {
                view! {
                    <span>
                        {format!(
                            "{} / {}",
                            format_bytes(job.copied_bytes as u64),
                            format_bytes(job.total_bytes as u64)
                        )}
                    </span>
                }
                .into_any()
            };
            let job_id = job.id;
            let cancel = {
                let (library, toasts) = (library.clone(), toasts.clone());
                move || {
                    let (library, toasts) = (library.clone(), toasts.clone());
                    wasm_bindgen_futures::spawn_local(async move {
                        if let Err(e) = library.cancel_move(job_id).await {
                            // Задание могло завершиться раньше: синхронизируем
                            // карточку из REST и показываем ошибку.
                            toasts.error(format!("не удалось отменить перенос: {e}"));
                            library.refresh();
                        }
                    });
                }
            };
            let current_path = job.current_path.clone();

            view! {
                // Фиксированный размер: карточка не прыгает при смене фазы,
                // появлении пути и обновлении счётчиков (ширина — до 360px,
                // на узких экранах — 92vw).
                <div class="fade-in fixed bottom-4 right-4 z-50 flex h-[116px] w-[min(92vw,360px)] flex-col overflow-hidden rounded-2xl border border-line bg-surface p-4 shadow-panel">
                    <div class="mb-2 flex shrink-0 items-center gap-2">
                        <p class="truncate text-sm font-medium text-ink">{phase_label(&job.phase)}</p>
                        {cancelable.then(|| view! {
                            <button
                                class="ml-auto shrink-0 text-sm font-medium text-danger hover:underline"
                                on:click=move |_| cancel()
                            >
                                "Отмена"
                            </button>
                        })}
                    </div>
                    <div class="h-2 shrink-0 overflow-hidden rounded-full bg-surface-alt">{bar}</div>
                    <div class="mt-2 flex shrink-0 justify-between text-xs text-ink-muted">
                        {files_meta}
                        {bytes_meta}
                    </div>
                    {current_path.as_ref().map(|path| view! {
                        <p class="mt-1 truncate text-xs text-ink-muted" title=path.clone()>{path.clone()}</p>
                    })}
                </div>
            }
        })}
    }
}

// ---------------------------------------------------------------------------
// Баннер недоступной библиотеки (§8.4)
// ---------------------------------------------------------------------------

#[component]
pub fn LibraryBanner(library: Arc<LibraryStore>, toasts: Arc<ToastStore>) -> impl IntoView {
    let status = library.status();

    let library_for_banner = library.clone();
    let toasts_for_banner = toasts.clone();

    let banner = move || {
        let Some(s) = status.get() else {
            return ().into_any();
        };
        if s.available {
            return ().into_any();
        };

        let attach = {
            let (library, toasts) = (library_for_banner.clone(), toasts_for_banner.clone());
            move |_| attach_existing(library.clone(), toasts.clone())
        };
        let retry = {
            let library = library_for_banner.clone();
            move |_| library.refresh()
        };

        view! {
            <div class="border-b border-danger/40 bg-danger/10 px-4 py-3">
                <div class="mx-auto flex max-w-6xl flex-wrap items-center gap-x-4 gap-y-2">
                    <p class="text-sm font-medium text-danger">
                        "Папка библиотеки недоступна: "
                        <span class="font-mono">{s.current.clone()}</span>
                    </p>
                    <p class="text-sm text-ink-muted">
                        {s.problem.clone().unwrap_or_else(|| "Подключите диск или выберите другую папку".to_string())}
                    </p>
                    <div class="ml-auto flex gap-2">
                        <button
                            class="rounded-lg bg-primary px-3 py-1.5 text-sm font-medium text-primary-ink transition-colors hover:bg-primary-hover"
                            on:click=attach
                        >
                            "Выбрать другую папку"
                        </button>
                        <button
                            class="rounded-lg border border-line px-3 py-1.5 text-sm font-medium text-ink hover:bg-surface-alt"
                            on:click=retry
                        >
                            "Повторить"
                        </button>
                    </div>
                </div>
            </div>
        }
        .into_any()
    };

    view! { {banner} }
}
