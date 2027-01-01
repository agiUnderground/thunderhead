//! The contract between the task host and pluggable execution engines (port
//! of `backend/internal/execution-engine/engine.go`).
//!
//! An execution engine owns everything between the user's task message and
//! the LLM API: how it gathers and processes screen data, which prompts it
//! sends, which action format it negotiates with the model, how it loops,
//! verifies and replans, and how it parses responses. The host only provides
//! capabilities (LLM access and session/screen access) and enforces task-state
//! and statistics reporting.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use th_core::{Ctx, Frame};

/// The engine-agnostic description of a unit of work (Go's
/// `executionengine.Task`).
#[derive(Clone, Debug, Default)]
pub struct EngineTask {
    pub id: String,
    pub message: String,
    /// The request before this one (as the engine read it): the subject of a
    /// follow-up that names none.
    pub previous_message: String,
    /// The task before this one in its session: what "undo" takes back.
    pub previous_task_id: String,
    /// This request as the engine read it (a follow-up completed with its
    /// subject); the host keeps it for the next request.
    pub subject: String,
    pub provider: String,
    pub model: String,
    pub thinking_level: String,
    pub session_id: String,
    pub ctx: Ctx,
}

/// The identity of an engine implementation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Info {
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(rename = "isDefault")]
    pub is_default: bool,
}

impl Info {
    /// The canonical `name/version` registry key.
    pub fn key(&self) -> String {
        format!("{}/{}", normalize_name(&self.name), normalize_version(&self.version))
    }
}

/// A pluggable execution engine.
pub trait Engine: Send + Sync {
    /// The engine identity shown in the UI and used for lookup.
    fn info(&self) -> Info;

    /// True when the engine can run without any LLM credentials (Go's
    /// separate `OptionalLLM` interface; the host skips its credential check
    /// for such engines).
    fn llm_optional(&self) -> bool {
        false
    }

    /// Execute the task. Progress, terminal task state and statistics are
    /// reported through `deps.reporter`. A returned error is treated as a
    /// broken task by the host unless a terminal status was already reported.
    fn run(
        &self,
        ctx: &Ctx,
        task: &mut EngineTask,
        deps: &Dependencies,
    ) -> anyhow::Result<()>;
}

/// Implemented by engines that can run without any LLM credentials (they
/// resolve requests locally and use a model only as an optional fallback). The
/// host skips its credential check for them.
pub trait OptionalLlm {
    /// True when the engine does not require LLM credentials.
    fn llm_optional(&self) -> bool {
        false
    }
}

/// The enforced reporting contract. Engines report task state and statistics
/// through it; they never touch the task manager or websocket layer directly.
pub trait Reporter: Send + Sync {
    /// Report a task status transition. Terminal statuses are completed,
    /// broken and canceled.
    fn update_task_status(&self, task_id: &str, status: &str, message: &str);

    /// Report a subtask and its current action payloads.
    fn update_subtask(
        &self,
        task_id: &str,
        subtask_id: i32,
        description: &str,
        is_active: bool,
        actions: Option<Vec<Map<String, Value>>>,
    );

    /// Report a single action payload for the live UI.
    fn update_action(
        &self,
        task_id: &str,
        subtask_id: i32,
        action_index: i32,
        action: Map<String, Value>,
    );

    /// Broadcast an engine-defined progress event (for example
    /// `"actionUpdate"`, `"subtaskUpdate"` or `"completionEvent"`).
    fn emit(&self, update_type: &str, data: Value);

    /// Report token usage statistics.
    fn add_tokens(&self, tokens: i64);

    /// A user-assist message injected by the user while the task is running.
    fn get_user_assist(&self, task_id: &str) -> Option<String>;

    /// Drop the user-assist messages of a finished task.
    fn cleanup_user_assist(&self, task_id: &str);
}

/// Access to the configured LLM providers.
pub trait LlmAccess: Send + Sync {
    /// A chat client and the resolved model ID for the requested
    /// provider/model. An empty provider/model falls back to the configured
    /// default.
    fn client(
        &self,
        provider: &str,
        model: &str,
    ) -> Result<(Arc<dyn th_llm::Client>, String), th_llm::LlmError>;
}

/// Read access to the session (server) screen and artifacts.
pub trait SessionAccess: Send + Sync {
    /// The current screen image.
    fn capture_screenshot(&self, ctx: &Ctx) -> anyhow::Result<Frame>;

    /// The current cursor position.
    fn cursor_position(&self) -> (i32, i32);

    /// The current cursor position as JSON.
    fn cursor_position_json(&self) -> anyhow::Result<String>;

    /// The session window list as JSON.
    fn windows_json(&self, ctx: &Ctx) -> anyhow::Result<String>;

    /// The (created) artifact directory for a task.
    fn prepare_artifacts_dir(&self, task_id: &str) -> anyhow::Result<String>;
}

/// The capabilities injected by the host into every engine.
#[derive(Clone)]
pub struct Dependencies {
    pub llm: Arc<dyn LlmAccess>,
    pub session: Arc<dyn SessionAccess>,
    pub reporter: Arc<dyn Reporter>,
}

/// Trim an engine name (`normalizeName`).
pub fn normalize_name(name: &str) -> String {
    name.trim().to_string()
}

/// Trim an engine version and drop a leading `v`/`V` (`normalizeVersion`).
pub fn normalize_version(version: &str) -> String {
    let version = version.trim();
    let bytes = version.as_bytes();
    if bytes.len() > 1 && (bytes[0] == b'v' || bytes[0] == b'V') {
        version[1..].to_string()
    } else {
        version.to_string()
    }
}
