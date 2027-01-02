//! Auth, preferences, workspaces, inventory, disposable containers and
//! capabilities (port of `backend/internal/http/api.go`).

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{OriginalUri, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{json, Value};
use th_db::{DbError, User};

use crate::disposable::{DisposableError, MAX_CONFIG_BYTES};
use crate::respond::{json_ok, json_raw, parse_json, text_error, write_json, write_json_error};
use crate::state::AppState;

/// The session cookie name.
pub const AUTH_COOKIE_NAME: &str = "ua_session";

/// `extractAuthToken`: a `Bearer` Authorization header, else the session
/// cookie.
pub fn extract_auth_token(headers: &HeaderMap) -> String {
    if let Some(auth) = headers.get(axum::http::header::AUTHORIZATION).and_then(|v| v.to_str().ok())
        && !auth.is_empty()
        && auth.to_ascii_lowercase().starts_with("bearer ")
    {
        return auth[7..].trim().to_string();
    }
    for value in headers.get_all(axum::http::header::COOKIE) {
        let Ok(cookie) = value.to_str() else { continue };
        for part in cookie.split(';') {
            let part = part.trim();
            if let Some((name, val)) = part.split_once('=')
                && name == AUTH_COOKIE_NAME
                && !val.is_empty()
            {
                return val.to_string();
            }
        }
    }
    String::new()
}

fn session_cookie(token: &str, max_age: i64) -> String {
    format!("{AUTH_COOKIE_NAME}={token}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax")
}

fn set_auth_cookie(resp: &mut Response, token: &str) {
    let max_age = th_db::SESSION_TTL.as_secs() as i64;
    if let Ok(value) = axum::http::HeaderValue::from_str(&session_cookie(token, max_age)) {
        resp.headers_mut().append(axum::http::header::SET_COOKIE, value);
    }
}

fn clear_auth_cookie(resp: &mut Response) {
    if let Ok(value) = axum::http::HeaderValue::from_str(&session_cookie("", 0)) {
        resp.headers_mut().append(axum::http::header::SET_COOKIE, value);
    }
}

/// Validate the session token; on failure return the 401 response.
pub fn require_auth(headers: &HeaderMap) -> Result<(User, th_db::AuthSession), Response> {
    let token = extract_auth_token(headers);
    match th_db::validate_auth_session(&token) {
        Ok((user, sess)) => Ok((user, sess)),
        Err(_) => Err(write_json_error(StatusCode::UNAUTHORIZED, "Unauthorized")),
    }
}

#[derive(Deserialize)]
struct Credentials {
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
}

/// `POST /api/auth/register`.
pub async fn auth_register_handler(method: Method, headers: HeaderMap, body: Bytes) -> Response {
    crate::respond::blocking(move || {
        if method != Method::POST {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let Some(req) = parse_json::<Credentials>(&body) else {
            return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
        };
        let user = match th_db::register_user(&req.username, &req.password) {
            Ok(user) => user,
            Err(DbError::UserExists) => {
                return write_json_error(StatusCode::CONFLICT, "Username already exists");
            }
            Err(e) => return write_json_error(StatusCode::BAD_REQUEST, &e.to_string()),
        };
        let sess = match th_db::create_auth_session(&user.id, th_db::SESSION_TTL) {
            Ok(s) => s,
            Err(_) => return write_json_error(StatusCode::INTERNAL_SERVER_ERROR, "Failed to create session"),
        };
        // Per-account XDG directories: config, data, state and cache live
        // under `<root>/users/<hash-of-username>/` for the account that is
        // logged in. Switch to this account, reopen the concept space in its
        // data dir, then encrypt / unlock its config with the password.
        if let Err(e) = th_config::activate_user_with_password(&user.username, Some(&req.password))
        {
            eprintln!("activate account directories failed: {e}");
        }
        th_engine::set_default(None);
        // A fresh install's plaintext config.json is encrypted with this
        // account's password now (config.json is encrypted at rest with the
        // password of the account that logs in); the LLM providers reload with
        // the keys it holds.
        match th_config::unlock_config(&req.password) {
            Ok(true) => {
                let _ = th_llm::reload_llm();
            }
            Ok(false) => {}
            Err(e) => eprintln!("config unlock/encrypt failed: {e}"),
        }
        let payload = json!({
            "token": sess.token,
            // Go's AuthSession.ExpiresAt is an int64 Unix-ms number, not a date
            // string (the UI compares it with Date.now()).
            "expiresAt": sess.expires_at,
            "user": user,
        });
        let mut resp = write_json(StatusCode::CREATED, &payload);
        set_auth_cookie(&mut resp, &sess.token);
        let _ = headers;
        resp
    }).await
}

/// `POST /api/auth/login`.
pub async fn auth_login_handler(method: Method, body: Bytes) -> Response {
    crate::respond::blocking(move || {
        if method != Method::POST {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let Some(req) = parse_json::<Credentials>(&body) else {
            return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
        };
        let user = match th_db::authenticate_user(&req.username, &req.password) {
            Ok(user) => user,
            Err(_) => return write_json_error(StatusCode::UNAUTHORIZED, "Invalid username or password"),
        };
        let sess = match th_db::create_auth_session(&user.id, th_db::SESSION_TTL) {
            Ok(s) => s,
            Err(_) => return write_json_error(StatusCode::INTERNAL_SERVER_ERROR, "Failed to create session"),
        };
        // Per-account XDG directories (config, data, state, cache under
        // `<root>/users/<hash-of-username>/`): switch to this account and
        // reopen the concept space in its data dir.
        if let Err(e) = th_config::activate_user_with_password(&user.username, Some(&req.password))
        {
            eprintln!("activate account directories failed: {e}");
        }
        th_engine::set_default(None);
        // The config file is encrypted at rest with the password of the
        // account that encrypts it (the first login after install): a login
        // with that password unlocks it (a per-boot unlock after a restart)
        // and reloads the LLM providers with the keys it holds; a plaintext
        // file from before the encryption existed is encrypted right here.
        match th_config::unlock_config(&req.password) {
            Ok(true) => {
                let _ = th_llm::reload_llm();
            }
            Ok(false) => {}
            Err(e) => eprintln!("config unlock failed: {e}"),
        }
        let payload = json!({
            "token": sess.token,
            "expiresAt": sess.expires_at,
            "user": user,
        });
        let mut resp = write_json(StatusCode::OK, &payload);
        set_auth_cookie(&mut resp, &sess.token);
        resp
    }).await
}

/// `GET /api/auth/me`.
pub async fn auth_me_handler(method: Method, headers: HeaderMap) -> Response {
    crate::respond::blocking(move || {
        if method != Method::GET {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let (user, sess) = match require_auth(&headers) {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        json_ok(&json!({ "user": user, "expiresAt": sess.expires_at }))
    }).await
}

/// `POST /api/auth/logout`.
pub async fn auth_logout_handler(method: Method, headers: HeaderMap) -> Response {
    crate::respond::blocking(move || {
        if method != Method::POST {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let token = extract_auth_token(&headers);
        if !token.is_empty() {
            let _ = th_db::delete_auth_session(&token);
        }
        let mut resp = json_ok(&json!({ "result": "logged out" }));
        clear_auth_cookie(&mut resp);
        resp
    }).await
}

#[derive(Deserialize)]
struct PreferencesRequest {
    #[serde(rename = "activeWorkspaceId", default)]
    active_workspace_id: Option<String>,
    #[serde(rename = "starredModels", default)]
    starred_models: Option<Vec<String>>,
}

/// `PUT /api/user/preferences`.
pub async fn user_preferences_handler(method: Method, headers: HeaderMap, body: Bytes) -> Response {
    crate::respond::blocking(move || {
        if method != Method::PUT {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let (user, _) = match require_auth(&headers) {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        let Some(req) = parse_json::<PreferencesRequest>(&body) else {
            return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
        };
        if req.active_workspace_id.is_none() && req.starred_models.is_none() {
            return write_json_error(
                StatusCode::BAD_REQUEST,
                "Nothing to update: expected activeWorkspaceId or starredModels",
            );
        }
        let mut resp = json!({ "result": "saved" });
        if let Some(ws) = &req.active_workspace_id
            && let Err(e) = th_db::set_active_workspace(&user.id, ws)
        {
            return write_json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string());
        }
        if let Some(models) = &req.starred_models {
            let starred = th_db::normalize_starred_models(models);
            if let Err(e) = th_db::set_starred_models(&user.id, &starred) {
                return write_json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string());
            }
            resp["starredModels"] = json!(starred);
        }
        json_ok(&resp)
    }).await
}

/// `GET` and `POST /api/workspaces`.
pub async fn workspaces_handler(
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    crate::respond::blocking(move || {
        let (user, _) = match require_auth(&headers) {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        match method {
            Method::GET => match th_db::list_workspaces(&user.id) {
                Ok(workspaces) => json_ok(&json!({ "workspaces": workspaces })),
                Err(e) => write_json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            },
            Method::POST => {
                let Some(req) = parse_json::<WorkspaceName>(&body) else {
                    return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
                };
                match th_db::create_workspace(&user.id, &req.name) {
                    Ok(ws) => write_json(StatusCode::CREATED, &ws),
                    Err(e) => write_json_error(StatusCode::BAD_REQUEST, &e.to_string()),
                }
            }
            _ => write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
        }
    }).await
}

#[derive(Deserialize)]
struct WorkspaceName {
    #[serde(default)]
    name: String,
}

/// `/api/workspaces/{id}`, `/api/workspaces/{id}/state`,
/// `/api/workspaces/{id}/selection`.
pub async fn workspace_by_id_handler(
    State(_app): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    body: Bytes,
) -> Response {
    crate::respond::blocking(move || {
        let (user, _) = match require_auth(&headers) {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        let path = uri.path();
        let rest = path.strip_prefix("/api/workspaces/").unwrap_or("");
        let parts: Vec<&str> = rest.trim_matches('/').split('/').collect();
        if parts.is_empty() || parts[0].is_empty() {
            return write_json_error(StatusCode::NOT_FOUND, "Workspace ID required");
        }
        let ws_id = parts[0];

        // /api/workspaces/{id}/selection
        if parts.len() == 2 && parts[1] == "selection" {
            if method != Method::PUT {
                return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
            }
            let Some(sel) = parse_json::<th_db::WorkspaceSelection>(&body) else {
                return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
            };
            return match th_db::set_workspace_selection(&user.id, ws_id, &sel) {
                Ok(()) => json_ok(&json!({ "result": "saved" })),
                Err(e) => write_json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            };
        }

        // /api/workspaces/{id}/state
        if parts.len() == 2 && parts[1] == "state" {
            if method != Method::PUT {
                return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
            }
            let Some(req) = parse_json::<WorkspaceStateRequest>(&body) else {
                return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
            };
            return match th_db::save_workspace_state(
                &user.id,
                ws_id,
                &req.sessions,
                &req.tasks,
                req.fps,
                req.token_usage,
                req.network_usage,
            ) {
                Ok(()) => json_ok(&json!({ "result": "saved" })),
                Err(DbError::NotFound) => write_json_error(StatusCode::NOT_FOUND, "Workspace not found"),
                Err(e) => write_json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            };
        }

        if parts.len() != 1 {
            return write_json_error(StatusCode::NOT_FOUND, "Not found");
        }

        match method {
            Method::PATCH => {
                let Some(req) = parse_json::<WorkspaceName>(&body) else {
                    return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
                };
                match th_db::rename_workspace(&user.id, ws_id, &req.name) {
                    Ok(()) => json_ok(&json!({ "result": "updated" })),
                    Err(DbError::NotFound) => write_json_error(StatusCode::NOT_FOUND, "Workspace not found"),
                    Err(e) => write_json_error(StatusCode::BAD_REQUEST, &e.to_string()),
                }
            }
            Method::DELETE => match th_db::delete_workspace(&user.id, ws_id) {
                Ok(()) => json_ok(&json!({ "result": "deleted" })),
                Err(DbError::NotFound) => write_json_error(StatusCode::NOT_FOUND, "Workspace not found"),
                Err(DbError::CannotDeleteLast) => {
                    write_json_error(StatusCode::BAD_REQUEST, &DbError::CannotDeleteLast.to_string())
                }
                Err(e) => write_json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            },
            _ => write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
        }
    }).await
}

#[derive(Deserialize, Default)]
struct WorkspaceStateRequest {
    #[serde(default)]
    sessions: Vec<th_db::WorkspaceSession>,
    #[serde(default)]
    tasks: Vec<th_db::WorkspaceTask>,
    #[serde(default)]
    fps: i32,
    #[serde(rename = "tokenUsage", default)]
    token_usage: i64,
    #[serde(rename = "networkUsage", default)]
    network_usage: i64,
}

#[derive(Deserialize)]
struct InventoryRequest {
    #[serde(default)]
    name: String,
    #[serde(default)]
    ip: String,
    #[serde(default)]
    description: String,
}

/// `GET` and `POST /api/inventory`.
pub async fn inventory_handler(
    State(app): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (user, _) = match require_auth(&headers) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match method {
        Method::GET => {
            // Rows of disposable containers that are gone (a controller
            // restart purges them) go too.
            let disposable = app.disposable();
            if disposable.configured()
                // Go gives the controller 3 seconds here (`context.WithTimeout`).
                && let Ok(Ok(ids)) =
                    tokio::time::timeout(Duration::from_secs(3), disposable.list()).await
            {
                let _ = th_db::delete_missing_disposable_inventory_servers(&ids);
            }
            match th_db::list_inventory(&user.id) {
                Ok(servers) => json_ok(&json!({ "servers": servers })),
                Err(e) => write_json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            }
        }
        Method::POST => {
            let Some(req) = parse_json::<InventoryRequest>(&body) else {
                return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
            };
            match th_db::create_inventory_server(&user.id, &req.name, &req.ip, &req.description) {
                Ok(srv) => write_json(StatusCode::CREATED, &srv),
                Err(e) => write_json_error(StatusCode::BAD_REQUEST, &e.to_string()),
            }
        }
        _ => write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
    }
}

/// `PATCH` and `DELETE /api/inventory/{id}`.
pub async fn inventory_by_id_handler(
    State(app): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    body: Bytes,
) -> Response {
    let (user, _) = match require_auth(&headers) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let id = uri
        .path()
        .strip_prefix("/api/inventory/")
        .unwrap_or("")
        .trim_matches('/')
        .to_string();
    if id.is_empty() || id.contains('/') {
        return write_json_error(StatusCode::NOT_FOUND, "Server ID required");
    }
    let existing = match th_db::get_inventory_server(&user.id, &id) {
        Ok(s) => s,
        Err(DbError::NotFound) => return write_json_error(StatusCode::NOT_FOUND, "Server not found"),
        Err(e) => return write_json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    match method {
        Method::PATCH => {
            if existing.is_disposable {
                return write_json_error(
                    StatusCode::BAD_REQUEST,
                    "Disposable containers cannot be edited. Destroy it and create a new one.",
                );
            }
            let Some(req) = parse_json::<InventoryRequest>(&body) else {
                return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
            };
            match th_db::update_inventory_server(&user.id, &id, &req.name, &req.ip, &req.description) {
                Ok(srv) => json_ok(&srv),
                Err(DbError::NotFound) => write_json_error(StatusCode::NOT_FOUND, "Server not found"),
                Err(e) => write_json_error(StatusCode::BAD_REQUEST, &e.to_string()),
            }
        }
        Method::DELETE => match delete_inventory_server_for_user(&app, &user.id, &id).await {
            Ok(()) => json_ok(&json!({ "result": "deleted" })),
            Err((status, msg)) => write_json_error(status, &msg),
        },
        _ => write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
    }
}

/// Destroys the container behind a disposable inventory row (when it has
/// one) and deletes the row: the core of `DELETE /api/inventory/{id}`,
/// shared with the Telegram bot.
pub async fn delete_inventory_server_for_user(
    app: &Arc<AppState>,
    user_id: &str,
    id: &str,
) -> Result<(), (StatusCode, String)> {
    let existing = match th_db::get_inventory_server(user_id, id) {
        Ok(s) => s,
        Err(DbError::NotFound) => {
            return Err((StatusCode::NOT_FOUND, "Server not found".to_string()));
        }
        Err(e) => return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
    };
    if existing.is_disposable && !existing.container_id.is_empty() {
        // Destroy the container first. If that fails the row is kept so the
        // user can retry instead of leaking a running container.
        if let Err(e) = destroy_disposable(app, &existing.container_id).await {
            return Err((
                StatusCode::BAD_GATEWAY,
                format!("Could not destroy container: {e}"),
            ));
        }
    }
    match th_db::delete_inventory_server(user_id, id) {
        Ok(()) => Ok(()),
        Err(DbError::NotFound) => Err((StatusCode::NOT_FOUND, "Server not found".to_string())),
        Err(e) => Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
    }
}

/// Remove a disposable container. A container that is already gone counts as
/// success.
async fn destroy_disposable(app: &Arc<AppState>, container_id: &str) -> Result<(), DisposableError> {
    let client = app.disposable();
    if !client.configured() {
        return Err(DisposableError::NotConfigured);
    }
    match client.delete(container_id).await {
        Err(e) if e.status_code() == Some(404) => Ok(()),
        other => other,
    }
}

/// `desktopKey`: Plasma under any of its names, Xfce otherwise.
pub fn desktop_key(desktop: &str) -> &'static str {
    match desktop.trim().to_lowercase().as_str() {
        "kde" | "plasma" | "kde plasma" => "kde",
        _ => "xfce",
    }
}

/// The human desktop name for a disposable description.
pub fn desktop_name(desktop: &str) -> &'static str {
    if desktop_key(desktop) == "kde" { "KDE Plasma" } else { "Xfce" }
}

/// The `config.json` a disposable container should start with, or `None` when
/// there is none.
fn read_seed_config() -> Result<Option<Vec<u8>>, String> {
    let path = th_config::get_config_path();
    if path.is_empty() {
        return Ok(None);
    }
    // The seed is the plain configuration a disposable container gets (it has
    // no login to unlock an encrypted file): built from the in-memory values
    // — the file on disk is encrypted at rest.
    let data = th_config::export_plain_config();
    if data.is_empty() {
        return Ok(None);
    }
    if data.len() > MAX_CONFIG_BYTES {
        return Err(format!("the config is too large to copy ({} bytes)", data.len()));
    }
    Ok(Some(data))
}

/// Creates a disposable container and its inventory row for `user_id`: the
/// core of `POST /api/inventory/disposable`, shared with the Telegram bot.
/// Returns the new inventory row, or the HTTP status and message of the
/// error.
pub async fn create_disposable_for_user(
    app: &Arc<AppState>,
    user_id: &str,
    desktop: &str,
    network: bool,
) -> Result<th_db::InventoryServer, (StatusCode, String)> {
    let client = app.disposable();
    if !client.configured() {
        return Err((
            StatusCode::NOT_IMPLEMENTED,
            "Disposable containers are not available in this deployment".to_string(),
        ));
    }
    let seed = match read_seed_config() {
        Ok(seed) => seed.unwrap_or_default(),
        Err(msg) => return Err((StatusCode::INTERNAL_SERVER_ERROR, msg)),
    };
    let mut image = String::new();
    if desktop_key(desktop) == "kde" {
        image = std::env::var("KDE_IMAGE_TAG").unwrap_or_default();
        if image.is_empty() {
            image = "thunderhead-backend-kde:latest".to_string();
        }
    }
    let container = match client.create(user_id, &seed, &image, network).await {
        Ok(c) => c,
        Err(e) if e.status_code() == Some(503) => {
            return Err((StatusCode::SERVICE_UNAVAILABLE, e.message()));
        }
        Err(e) => {
            return Err((
                StatusCode::BAD_GATEWAY,
                format!("Could not create container: {}", e.message()),
            ));
        }
    };
    let name = container.name.strip_prefix("thunderhead-disp-").unwrap_or(&container.name);
    let mut desc = format!(
        "Temporary container {} ({}). Destroyed together with this entry.",
        container.name,
        desktop_name(desktop)
    );
    if !network {
        desc = format!(
            "Temporary container {} ({}, no internet). Destroyed together with this entry.",
            container.name,
            desktop_name(desktop)
        );
    }
    match th_db::create_disposable_inventory_server(
        user_id,
        &format!("disposable-{name}"),
        &container.ip,
        &desc,
        &container.id,
        desktop_key(desktop),
    ) {
        Ok(srv) => Ok(srv),
        Err(e) => {
            // Do not leak a running container when the row cannot be stored.
            let _ = client.delete(&container.id).await;
            Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
        }
    }
}

/// `POST /api/inventory/disposable`.
pub async fn disposable_create_handler(
    State(app): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if method != Method::POST {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    let (user, _) = match require_auth(&headers) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    #[derive(Deserialize, Default)]
    struct Body {
        #[serde(default)]
        desktop: String,
        #[serde(default)]
        network: Option<bool>,
    }
    let req = if body.len() > 4096 { Body::default() } else { parse_json::<Body>(&body).unwrap_or_default() };
    let network = req.network.unwrap_or(true);
    match create_disposable_for_user(&app, &user.id, &req.desktop, network).await {
        Ok(srv) => write_json(StatusCode::CREATED, &srv),
        Err((status, msg)) => write_json_error(status, &msg),
    }
}

/// `GET /api/capabilities`.
pub async fn capabilities_handler(
    State(app): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    if method != Method::GET {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    if let Err(resp) = require_auth(&headers) {
        return resp;
    }
    let client = app.disposable();
    let (enabled, reason) = if !client.configured() {
        (
            false,
            "Disposable containers are only available when started with docker compose and a configured controller."
                .to_string(),
        )
    } else {
        match client.health().await {
            Ok(()) => (true, String::new()),
            Err(e) => (false, format!("Container controller is unavailable: {}", e.message())),
        }
    };
    json_ok(&json!({
        "disposableContainers": enabled,
        "disposableContainersReason": reason,
    }))
}

/// Write a JSON error body for a non-JSON handler (used by the tests).
pub fn json_error_body(status: StatusCode, msg: &str) -> Response {
    write_json_error(status, msg)
}

/// A convenience wrapper used by tests: return a raw JSON value with status.
pub fn json_value_response(status: StatusCode, value: &Value) -> Response {
    json_raw(status, value)
}

/// A 400 for a malformed body (shared helper).
pub fn invalid_json() -> Response {
    text_error(StatusCode::BAD_REQUEST, "Invalid JSON payload")
}

/// The duration Go uses for a workspace state save timeout (unused, kept for
/// parity with the Go helpers).
pub const _UNUSED_TIMEOUT: Duration = Duration::from_secs(3);
