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
        let path = std::env::temp_dir().join(format!("thunderhead-test-{}-{tag}-{nanos}", std::process::id()));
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
    let _ = th_config::activate_user("");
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

/// A test-account name: never an ordinary username, so a test that ever ran
/// against a real database could not collide with (or take over the
/// per-account directories of) a real account.
fn test_user(tag: &str) -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    format!("zz-th-test-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst))
}

/// Register a user and return (token, user id).
async fn register_user(username: &str) -> String {
    let payload = serde_json::to_vec(&json!({"username": username, "password": "secret123"})).expect("json");
    let resp = crate::api::auth_register_handler(Method::POST, HeaderMap::new(), Bytes::from(payload)).await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    let (_, v) = body_json(resp).await;
    v["token"].as_str().expect("token").to_string()
}

/// The router registers every route without path conflicts (axum panics on
/// an overlapping route at build time), including the trailing-slash aliases
/// (`/artifacts/`, `/api/workspaces/`, `/api/inventory/`,
/// `/api/whisper/models/`) that Go's ServeMux routes to the wildcard handlers.
#[test]
fn build_router_registers_every_route() {
    let env = setup("router-build");
    let _router = crate::build_router(std::sync::Arc::clone(&env.state));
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
    let token = register_user(&test_user("alice")).await;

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
    let token = register_user(&test_user("alice")).await;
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
    let token = register_user(&test_user("alice")).await;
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
    let token = register_user(&test_user("alice")).await;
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
    let bob = test_user("bob");
    let token = register_user(&bob).await;

    let resp = crate::api::auth_me_handler(Method::GET, bearer(&token)).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (_, me) = body_json(resp).await;
    assert_eq!(me["user"]["username"], bob.as_str());
    // Go's db.AuthSession.ExpiresAt is a Unix-ms number (the UI compares it
    // with Date.now()), not an RFC 3339 string.
    assert!(
        me["expiresAt"].is_i64() && me["expiresAt"].as_i64().unwrap_or(0) > 0,
        "expiresAt must be a Unix-ms number: {me}"
    );

    // Registering the same user again conflicts.
    let payload = serde_json::to_vec(&json!({"username": bob, "password": "secret123"})).expect("json");
    let resp = crate::api::auth_register_handler(Method::POST, HeaderMap::new(), Bytes::from(payload)).await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);

    // Logging in works and returns a fresh session.
    let payload = serde_json::to_vec(&json!({"username": bob, "password": "secret123"})).expect("json");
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

// ---------------------------------------------------------------------------
// The live prompt corpus (Go: live_prompts_test.go, build tag "live")
// ---------------------------------------------------------------------------

/// Live prompt corpus test — the prompts people actually typed, replayed
/// against the running backend with a screenshot after every one, for visual
/// validation. Not part of the unit tests (Go's build tag "live"; `#[ignore]`
/// here):
///
/// ```text
/// TH_LIVE_SAMPLE=5 cargo test -p thunderhead --lib live_prompts -- --ignored --nocapture
/// ```
///
/// The corpus (`testdata/prompts/sequences.json` of the Go package) is
/// extracted from the session logs: every chat session's prompts in order, so
/// a follow-up ("close it", "maximize") always runs right after the task it
/// belongs to. Identical sequences are deduplicated; the prompt list is
/// deduplicated per task.
///
/// Environment:
///
/// ```text
/// TH_LIVE_URL        backend to drive (default http://localhost:8080)
/// TH_LIVE_ONLY       just the sequences containing a prompt with this text
/// TH_LIVE_SAMPLE     N sequences to run, drawn at random (0 = all)
/// TH_LIVE_SEED       random seed for the sample (default: time)
/// TH_LIVE_SKIP_SLOW  skip prompts that wait/sleep for minutes (default 1)
/// TH_LIVE_TIMEOUT    seconds per prompt (default 90)
/// TH_LIVE_CLEANUP    "close all windows" before each sequence (default 1)
/// TH_LIVE_OUT        results directory (default testdata/results/live/<time>)
/// TH_LIVE_FAIL_ON_BROKEN  fail the test when a prompt ends "broken" (default 0: report only)
/// ```
#[cfg(test)]
mod live_prompts {
    use serde::{Deserialize, Serialize};
    use serde_json::{Value, json};
    use std::collections::{BTreeMap, HashMap};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    #[derive(Deserialize, Default)]
    struct LiveCorpus {
        #[serde(default)]
        sequences: Vec<LiveSequence>,
        #[serde(default)]
        prompts: Vec<LivePrompt>,
    }

