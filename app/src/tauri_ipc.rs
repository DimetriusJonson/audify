//! IPC to the desktop shell's updater commands (`src-tauri/src/update.rs`) through
//! `window.__TAURI__`, injected only in the packaged app (`withGlobalTauri`).

use js_sys::{Array, Error, Function, Promise, Reflect};
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::JsFuture;
use web_sys::window;

use crate::update::{UpdateCheck, UpdateProgress};

/// Commands the desktop shell registers in `src-tauri/src/update.rs`.
const CHECK_COMMAND: &str = "check_update";
const INSTALL_COMMAND: &str = "install_update";
const RESTART_COMMAND: &str = "restart_app";

/// A check answers in seconds; an install streams a package for minutes.
const CHECK_TIMEOUT_MS: i32 = 20_000;
const INSTALL_TIMEOUT_MS: i32 = 300_000;

/// The browser build has no update path and keeps the banner and the header button hidden.
pub fn is_tauri_runtime() -> bool {
    tauri_member("core").is_some()
}

fn tauri_member(name: &str) -> Option<JsValue> {
    let window = window()?;
    let tauri = Reflect::get(&window, &JsValue::from_str("__TAURI__")).ok()?;
    if tauri.is_undefined() || tauri.is_null() {
        return None;
    }
    let member = Reflect::get(&tauri, &JsValue::from_str(name)).ok()?;
    (!member.is_undefined() && !member.is_null()).then_some(member)
}

/// Text of whatever the IPC layer rejected with: a plain string, or the `message` of an Error.
fn error_text(error: JsValue) -> String {
    if let Some(text) = error.as_string() {
        return text;
    }
    Reflect::get(&error, &JsValue::from_str("message"))
        .ok()
        .and_then(|message| message.as_string())
        .unwrap_or_default()
}

/// `__TAURI__.core.invoke`, bound so it is called without a receiver.
fn invoke_promise(cmd: &str, args: &JsValue) -> Result<JsValue, String> {
    let core = tauri_member("core").ok_or("Tauri IPC is not available")?;
    let invoke = Reflect::get(&core, &JsValue::from_str("invoke"))
        .map_err(error_text)?
        .dyn_into::<Function>()
        .map_err(|_| "Tauri IPC is not available".to_owned())?;

    invoke
        .call2(&JsValue::NULL, &JsValue::from_str(cmd), args)
        .map_err(error_text)
}

/// A promise that rejects after `ms`, used to cap a command that never answers.
fn timeout_promise(ms: i32, message: &str) -> Result<Promise, String> {
    let window = window().ok_or("No window")?;
    let error = Error::new(message);
    let error: JsValue = error.into();

    let mut executor = move |_resolve: Function, reject: Function| {
        let reject = reject.clone();
        let error = error.clone();
        // The handler must outlive the executor, so it is handed to JavaScript for good.
        let handler = Closure::once_into_js(move || {
            let _ = reject.call1(&JsValue::NULL, &error);
        });
        let handler = handler.dyn_into::<Function>().ok();
        if let Some(handler) = handler {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&handler, ms);
        }
    };

    Ok(Promise::new(&mut executor))
}

async fn invoke<T: serde::de::DeserializeOwned>(
    cmd: &str,
    args: &JsValue,
    ms: i32,
) -> Result<T, String> {
    let call = invoke_promise(cmd, args)?;
    let limit = timeout_promise(ms, "The update request timed out")?;

    let value = JsFuture::from(Promise::race(&Array::of2(&call, &limit.into())))
        .await
        .map_err(error_text)?;
    serde_wasm_bindgen::from_value(value).map_err(|err| err.to_string())
}

/// Asks the announce endpoint what the newest release is.
pub async fn check_update() -> Result<UpdateCheck, String> {
    invoke(CHECK_COMMAND, &JsValue::undefined(), CHECK_TIMEOUT_MS).await
}

/// Downloads and installs `version`, forwarding the plugin's download events as progress.
pub async fn install_update(
    version: &str,
    on_progress: impl Fn(UpdateProgress) + 'static,
) -> Result<(), String> {
    let channel = progress_channel(on_progress)?;
    let args = js_sys::Object::new();
    Reflect::set(&args, &JsValue::from_str("version"), &JsValue::from_str(version))
        .map_err(error_text)?;
    // Command arguments are matched by their camelCase name (`#[tauri::command]` default).
    Reflect::set(&args, &JsValue::from_str("onProgress"), &channel).map_err(error_text)?;

    invoke(INSTALL_COMMAND, &args, INSTALL_TIMEOUT_MS).await
}

/// Restarts the app so the installed binary runs.
pub async fn restart_app() -> Result<(), String> {
    invoke(RESTART_COMMAND, &JsValue::undefined(), CHECK_TIMEOUT_MS).await
}

/// `__TAURI__.core.Channel` the Rust command streams `UpdateProgress` into. The callback is
/// handed to JavaScript permanently: the channel outlives this function and has no way to be
/// unregistered from Rust.
fn progress_channel(on_message: impl Fn(UpdateProgress) + 'static) -> Result<JsValue, String> {
    let core = tauri_member("core").ok_or("Tauri IPC is not available")?;
    let constructor = Reflect::get(&core, &JsValue::from_str("Channel"))
        .map_err(error_text)?
        .dyn_into::<Function>()
        .map_err(|_| "Tauri IPC is not available".to_owned())?;

    let callback = Closure::once_into_js(move |message: JsValue| {
        if let Some(progress) = progress_from_js(&message) {
            on_message(progress);
        }
    });

    Reflect::construct(&constructor, &Array::of1(&callback)).map_err(error_text)
}

/// The channel payload arrives as an object, but an older runtime may hand the JSON text over.
fn progress_from_js(message: &JsValue) -> Option<UpdateProgress> {
    if let Ok(progress) = serde_wasm_bindgen::from_value::<UpdateProgress>(message.clone()) {
        return Some(progress);
    }
    message
        .as_string()
        .and_then(|text| serde_json::from_str::<UpdateProgress>(&text).ok())
}
