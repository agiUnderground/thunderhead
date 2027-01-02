//! Task wire types (port of `backend/internal/task/types.go`).
//!
//! The JSON field names and `omitempty` behaviour are identical to the Go
//! structs, so the server endpoints and the WebSocket payloads keep the same
//! shape.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use th_core::Ctx;

/// The task is waiting in the queue.
pub const STATUS_QUEUED: &str = "in-the-queue";
/// The task is being executed by an engine.
pub const STATUS_IN_PROGRESS: &str = "in-progress";
/// The task finished successfully.
pub const STATUS_COMPLETED: &str = "completed";
/// The task failed.
pub const STATUS_BROKEN: &str = "broken";
/// The task was canceled.
pub const STATUS_CANCELED: &str = "canceled";

/// A task: its prompt, lifecycle status, LLM and engine selection.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Task {
    /// Unique task id (`task-<n>-<unix>`).
    pub id: String,
    /// One of the `STATUS_*` constants.
    pub status: String,
    /// The user's prompt; never replaced by a status reason.
    pub message: String,
    /// The request as the engine read it (a follow-up completed with its
    /// subject).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subject: String,
    /// The previous request: the subject of a follow-up that names none.
    #[serde(skip)]
    pub previous_message: String,
    /// The task before this one: what "undo" takes back.
    #[serde(skip)]
    pub previous_task_id: String,
    /// Terminal status reason/summary (why it broke, what happened).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(rename = "thinkingLevel", default, skip_serializing_if = "String::is_empty")]
    pub thinking_level: String,
    #[serde(rename = "executionEngine", default, skip_serializing_if = "String::is_empty")]
    pub execution_engine: String,
    #[serde(rename = "executionEngineVersion", default, skip_serializing_if = "String::is_empty")]
    pub execution_engine_version: String,
    #[serde(rename = "sessionId", default, skip_serializing_if = "String::is_empty")]
    pub session_id: String,
    /// What created the task: "web" (the web UI), an integration id such as
    /// "telegram", or empty when unknown.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// When the task was created.
    #[serde(rename = "createdAt")]
    pub created_at: DateTime<Utc>,
    /// The cancellation context (Go's `Context`/`CancelFunc`, not serialized).
    #[serde(skip)]
    pub ctx: Option<Ctx>,
}

/// A task status update (Go's `TaskUpdate`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TaskUpdate {
    #[serde(rename = "type")]
    pub update_type: String,
    #[serde(rename = "taskId")]
    pub task_id: String,
    pub status: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
}

/// The serializable live state of a subtask for the execution engine UI.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SubtaskSnapshot {
    pub id: i32,
    pub description: String,
    #[serde(rename = "isActive")]
    pub is_active: bool,
    #[serde(rename = "isCompleted")]
    pub is_completed: bool,
    pub actions: Vec<Map<String, Value>>,
}

/// The current execution engine state (`/execution-state`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ExecutionState {
    pub tasks: Vec<Task>,
    #[serde(rename = "selectedTask")]
    pub selected_task: String,
    #[serde(rename = "runningTask")]
    pub running_task: String,
    #[serde(rename = "queuedTasks")]
    pub queued_tasks: Vec<String>,
    pub subtasks: BTreeMap<String, Vec<SubtaskSnapshot>>,
}

/// A user-assist message waiting to be injected into a running task.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UserAssistMessage {
    #[serde(rename = "taskId")]
    pub task_id: String,
    pub message: String,
    #[serde(rename = "createdAt")]
    pub created_at: DateTime<Utc>,
    pub injected: bool,
}
