//! Kebab ("⋯") actions menu: a round button next to the Play button that opens a
//! small dropdown with the page actions. Destructive actions are guarded by an
//! in-app confirmation dialog — the native `window.confirm` is unreliable in the
//! Tauri webview, so the app never uses it.
//!
//! `TrackMenu` is the row-level variant: a compact "⋯" button next to the track
//! duration with an "Add to playlist" submenu.

use std::sync::Arc;

use leptos::prelude::*;
use wasm_bindgen::JsCast;

use crate::api::{self, PlaylistSummary, TrackView};
use crate::components::icons::{IconImage, IconTrash};
use crate::i18n::{t_display, t_string, use_i18n};
use crate::state::ToastStore;

#[component]
pub fn ActionsMenu(
    confirm_message: String,
    on_delete: Arc<dyn Fn() + Send + Sync>,
    /// Optional page action shown above "Удалить" (e.g. the artist's cover picker).
    #[prop(optional)]
    on_pick_cover: Option<Arc<dyn Fn() + Send + Sync>>,
) -> impl IntoView {
    let i18n = use_i18n();
    let (open, set_open) = signal(false);
    let (confirming, set_confirming) = signal(false);

    view! {
        <div class="relative inline-block">
            <button
                class="inline-flex h-10 w-10 items-center justify-center rounded-full border border-line text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                title=move || t_string!(i18n, menu_other_actions).to_string()
                aria-label=move || t_string!(i18n, menu_other_actions).to_string()
                on:click=move |e| {
                    e.stop_propagation();
                    set_open.update(|open| *open = !*open);
                }
            >
                <svg class="h-5 w-5" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                    <circle cx="5" cy="12" r="1.8"/>
                    <circle cx="12" cy="12" r="1.8"/>
                    <circle cx="19" cy="12" r="1.8"/>
                </svg>
            </button>
            {move || {
                if !open.get() {
                    return Option::<AnyView>::None;
                }
                Some(view! {
                    <>
                        // A transparent backdrop: any click outside closes the menu.
                        <div class="fixed inset-0 z-40" on:click=move |_| set_open.set(false)></div>
                        <div class="fade-in absolute right-0 top-full z-50 mt-2 w-44 overflow-hidden rounded-xl border border-line bg-surface py-1 shadow-panel">
                            {on_pick_cover.clone().map(|on_pick_cover| view! {
                                <button
                                    class="flex w-full items-center gap-2 px-3 py-2 text-left text-sm text-ink transition-colors hover:bg-surface-alt"
                                    on:click=move |_| {
                                        set_open.set(false);
                                        on_pick_cover();
                                    }
                                >
                                    <IconImage class="h-4 w-4"/>
                                    {move || t_display!(i18n, common_pick_cover).to_string()}
                                </button>
                            })}
                            <button
                                class="flex w-full items-center gap-2 px-3 py-2 text-left text-sm text-danger transition-colors hover:bg-danger-bg"
                                on:click=move |_| {
                                    set_open.set(false);
                                    set_confirming.set(true);
                                }
                            >
                                <IconTrash class="h-4 w-4"/>
                                {move || t_display!(i18n, menu_delete).to_string()}
                            </button>
                        </div>
                    </>
                }
                .into_any())
            }}
            {move || {
                let on_delete = on_delete.clone();
                if !confirming.get() {
                    return Option::<AnyView>::None;
                }
                let message = confirm_message.clone();
                Some(view! {
                    // Confirmation overlay: the delete only runs after an explicit click.
                    <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4"
                         on:click=move |_| set_confirming.set(false)>
                        <div
                            class="fade-in w-full max-w-sm rounded-2xl border border-line bg-surface p-5 shadow-panel"
                            on:click=move |e| e.stop_propagation()
                        >
                            <p class="text-base font-semibold text-ink">
                                {move || t_display!(i18n, menu_confirm_delete).to_string()}
                            </p>
                            <p class="mt-2 text-sm text-ink-muted">{message}</p>
                            <div class="mt-5 flex justify-end gap-2">
                                <button
                                    class="rounded-lg border border-line px-4 py-2 text-sm text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                                    on:click=move |_| set_confirming.set(false)
                                >
                                    {move || t_display!(i18n, common_cancel).to_string()}
                                </button>
                                <button
                                    class="inline-flex items-center gap-1.5 rounded-lg bg-danger px-4 py-2 text-sm font-medium text-white transition-colors hover:opacity-90"
                                    on:click=move |_| {
                                        set_confirming.set(false);
                                        on_delete();
                                    }
                                >
                                    <IconTrash class="h-4 w-4"/>
                                    {move || t_display!(i18n, menu_delete).to_string()}
                                </button>
                            </div>
                        </div>
                    </div>
                }
                .into_any())
            }}
        </div>
    }
}

