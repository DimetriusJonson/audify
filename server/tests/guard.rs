//! The Host/Origin guard: DNS-rebinding protection must let the local webview
//! through and block everything else.

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    middleware,
    routing::get,
};
use tower::ServiceExt;

fn guarded() -> Router {
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .layer(middleware::from_fn(server::app_router::guard::host_origin_guard))
}

async fn check(host: &str, origin: Option<&str>) -> StatusCode {
    let mut builder = Request::get("http://any/health");
    builder = builder.header(header::HOST, host);
    if let Some(origin) = origin {
        builder = builder.header(header::ORIGIN, origin);
    }
    guarded().oneshot(builder.body(Body::empty()).unwrap()).await.unwrap().status()
}

#[tokio::test]
async fn loopback_hosts_pass() {
    for host in ["127.0.0.1:3000", "localhost:3000", "127.0.0.1:38471", "[::1]:3000"] {
        assert_eq!(check(host, None).await, StatusCode::OK, "host {host} must pass");
    }
}

#[tokio::test]
async fn non_loopback_host_is_forbidden() {
    // The classic DNS-rebinding shape: a public Host header.
    assert_eq!(check("evil.example.com", None).await, StatusCode::FORBIDDEN);
    assert_eq!(check("192.168.1.10:3000", None).await, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn loopback_prefixed_hosts_are_forbidden() {
    // CODE_REVIEW №1: a prefix check let these through.
    for host in [
        "127.0.0.1.attacker.example",
        "127.0.0.1.attacker.example:3000",
        "127.0.0.1evil.example",
        "localhost.attacker.example",
        "localhostx:3000",
        "[::1].attacker.example",
        "notlocalhost",
    ] {
        assert_eq!(check(host, None).await, StatusCode::FORBIDDEN, "host {host} must be rejected");
    }
    // Bare loopback hosts (no port) still pass.
    for host in ["127.0.0.1", "localhost", "[::1]"] {
        assert_eq!(check(host, None).await, StatusCode::OK, "host {host} must pass");
    }
}

#[tokio::test]
async fn foreign_origin_is_forbidden() {
    assert_eq!(
        check("127.0.0.1:3000", Some("http://evil.example.com")).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(check("127.0.0.1:3000", Some("null")).await, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn same_origin_and_tauri_pass() {
    assert_eq!(check("127.0.0.1:3000", Some("http://127.0.0.1:3000")).await, StatusCode::OK);
    // The desktop webview.
    assert_eq!(check("127.0.0.1:38471", Some("tauri://localhost")).await, StatusCode::OK);
    assert_eq!(check("127.0.0.1:38471", Some("http://tauri.localhost")).await, StatusCode::OK);
}
