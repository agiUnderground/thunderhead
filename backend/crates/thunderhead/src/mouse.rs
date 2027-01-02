//! The session-view mouse control HTTP handlers (port of
//! `backend/internal/mouse/control.go`).

use std::sync::Mutex;

use axum::extract::OriginalUri;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::websocket::parse_query;

/// Serializes the mouse-control requests (Go's `mouseMutex` /
/// `withMouseLock`). All requests share the one X11 connection; letting a
/// press/release race a move can lose ordering or wedge the connection, after
/// which the cursor silently stops responding.
static MOUSE_LOCK: Mutex<()> = Mutex::new(());

/// Run one mouse-control X11 operation while holding the process-wide mouse
/// lock (Go's `withMouseLock`). Also taken by the push input worker
/// (`input.rs`), so a click from a WebSocket / data channel never races an X11
/// call from an HTTP request.
pub(crate) fn with_mouse_lock<T>(f: impl FnOnce() -> T) -> T {
    let _guard = MOUSE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    f()
}

fn write_ok() -> Response {
    let mut resp = th_x11::write_ok_body().as_bytes().to_vec().into_response();
    for (name, value) in th_x11::OK_HEADERS {
        if let (Ok(name), Ok(value)) = (
            header::HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            resp.headers_mut().insert(name, value);
        }
    }
    resp
}

fn mouse_error(e: impl std::fmt::Display) -> Response {
    crate::respond::text_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string())
}

fn query_int(q: &std::collections::HashMap<String, String>, key: &str) -> i32 {
    q.get(key).map(|v| th_x11::atoi_default(v, 0)).unwrap_or(0)
}

/// `/mouse-input`: move the cursor relative to its current position.
pub async fn mouse_input_handler(OriginalUri(uri): OriginalUri) -> Response {
    let q = parse_query(uri.query().unwrap_or(""));
    let x = query_int(&q, "x");
    let y = query_int(&q, "y");
    let display = th_config::display();
    match tokio::task::spawn_blocking(move || with_mouse_lock(|| th_x11::mouse_move_relative(&display, x, y)))
        .await
    {
        Ok(Ok(())) => write_ok(),
        Ok(Err(e)) => mouse_error(e),
        Err(e) => mouse_error(e),
    }
}

/// `/mouse-move`: move the cursor to an absolute screen position.
pub async fn mouse_move_handler(OriginalUri(uri): OriginalUri) -> Response {
    let q = parse_query(uri.query().unwrap_or(""));
    let x = query_int(&q, "x");
    let y = query_int(&q, "y");
    let display = th_config::display();
    match tokio::task::spawn_blocking(move || with_mouse_lock(|| th_x11::mouse_move_to(&display, x, y)))
        .await
    {
        Ok(Ok(())) => write_ok(),
        Ok(Err(e)) => mouse_error(e),
        Err(e) => mouse_error(e),
    }
}

/// `/mouse-click`: click at the current cursor position.
pub async fn mouse_click_handler(OriginalUri(uri): OriginalUri) -> Response {
    let q = parse_query(uri.query().unwrap_or(""));
    let button = th_x11::mouse_button(q.get("button").map(String::as_str).unwrap_or(""));
    let display = th_config::display();
    match tokio::task::spawn_blocking(move || with_mouse_lock(|| th_x11::mouse_click(&display, button)))
        .await
    {
        Ok(Ok(())) => write_ok(),
        Ok(Err(e)) => mouse_error(e),
        Err(e) => mouse_error(e),
    }
}

/// `/mouse-press`: press a mouse button at the current cursor position.
pub async fn mouse_press_handler(OriginalUri(uri): OriginalUri) -> Response {
    let q = parse_query(uri.query().unwrap_or(""));
    let button = th_x11::mouse_button(q.get("button").map(String::as_str).unwrap_or(""));
    let display = th_config::display();
    match tokio::task::spawn_blocking(move || with_mouse_lock(|| th_x11::mouse_press(&display, button)))
        .await
    {
        Ok(Ok(())) => write_ok(),
        Ok(Err(e)) => mouse_error(e),
        Err(e) => mouse_error(e),
    }
}

/// `/mouse-release`: release the pressed mouse button.
pub async fn mouse_release_handler(OriginalUri(uri): OriginalUri) -> Response {
    let q = parse_query(uri.query().unwrap_or(""));
    let button = th_x11::mouse_button(q.get("button").map(String::as_str).unwrap_or(""));
    let display = th_config::display();
    match tokio::task::spawn_blocking(move || with_mouse_lock(|| th_x11::mouse_release(&display, button)))
        .await
    {
        Ok(Ok(())) => write_ok(),
        Ok(Err(e)) => mouse_error(e),
        Err(e) => mouse_error(e),
    }
}

/// `/mouse-scroll?x=&y=&dx=&dy=`: turn the wheel at a point of the screen.
pub async fn mouse_scroll_handler(OriginalUri(uri): OriginalUri) -> Response {
    let q = parse_query(uri.query().unwrap_or(""));
    let xs = q.get("x").map(String::as_str).unwrap_or("");
    let ys = q.get("y").map(String::as_str).unwrap_or("");
    let (x, y) = if !xs.is_empty() && !ys.is_empty() {
        (Some(th_x11::atoi_default(xs, 0)), Some(th_x11::atoi_default(ys, 0)))
    } else {
        (None, None)
    };
    let dy = th_x11::clamp_wheel(query_int(&q, "dy"));
    let dx = th_x11::clamp_wheel(query_int(&q, "dx"));
    let display = th_config::display();
    match tokio::task::spawn_blocking(move || with_mouse_lock(|| th_x11::mouse_scroll(&display, x, y, dx, dy)))
        .await
    {
        Ok(Ok(())) => write_ok(),
        Ok(Err(e)) => mouse_error(e),
        Err(e) => mouse_error(e),
    }
}
