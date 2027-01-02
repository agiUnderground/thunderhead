//! The Thunderhead backend: the HTTP + WebSocket API and the server binary.
//!
//! Port of `backend/internal/http` (`api.go`, `handlers.go`, `concept_space.go`,
//! `recordings.go`, `whisper.go`), `backend/internal/websocket`,
//! `backend/internal/mouse` (handlers), `backend/internal/disposable` and
//! `backend/cmd/server`. Routes and JSON payloads match the Go API; the
//! WebSocket hub implements `th_task::Broadcaster`, so task updates, subtask
//! and action updates, token updates and log lines reach every client with the
//! same message shapes as the Go server.

pub mod api;
pub mod buildinfo;
pub mod execution_engine;
pub mod concept_space;
pub mod disposable;
pub mod handlers;
pub mod input;
pub mod log_stream;
pub mod mouse;
pub mod recordings;
pub mod respond;
pub mod settings;
pub mod state;
pub mod threads;
pub mod telegram;
pub mod websocket;
pub mod whisper;
pub mod webrtc_link;

#[cfg(test)]
mod tests;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Request};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::Router;
use tower_http::compression::CompressionLayer;

pub use state::AppState;

/// The CORS headers every response carries (Go's `CORSMiddleware`).
async fn cors_middleware(request: Request, next: Next) -> Response {
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let is_options = request.method() == Method::OPTIONS;

    let mut response = if is_options {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    // Go's middleware sets its headers on the writer before the handler runs,
    // so a handler that calls `w.Header().Set("Access-Control-Allow-Origin", "*")`
    // (/screenshot, /execution-state) wins over the middleware's value. A
    // response that already carries the header keeps it.
    let handler_set_origin = headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN);
    match origin {
        Some(origin) => {
            if !handler_set_origin
                && let Ok(v) = HeaderValue::from_str(&origin)
            {
                headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
            }
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
                HeaderValue::from_static("true"),
            );
            headers.insert(header::VARY, HeaderValue::from_static("Origin"));
        }
        None => {
            if !handler_set_origin {
                headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
            }
        }
    }
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("Content-Type, Authorization"),
    );
    response
}

