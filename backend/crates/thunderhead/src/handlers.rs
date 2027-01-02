//! The main HTTP handlers (port of `backend/internal/http/handlers.go`).

use std::io::Cursor;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, FromRequest, Multipart, OriginalUri, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::buildinfo;
use crate::respond::{json_ok, json_raw, parse_json, text_error, write_json, write_json_error};
use crate::state::AppState;
use crate::websocket::parse_query;

/// `GET /screenshot`: capture the screen and return it as PNG.
pub async fn screenshot_handler() -> Response {
    // The capture (X11 round-trip) and the PNG encode (CPU) both run on the
    // blocking pool: doing the encode on a runtime worker stalled every other
    // request for the encode time (tens of ms per screenshot).
    let out = tokio::task::spawn_blocking(|| {
        let frame = th_x11::capture_x11_frame(&th_config::display())
            .map_err(|e| format!("Failed to capture screenshot: {e}"))?;
        th_x11::encode_to_png(&frame).map_err(|e| format!("Failed to encode image: {e}"))
    })
    .await;
    match out {
        Ok(Ok(png)) => {
            let mut resp = png.into_response();
            resp.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
            with_cors(resp)
        }
        Ok(Err(msg)) => with_cors(text_error(StatusCode::INTERNAL_SERVER_ERROR, &msg)),
        Err(e) => with_cors(text_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Failed to capture screenshot: {e}"),
        )),
    }
}

fn with_cors(mut resp: Response) -> Response {
    resp.headers_mut()
        .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    resp
}

#[derive(Deserialize, Default, Clone)]
pub struct LlmInputRequest {
    #[serde(default)]
    pub text: String,
    #[serde(rename = "sessionId", default)]
    pub session_id: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub provider: String,
    #[serde(rename = "thinkingLevel", default)]
    pub thinking_level: String,
    #[serde(rename = "executionEngine", default)]
    pub execution_engine: String,
    #[serde(rename = "executionEngineVersion", default)]
    pub execution_engine_version: String,
    /// What created the task: the web UI leaves it empty ("web"); an
    /// integration sends its id (e.g. "telegram").
    #[serde(default)]
    pub source: String,
}