    #[derive(Deserialize, Clone, Default)]
    struct LiveSequence {
        #[serde(default)]
        session: String,
        #[serde(default)]
        prompts: Vec<String>,
    }

    #[derive(Deserialize, Default)]
    struct LivePrompt {
        #[serde(default)]
        text: String,
        #[serde(default)]
        #[allow(dead_code)] // the corpus counts each prompt (unused here, as in Go)
        count: i32,
        #[serde(default)]
        followup: bool,
        #[serde(default)]
        slow: bool,
    }

    #[derive(Clone, Debug, Serialize)]
    struct LiveResult {
        seq: i32,
        session: String,
        step: i32,
        prompt: String,
        followup: bool,
        status: String,
        detail: String,
        seconds: f64,
        shot: String,
    }

    fn env_int(name: &str, def: i64) -> i64 {
        match std::env::var(name) {
            Ok(v) if !v.is_empty() => {
                // Go: fmt.Sscanf(v, "%d", &n) — a leading integer, else the default
                let digits: String = v
                    .trim_start()
                    .chars()
                    .take_while(|c| c.is_ascii_digit() || *c == '-')
                    .collect();
                digits.parse::<i64>().unwrap_or(def)
            }
            _ => def,
        }
    }

    /// The testdata folder (the corpus lives in `prompts/`; the ported Go
    /// testdata sits in the engine crate's `testdata/`).
    fn go_testdata_dir() -> Option<PathBuf> {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut tried = vec![base.join("testdata"), base.join("../th-engine/testdata")];
        if let Ok(dir) = std::env::var("TH_GO_TESTDATA") {
            tried.push(PathBuf::from(dir));
        }
        tried.into_iter().find(|p| p.is_dir())
    }

    /// Keeps the first object of a JSON array response (the task endpoints
    /// answer with a one-element array).
    fn flatten(v: Value) -> Value {
        match v {
            Value::Array(a) => a.into_iter().find(|e| e.is_object()).unwrap_or_else(|| json!({})),
            Value::Object(_) => v,
            _ => json!({}),
        }
    }

    fn first_task_id(m: &Value) -> String {
        m.get("taskId").and_then(|v| v.as_str()).unwrap_or("").to_string()
    }

