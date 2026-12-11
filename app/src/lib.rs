#![recursion_limit = "256"]
pub mod api;
pub mod app;
pub mod components;
pub mod pages;
pub mod state;
pub mod tauri_ipc;
// The update types are shared with the desktop shell (`model::update`); the model crate
// itself is server-only, so the pure module is pulled in by path instead.
#[path = "../../model/src/update.rs"]
pub mod update;
pub mod update_store;