/// The core of `POST /llm-input`: validate the model/engine selection, create
/// the task in the queue and broadcast it to the WebSocket clients.
///
/// `client_ip` is recorded in the session log (the HTTP handler passes the
/// request's remote address; the Telegram bot passes `"telegram"`). Returns
/// the response body, or the HTTP status and plain-text error message. Shared
/// by the HTTP handler and the Telegram bot so a task sent from Telegram is
/// created exactly like one sent from the UI.
pub fn submit_llm_input(
    received: &LlmInputRequest,
    client_ip: &str,
) -> Result<Value, (StatusCode, String)> {
    let source = match received.source.trim() {
        "" => "web",
        s => s,
    };
    // Resolve provider and model.
    let mut provider_name = received.provider.clone();
    let mut model_name = received.model.clone();
    if provider_name.is_empty()
        && !model_name.is_empty()
        && let Some(resolved) = th_config::resolve_provider_for_model(&model_name)
    {
        provider_name = resolved;
    }
    if provider_name.is_empty() && model_name.is_empty() {
        let (p, m) = th_config::get_default_provider_and_model();
        provider_name = p;
        model_name = m;
    } else if provider_name.is_empty() {
        let (p, _) = th_config::get_default_provider_and_model();
        provider_name = p;
    }

    // Resolve the execution engine before the credential check: engines that
    // work without an LLM do not need provider credentials.
    let mut engine_name = received.execution_engine.trim().to_string();
    let mut engine_version = received.execution_engine_version.trim().to_string();
    if engine_name.is_empty() {
        let info = th_task::default_info();
        engine_name = info.name;
        engine_version = info.version;
    } else if engine_version.is_empty() {
        let Some(engine) = th_task::lookup(&engine_name, "") else {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("Unknown execution engine {engine_name:?}"),
            ));
        };
        let info = engine.info();
        engine_name = info.name;
        engine_version = info.version;
    }
    let Some(engine) = th_task::lookup(&engine_name, &engine_version) else {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("Unknown execution engine {engine_name:?}/{engine_version:?}"),
        ));
    };
    let llm_optional = engine.llm_optional();

    if !llm_optional {
        let has_creds = th_config::get_provider_config(&provider_name)
            .map(|p| !p.api_key.is_empty())
            .unwrap_or(false);
        if !has_creds {
            return Err((
                StatusCode::BAD_REQUEST,
                format!(
                    "No API credentials configured for provider {provider_name:?} (model {model_name:?})"
                ),
            ));
        }
    }

    // Send the acknowledgment via WebSocket.
    let mut ack = serde_json::Map::new();
    if !received.text.is_empty() {
        ack.insert("Received llm input text".to_string(), json!(received.text));
    }
    th_task::broadcast(th_task::broadcast_message_json(
        "llmInputReceived",
        Value::Object(ack),
    ));

    let session_id = if received.session_id.is_empty() {
        "default".to_string()
    } else {
        received.session_id.clone()
    };
    // Go uses the request's remote address (`r.RemoteAddr`), without the port.
    th_storage::start_session_log(client_ip, &session_id);

    // Resolve the thinking level: only a level the model actually supports is
    // sent.
    let mut thinking_level = String::new();
    if let Some(levels) = th_config::thinking_levels_for_model(&model_name)
        && !levels.is_empty()
    {
        thinking_level = levels[0].clone();
        let requested = received.thinking_level.trim();
        for level in &levels {
            if requested.eq_ignore_ascii_case(level) {
                thinking_level = level.clone();
                break;
            }
        }
    }

    let new_task = th_task::create_task_with_engine(
        &received.text,
        &provider_name,
        &model_name,
        &thinking_level,
        &session_id,
        &engine_name,
        &engine_version,
        source,
    );
    eprintln!(
        "Created task {} with message: {} (provider: {}, model: {}, engine: {}/{}, source: {})",
        new_task.id, received.text, provider_name, model_name, engine_name, engine_version, source
    );
    th_task::enqueue_task(&new_task);

    Ok(json!([{
        "result": "Task queued successfully",
        "taskId": new_task.id,
        "sessionId": session_id,
        "model": new_task.model,
        "provider": new_task.provider,
        "thinkingLevel": new_task.thinking_level,
        "executionEngine": new_task.execution_engine,
        "executionEngineVersion": new_task.execution_engine_version,
    }]))
}

/// `POST /llm-input`: a new task for the user's prompt.
pub async fn llm_input_handler(
    State(_app): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    _headers: HeaderMap,
    body: Bytes,
) -> Response {
    let received = parse_json::<LlmInputRequest>(&body).unwrap_or_default();
    // Go uses the request's remote address (`r.RemoteAddr`), without the port.
    let client_ip = addr.ip().to_string();
    match submit_llm_input(&received, &client_ip) {
        Ok(response) => json_raw(StatusCode::OK, &response),
        Err((status, message)) => text_error(status, &message),
    }
}

/// `GET /execution-engines`: all registered execution engines and the default.
pub async fn execution_engines_handler() -> Response {
    let info = th_task::default_info();
    let payload = json!({
        "defaultEngine": info.name,
        "defaultVersion": info.version,
        "engines": th_task::list(),
    });
    json_raw(StatusCode::OK, &payload)
}

/// `GET /models`: the available models and whether their providers have
/// credentials configured.
pub async fn models_handler() -> Response {
    let (default_provider, default_model) = th_config::get_default_provider_and_model();
    let payload = json!({
        "defaultProvider": default_provider,
        "defaultModel": default_model,
        "models": th_config::get_available_models(),
    });
    json_raw(StatusCode::OK, &payload)
}

