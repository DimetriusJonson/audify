use axum::{
    body::Body,
    extract::Request,
    http::{StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::error::problem;

/// Localhost origins this app may serve. The Tauri webview talks to the same port
/// through `http://127.0.0.1:<port>` / `http://localhost:<port>`.
fn allowed_origins(req: &Request<Body>) -> Vec<String> {
    let mut origins = Vec::new();

    if let Some(host) = req.headers().get(header::HOST).and_then(|v| v.to_str().ok()) {
        origins.push(host.to_string());
    }
    // Common dev addresses regardless of the bound host.
    for port in [3000u16, 38471] {
        origins.push(format!("127.0.0.1:{port}"));
        origins.push(format!("localhost:{port}"));
    }

    origins
}

/// DNS-rebinding / cross-origin guard: the `Host` header must be a loopback address
/// and any `Origin` header must match one of the allowed hosts.
pub async fn host_origin_guard(req: Request<Body>, next: Next) -> Response {
    let allowed = allowed_origins(&req);

    let host_ok = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|host| {
            let host = host.trim_ascii_end();
            host.starts_with("127.0.0.1")
                || host.starts_with("localhost")
                || host.starts_with("[::1]")
        })
        .unwrap_or(false);

    if !host_ok {
        return problem(StatusCode::FORBIDDEN, "forbidden_host", "недопустимый Host")
            .into_response();
    }

    if let Some(origin) = req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        let origin = origin.trim_end_matches('/');
        let ok = allowed.iter().any(|host| {
            let host = host.trim_end_matches('/');
            origin == format!("http://{host}") || origin == host
        }) || origin.starts_with("tauri://")
            || origin.starts_with("http://tauri.localhost");

        if !ok {
            return problem(StatusCode::FORBIDDEN, "forbidden_origin", "недопустимый Origin")
                .into_response();
        }
    }

    next.run(req).await
}
