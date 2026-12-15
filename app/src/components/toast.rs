//! Toast stack, bottom-right, auto-dismissing.

use leptos::prelude::*;

use crate::components::icons::IconClose;
use crate::i18n::{t_string, use_i18n};
use crate::state::{ToastKind, ToastStore};

#[component]
pub fn ToastHost(toasts: std::sync::Arc<ToastStore>) -> impl IntoView {
    let i18n = use_i18n();
    let list = toasts.toasts();

    view! {
        <div class="pointer-events-none fixed bottom-4 right-4 z-[60] flex w-[min(92vw,360px)] flex-col gap-2">
            {move || {
                list.get()
                    .into_iter()
                    .map(|toast| {
                        let toasts = toasts.clone();
                        let (border, icon) = match toast.kind {
                            ToastKind::Info => (
                                "border-line",
                                view! {
                                    <span class="h-2 w-2 shrink-0 rounded-full bg-primary"></span>
                                }
                                .into_any(),
                            ),
                            ToastKind::Success => (
                                "border-primary/40",
                                view! {
                                    <svg class="h-4 w-4 shrink-0 text-primary" viewBox="0 0 24 24"
                                         fill="none" stroke="currentColor" stroke-width="2.5"
                                         stroke-linecap="round" stroke-linejoin="round">
                                        <path d="M4 12.5l5 5L20 6.5"/>
                                    </svg>
                                }
                                .into_any(),
                            ),
                            ToastKind::Error => (
                                "border-danger/50",
                                view! {
                                    <svg class="h-4 w-4 shrink-0 text-danger" viewBox="0 0 24 24"
                                         fill="none" stroke="currentColor" stroke-width="2.5"
                                         stroke-linecap="round">
                                        <circle cx="12" cy="12" r="9"/>
                                        <path d="M12 8v5M12 16.5v.5"/>
                                    </svg>
                                }
                                .into_any(),
                            ),
                        };

                        view! {
                            <div class=format!(
                                "pointer-events-auto fade-in flex items-start gap-3 rounded-xl border bg-surface px-4 py-3 shadow-panel {border}"
                            )>
                                {icon}
                                <p class="min-w-0 flex-1 text-sm text-ink">{toast.text.clone()}</p>
                                <button
                                    class="shrink-0 rounded-full p-1 text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
                                    aria-label=move || t_string!(i18n, common_close_notification).to_string()
                                    on:click=move |_| toasts.dismiss(toast.id)
                                >
                                    <IconClose class="h-3.5 w-3.5"/>
                                </button>
                            </div>
                        }
                    })
                    .collect_view()
            }}
        </div>
    }
}