/// `GET` and `POST /artifacts`: list or upload persistent task artifacts.
pub async fn artifacts_handler(
    State(_app): State<Arc<AppState>>,
    method: Method,
    OriginalUri(uri): OriginalUri,
    req: Request,
) -> Response {
    match method {
        Method::GET => {
            let query = parse_query(uri.query().unwrap_or(""));
            let task_id = query.get("taskId").cloned().unwrap_or_default();
            // Walks the artifacts directory (file stats for every artifact):
            // keep it off the async runtime.
            let listed = tokio::task::spawn_blocking(move || th_storage::list_artifacts(&task_id)).await;
            match listed {
                Ok(Ok(artifacts)) => {
                    let payload = json!({
                        "artifactsDir": th_config::get_artifacts_dir(),
                        "artifacts": artifacts,
                    });
                    json_raw(StatusCode::OK, &payload)
                }
                Ok(Err(e)) => text_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("Failed to list artifacts: {e}"),
                ),
                Err(e) => text_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("Failed to list artifacts: {e}"),
                ),
            }
        }
        Method::POST => {
            let mut multipart = match Multipart::from_request(req, &()).await {
                Ok(m) => m,
                Err(e) => {
                    return text_error(
                        StatusCode::BAD_REQUEST,
                        &format!("Expected multipart form upload: {e}"),
                    );
                }
            };
            let mut task_id = String::new();
            let mut file: Option<(String, Vec<u8>)> = None;
            loop {
                let field = match multipart.next_field().await {
                    Ok(Some(f)) => f,
                    Ok(None) => break,
                    Err(e) => {
                        return text_error(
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
                        return text_error(
                            StatusCode::BAD_REQUEST,
                            &format!("Expected multipart form upload: {e}"),
                        );
                    }
                };
                if let Some(file_name) = file_name {
                    // Go's `r.FormFile("file")`: only the part named `file`,
                    // and the first one wins.
                    if name == "file" && file.is_none() {
                        file = Some((file_name, data.to_vec()));
                    }
                } else if name == "taskId" {
                    task_id = String::from_utf8_lossy(&data).to_string();
                }
            }
            let Some((file_name, data)) = file else {
                return text_error(
                    StatusCode::BAD_REQUEST,
                    "Missing 'file' field: http: no such file",
                );
            };
            let mut reader = Cursor::new(data);
            match th_storage::save_artifact(&task_id, &file_name, &mut reader) {
                Ok(info) => json_raw(StatusCode::CREATED, &info),
                Err(e) => text_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("Failed to save artifact: {e}"),
                ),
            }
        }
        _ => text_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
    }
}

/// `/artifacts/`: serve a saved artifact file by relative path (Go's
/// `http.ServeFile`). A request to `/artifacts/` itself is the list/upload
/// endpoint (`ArtifactsHandler`), as in Go.
pub async fn artifact_download_handler(
    State(app): State<Arc<AppState>>,
    method: Method,
    OriginalUri(uri): OriginalUri,
    req: Request,
) -> Response {
    let rel_path = uri
        .path()
        .strip_prefix("/artifacts/")
        .unwrap_or("")
        .to_string();
    if rel_path.is_empty() {
        return artifacts_handler(State(app), method, OriginalUri(uri), req).await;
    }
    // Go's `http.ServeFile` only serves GET and HEAD.
    if method != Method::GET && method != Method::HEAD {
        return text_error(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed");
    }
    let clean = clean_path(&rel_path);
    if clean.starts_with("..") || clean.starts_with('/') {
        return text_error(StatusCode::BAD_REQUEST, "Invalid artifact path");
    }
    let full = format!("{}/{}", th_config::get_artifacts_dir().trim_end_matches('/'), clean);
    match tokio::fs::read(&full).await {
        Ok(data) => {
            let ct = content_type_for(&full)
                .map(str::to_string)
                .unwrap_or_else(|| sniff_content_type(&data).to_string());
            let len = data.len();
            let mut resp = if method == Method::HEAD {
                StatusCode::OK.into_response()
            } else {
                data.into_response()
            };
            resp.headers_mut().insert(header::CONTENT_LENGTH, HeaderValue::from(len));
            if let Ok(v) = HeaderValue::from_str(&ct) {
                resp.headers_mut().insert(header::CONTENT_TYPE, v);
            }
            resp
        }
        Err(_) => text_error(StatusCode::NOT_FOUND, "404 page not found"),
    }
}

/// Go's `http.DetectContentType` for the types an artifact can be.
fn sniff_content_type(data: &[u8]) -> &'static str {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "image/png";
    }
    if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return "image/jpeg";
    }
    if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        return "image/gif";
    }
    if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return "image/webp";
    }
    if data.starts_with(b"%PDF-") {
        return "application/pdf";
    }
    if data.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return "video/webm";
    }
    if data.starts_with(b"<!DOCTYPE HTML") || data.starts_with(b"<HTML") || data.starts_with(b"<html") {
        return "text/html; charset=utf-8";
    }
    "application/octet-stream"
}

