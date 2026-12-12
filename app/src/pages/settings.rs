//! `/settings` — the app settings page (plan §11.2): the library folder
//! section (план `doc/library-folder-plan.md` §8.1), the metadata
//! identification section plus a pointer to the analysis state.

use std::sync::Arc;

use leptos::prelude::*;

use crate::components::library_settings::LibrarySettingsSection;
use crate::components::metadata::MetadataSection;
use crate::state::{AnalysisStore, LibraryStore, MetadataStore, ToastStore};

#[component]
pub fn SettingsPage(
    toasts: Arc<ToastStore>,
    metadata: Arc<MetadataStore>,
    library: Arc<LibraryStore>,
    #[allow(unused_variables)] analysis: Arc<AnalysisStore>,
) -> impl IntoView {
    view! {
        <div class="mx-auto max-w-3xl">
            <h1 class="mb-6 text-3xl font-bold text-ink">"Настройки"</h1>

            <div class="flex flex-col gap-6">
                <LibrarySettingsSection library=library.clone() toasts=toasts.clone() />
                <MetadataSection metadata=metadata toasts=toasts />
            </div>
        </div>
    }
}
