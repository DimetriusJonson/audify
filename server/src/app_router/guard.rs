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

/// The `Host` value is exactly a loopback host (`127.0.0.1`, `localhost`,
/// `[::1]`/`::1`), with an optional port. Parsed as an authority instead of a
/// prefix check, so `127.0.0.1.attacker.example` & friends are rejected
/// (CODE_REVIEW №1).
fn host_is_loopback(host: &str) -> bool {
    let Ok(authority) = host.parse::<http::uri::Authority>() else {
        return false;
    };
    let s = authority.as_str();
    let hostname = if let Some(rest) = s.strip_prefix('[') {
        // `+1`: `rest` is offset by the stripped '['.
        match rest.find(']').map(|i| i + 1) {
            Some(i)
                if rest.get(i..).unwrap_or("").is_empty() || rest[i..].starts_with(':') =>
            {
                &s[..=i]
            }
            _ => return false,
        }
    } else {
        match s.rfind(':') {
            // An unbracketed colon pair would be a malformed IPv6 literal.
            Some(i) => &s[..i],
            None => s,
        }
    };
    matches!(hostname.to_ascii_lowercase().as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]")
}

/// DNS-rebinding / cross-origin guard: the `Host` header must be a loopback address
/// and any `Origin` header must match one of the allowed hosts.
pub async fn host_origin_guard(req: Request<Body>, next: Next) -> Response {
    let allowed = allowed_origins(&req);

    let host_ok = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|host| host_is_loopback(host.trim_ascii_end()))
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