/// Go's `filepath.Clean` for relative paths.
pub fn clean_path(p: &str) -> String {
    let rooted = p.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if let Some(last) = parts.last()
                    && *last != ".."
                {
                    parts.pop();
                    continue;
                }
                if !rooted {
                    parts.push("..");
                }
            }
            s => parts.push(s),
        }
    }
    let out = parts.join("/");
    if rooted { format!("/{out}") } else if out.is_empty() { ".".to_string() } else { out }
}

fn content_type_for(path: &str) -> Option<&'static str> {
    let ext = std::path::Path::new(path).extension()?.to_str()?.to_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "json" => "application/json",
        "txt" | "log" => "text/plain; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "pdf" => "application/pdf",
        "webm" => "video/webm",
        "mp4" => "video/mp4",
        _ => return None,
    })
}

/// Cancels a running or queued task and broadcasts the `canceled` update
/// (the core of `GET /task-cancel`, shared with the Telegram bot). Returns
/// whether the task was canceled.
pub fn cancel_task_by_id(task_id: &str) -> bool {
    let success = th_task::cancel_task(task_id);
    if success {
        let (
            message,
            detail,
            model,
            thinking_level,
            engine_name,
            engine_version,
            session_id,
            source,
        ) = match th_task::get_task(task_id) {
            Some(t) => {
                let detail = if t.detail.is_empty() {
                    "Task canceled by user".to_string()
                } else {
                    t.detail.clone()
                };
                (
                    t.message,
                    detail,
                    t.model,
                    t.thinking_level,
                    t.execution_engine,
                    t.execution_engine_version,
                    t.session_id,
                    t.source,
                )
            }
            None => (
                String::new(),
                "Task canceled by user".to_string(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
            ),
        };
        th_task::broadcast(th_task::task_update_json(
            task_id,
            "canceled",
            &message,
            &detail,
            &model,
            &thinking_level,
            &engine_name,
            &engine_version,
            &session_id,
            &source,
        ));
    }
    success
}

/// `GET /task-cancel?taskId=...`: cancel a running or queued task.
pub async fn task_cancel_handler(OriginalUri(uri): OriginalUri) -> Response {
    let query = parse_query(uri.query().unwrap_or(""));
    let task_id = query.get("taskId").cloned().unwrap_or_default();
    if task_id.is_empty() {
        return text_error(StatusCode::BAD_REQUEST, "taskId parameter is required");
    }
    let success = cancel_task_by_id(&task_id);
    let result = if success {
        "Task canceled successfully"
    } else {
        "Task not found or already completed/canceled"
    };
    json_raw(StatusCode::OK, &json!([{ "result": result, "taskId": task_id }]))
}

/// `POST /user-assist`: inject a message into a running task.
pub async fn user_assist_handler(body: Bytes) -> Response {
    #[derive(Deserialize, Default)]
    struct UserAssistRequest {
        #[serde(rename = "taskId", default)]
        task_id: String,
        #[serde(default)]
        message: String,
    }
    let Some(request) = parse_json::<UserAssistRequest>(&body) else {
        return text_error(StatusCode::BAD_REQUEST, "Invalid JSON request");
    };
    if request.task_id.is_empty() || request.message.is_empty() {
        return text_error(StatusCode::BAD_REQUEST, "taskId and message are required");
    }
    eprintln!(
        "Received user-assist message for task {}: {}",
        request.task_id, request.message
    );
    let accepted = th_task::add_user_assist_message(&request.task_id, &request.message);
    let response = json!({
        "result": "User-assist message processed",
        "taskId": request.task_id,
        "accepted": accepted,
    });
    json_raw(StatusCode::OK, &response)
}

/// `GET /ping`.
pub async fn ping_handler() -> Response {
    StatusCode::OK.into_response()
}

/// `GET /api/version`: the backend's version (release number plus build time).
pub async fn version_handler(method: Method) -> Response {
    if method != Method::GET {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    json_ok(&json!({
        "name": "thunderhead-backend",
        "version": buildinfo::VERSION,
        "buildTime": buildinfo::build_time(),
        "full": buildinfo::string(),
    }))
}

/// `GET /execution-state`: the live task/queue/subtask state.
pub async fn execution_state_handler() -> Response {
    let state = th_task::get_execution_state();
    with_cors(json_raw(StatusCode::OK, &state))
}

/// `GET /video2`: capture, find dominant colors and draw bounding boxes.
pub async fn video2_handler() -> Response {
    crate::respond::blocking(move || {
        // Already on the blocking pool: the capture (X11), the vision work and
        // the PNG encode all run here.
        let img = match th_x11::capture_x11_frame(&th_config::display()) {
            Ok(img) => img,
            Err(e) => {
                return text_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("Failed to capture screenshot with BB: {e}"),
                );
            }
        };
        // Convert to grayscale, then back to RGBA.
        let gray = th_x11::convert_to_grayscale(&img);
        let mut rgba = th_core::Frame::new(img.w, img.h);
        for y in 0..img.h as i32 {
            for x in 0..img.w as i32 {
                let v = gray.at(x, y);
                rgba.set(x, y, [v, v, v, 255]);
            }
        }
        let mut dominant = th_vision::find_dominant_colors(&rgba);
        dominant.truncate(20);

        let mut draw_img = rgba.clone();
        let mut bb_counter = 1i32;
        for color in dominant {
            let mask = th_vision::create_mask(&rgba, color, 0);
            let mut components = th_vision::find_connected_components(&mask);
            let mask2 = th_vision::create_mask(&rgba, color, 80);
            components.extend(th_vision::find_connected_components(&mask2));
            for component in components {
                let percentage = th_vision::calculate_percentage(&component, &mask);
                if percentage < 80.0 {
                    continue;
                }
                let (x1, y1, x2, y2) = th_vision::find_bounding_box(&component);
                let absy = (y2 - y1).abs();
                let absx = (x2 - x1).abs();
                if absy < 10 || absx < 10 {
                    continue;
                }
                th_vision::draw_bounding_box(&mut draw_img, x1, y1, x2, y2, [255, 0, 132, 255]);
                if absy >= 25 && absx >= 25 {
                    th_vision::draw_bounding_box(&mut draw_img, x1 + 1, y1 + 1, x1 + 15, y1 + 15, [12, 236, 28, 255]);
                    let _ = bb_counter;
                    bb_counter += 1;
                }
            }
        }
        match th_x11::encode_to_png(&draw_img) {
            Ok(png) => {
                let mut resp = png.into_response();
                resp.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
                resp
            }
            Err(e) => text_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("Failed to encode image: {e}")),
        }
    }).await
}

/// Keep `write_json` reachable for the modules that only use the helpers
/// through here.
pub fn ok_response(value: &Value) -> Response {
    write_json(StatusCode::OK, value)
}
