// Folder picker bridged through the Tauri dialog plugin
// (https://v2.tauri.app/plugin/dialog/#open-a-file-selector-dialog). The
// embedded server serves this file as part of the app bundle, so it is always
// available in the desktop webview. Import is desktop-only: there is no
// browser fallback on purpose.

export async function audifyPickFolder() {
    if (!window.__TAURI_INTERNALS__) {
        return null;
    }
    const path = await window.__TAURI_INTERNALS__.invoke("plugin:dialog|open", {
        options: {
            title: "Выберите папку с музыкой",
            directory: true,
            multiple: false,
        },
    });
    return path ?? null;
}

export async function audifyPickImage() {
    if (!window.__TAURI_INTERNALS__) {
        return null;
    }
    const path = await window.__TAURI_INTERNALS__.invoke("plugin:dialog|open", {
        options: {
            title: "Выберите изображение обложки",
            directory: false,
            multiple: false,
            filters: [
                {
                    name: "Изображения",
                    extensions: ["jpg", "jpeg", "png", "webp", "bmp", "gif", "tiff", "tif"],
                },
            ],
        },
    });
    return path ?? null;
}