/// Build the HTTP router with every route of the Go server.
///
/// `DefaultBodyLimit` is disabled because the upload endpoints enforce their
/// own caps (recordings up to 2 GiB, artifacts 100 MiB, audio 32 MiB) like
/// Go's `http.MaxBytesReader`.
pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        // WebSocket streams.
        .route("/ws", any(websocket::ws_handler))
        .route("/ws/video", any(websocket::ws_video_handler))
        .route("/ws/webrtc", any(webrtc_link::ws_webrtc_handler))
        .route("/ws/input", any(input::ws_input_handler))
        // Screen and input.
        .route("/screenshot", any(handlers::screenshot_handler))
        .route("/mouse-input", any(mouse::mouse_input_handler))
        .route("/mouse-press", any(mouse::mouse_press_handler))
        .route("/mouse-release", any(mouse::mouse_release_handler))
        .route("/mouse-move", any(mouse::mouse_move_handler))
        .route("/mouse-click", any(mouse::mouse_click_handler))
        .route("/mouse-scroll", any(mouse::mouse_scroll_handler))
        // Tasks and engine metadata.
        .route("/llm-input", any(handlers::llm_input_handler))
        .route("/models", any(handlers::models_handler))
        .route("/execution-engines", any(handlers::execution_engines_handler))
        .route("/execution-state", any(handlers::execution_state_handler))
        .route("/task-cancel", any(handlers::task_cancel_handler))
        .route("/user-assist", any(handlers::user_assist_handler))
        .route("/video2", any(handlers::video2_handler))
        // Artifacts.
        .route("/artifacts", any(handlers::artifacts_handler))
        // Go's ServeMux sends `/artifacts/` (nothing after the slash) to
        // ArtifactDownloadHandler, which delegates to ArtifactsHandler; the
        // wildcard route in axum does not match an empty remainder.
        .route("/artifacts/", any(handlers::artifacts_handler))
        .route("/artifacts/{*rest}", any(handlers::artifact_download_handler))
        // Concept space (inspection/debug endpoints).
        .route("/concept-space/state", any(concept_space::concept_space_state_handler))
        .route(
            "/concept-space/frame",
            any(concept_space::concept_space_frame_handler),
        )
        .route(
            "/concept-space/goroutines",
            any(concept_space::concept_space_goroutines_handler),
        )
        .route("/concept-space/graph", any(concept_space::concept_space_graph_handler))
        .route(
            "/concept-space/revisions",
            any(concept_space::concept_space_revisions_handler),
        )
        .route(
            "/concept-space/observe",
            any(concept_space::concept_space_observe_handler),
        )
        .route("/concept-space/teach", any(concept_space::concept_space_teach_handler))
        .route(
            "/concept-space/teach/import",
            any(concept_space::concept_space_teach_import_handler),
        )
        .route("/concept-space/debug", any(concept_space::concept_space_debug_handler))
        .route(
            "/concept-space/debug/tunables",
            any(concept_space::concept_space_debug_tunables_handler),
        )
        .route(
            "/concept-space/debug/step",
            any(concept_space::concept_space_debug_step_handler),
        )
        .route(
            "/concept-space/debug/pixels",
            any(concept_space::concept_space_debug_pixels_handler),
        )
        .route(
            "/concept-space/debug/verdict",
            any(concept_space::concept_space_debug_verdict_handler),
        )
        .route(
            "/concept-space/debug/not-agi",
            any(concept_space::concept_space_debug_not_agi_handler),
        )
        .route("/concept-space/feedback", any(concept_space::concept_space_feedback_handler))
        .route("/concept-space/entropy", any(concept_space::concept_space_entropy_handler))
        .route(
            "/concept-space/entropy/region",
            any(concept_space::concept_space_entropy_region_handler),
        )
        .route(
            "/concept-space/entropy/glyphs",
            any(concept_space::concept_space_entropy_glyphs_handler),
        )
        .route(
            "/concept-space/entropy/reference",
            any(concept_space::concept_space_entropy_reference_handler),
        )
        .route("/concept-space/evidence", any(concept_space::concept_space_evidence_handler))
        .route("/concept-space/layers", any(concept_space::concept_space_layers_handler))
        .route("/concept-space/x11", any(concept_space::concept_space_x11_handler))
        // Health / version.
        .route("/ping", any(handlers::ping_handler))
        .route("/api/version", any(handlers::version_handler))
        // Auth and persistence API.
        .route("/api/auth/register", any(api::auth_register_handler))
        .route("/api/auth/login", any(api::auth_login_handler))
        .route("/api/auth/me", any(api::auth_me_handler))
        .route("/api/auth/logout", any(api::auth_logout_handler))
        .route("/api/user/preferences", any(api::user_preferences_handler))
        .route("/api/workspaces", any(api::workspaces_handler))
        .route("/api/workspaces/", any(api::workspace_by_id_handler))
        .route("/api/workspaces/{*rest}", any(api::workspace_by_id_handler))
        .route("/api/inventory", any(api::inventory_handler))
        .route(
            "/api/inventory/disposable",
            any(api::disposable_create_handler),
        )
        .route("/api/inventory/", any(api::inventory_by_id_handler))
        .route("/api/inventory/{*rest}", any(api::inventory_by_id_handler))
        .route("/api/capabilities", any(api::capabilities_handler))
        // Integration status for the Settings → Integrations tab.
        .route(
            "/api/integrations/telegram",
            any(telegram::telegram_integration_handler),
        )
        // Generic settings (Settings → Integrations / LLM providers).
        .route(
            "/api/settings/providers",
            any(settings::providers_settings_handler),
        )
        .route("/api/recordings", any(recordings::recordings_handler))
        .route("/api/whisper/status", any(whisper::whisper_status_handler))
        // `/api/whisper/models/` with no id: Go's handler answers 404
        // `Whisper model id required`.
        .route("/api/whisper/models/", any(whisper::whisper_models_handler))
        .route("/api/whisper/models/{*rest}", any(whisper::whisper_models_handler))
        .route("/api/whisper/selection", any(whisper::whisper_selection_handler))
        .route("/api/transcribe", any(whisper::transcribe_handler))
        .layer(DefaultBodyLimit::disable())
        .layer(middleware::from_fn(cors_middleware))
        // Gzip / brotli / deflate for the JSON (and text) responses: the
        // concept-space graph alone is 6.5 MB raw and ~400 KB compressed.
        // Binary payloads (screen JPEGs, video) are left uncompressed.
        .layer(CompressionLayer::new().compress_when(CompressJsonOrText))
        .with_state(state)
}

/// Compresses JSON / text responses only (never images, video or anything
/// already encoded).
#[derive(Clone, Copy)]
struct CompressJsonOrText;

impl tower_http::compression::predicate::Predicate for CompressJsonOrText {
    fn should_compress<B>(&self, response: &axum::http::Response<B>) -> bool {
        let compressible = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|ct| {
                ct.starts_with("application/json")
                    || ct.starts_with("text/")
                    || ct.starts_with("application/javascript")
                    || ct.starts_with("image/svg")
                    || ct.starts_with("application/xml")
                    || ct.starts_with("application/x-ndjson")
            })
            .unwrap_or(false);
        compressible && response.headers().get(header::CONTENT_ENCODING).is_none()
    }
}

/// Run the HTTP server on `addr` (attaching the peer address so the WebSocket
/// handler can log the client IP).
pub async fn serve(addr: &str, state: Arc<AppState>) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let router = build_router(state);
    axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(std::io::Error::other)
}
