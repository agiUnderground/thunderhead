//! Response helpers matching the Go handlers' exact headers and bodies.

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

use serde::Serialize;
use serde_json::{json, Value};

/// `writeJSON`: `Content-Type: application/json`, the status, the JSON and a
/// trailing newline (Go's `json.NewEncoder(...).Encode`).
pub fn write_json<T: Serialize>(status: StatusCode, value: &T) -> Response {
    match serde_json::to_vec(value) {
        Ok(mut body) => {
            body.push(b'\n');
            raw_json(status, body)
        }
        Err(e) => text_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("Failed to encode JSON: {e}")),
    }
}

/// `writeJSON` with 200 OK.
pub fn json_ok<T: Serialize>(value: &T) -> Response {
    write_json(StatusCode::OK, value)
}

/// `writeJSONError`: `{"error": msg}` with the given status.
pub fn write_json_error(status: StatusCode, msg: &str) -> Response {
    write_json(status, &json!({ "error": msg }))
}

/// `json.Marshal` + `w.Write`: JSON without status change and without a
/// trailing newline.
pub fn raw_json(status: StatusCode, body: Vec<u8>) -> Response {
    let mut resp = body.into_response();
    *resp.status_mut() = status;
    resp.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    resp
}

/// Marshal a value and write it like `json.Marshal` + `w.Write` (no newline).
pub fn json_raw<T: Serialize>(status: StatusCode, value: &T) -> Response {
    match serde_json::to_vec(value) {
        Ok(body) => raw_json(status, body),
        Err(e) => text_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("Failed to encode JSON: {e}")),
    }
}

/// Go's `http.Error`: plain text with the message and a newline.
pub fn text_error(status: StatusCode, msg: &str) -> Response {
    let mut resp = format!("{msg}\n").into_response();
    *resp.status_mut() = status;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    resp
}

/// Parse a JSON request body; `None` when it is not valid JSON (`Invalid
/// JSON payload` in the Go handlers).
pub fn parse_json<T: serde::de::DeserializeOwned>(body: &[u8]) -> Option<T> {
    serde_json::from_slice::<T>(body).ok()
}

/// A JSON value from a slice (`Value` for generic payloads).
pub fn json_value(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap_or(Value::Null)
}

/// Runs blocking work (CPU-bound engine calls, X11 round-trips, SQLite, file
/// system) on tokio's blocking pool so it cannot stall the async workers that
/// also serve `/ws`, `/ws/video` and the lightweight API endpoints. A panic
/// inside the closure becomes a 500 instead of killing the connection.
pub async fn blocking<F>(f: F) -> Response
where
    F: FnOnce() -> Response + Send + 'static,
{
    match tokio::task::spawn_blocking(f).await {
        Ok(resp) => resp,
        Err(e) => text_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("request handler failed: {e}"),
        ),
    }
}
