//! Album image gallery: a slider with one page per photo — every cover gets
//! its turn shown fully, while the next one peeks in halfway as a hint that
//! more photos follow. All photos sit on one track that slides with a CSS
//! transform, so moving between pages animates smoothly. The slider serves
//! the small previews; clicking a photo opens a lightbox that loads the
//! original — and only then.

use leptos::prelude::*;

use crate::api::{AlbumImage, album_image_full_url, album_image_url};
use crate::components::lightbox::Lightbox;
use crate::i18n::{t_string, use_i18n};

#[component]
pub fn AlbumGallery(images: Vec<AlbumImage>) -> impl IntoView {
    let i18n = use_i18n();
    // Index of the photo currently shown fully. One page per photo: every
    // cover gets its turn, the last page repeats the first photo so the
    // viewport never ends up with empty space next to the final cover.
    let (page, set_page) = signal(0usize);
    let last_page = images.len().saturating_sub(1);
    let multi = images.len() > 1;
    // The track: every photo plus a copy of the first one at the end, so the
    // page after the last photo still shows two photos (last + first peeking).
    // With a single photo there is nothing to peek at, so no copy is added.
    let track: Vec<&AlbumImage> =
        if multi { images.iter().chain(images.first()).collect() } else { images.iter().collect() };
    // Id of the photo shown in the lightbox; `None` while it is closed. The
    // lightbox `<img>` (and thus the original file) exists only while open.
    let (zoomed, set_zoomed) = signal::<Option<i64>>(None);

    // Wraps around the valid range: from the last photo, ">" jumps back to the
    // first photo, so the slider cycles endlessly.
    let prev = move |_| set_page.update(|p| *p = (*p + last_page) % (last_page + 1));
    let next = move |_| set_page.update(|p| *p = (*p + 1) % (last_page + 1));

    view! {
        <div class="flex flex-col gap-2">
            <div class="flex items-center gap-2">
                {multi.then(|| view! {
                    <button
                        class="flex h-8 w-8 shrink-0 items-center justify-center rounded-full border border-line bg-surface text-ink transition-colors hover:bg-surface-alt"
                        aria-label=move || t_string!(i18n, gallery_prev).to_string()
                        title=move || t_string!(i18n, gallery_prev).to_string()
                        on:click=prev
                    >
                        <svg class="h-4 w-4" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                             stroke-width="2" aria-hidden="true">
                            <path d="M15 6l-6 6 6 6"/>
                        </svg>
                    </button>
                })}
                // The viewport caps its width at one and a half photo steps
                // (`--slide-step`, per breakpoint, kept in sync with the `img`
                // classes below: `w-40` + `gap-2`, `w-52` at `sm`), giving the
                // "full photo plus half peek" look. The track inside holds
                // every photo and slides under the cap by exactly one photo
                // per page.
                <div class="overflow-hidden max-w-[calc(1.5*var(--slide-step))] [--slide-step:10.5rem] sm:[--slide-step:13.5rem]">
                    <div
                        class="flex gap-2 transition-transform duration-300 ease-out"
                        style=move || format!("transform: translateX(calc(var(--slide-step) * -{}))", page.get())
                    >
                        {track
                            .iter()
                            .map(|image| view! {
                                <img
                                    src=album_image_url(image.id)
                                    alt=move || t_string!(i18n, gallery_alt).to_string()
                                    class="h-40 w-40 shrink-0 cursor-zoom-in rounded-xl border border-line object-cover transition-opacity hover:opacity-80 sm:h-52 sm:w-52"
                                    on:click={{
                                        let id = image.id;
                                        move |_| set_zoomed.set(Some(id))
                                    }}
                                />
                            })
                            .collect_view()}
                    </div>
                </div>
                {multi.then(|| view! {
                    <button
                        class="flex h-8 w-8 shrink-0 items-center justify-center rounded-full border border-line bg-surface text-ink transition-colors hover:bg-surface-alt"
                        aria-label=move || t_string!(i18n, gallery_next).to_string()
                        title=move || t_string!(i18n, gallery_next).to_string()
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
                    alt=t_string!(i18n, gallery_alt).to_string()
                    on_close=Callback::new(move |_| set_zoomed.set(None))
                />
            })}
        </div>
    }
}
