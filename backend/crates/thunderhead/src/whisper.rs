//! Voice input endpoints (port of `backend/internal/http/whisper.go`).

use std::sync::Arc;
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::{FromRequest, Multipart, OriginalUri, Request, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::json;

use crate::api::require_auth;
use crate::respond::{json_ok, parse_json, write_json, write_json_error};
use crate::state::AppState;

/// One audio chunk posted to `/api/transcribe` is capped at 32 MiB.
pub const MAX_TRANSCRIBE_AUDIO_BYTES: usize = 32 << 20;

/// `GET /api/whisper/status`: the model catalog, what is downloaded, the
/// selection and whether the engine binary is present.
pub async fn whisper_status_handler(
    State(app): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_auth(&headers) {
        return resp;
    }
    if method != Method::GET {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    json_ok(&app.whisper_manager().status())
}

/// `/api/whisper/models/{id}`, `/api/whisper/models/{id}/download`,
/// `/api/whisper/models/{id}/cancel`.
pub async fn whisper_models_handler(
    State(app): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> Response {
    if let Err(resp) = require_auth(&headers) {
        return resp;
    }
    let rest = uri
        .path()
        .strip_prefix("/api/whisper/models/")
        .unwrap_or("")
        .trim_matches('/')
        .to_string();
    let parts: Vec<&str> = rest.split('/').collect();
    if parts.is_empty() || parts[0].is_empty() {
        return write_json_error(StatusCode::NOT_FOUND, "Whisper model id required");
    }
    let id = parts[0];
    let mgr = app.whisper_manager();

    if parts.len() == 2 {
        match parts[1] {
            "download" => {
                if method != Method::POST {
                    return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
                }
                if th_whisper::find_model(id).is_none() {
                    return write_json_error(
                        StatusCode::NOT_FOUND,
                        &th_whisper::err_unknown_model(id).to_string(),
                    );
                }
                if let Err(e) = mgr.start_download(id) {
                    return write_json_error(StatusCode::BAD_REQUEST, &e.to_string());
                }
                return write_json(StatusCode::ACCEPTED, &mgr.status());
            }
            "cancel" => {
                if method != Method::POST {
                    return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
                }
                mgr.cancel_download(id);
                return json_ok(&mgr.status());
            }
            _ => return write_json_error(StatusCode::NOT_FOUND, "Not found"),
        }
    }
    if parts.len() != 1 {
        return write_json_error(StatusCode::NOT_FOUND, "Not found");
    }
    match method {
        Method::DELETE => {
            if th_whisper::find_model(id).is_none() {
                return write_json_error(
                    StatusCode::NOT_FOUND,
                    &th_whisper::err_unknown_model(id).to_string(),
                );
            }
            if let Err(e) = mgr.delete(id) {
                return write_json_error(StatusCode::CONFLICT, &e.to_string());
            }
            json_ok(&mgr.status())
        }
        _ => write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
    }
}

/// `PUT /api/whisper/selection`: choose the model used for voice input.
pub async fn whisper_selection_handler(
    State(app): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = require_auth(&headers) {
        return resp;
    }
    if method != Method::PUT {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    #[derive(Deserialize, Default)]
    struct SelectionRequest {
        #[serde(default)]
        model: String,
    }
    let Some(req) = parse_json::<SelectionRequest>(&body) else {
        return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
    };
    let mgr = app.whisper_manager();
    if let Err(e) = mgr.select(req.model.trim()) {
        return write_json_error(StatusCode::BAD_REQUEST, &e.to_string());
    }
    json_ok(&mgr.status())
}

/// `POST /api/transcribe`: transcribe one short WAV recording locally.
pub async fn transcribe_handler(
    State(app): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
    req: Request,
) -> Response {
    if let Err(resp) = require_auth(&headers) {
        return resp;
    }
    if method != Method::POST {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    let mut multipart = match Multipart::from_request(req, &()).await {
        Ok(m) => m,
        Err(e) => {
            return write_json_error(
                StatusCode::BAD_REQUEST,
                &format!("Expected multipart form upload: {e}"),
            );
        }
    };
    let mut audio: Option<Vec<u8>> = None;
    loop {
        let field = match multipart.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(e) => {
                return write_json_error(
                    StatusCode::BAD_REQUEST,
                    &format!("Expected multipart form upload: {e}"),
                );
            }
        };
        let name = field.name().unwrap_or("").to_string();
        let data = match field.bytes().await {
            Ok(b) => b,
            Err(e) => {
                return write_json_error(
                    StatusCode::BAD_REQUEST,
                    &format!("Expected multipart form upload: {e}"),
                );
            }
        };
        if data.len() > MAX_TRANSCRIBE_AUDIO_BYTES {
            // Go's `http.MaxBytesReader` makes ParseMultipartForm fail with
            // "http: request body too large", which the handler reports as a
            // 400 with the multipart prefix.
            return write_json_error(
                StatusCode::BAD_REQUEST,
                "Expected multipart form upload: http: request body too large",
            );
        }
        if name == "file" {
            audio = Some(data.to_vec());
        }
    }
    let Some(audio) = audio else {
        return write_json_error(
            StatusCode::BAD_REQUEST,
            "Missing 'file' field: http: no such file",
        );
    };
    if audio.is_empty() {
        return write_json_error(StatusCode::BAD_REQUEST, "Empty audio");
    }
    let mgr = app.whisper_manager();
    let start = Instant::now();
    let ctx = th_core::Ctx::background();
    let result = tokio::task::spawn_blocking(move || mgr.transcribe(&ctx, &audio)).await;
    match result {
        Ok(Ok(text)) => json_ok(&json!({
            "text": text,
            "durationMs": start.elapsed().as_millis() as i64,
        })),
        Ok(Err(e)) => write_json_error(StatusCode::SERVICE_UNAVAILABLE, &e.to_string()),
        Err(e) => write_json_error(StatusCode::SERVICE_UNAVAILABLE, &e.to_string()),
    }
}