    /// Go's `url.QueryEscape` for a task id.
    fn query_escape(s: &str) -> String {
        let mut out = String::new();
        for b in s.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
                b' ' => out.push('+'),
                _ => out.push_str(&format!("%{b:02X}")),
            }
        }
        out
    }

    /// A small seeded generator for the sample shuffle (Go: `rand.New(rand.NewSource(seed))`).
    struct SplitMix64(u64);

    impl SplitMix64 {
        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
        /// Fisher–Yates, as Go's `rand.Shuffle` does.
        fn shuffle<T>(&mut self, xs: &mut [T]) {
            for i in (1..xs.len()).rev() {
                let j = (self.next_u64() % (i as u64 + 1)) as usize;
                xs.swap(i, j);
            }
        }
    }

    /// The clock Go's `time.Now().UnixNano()` reads (for the shuffle seed).
    fn unix_nanos_now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0)
    }

    /// Writes results.json and a visual report (every screenshot with its
    /// prompt, status and the engine's detail), plus a summary grouped by
    /// unique prompt (Go `writeLiveReport`).
    fn write_live_report(out: &Path, results: &[LiveResult]) {
        let b = serde_json::to_string_pretty(results).unwrap_or_default();
        let _ = std::fs::write(out.join("results.json"), b);
        let mut sb = String::new();
        let mut by_status: BTreeMap<String, i32> = BTreeMap::new();
        for r in results {
            *by_status.entry(r.status.clone()).or_insert(0) += 1;
        }
        sb.push_str(&format!(
            "# Live prompt run — {}\n\n{} prompts: ",
            chrono::Local::now().format("%Y-%m-%d %H:%M"),
            results.len()
        ));
        sb.push_str(
            &by_status
                .iter()
                .map(|(k, n)| format!("{k} {n}"))
                .collect::<Vec<_>>()
                .join(", "),
        );
        sb.push_str("\n\n");
        for r in results {
            let tag = if r.followup { " *(follow-up)*" } else { "" };
            sb.push_str(&format!(
                "## seq {} · step {}{} — {}\n\n`{}`\n\n{} in {:.1}s — {}\n\n",
                r.seq, r.step, tag, r.status, r.prompt, r.status, r.seconds, r.detail
            ));
            if !r.shot.is_empty() {
                sb.push_str(&format!("![{}]({})\n\n", r.shot, r.shot));
            }
        }
        let _ = std::fs::write(out.join("report.md"), sb);
        eprintln!("report: {}", out.join("report.md").display());
    }

    /// Go: `TestLivePrompts`.
    #[test]
    #[ignore = "live: drives the running backend over HTTP (Go build tag live); see the module docs"]
    fn live_prompts() {
        let corpus_path = go_testdata_dir()
            .map(|d| d.join("prompts").join("sequences.json"))
            .unwrap_or_else(|| PathBuf::from("testdata/prompts/sequences.json"));
        let raw = std::fs::read(&corpus_path).unwrap_or_else(|e| panic!("corpus: {e}"));
        let corpus: LiveCorpus = serde_json::from_slice(&raw).unwrap_or_else(|e| panic!("{e}"));
        let mut base = std::env::var("TH_LIVE_URL").unwrap_or_default();
        if base.is_empty() {
            base = "http://localhost:8080".to_string();
        }
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .expect("http client");
        let poll = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .expect("http client");
        let mut is_followup: HashMap<String, bool> = HashMap::new();
        let mut is_slow: HashMap<String, bool> = HashMap::new();
        for p in &corpus.prompts {
            is_followup.insert(p.text.clone(), p.followup);
            is_slow.insert(p.text.clone(), p.slow);
        }

        let mut seqs: Vec<LiveSequence> = corpus.sequences.clone();
        // TH_LIVE_ONLY=<text>: just the sequences containing a prompt with that text.
        if let Ok(only) = std::env::var("TH_LIVE_ONLY")
            && !only.is_empty()
        {
            seqs.retain(|s| s.prompts.iter().any(|p| p.to_lowercase().contains(&only.to_lowercase())));
        }
        let n = env_int("TH_LIVE_SAMPLE", 0);
        if n > 0 && (n as usize) < seqs.len() {
            let mut seed = unix_nanos_now();
            let s = env_int("TH_LIVE_SEED", 0);
            if s != 0 {
                seed = s as u64;
            }
            let mut rng = SplitMix64(seed);
            rng.shuffle(&mut seqs);
            seqs.truncate(n as usize);
            eprintln!("sample {} of {} sequences (seed {})", n, corpus.sequences.len(), seed);
        }
        let mut out: PathBuf = std::env::var("TH_LIVE_OUT").map(PathBuf::from).unwrap_or_default();
        if out.as_os_str().is_empty() {
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
            out = go_testdata_dir()
                .unwrap_or_else(|| PathBuf::from("testdata"))
                .join("results")
                .join("live")
                .join(stamp);
        }
        std::fs::create_dir_all(&out).unwrap_or_else(|e| panic!("{e}"));
        let timeout = Duration::from_secs(env_int("TH_LIVE_TIMEOUT", 90).max(0) as u64);
        let skip_slow = env_int("TH_LIVE_SKIP_SLOW", 1) != 0;
        let cleanup = env_int("TH_LIVE_CLEANUP", 1) != 0;

        let mut results: Vec<LiveResult> = Vec::new();
        let post = |path: &str, body: &Value| -> Result<Value, String> {
            let resp = client
                .post(format!("{base}{path}"))
                .header("content-type", "application/json")
                .json(body)
                .send()
                .map_err(|e| e.to_string())?;
            let v: Value = resp.json().map_err(|e| format!("{path}: {e}"))?;
            Ok(flatten(v))
        };
        let run = |session: &str, prompt: &str, seq: i32, step: i32, followup: bool| -> LiveResult {
            let mut res = LiveResult {
                seq,
                session: session.to_string(),
                step,
                prompt: prompt.to_string(),
                followup,
                status: String::new(),
                detail: String::new(),
                seconds: 0.0,
                shot: String::new(),
            };
            let t0 = Instant::now();
            let m = match post(
                "/llm-input",
                &json!({"text": prompt, "sessionId": session, "executionEngine": "Concept space"}),
            ) {
                Ok(m) => m,
                Err(e) => {
                    res.status = "error".to_string();
                    res.detail = e;
                    return res;
                }
            };
            let task_id = first_task_id(&m);
            let deadline = Instant::now() + timeout;
            while !task_id.is_empty() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(500));
                let Ok(resp) = poll.get(format!("{base}/execution-state")).send() else {
                    break;
                };
                let Ok(st) = resp.json::<Value>() else {
                    break;
                };
                for tk in st
                    .get("tasks")
                    .and_then(|t| t.as_array())
                    .into_iter()
                    .flatten()
                {
                    if tk.get("id").and_then(|v| v.as_str()) == Some(task_id.as_str()) {
                        res.status = tk.get("status").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        res.detail = tk.get("detail").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    }
                }
                if res.status == "completed" || res.status == "broken" || res.status == "canceled" {
                    break;
                }
            }
            if !task_id.is_empty() && res.status.is_empty() {
                res.status = "timeout".to_string();
                let _ = post(&format!("/task-cancel?taskId={}", query_escape(&task_id)), &json!({}));
            }
            res.seconds = t0.elapsed().as_secs_f64();
            std::thread::sleep(Duration::from_millis(700)); // the screen settles before the picture
            // Go decodes the screenshot with png.Decode and re-encodes it into
            // the results folder; the PNG bytes are kept as they came.
            if let Ok(resp) = client.get(format!("{base}/screenshot")).send()
                && let Ok(bytes) = resp.bytes()
                && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            {
                let name = format!("seq{seq:02}_step{step:02}.png");
                if std::fs::write(out.join(&name), &bytes).is_ok() {
                    res.shot = name;
                }
            }
            res
        };
        for (i, s) in seqs.iter().enumerate() {
            if cleanup {
                let r = run(&format!("live-cleanup-{i}"), "close all windows", i as i32, 0, false);
                eprintln!("cleanup: {} ({:.1}s) {}", r.status, r.seconds, r.detail);
            }
            let session = format!("live-seq{i:02}");
            for (j, p) in s.prompts.iter().enumerate() {
                if skip_slow && is_slow.get(p).copied().unwrap_or(false) {
                    eprintln!("seq {i} step {} skipped (slow): {p:?}", j + 1);
                    continue;
                }
                let r = run(&session, p, i as i32, j as i32 + 1, is_followup.get(p).copied().unwrap_or(false));
                eprintln!(
                    "seq {i} [{}] step {} {:?} -> {} ({:.1}s) {}",
                    s.session,
                    j + 1,
                    p,
                    r.status,
                    r.seconds,
                    r.detail
                );
                results.push(r);
            }
        }
        write_live_report(&out, &results);
        if env_int("TH_LIVE_FAIL_ON_BROKEN", 0) != 0 {
            let mut failed: Vec<String> = Vec::new();
            for r in &results {
                if r.status == "broken" || r.status == "timeout" || r.status == "error" {
                    failed.push(format!("{:?} -> {}: {}", r.prompt, r.status, r.detail));
                }
            }
            assert!(failed.is_empty(), "{}", failed.join("\n"));
        }
    }
}

