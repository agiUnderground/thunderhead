//! Session recordings endpoints (port of `backend/internal/http/recordings.go`).

use std::io::Cursor;

use axum::extract::{FromRequest, Multipart, Request};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use chrono::{DateTime, Utc};

use crate::api::require_auth;
use crate::respond::{json_ok, write_json, write_json_error};

/// A single recording upload is capped at 2 GiB.
pub const MAX_RECORDING_UPLOAD_BYTES: usize = 2 << 30;

/// `GET` and `POST /api/recordings`: list and upload session recordings.
pub async fn recordings_handler(
    method: Method,
    headers: HeaderMap,
    req: Request,
) -> Response {
    if let Err(resp) = require_auth(&headers) {
        return resp;
    }
    match method {
        Method::GET => match th_storage::list_session_recordings() {
            Ok(recordings) => json_ok(&serde_json::json!({ "recordings": recordings })),
            Err(e) => write_json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("Failed to list recordings: {e}"),
            ),
        },
        Method::POST => {
            let mut multipart = match Multipart::from_request(req, &()).await {
                Ok(m) => m,
                Err(e) => {
                    return write_json_error(
                        StatusCode::BAD_REQUEST,
                        &format!("Expected multipart form upload: {e}"),
                    );
                }
            };
            let mut fields: std::collections::HashMap<String, String> = std::collections::HashMap::new();
            let mut file: Option<(String, Vec<u8>)> = None;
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
                let file_name = field.file_name().map(str::to_string);
                let data = match field.bytes().await {
                    Ok(b) => b,
                    Err(e) => {
                        return write_json_error(
                            StatusCode::BAD_REQUEST,
                            &format!("Expected multipart form upload: {e}"),
                        );
                    }
                };
                if data.len() > MAX_RECORDING_UPLOAD_BYTES {
                    // Go's `http.MaxBytesReader` makes ParseMultipartForm fail
                    // with "http: request body too large".
                    return write_json_error(
                        StatusCode::BAD_REQUEST,
                        "Expected multipart form upload: http: request body too large",
                    );
                }
                if let Some(file_name) = file_name {
                    if name == "file" && file.is_none() {
                        file = Some((file_name, data.to_vec()));
                    }
                } else {
                    fields.insert(name, String::from_utf8_lossy(&data).to_string());
                }
            }
            let Some((file_name, data)) = file else {
                return write_json_error(
                    StatusCode::BAD_REQUEST,
                    "Missing 'file' field: http: no such file",
                );
            };

            let mut started_at = Utc::now();
            let raw_started = fields.get("startedAt").map(|s| s.trim()).unwrap_or("");
            if !raw_started.is_empty() {
                match DateTime::parse_from_rfc3339(raw_started) {
                    Ok(t) => started_at = t.with_timezone(&Utc),
                    Err(_) => {
                        return write_json_error(
                            StatusCode::BAD_REQUEST,
                            "Invalid startedAt (RFC3339 expected)",
                        );
                    }
                }
            }
            let mut session = fields.get("sessionIp").map(|s| s.trim().to_string()).unwrap_or_default();
            if session.is_empty() {
                session = fields.get("sessionId").map(|s| s.trim().to_string()).unwrap_or_default();
            }
            let ext = std::path::Path::new(&file_name)
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let mut reader = Cursor::new(data);
            if fields.get("append").map(String::as_str) == Some("1") {
                let name = fields.get("name").map(|s| s.trim().to_string()).unwrap_or_default();
                return match th_storage::append_session_recording_chunk(
                    &name,
                    started_at,
                    &session,
                    &ext,
                    &mut reader,
                ) {
                    Ok(info) => json_ok(&info),
                    Err(e) => write_json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        &format!("Failed to append recording chunk: {e}"),
                    ),
                };
            }
            match th_storage::save_session_recording(started_at, &session, &ext, &mut reader) {
                Ok(info) => write_json(StatusCode::CREATED, &info),
                Err(e) => write_json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("Failed to save recording: {e}"),
                ),
            }
        }
        _ => write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
    }
}
