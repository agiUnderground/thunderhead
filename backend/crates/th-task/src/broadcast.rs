//! WebSocket payloads emitted by the task manager, token tracker and execution
//! engines (port of the `Send*` helpers in
//! `backend/internal/websocket/handler.go`).
//!
//! The server's WebSocket hub installs itself as the [`Broadcaster`]; the
//! payload builders here keep the exact JSON shapes the Go server sends, so
//! the browser UI keeps working unchanged.

use std::sync::{Arc, LazyLock, RwLock};

use serde_json::{Map, Value, json};

use crate::types::Task;

/// A sink for server-wide broadcasts (the WebSocket hub).
pub trait Broadcaster: Send + Sync {
    /// Send one JSON payload to every connected client.
    fn broadcast(&self, payload: Value);
}

static BROADCASTER: LazyLock<RwLock<Option<Arc<dyn Broadcaster>>>> =
    LazyLock::new(|| RwLock::new(None));

/// Install (or clear) the process-wide broadcaster.
pub fn set_broadcaster(broadcaster: Option<Arc<dyn Broadcaster>>) {
    let mut slot = BROADCASTER.write().unwrap_or_else(|e| e.into_inner());
    *slot = broadcaster;
}

/// Send a payload to the current broadcaster (no-op when none is installed).
pub fn broadcast(payload: Value) {
    let broadcaster = {
        let slot = BROADCASTER.read().unwrap_or_else(|e| e.into_inner());
        slot.clone()
    };
    if let Some(b) = broadcaster {
        b.broadcast(payload);
    }
}

/// The `taskUpdate` message (`websocket.SendTaskUpdate`).
///
/// `detail`, `model` and `thinkingLevel` are only present when non-empty.
#[allow(clippy::too_many_arguments)]
pub fn task_update_json(
    task_id: &str,
    status: &str,
    message: &str,
    detail: &str,
    model: &str,
    thinking_level: &str,
    execution_engine: &str,
    execution_engine_version: &str,
    session_id: &str,
    source: &str,
) -> Value {
    let mut update = Map::new();
    update.insert("type".to_string(), json!("taskUpdate"));
    update.insert("taskId".to_string(), json!(task_id));
    update.insert("status".to_string(), json!(status));
    update.insert("message".to_string(), json!(message));
    update.insert("executionEngine".to_string(), json!(execution_engine));
    update.insert("executionEngineVersion".to_string(), json!(execution_engine_version));
    if !detail.is_empty() {
        update.insert("detail".to_string(), json!(detail));
    }
    if !model.is_empty() {
        update.insert("model".to_string(), json!(model));
    }
    if !thinking_level.is_empty() {
        update.insert("thinkingLevel".to_string(), json!(thinking_level));
    }
    // The session the task belongs to and what created it (the UI, an
    // integration such as Telegram): clients attribute a task they did not
    // create themselves.
    if !session_id.is_empty() {
        update.insert("sessionId".to_string(), json!(session_id));
    }
    if !source.is_empty() {
        update.insert("source".to_string(), json!(source));
    }
    Value::Object(update)
}

/// Send a `taskUpdate` for a task snapshot (`task.SendTaskUpdate`).
pub fn send_task_update(task: &Task) {
    broadcast(task_update_json(
        &task.id,
        &task.status,
        &task.message,
        &task.detail,
        &task.model,
        &task.thinking_level,
        &task.execution_engine,
        &task.execution_engine_version,
        &task.session_id,
        &task.source,
    ));
}

/// The `tokenUpdate` message (`websocket.SendTokenUpdate`).
pub fn token_update_json(total: i64) -> Value {
    json!({"type": "tokenUpdate", "total": total})
}

/// Send a `tokenUpdate`.
pub fn send_token_update(total: i64) {
    broadcast(token_update_json(total));
}

/// The `broadcast` message (`websocket.BroadcastMessage`).
pub fn broadcast_message_json(message_type: &str, data: Value) -> Value {
    json!({"type": message_type, "data": data})
}

/// The `log` message (`websocket.SendLogMessage`).
pub fn log_message_json(log_data: &str) -> Value {
    json!({"type": "log", "data": log_data})
}

/// The `executionEngineUpdate` message (`websocket.SendExecutionEngineUpdate`).
pub fn execution_engine_update_json(update_type: &str, data: Value) -> Value {
    json!({"type": "executionEngineUpdate", "updateType": update_type, "data": data})
}

/// Send an `executionEngineUpdate`.
pub fn send_execution_engine_update(update_type: &str, data: Value) {
    broadcast(execution_engine_update_json(update_type, data));
}

/// The `subtaskUpdate` message (`websocket.SendSubtaskUpdate`).
pub fn subtask_update_json(
    task_id: &str,
    subtask_id: i32,
    description: &str,
    is_active: bool,
    actions: Vec<Value>,
) -> Value {
    json!({
        "type": "subtaskUpdate",
        "taskId": task_id,
        "subtaskId": subtask_id,
        "subtask": {
            "id": subtask_id,
            "description": description,
            "isActive": is_active,
            "actions": actions,
        },
    })
}

/// Send a `subtaskUpdate`.
pub fn send_subtask_update(
    task_id: &str,
    subtask_id: i32,
    description: &str,
    is_active: bool,
    actions: Vec<Value>,
) {
    broadcast(subtask_update_json(task_id, subtask_id, description, is_active, actions));
}

/// The `actionUpdate` message (`websocket.SendActionUpdate`).
pub fn action_update_json(task_id: &str, subtask_id: i32, action_index: i32, action: Value) -> Value {
    json!({
        "type": "actionUpdate",
        "taskId": task_id,
        "subtaskId": subtask_id,
        "actionIndex": action_index,
        "action": action,
    })
}

/// Send an `actionUpdate`.
pub fn send_action_update(task_id: &str, subtask_id: i32, action_index: i32, action: Value) {
    broadcast(action_update_json(task_id, subtask_id, action_index, action));
}
