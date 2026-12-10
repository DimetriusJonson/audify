//! Album image gallery: a slider that steps one photo at a time. The viewport
//! is a little wider than a single photo, so the next one peeks in halfway — a
//! hint that more photos follow. The slider serves the small previews; clicking
//! a photo opens a lightbox that loads the original — and only then.

use leptos::prelude::*;

use crate::api::{AlbumImage, album_image_full_url, album_image_url};
use crate::components::lightbox::Lightbox;

/// Photos rendered side by side in the slider window. The viewport clips the
/// second one in half, which is the intended "peek" affordance.
const WINDOW: usize = 2;

#[component]
pub fn AlbumGallery(images: Vec<AlbumImage>) -> impl IntoView {
    // Index of the first photo in the current window.
    let (page, set_page) = signal(0usize);
    // The window holds two photos whenever there are at least two, so the last
    // window starts at the second-to-last photo and still shows it fully plus
    // the next one peeking in — a window with a single photo is never shown.
    let last_page = images.len().saturating_sub(WINDOW);
    let multi = images.len() > 1;
    // Id of the photo shown in the lightbox; `None` while it is closed. The
    // lightbox `<img>` (and thus the original file) exists only while open.
    let (zoomed, set_zoomed) = signal::<Option<i64>>(None);

    // Wraps around the valid range: from the last window, ">" jumps back to the
    // first window, keeping two photos fully/peek in view at every step.
    let prev = move |_| set_page.update(|p| *p = (*p + last_page) % (last_page + 1));
    let next = move |_| set_page.update(|p| *p = (*p + 1) % (last_page + 1));

    view! {
        <div class="flex flex-col gap-2">
            <div class="flex items-center gap-2">
                {multi.then(|| view! {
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
                            .skip(page.get())
                            .take(WINDOW)
                            .map(|image| view! {
                                <img
                                    src=album_image_url(image.id)
                                    alt="Фото альбома"
                                    loading="lazy"
                                    class="h-40 w-40 shrink-0 cursor-zoom-in rounded-xl border border-line object-cover transition-opacity hover:opacity-80 sm:h-52 sm:w-52"
                                    on:click={{
                                        let id = image.id;
                                        move |_| set_zoomed.set(Some(id))
                                    }}
                                />
                            })
                            .collect_view()
                    }}
                </div>
                {multi.then(|| view! {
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

            {move || (zoomed.get()).map(|id| view! {
                <Lightbox
                    src=album_image_full_url(id)
                    alt="Фото альбома".to_string()
                    on_close=Callback::new(move |_| set_zoomed.set(None))
                />
            })}
        </div>
    }
}
