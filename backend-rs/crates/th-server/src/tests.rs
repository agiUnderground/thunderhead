//! Tests ported from the Go suites (`execution_engines_test.go`,
//! `disposable_create_test.go`, `whisper_test.go`) plus endpoint coverage for
//! the auth, preferences and task routes. The handlers are called directly
//! with axum extractors, so no live server or X display is needed.

use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::{OriginalUri, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::Response;
use serde_json::{json, Value};

use crate::state::AppState;

static TEST_LOCK: Mutex<()> = Mutex::new(());

struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("th-server-test-{}-{tag}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).expect("create temp dir");
        TempDir(path)
    }
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    fn str(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct TestEnv {
    _guard: std::sync::MutexGuard<'static, ()>,
    _dir: TempDir,
    state: Arc<AppState>,
}

/// Configure the global config/storage/db in a throwaway directory.
fn setup(tag: &str) -> TestEnv {
    let guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new(tag);
    let args = th_config::CliArgs {
        data_dir: dir.str(),
        config_path: dir.path().join("config.json").to_string_lossy().into_owned(),
        ..th_config::CliArgs::default()
    };
    let _ = th_config::load_config_with(&args);
    let _ = th_storage::init_storage();
    th_db::init_db(dir.path().join("test.db")).expect("init db");
    let state = AppState::new();
    TestEnv { _guard: guard, _dir: dir, state }
}

fn bearer(token: &str) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(
        axum::http::header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}")).expect("header"),
    );
    h
}

async fn body_bytes(resp: Response) -> Vec<u8> {
    axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .map(|b| b.to_vec())
        .unwrap_or_default()
}

