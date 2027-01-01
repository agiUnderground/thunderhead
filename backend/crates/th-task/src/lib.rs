//! Task management: the task map, queue and execution-engine contract.
//!
//! Port of `backend/internal/task` (`types.go`, `manager.go`),
//! `backend/internal/execution-engine` (`engine.go`, `registry.go`) and
//! `backend/internal/token` (`tracker.go`).
//!
//! The task manager is process-global like the Go package's globals: the
//! tasks, the queue, the running task and the subtask snapshots live behind
//! one mutex. Engine updates that the Go code sends through the websocket
//! package go through a [`Broadcaster`] installed by the server; the payload
//! builders in [`broadcast`] keep the exact JSON shapes.

pub mod broadcast;
pub mod engine;
pub mod manager;
pub mod registry;
pub mod token;
pub mod types;

pub use broadcast::{
    Broadcaster, broadcast, broadcast_message_json, execution_engine_update_json,
    log_message_json, set_broadcaster, subtask_update_json, task_update_json, token_update_json,
};
pub use engine::{
    Dependencies, Engine, EngineTask, Info, LlmAccess, OptionalLlm, Reporter, SessionAccess,
    normalize_name, normalize_version,
};
pub use manager::{
    CANCEL_GRACE, TaskRunner, add_user_assist_message, broadcast_execution_engine_update,
    cancel_task, cleanup_user_assist_messages, create_context, create_task,
    create_task_with_engine, dequeue_next_task, enqueue_task, get_execution_state, get_queue_length,
    get_task, get_user_assist_message, is_task_running, is_terminal_status, is_valid_transition,
    process_next_task, record_action_update_map, record_subtask_update_maps, reset_manager_for_test,
    reset_task_runner, run_task, send_task_update, set_cancel_grace, set_task_runner, task_status,
    update_action, update_action_map, update_subtask, update_subtask_maps, update_task_status,
};
pub use registry::{
    compare_versions, default_info, list, lookup, register, reset_registry,
};
pub use token::{
    add_tokens_and_send_update, create_token_update_json, get_total_tokens, reset_token_counter,
};
pub use types::{
    ExecutionState, STATUS_BROKEN, STATUS_CANCELED, STATUS_COMPLETED, STATUS_IN_PROGRESS,
    STATUS_QUEUED, SubtaskSnapshot, Task, TaskUpdate, UserAssistMessage,
};