/// The concept-space inspection endpoints (port of
/// `internal/http/concept_space.go`): graph (`all`, neighborhood + detail),
/// debug, tunables, step, verdict/feedback validation, layers, and the state
/// snapshot. The handlers used to answer 501 because the engine APIs were not
/// wired in; these assertions keep them wired.
#[test]
fn concept_space_inspection_endpoints() {
    let env = setup("cs-inspect");
    let _ = &env;
    let s = th_engine::open(":memory:", "").expect("concept space");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    th_engine::with_thread_space(&s, || {
        rt.block_on(async {
            // graph?all=1: the whole catalogue.
            let uri: Uri = "/concept-space/graph?all=1".parse().expect("uri");
            let resp =
                crate::concept_space::concept_space_graph_handler(Method::GET, OriginalUri(uri)).await;
            assert_eq!(resp.status(), StatusCode::OK);
            let (_, v) = body_json(resp).await;
            assert!(
                !v["concepts"].as_array().map(|a| a.is_empty()).unwrap_or(true),
                "graph?all=1 returned no concepts: {v}"
            );
            assert!(
                !v["edges"].as_array().map(|a| a.is_empty()).unwrap_or(true),
                "graph?all=1 returned no edges"
            );

            // graph?concept=ID&depth=1: the neighborhood plus the detail.
            let uri: Uri = "/concept-space/graph?concept=desktop.applications-button&depth=1"
                .parse()
                .expect("uri");
            let resp =
                crate::concept_space::concept_space_graph_handler(Method::GET, OriginalUri(uri)).await;
            assert_eq!(resp.status(), StatusCode::OK);
            let (_, v) = body_json(resp).await;
            assert_eq!(v["graph"]["root"], "desktop.applications-button");
            assert!(
                !v["graph"]["nodes"].as_array().map(|a| a.is_empty()).unwrap_or(true),
                "graph returned no nodes"
            );
            assert_eq!(v["detail"]["concept"]["id"], "desktop.applications-button");

            // GET only.
            let uri: Uri = "/concept-space/graph".parse().expect("uri");
            let resp =
                crate::concept_space::concept_space_graph_handler(Method::POST, OriginalUri(uri)).await;
            assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);

            // debug: tunables, probers, step state.
            let resp = crate::concept_space::concept_space_debug_handler(Method::GET).await;
            assert_eq!(resp.status(), StatusCode::OK);
            let (_, dbg) = body_json(resp).await;
            assert!(dbg["tunables"]["identifyThreshold"].is_number(), "tunables missing: {dbg}");
            assert!(dbg["probers"].is_array(), "probers missing: {dbg}");

            // tunables round-trip; an out-of-range value is rejected.
            let body = Bytes::from(serde_json::to_vec(&dbg["tunables"]).expect("json"));
            let resp =
                crate::concept_space::concept_space_debug_tunables_handler(Method::POST, body).await;
            assert_eq!(resp.status(), StatusCode::OK);
            let resp = crate::concept_space::concept_space_debug_tunables_handler(
                Method::POST,
                Bytes::from_static(br#"{"identifyThreshold":0}"#),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

            // step on/off.
            let resp = crate::concept_space::concept_space_debug_step_handler(
                Method::POST,
                Bytes::from_static(br#"{"enabled":false}"#),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::OK);
            // Disabled: the debug view carries no step state.
            assert!(body_json(resp).await.1.get("step").map(|v| v.is_null()).unwrap_or(true));
            let resp = crate::concept_space::concept_space_debug_step_handler(
                Method::POST,
                Bytes::from_static(br#"{"enabled":true}"#),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::OK);
            let (_, dbg) = body_json(resp).await;
            assert_eq!(dbg["step"]["enabled"], true, "step state missing: {dbg}");
            // Back to normal operation.
            let resp = crate::concept_space::concept_space_debug_step_handler(
                Method::POST,
                Bytes::from_static(br#"{"enabled":false}"#),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::OK);

            // verdict with no episode to judge.
            let resp = crate::concept_space::concept_space_debug_verdict_handler(
                Method::POST,
                Bytes::from_static(br#"{"index":1,"success":true}"#),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

            // feedback needs a taskId; an unknown task is rejected.
            let resp = crate::concept_space::concept_space_feedback_handler(
                Method::POST,
                Bytes::from_static(br#"{"approved":true}"#),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
            let resp = crate::concept_space::concept_space_feedback_handler(
                Method::POST,
                Bytes::from_static(br#"{"taskId":"nope","approved":true}"#),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

            // layers without an observation yet.
            let resp = crate::concept_space::concept_space_layers_handler(Method::GET).await;
            assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);

            // state carries the snapshot (not null), the full memory block
            // and Go's `[]Prober` shape (one empty object per prober).
            let resp = crate::concept_space::concept_space_state_handler(Method::GET).await;
            assert_eq!(resp.status(), StatusCode::OK);
            let (_, st) = body_json(resp).await;
            assert!(st["snapshot"]["engine"].is_object(), "snapshot missing: {st}");
            assert!(
                st["snapshot"]["concepts"].as_i64().unwrap_or(0) > 0,
                "snapshot has no concepts: {st}"
            );
            for key in ["heapAllocMB", "heapSysMB", "sysMB", "objects", "goroutines", "framesKept"] {
                assert!(st["memory"].get(key).is_some(), "memory.{key} missing: {st}");
            }
            let probers = st["probers"].as_array().expect("probers array");
            assert!(!probers.is_empty(), "probers empty");
            assert!(probers.iter().all(|p| p.as_object().map(|o| o.is_empty()).unwrap_or(false)),
                "probers must be empty objects like Go's []Prober: {probers:?}");

            // debug/pixels and debug/not-agi answer with the debug view (Go: s.Debug()).
            let resp = crate::concept_space::concept_space_debug_pixels_handler(
                Method::POST,
                Bytes::from_static(br#"{"record":false}"#),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::OK);
            let (_, dbg) = body_json(resp).await;
            assert!(dbg["tunables"].is_object(), "debug/pixels must return the debug view: {dbg}");
            let resp = crate::concept_space::concept_space_debug_not_agi_handler(
                Method::POST,
                Bytes::from_static(br#"{"on":false}"#),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::OK);
            let (_, dbg) = body_json(resp).await;
            assert!(dbg["tunables"].is_object(), "debug/not-agi must return the debug view: {dbg}");

            // No observation yet: evidence, entropy and the entropy survey
            // answer 503 "no frame yet".
            let uri: Uri = "/concept-space/evidence".parse().expect("uri");
            let resp = crate::concept_space::concept_space_evidence_handler(Method::GET, OriginalUri(uri))
                .await;
            assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
            let uri: Uri = "/concept-space/entropy".parse().expect("uri");
            let resp = crate::concept_space::concept_space_entropy_handler(
                State(Arc::clone(&env.state)),
                Method::GET,
                OriginalUri(uri),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
            let (_, body) = body_json(resp).await;
            assert_eq!(body["error"], "no frame yet");
        });
    });
}

/// The log sink (port of Go's `setupLogStreaming` / `LogWriter` /
/// `websocket.SendLogMessage` / `storage.WriteSessionLog`): a streamed line is
/// written to stdout with Go's log timestamp, broadcast to the WebSocket
/// clients as `{"type":"log","data":"<line>"}` and mirrored into the
/// persistent session log; the Go filter keeps short `===` separators off the
/// wire.
#[tokio::test]
async fn log_stream_broadcasts_log_message_and_mirrors_session_log() {
    let env = setup("log-stream");
    let mut rx = env.state.hub.subscribe();

    // A filtered separator: stdout only, nothing on the hub or the session log.
    let mut out: Vec<u8> = Vec::new();
    assert!(!crate::log_stream::write_line(&mut out, "===="));
    let filtered = String::from_utf8(out).expect("utf8");
    assert!(filtered.ends_with(" ====\n"), "stdout line: {filtered:?}");
    assert!(rx.try_recv().is_err(), "a filtered line must not be streamed");

    // An ordinary line: stdout, the WebSocket hub and the session log.
    let mut out: Vec<u8> = Vec::new();
    assert!(crate::log_stream::write_line(&mut out, "hello from the log sink"));
    let text = String::from_utf8(out).expect("utf8");
    assert!(text.ends_with(" hello from the log sink\n"), "stdout line: {text:?}");
    let msg = rx.try_recv().expect("log message broadcast to the WebSocket hub");
    let v: Value = serde_json::from_str(&msg).expect("log message is JSON");
    assert_eq!(v["type"], "log", "{v}");
    assert_eq!(v["data"], text, "{v}");
    // Mirrored into the persistent session log.
    let path = th_storage::active_log_file_name();
    assert!(!path.is_empty(), "session log file must be created on first write");
    let content = std::fs::read_to_string(&path).expect("read session log");
    assert!(content.contains("hello from the log sink"), "session log {path} missing the line: {content:?}");
    assert!(!content.contains("===="), "filtered line leaked into the session log: {content:?}");
}

/// `GET /concept-space/goroutines` returns a `text/plain` dump of the
/// process's threads and the request thread's stack (Go: `runtime.Stack`).
#[tokio::test]
async fn concept_space_goroutines_dumps_threads() {
    let resp = crate::concept_space::concept_space_goroutines_handler().await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/plain; charset=utf-8")
    );
    let text = String::from_utf8(body_bytes(resp).await).expect("utf8 dump");
    assert!(text.starts_with(&format!("pid {}", std::process::id())), "{text}");
    assert!(text.contains("threads "), "{text}");
    assert!(text.lines().any(|l| l.starts_with("thread ") && l.contains("] state ")), "{text}");
    assert!(text.contains("(this thread) stack:"), "{text}");
    assert!(text.contains("concept_space_goroutines_handler"), "stack not symbolized: {text}");
}

/// Closing a `/ws` client must drop its hub subscription: a client that
/// reconnects (a browser tab reloaded, a network blip) used to leave nothing
/// behind, and this pins it down — after every disconnect the hub has no
/// receivers left, so reconnecting cannot accumulate subscribers or the
/// broadcast ring behind them.
#[tokio::test]
async fn ws_disconnect_drops_the_hub_subscriber() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let env = setup("ws-reconnect");
    let app = crate::build_router(Arc::clone(&env.state));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    async fn wait_for(cond: impl Fn() -> bool) -> bool {
        for _ in 0..200 {
            if cond() {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        cond()
    }

    assert_eq!(env.state.hub.receiver_count(), 0);
    for i in 0..5 {
        let mut stream = tokio::net::TcpStream::connect(addr).await.expect("connect");
        // RFC 6455 handshake (the key is the example from the RFC).
        stream
            .write_all(
                b"GET /ws HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n\
                  Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
                  Sec-WebSocket-Version: 13\r\n\r\n",
            )
            .await
            .expect("write handshake");
        let mut buf = [0u8; 512];
        let n = stream.read(&mut buf).await.expect("read handshake");
        let head = String::from_utf8_lossy(&buf[..n]).to_string();
        assert!(head.starts_with("HTTP/1.1 101"), "handshake failed: {head:?}");
        assert!(
            wait_for(|| env.state.hub.receiver_count() == 1).await,
            "iteration {i}: /ws handler did not subscribe (count {})",
            env.state.hub.receiver_count()
        );

        // Abrupt disconnect (drop the socket without a close frame).
        drop(stream);
        assert!(
            wait_for(|| env.state.hub.receiver_count() == 0).await,
            "iteration {i}: subscriber not dropped after disconnect (count {})",
            env.state.hub.receiver_count()
        );
    }
    server.abort();
}