/// The row-level "⋯" menu: shown on row hover, opens a dropdown pinned to the
/// viewport (the table clips absolutely-positioned children) with a second-level
/// submenu listing the playlists. Picking a playlist adds the track to it — the
/// server upserts (`INSERT OR IGNORE` on the `(playlist_id, track_id)` primary
/// key), so a track can never end up twice in one playlist.
///
/// `on_delete` is optional: when provided, a destructive "Удалить" entry appears
/// at the bottom of the menu, guarded by an in-app confirmation dialog (the
/// album page passes it to delete the track from the library).
#[component]
pub fn TrackMenu(
    toasts: Arc<ToastStore>,
    track: TrackView,
    #[prop(optional)]
    on_delete: Option<Arc<dyn Fn() + Send + Sync>>,
) -> impl IntoView {
    let i18n = use_i18n();
    let (open, set_open) = signal(false);
    let (confirming, set_confirming) = signal(false);
    // Menu anchor: top/left of the viewport, computed from the button's rect.
    let (pos, set_pos) = signal((0.0f64, 0.0f64));
    let (sub_open, set_sub_open) = signal(false);
    let (playlists, set_playlists) = signal(Option::<Vec<PlaylistSummary>>::None);
    // Per-track identification modal (plan §11.4, "Метаданные").
    let (dialog_open, set_dialog_open) = signal(false);
    let metadata = crate::app::stores().metadata;

    // Fetch the playlist list lazily, once per menu instance.
    let load = {
        let (playlists, set_playlists) = (playlists, set_playlists);
        move || {
            if playlists.get_untracked().is_some() {
                return;
            }
            wasm_bindgen_futures::spawn_local(async move {
                let list = api::list_playlists().await.unwrap_or_default();
                set_playlists.set(Some(list));
            });
        }
    };

    let toggle = {
        let (open, set_open) = (open, set_open);
        move |e: leptos::ev::MouseEvent| {
            e.stop_propagation();
            if open.get_untracked() {
                set_open.set(false);
                return;
            }
            let win = web_sys::window();
            let win_w = win
                .as_ref()
                .and_then(|w| w.inner_width().ok())
                .and_then(|v| v.as_f64())
                .unwrap_or(1024.0);
            let win_h = win
                .as_ref()
                .and_then(|w| w.inner_height().ok())
                .and_then(|v| v.as_f64())
                .unwrap_or(768.0);
            // The button, not `e.target()`: the click lands on the inner SVG
            // icon, which is an SVGElement, not an HtmlElement.
            let target = e.current_target();
            let (top, right) =
                match target.as_ref().and_then(|t| t.dyn_ref::<web_sys::HtmlElement>()) {
                    Some(el) => {
                        let rect = el.get_bounding_client_rect();
                        // Keep the menu inside the viewport even on the last rows.
                        (
                            (rect.bottom() + 4.0).min(win_h - 320.0).max(8.0),
                            (win_w - rect.right()).max(8.0),
                        )
                    }
                    None => (8.0, 8.0),
                };
            set_pos.set((top, right));
            set_open.set(true);
            load();
        }
    };

    let close = {
        let (open, sub_open) = (set_open, set_sub_open);
        move || {
            open.set(false);
            sub_open.set(false);
        }
    };

    // Extracted before the view: the menu's reactive closure moves `track`,
    // and the confirmation overlay below needs its own handle of `on_delete`.
    let track_id_dialog = track.id;
    let track_title_dialog = track.title.clone();
    let on_delete_confirm = on_delete.clone();

    view! {
        <button
            class="inline-flex h-7 w-7 items-center justify-center rounded-full text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
            title=move || t_string!(i18n, menu_other_actions).to_string()
            aria-label=move || t_string!(i18n, menu_other_actions).to_string()
            on:click=toggle
        >
            <svg class="h-4 w-4" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                <circle cx="5" cy="12" r="1.8"/>
                <circle cx="12" cy="12" r="1.8"/>
                <circle cx="19" cy="12" r="1.8"/>
            </svg>
        </button>
        {
            // Each reactive block below needs its own handle of the shared store.
            let toasts_menu = toasts.clone();
            let metadata_menu = metadata.clone();
            move || {
            if !open.get() {
                return Option::<AnyView>::None;
            }
            let (top, right) = pos.get();
            let track_id = track.id;
            let (toasts, playlists) = (toasts_menu.clone(), playlists);
            // Fresh local per run: nested closures must not move the component
            // parameter `track` out of this reactive closure's environment.
            let track_menu = track.clone();
            Some(view! {
                <>
                    // Any click outside closes the menu (and the submenu). The
                    // stop_propagation keeps the row's play handler from firing.
                    <div class="fixed inset-0 z-40" on:click=move |e| {
                        e.stop_propagation();
                        close();
                    }></div>
                    <div
                        class="fade-in fixed z-50 w-52 rounded-xl border border-line bg-surface py-1 shadow-panel"
                        style=format!("top: {top}px; right: {right}px")
                    >
                        <div
                            class="relative"
                            on:mouseenter=move |_| set_sub_open.set(true)
                            on:mouseleave=move |_| set_sub_open.set(false)
                        >
                            <div class="flex w-full items-center justify-between gap-2 px-3 py-2 text-left text-sm text-ink">
                                {move || t_display!(i18n, playlist_add).to_string()}
                                <svg class="h-4 w-4 shrink-0 text-ink-muted" viewBox="0 0 24 24" fill="none"
                                     stroke="currentColor" stroke-width="2" aria-hidden="true">
                                    <path d="M9 6l6 6-6 6"/>
                                </svg>
                            </div>
                            {move || {
                                if !sub_open.get() {
                                    return Option::<AnyView>::None;
                                }
                                let list = playlists.get().unwrap_or_default();
                                let track_seed = track_menu.clone();
                                Some(view! {
                                    // The menu sits near the right edge, so the submenu
                                    // opens to its left.
                                    <div class="fade-in absolute right-full top-0 z-50 mr-1 max-h-72 w-52 overflow-y-auto rounded-xl border border-line bg-surface py-1 shadow-panel">
                                        // First entry: create a playlist seeded with this track.
                                        <button
                                            class="block w-full px-3 py-2 text-left text-sm text-ink transition-colors hover:bg-surface-alt"
                                            on:click=move |e| {
                                                e.stop_propagation();
                                                close();
                                                // Open the app-level dialog seeded with
                                                // this track; refresh the cached list on
                                                // success so the submenu shows the new one.
                                                let on_created: Arc<dyn Fn(PlaylistSummary) + Send + Sync> =
                                                    Arc::new(move |_: PlaylistSummary| {
                                                        wasm_bindgen_futures::spawn_local(async move {
                                                            let list = api::list_playlists().await.unwrap_or_default();
                                                            set_playlists.set(Some(list));
                                                        });
                                                    });
                                                crate::app::stores().dialog.show(Some(track_seed.clone()), on_created);
                                            }
                                        >
                                            {move || t_display!(i18n, common_create_playlist).to_string()}
                                        </button>
                                        <div class="my-1 border-t border-line"></div>
                                        {if list.is_empty() {
                                            view! {
                                                <p class="px-3 py-2 text-sm text-ink-muted">
                                                    {move || t_display!(i18n, playlist_no_playlists).to_string()}
                                                </p>
                                            }
                                            .into_any()
                                        } else {
                                            view! {
                                                {list.into_iter().map(|playlist| {
                                                    let toasts = toasts.clone();
                                                    let title = playlist.title.clone();
                                                    let playlist_id = playlist.id;
                                                    view! {
                                                        <button
                                                            class="block w-full truncate px-3 py-2 text-left text-sm text-ink transition-colors hover:bg-surface-alt"
                                                            title=playlist.title.clone()
                                                            on:click=move |e| {
                                                                e.stop_propagation();
                                                                close();
                                                                let toasts = toasts.clone();
                                                                let title = title.clone();
                                                                wasm_bindgen_futures::spawn_local(async move {
                                                                    match api::add_playlist_track(playlist_id, track_id).await {
                                                                        Ok(()) => toasts.success(t_string!(i18n, playlist_added_to, title = title)),
                                                                        Err(err) => toasts.error(err.localize(i18n)),
                                                                    }
                                                                });
                                                            }
                                                        >
                                                            {playlist.title.clone()}
                                                        </button>
                                                    }
                                                })
                                                .collect_view()}
                                            }
                                            .into_any()
                                        }}
                                    </div>
                                }
                                .into_any())
                            }}
                        </div>
                        <div class="my-1 border-t border-line"></div>
                        {
                            // "Найти метаданные": queue identification for this one
                            // track (plan §11.4).
                            let (metadata, toasts) = (metadata_menu.clone(), toasts_menu.clone());
                            let track_id = track.id;
                            view! {
                                <button
                                    class="block w-full px-3 py-2 text-left text-sm text-ink transition-colors hover:bg-surface-alt"
                                    on:click=move |e| {
                                        e.stop_propagation();
                                        close();
                                        let (metadata, toasts) = (metadata.clone(), toasts.clone());
                                        wasm_bindgen_futures::spawn_local(async move {
                                            match metadata.run(&[track_id], false, false, false).await {
                                                Ok(_) => toasts.info(t_string!(i18n, metadata_search_started)),
                                                Err(err) => toasts.error(err.localize(i18n)),
                                            }
                                        });
                                    }
                                >
                                    {move || t_display!(i18n, common_find_metadata).to_string()}
                                </button>
                            }
                        }
                        <button
                            class="block w-full px-3 py-2 text-left text-sm text-ink transition-colors hover:bg-surface-alt"
                            on:click=move |e| {
                                e.stop_propagation();
                                close();
                                set_dialog_open.set(true);
                            }
                        >
                            {move || t_display!(i18n, settings_tab_metadata).to_string()}
                        </button>
                        {on_delete.clone().is_some().then(|| view! {
                            <>
                                <div class="my-1 border-t border-line"></div>
                                <button
                                    class="flex w-full items-center gap-2 px-3 py-2 text-left text-sm text-danger transition-colors hover:bg-danger-bg"
                                    on:click=move |e| {
                                        e.stop_propagation();
                                        close();
                                        set_confirming.set(true);
                                    }
                                >
                                    <IconTrash class="h-4 w-4"/>
                                    {move || t_display!(i18n, menu_delete).to_string()}
                                </button>
                            </>
                        })}
                    </div>
                </>
            }
            .into_any())
        }}
        {
            // The identification modal lives at the component root (not inside
            // the menu's reactive closure, which must stay `FnMut`).
            let (metadata_dialog, toasts_dialog) = (metadata.clone(), toasts.clone());
            move || {
                if !dialog_open.get() {
                    return Option::<AnyView>::None;
                }
                let on_close: Arc<dyn Fn() + Send + Sync> =
                    Arc::new(move || set_dialog_open.set(false));
                Some(view! {
                    <crate::components::metadata::IdentificationDialog
                        track_id=track_id_dialog
                        metadata=metadata_dialog.clone()
                        toasts=toasts_dialog.clone()
                        on_close=on_close
                    />
                }
                .into_any())
            }
        }
        {
            // Track-deletion confirmation: the delete only runs after an explicit
            // click, mirroring the page-level ActionsMenu overlay.
            move || {
                if !confirming.get() {
                    return Option::<AnyView>::None;
                }
                let on_delete = on_delete_confirm.clone()?;
                Some(view! {
                    <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4"
                         on:click=move |e| {
                             e.stop_propagation();
                             set_confirming.set(false);
                         }>
                        <div
                            class="fade-in w-full max-w-sm rounded-2xl border border-line bg-surface p-5 shadow-panel"
                            on:click=move |e| e.stop_propagation()
                        >
                            <p class="text-base font-semibold text-ink">
                                {move || t_display!(i18n, menu_confirm_delete).to_string()}
                            </p>
                            <p class="mt-2 text-sm text-ink-muted">
                                {t_string!(i18n, track_delete_msg, title = track_title_dialog.clone()).to_string()}
                            </p>
                            <div class="mt-5 flex justify-end gap-2">
                                <button
                                    class="rounded-lg border border-line px-4 py-2 text-sm text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                                    on:click=move |_| set_confirming.set(false)
                                >
                                    {move || t_display!(i18n, common_cancel).to_string()}
                                </button>
                                <button
                                    class="inline-flex items-center gap-1.5 rounded-lg bg-danger px-4 py-2 text-sm font-medium text-white transition-colors hover:opacity-90"
                                    on:click=move |_| {
                                        set_confirming.set(false);
                                        on_delete();
                                    }
                                >
                                    <IconTrash class="h-4 w-4"/>
                                    {move || t_display!(i18n, menu_delete).to_string()}
                                </button>
                            </div>
                        </div>
                    </div>
                }
                .into_any())
            }
        }
    }
}
