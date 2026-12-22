//! Static hosting for the browser SPA.
//!
//! The bundle is built outside this public repository and staged into
//! `SPA_DIR` (`spa/` in the image): `index.html`, `pkg/*.js`, `pkg/*.wasm`.
//! Files are served from the site root; any other extension-less GET path is
//! a client-side route and gets `index.html` (history fallback). Missing files
//! with an extension stay 404, `/api/*` never answers HTML, and paths that
//! try to leave `SPA_DIR` are rejected.
//!
//! Assets keep fixed names across builds, so everything is `no-cache` with an
//! `ETag`: browsers revalidate cheaply and a deploy is picked up immediately.

use std::path::Path;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::app_state::AppState;

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("ttf") => "font/ttf",
        Some("woff2") => "font/woff2",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Decode a URL path into path components, rejecting traversal, hidden files
/// and anything that could escape the bundle directory.
fn safe_segments(raw_path: &str) -> Option<Vec<String>> {
    let decoded = urlencoding::decode(raw_path).ok()?;
    let mut segments = Vec::new();
    for part in decoded.trim_start_matches('/').split('/') {
        if part.is_empty() {
            continue;
        }
        if part == "."
            || part == ".."
            || part.starts_with('.')
            || part.contains('\\')
            || part.contains('\0')
        {
            return None;
        }
        segments.push(part.to_string());
    }
    Some(segments)
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "Not Found").into_response()
}

fn bundle_missing() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        "SPA bundle is not staged in SPA_DIR",
    )
        .into_response()
}

fn method_not_allowed() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(header::ALLOW, "GET, HEAD")],
        "Method Not Allowed",
    )
        .into_response()
}

async fn file_exists(path: &Path) -> bool {
    tokio::fs::metadata(path)
        .await
        .is_ok_and(|meta| meta.is_file())
}

/// Serve one file from the bundle with `ETag` revalidation.
async fn serve_file(path: &Path, headers: &HeaderMap, head_only: bool) -> Response {
    let metadata = match tokio::fs::metadata(path).await {
        Ok(meta) if meta.is_file() => meta,
        _ => return not_found(),
    };
    let len = metadata.len();
    let stamp = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos());
    let etag = format!("\"{len:x}-{stamp:x}\"");

    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(',')
                .any(|candidate| matches!(candidate.trim(), "*") || candidate.trim() == etag)
        })
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    let body = if head_only {
        Body::empty()
    } else {
        match tokio::fs::read(path).await {
            Ok(bytes) => Body::from(bytes),
            Err(_) => return not_found(),
        }
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type(path))
        .header(header::CONTENT_LENGTH, len.to_string())
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::ETAG, etag)
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Top-level fallback: bundle files and client-side routes.
///
/// `/api/*` paths that reach this handler are old HTML/API routes that no
/// longer exist, so they answer the JSON `404` envelope, never `index.html`.
pub async fn serve(State(state): State<AppState>, req: Request) -> Response {
    let raw_path = req.uri().path();
    if raw_path == "/api" || raw_path.starts_with("/api/") {
        return crate::api::not_found().await;
    }

    let head_only = match *req.method() {
        Method::GET => false,
        Method::HEAD => true,
        _ => return method_not_allowed(),
    };

    let Some(segments) = safe_segments(raw_path) else {
        return not_found();
    };
    let index_path = state.spa_dir.join("index.html");
    if segments.is_empty() {
        return if file_exists(&index_path).await {
            serve_file(&index_path, req.headers(), head_only).await
        } else {
            bundle_missing()
        };
    }

    let candidate = segments
        .iter()
        .fold(state.spa_dir.clone(), |path, segment| path.join(segment));
    if file_exists(&candidate).await {
        return serve_file(&candidate, req.headers(), head_only).await;
    }

    // A missing asset (`.../pkg/x.js`, `favicon.ico`) is a real 404; only
    // extension-less paths are client-side routes.
    let last = segments.last().map_or("", String::as_str);
    if Path::new(last).extension().is_some() {
        return not_found();
    }
    if file_exists(&index_path).await {
        serve_file(&index_path, req.headers(), head_only).await
    } else {
        bundle_missing()
    }
}
