//! Album image gallery: a slider that shows two photos per page.

use leptos::prelude::*;

use crate::api::{AlbumImage, album_image_url};

/// Photos shown side by side on one page.
const PER_PAGE: usize = 2;

#[component]
pub fn AlbumGallery(images: Vec<AlbumImage>) -> impl IntoView {
    let pages = images.len().div_ceil(PER_PAGE).max(1);
    let (page, set_page) = signal(0usize);

    let prev = move |_| set_page.update(|p| *p = (*p + pages - 1) % pages);
    let next = move |_| set_page.update(|p| *p = (*p + 1) % pages);

    view! {
        <div class="flex flex-col gap-2">
            <p class="text-xs font-semibold uppercase tracking-wide text-ink-muted">"Другие фото"</p>
            <div class="flex items-center gap-2">
                {(pages > 1).then(|| view! {
                    <button
                        class="flex h-8 w-8 shrink-0 items-center justify-center rounded-full border border-line bg-surface text-ink transition-colors hover:bg-surface-alt"
                        aria-label="Предыдущее фото"
                        title="Предыдущее фото"
                        on:click=prev
                    >
                        <svg class="h-4 w-4" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                             stroke-width="2" aria-hidden="true">
                            <path d="M15 6l-6 6 6 6"/>
                        </svg>
                    </button>
                })}
                <div class="flex gap-2 overflow-hidden">
                    {move || {
                        images
                            .iter()
                            .skip(page.get() * PER_PAGE)
                            .take(PER_PAGE)
                            .map(|image| view! {
                                <img
                                    src=album_image_url(image.id)
                                    alt="Фото альбома"
                                    loading="lazy"
                                    class="h-40 w-40 shrink-0 rounded-xl border border-line object-cover sm:h-52 sm:w-52"
                                />
                            })
                            .collect_view()
                    }}
                </div>
                {(pages > 1).then(|| view! {
                    <button
                        class="flex h-8 w-8 shrink-0 items-center justify-center rounded-full border border-line bg-surface text-ink transition-colors hover:bg-surface-alt"
                        aria-label="Следующее фото"
                        title="Следующее фото"
                        on:click=next
                    >
                        <svg class="h-4 w-4 rotate-180" viewBox="0 0 24 24" fill="none"
                             stroke="currentColor" stroke-width="2" aria-hidden="true">
                            <path d="M15 6l-6 6 6 6"/>
                        </svg>
                    </button>
                })}
            </div>
        </div>
    }
}
