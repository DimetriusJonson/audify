use std::env;
use std::net::SocketAddr;

use server::server_starter::start_axum_server;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // cargo-leptos passes the site address through LEPTOS_SITE_ADDR; src-tauri pins
    // its own port. Anything else falls back to the workspace default.
    let addr = env::var("LEPTOS_SITE_ADDR")
        .ok()
        .and_then(|v| v.parse::<SocketAddr>().ok())
        .or_else(|| Some("127.0.0.1:3000".parse().unwrap()));

    start_axum_server(addr).await
}
