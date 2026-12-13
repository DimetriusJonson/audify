#![recursion_limit = "256"]
pub mod api;
pub mod app;
pub mod components;
pub mod pages;
pub mod state;
pub mod tauri_ipc;
// The update types are shared with the desktop shell via the `model` crate.
pub use model::update;
pub mod update_store;