async fn body_json(resp: Response) -> (StatusCode, Value) {
    let status = resp.status();
    let bytes = body_bytes(resp).await;
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn bad_request() -> HeaderValue {
    HeaderValue::from_static("application/json")
}

/// Register a user and return (token, user id).
async fn register_user(username: &str) -> String {
    let payload = serde_json::to_vec(&json!({"username": username, "password": "secret123"})).expect("json");
    let resp = crate::api::auth_register_handler(Method::POST, HeaderMap::new(), Bytes::from(payload)).await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    let (_, v) = body_json(resp).await;
    v["token"].as_str().expect("token").to_string()
}

/// Port of `TestExecutionEnginesHandlerListsDefaultEngine`.
#[tokio::test]
async fn execution_engines_handler_lists_default_engine() {
    let env = setup("engines");
    let _ = &env;

    struct ConceptSpaceEngine;
    impl th_task::Engine for ConceptSpaceEngine {
        fn info(&self) -> th_task::Info {
            th_task::Info {
                name: "Concept space".to_string(),
                version: "1".to_string(),
                description: String::new(),
                is_default: true,
            }
        }
        fn run(
            &self,
            _ctx: &th_core::Ctx,
            _task: &mut th_task::EngineTask,
            _deps: &th_task::Dependencies,
        ) -> anyhow::Result<()> {
            Ok(())
        }
    }
    th_task::reset_registry();
    th_task::register(Arc::new(ConceptSpaceEngine));

    let resp = crate::handlers::execution_engines_handler().await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (_, v) = body_json(resp).await;
    assert_eq!(v["defaultEngine"], "Concept space");
    assert_eq!(v["defaultVersion"], "1");
    let engines = v["engines"].as_array().expect("engines");
    assert!(!engines.is_empty());
    assert!(engines
        .iter()
        .any(|e| e["name"] == "Concept space" && e["version"] == "1" && e["isDefault"] == true));

    th_task::reset_registry();
}

/// Port of `TestDisposableCreatePassesNetworkChoice`.
#[tokio::test]
async fn disposable_create_passes_network_choice() {
    let env = setup("disposable");
    let token = register_user("alice").await;

    // A mock docker-controller that records the `network` flag it was sent.
    let seen: Arc<Mutex<Vec<Option<bool>>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_route = Arc::clone(&seen);
    let controller = axum::Router::new().route(
        "/containers",
        axum::routing::post(move |body: Bytes| {
            let seen = Arc::clone(&seen_route);
            async move {
                let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                seen.lock().unwrap_or_else(|e| e.into_inner()).push(v.get("network").and_then(Value::as_bool));
                axum::Json(json!({
                    "id": "cid-1",
                    "name": "thunderhead-disp-abcd",
                    "ip": "172.19.0.9",
                    "createdAt": 1
                }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, controller).await;
    });
    env.state
        .set_disposable_client(crate::disposable::DisposableClient::new(format!("http://{addr}"), "test-token", ""));

    let post = |body: &'static str| dispatch_disposable_create(&env.state, &token, body);

    // Off: the controller is told networking is not allowed.
    let (status, created) = post(r#"{"desktop":"xfce","network":false}"#).await;
    assert_eq!(status, StatusCode::CREATED, "created = {created}");
    assert_eq!(seen.lock().unwrap_or_else(|e| e.into_inner()).last().copied(), Some(Some(false)));
    assert_eq!(created["ip"], "172.19.0.9");
    assert!(created["description"].as_str().unwrap_or("").contains("no internet"), "row = {created}");

    // Omitted: networking is allowed (the default).
    let (status, _) = post(r#"{"desktop":"kde"}"#).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(seen.lock().unwrap_or_else(|e| e.into_inner()).last().copied(), Some(Some(true)));

    // Explicit on stays on.
    let (status, _) = post(r#"{"desktop":"xfce","network":true}"#).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(seen.lock().unwrap_or_else(|e| e.into_inner()).last().copied(), Some(Some(true)));
}

async fn dispatch_disposable_create(state: &Arc<AppState>, token: &str, body: &'static str) -> (StatusCode, Value) {
    let resp = crate::api::disposable_create_handler(
        State(Arc::clone(state)),
        Method::POST,
        bearer(token),
        Bytes::from_static(body.as_bytes()),
    )
    .await;
    body_json(resp).await
}

/// Port of `TestWhisperStatusRequiresAuth`.
#[tokio::test]
async fn whisper_status_requires_auth() {
    let env = setup("whisper-auth");
    let resp = crate::whisper::whisper_status_handler(
        State(Arc::clone(&env.state)),
        Method::GET,
        HeaderMap::new(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

/// Port of `TestWhisperStatusAndSelection`.
#[tokio::test]
async fn whisper_status_and_selection() {
    let env = setup("whisper-select");
    let token = register_user("alice").await;
    let dir = TempDir::new("whisper-models");
    env.state
        .set_whisper_manager(Arc::new(th_whisper::Manager::new(dir.path(), "no-such-whisper-server")));

    let resp = crate::whisper::whisper_status_handler(
        State(Arc::clone(&env.state)),
        Method::GET,
        bearer(&token),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (_, st) = body_json(resp).await;
    assert_eq!(st["selected"], th_whisper::DEFAULT_MODEL_ID);
    assert_eq!(st["engineReady"], false);
    assert_eq!(st["models"].as_array().map(|a| a.len()), Some(th_whisper::CATALOG.len()));

    // Pick another (not downloaded) model: selection is persisted anyway.
    let resp = crate::whisper::whisper_selection_handler(
        State(Arc::clone(&env.state)),
        Method::PUT,
        bearer(&token),
        Bytes::from_static(br#"{"model":"tiny.en"}"#),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (_, st) = body_json(resp).await;
    assert_eq!(st["selected"], "tiny.en");

    // Unknown models are rejected.
    let resp = crate::whisper::whisper_selection_handler(
        State(Arc::clone(&env.state)),
        Method::PUT,
        bearer(&token),
        Bytes::from_static(br#"{"model":"nope.en"}"#),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

/// Port of `TestWhisperModelRoutesValidate`.
#[tokio::test]
async fn whisper_model_routes_validate() {
    let env = setup("whisper-models");
    let token = register_user("alice").await;
    let dir = TempDir::new("whisper-models2");
    env.state
        .set_whisper_manager(Arc::new(th_whisper::Manager::new(dir.path(), "no-such-whisper-server")));

    let uri = |p: &'static str| OriginalUri(Uri::from_static(p));

    let resp = crate::whisper::whisper_models_handler(
        State(Arc::clone(&env.state)),
        Method::POST,
        bearer(&token),
        uri("/api/whisper/models/nope.en/download"),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // Deleting a model that was never downloaded is a clean no-op.
    let resp = crate::whisper::whisper_models_handler(
        State(Arc::clone(&env.state)),
        Method::DELETE,
        bearer(&token),
        uri("/api/whisper/models/tiny.en"),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = crate::whisper::whisper_models_handler(
        State(Arc::clone(&env.state)),
        Method::GET,
        bearer(&token),
        uri("/api/whisper/models/tiny.en"),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);
}

/// Port of `TestTranscribeRequiresAudio`.
#[tokio::test]
async fn transcribe_requires_audio() {
    let env = setup("transcribe");
    let token = register_user("alice").await;
    let dir = TempDir::new("whisper-tr");
    env.state
        .set_whisper_manager(Arc::new(th_whisper::Manager::new(dir.path(), "no-such-whisper-server")));

    let body = b"--xyz\r\nContent-Disposition: form-data; name=\"other\"\r\n\r\nv\r\n--xyz--\r\n";
    let mut req = axum::http::Request::builder()
        .method("POST")
        .uri("/api/transcribe")
        .header("content-type", "multipart/form-data; boundary=xyz")
        .body(axum::body::Body::from(&body[..]))
        .expect("request");
    req.extensions_mut().insert(());
    let resp = crate::whisper::transcribe_handler(
        State(Arc::clone(&env.state)),
        Method::POST,
        bearer(&token),
        req,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn auth_preferences_and_workspaces_roundtrip() {
    let env = setup("auth");
    let token = register_user("bob").await;

    let resp = crate::api::auth_me_handler(Method::GET, bearer(&token)).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (_, me) = body_json(resp).await;
    assert_eq!(me["user"]["username"], "bob");

    // Registering the same user again conflicts.
    let payload = serde_json::to_vec(&json!({"username": "bob", "password": "secret123"})).expect("json");
    let resp = crate::api::auth_register_handler(Method::POST, HeaderMap::new(), Bytes::from(payload)).await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);

    // Logging in works and returns a fresh session.
    let payload = serde_json::to_vec(&json!({"username": "bob", "password": "secret123"})).expect("json");
    let resp = crate::api::auth_login_handler(Method::POST, Bytes::from(payload)).await;
    assert_eq!(resp.status(), StatusCode::OK);

    // Preferences: only provided fields are updated.
    let resp = crate::api::user_preferences_handler(
        Method::PUT,
        bearer(&token),
        Bytes::from_static(br#"{"starredModels":["openai/gpt-6.2-sol","openai/gpt-6.2-sol"]}"#),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (_, prefs) = body_json(resp).await;
    assert_eq!(prefs["result"], "saved");
    assert_eq!(prefs["starredModels"], json!(["openai/gpt-6.2-sol"]));

    let resp = crate::api::user_preferences_handler(Method::PUT, bearer(&token), Bytes::from_static(b"{}")).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // Workspaces: list includes the default workspace.
    let resp = crate::api::workspaces_handler(Method::GET, bearer(&token), Bytes::new()).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (_, list) = body_json(resp).await;
    let workspaces = list["workspaces"].as_array().expect("workspaces");
    assert!(!workspaces.is_empty());
    let ws_id = workspaces[0]["id"].as_str().expect("id").to_string();

    // Workspace state save.
    let state_body = serde_json::to_vec(&json!({
        "sessions": [{"id": "s1", "ip": "1.2.3.4", "name": "tab", "selected": true}],
        "tasks": [{"id": "t1", "status": "completed", "message": "hi"}],
        "fps": 20, "tokenUsage": 10, "networkUsage": 2
    }))
    .expect("json");
    let uri: Uri = format!("/api/workspaces/{ws_id}/state").parse().expect("uri");
    let resp = crate::api::workspace_by_id_handler(
        State(Arc::clone(&env.state)),
        Method::PUT,
        bearer(&token),
        OriginalUri(uri),
        Bytes::from(state_body),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // Rename and delete a workspace.
    let resp = crate::api::workspaces_handler(
        Method::POST,
        bearer(&token),
        Bytes::from_static(br#"{"name":"second"}"#),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    let (_, created) = body_json(resp).await;
    let second = created["id"].as_str().expect("id").to_string();
    let uri: Uri = format!("/api/workspaces/{second}").parse().expect("uri");
    let resp = crate::api::workspace_by_id_handler(
        State(Arc::clone(&env.state)),
        Method::PATCH,
        bearer(&token),
        OriginalUri(uri.clone()),
        Bytes::from_static(br#"{"name":"renamed"}"#),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = crate::api::workspace_by_id_handler(
        State(Arc::clone(&env.state)),
        Method::DELETE,
        bearer(&token),
        OriginalUri(uri),
        Bytes::new(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // Logout clears the session.
    let resp = crate::api::auth_logout_handler(Method::POST, bearer(&token)).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = crate::api::auth_me_handler(Method::GET, bearer(&token)).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let _ = bad_request();
}

#[tokio::test]
async fn task_cancel_and_user_assist_validate() {
    let env = setup("tasks");
    let _ = &env;
    th_task::reset_manager_for_test();

    // Missing taskId.
    let uri: Uri = "/task-cancel".parse().expect("uri");
    let resp = crate::handlers::task_cancel_handler(OriginalUri(uri)).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // Unknown task.
    let uri: Uri = "/task-cancel?taskId=task-1".parse().expect("uri");
    let resp = crate::handlers::task_cancel_handler(OriginalUri(uri)).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (_, v) = body_json(resp).await;
    assert_eq!(v[0]["result"], "Task not found or already completed/canceled");

    // User assist requires both fields.
    let resp = crate::handlers::user_assist_handler(Bytes::from_static(br#"{"taskId":"x"}"#)).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    let resp = crate::handlers::user_assist_handler(Bytes::from_static(br#"{"taskId":"x","message":"hi"}"#)).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (_, v) = body_json(resp).await;
    assert_eq!(v["accepted"], false);

    let resp = crate::handlers::version_handler(Method::GET).await;
    let (status, v) = body_json(resp).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["name"], "thunderhead-backend");
    assert_eq!(v["version"], crate::buildinfo::VERSION);
    let resp = crate::handlers::version_handler(Method::POST).await;
    assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);

    let _ = Query::<()>;
}
