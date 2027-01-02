//! The task manager: the task map, the queue, the running task, subtask
//! snapshots, user-assist messages and the engine runner (port of
//! `backend/internal/task/manager.go`).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use chrono::Utc;
use serde_json::{Map, Value, json};
use th_core::Ctx;

use crate::broadcast;
use crate::engine::{Dependencies, Engine, EngineTask, LlmAccess, Reporter, SessionAccess};
use crate::registry;
use crate::token;
use crate::types::{
    ExecutionState, STATUS_BROKEN, STATUS_CANCELED, STATUS_COMPLETED, STATUS_IN_PROGRESS,
    STATUS_QUEUED, SubtaskSnapshot, Task, UserAssistMessage,
};

/// How long a canceled engine has to return before the queue moves on without
/// it (`cancelGrace`).
pub const CANCEL_GRACE: Duration = Duration::from_secs(5);

/// A test seam to shorten [`CANCEL_GRACE`] (milliseconds; 0 = use the
/// constant). The Go test waits for the real 5 seconds.
static CANCEL_GRACE_OVERRIDE_MS: AtomicU64 = AtomicU64::new(0);

fn cancel_grace() -> Duration {
    let ms = CANCEL_GRACE_OVERRIDE_MS.load(Ordering::SeqCst);
    if ms > 0 { Duration::from_millis(ms) } else { CANCEL_GRACE }
}

/// Override the cancellation grace period (test seam; `Duration::ZERO`
/// restores the default).
pub fn set_cancel_grace(grace: Duration) {
    CANCEL_GRACE_OVERRIDE_MS.store(grace.as_millis() as u64, Ordering::SeqCst);
}

/// The function used to execute a dequeued task (Go's `taskRunner`; tests
/// replace it).
pub type TaskRunner = Arc<dyn Fn(&Task) + Send + Sync>;

#[derive(Default)]
struct ManagerState {
    tasks: BTreeMap<String, Task>,
    task_id_counter: i64,
    task_queue: VecDeque<String>,
    running_task: Option<String>,
    subtasks: HashMap<String, Vec<SubtaskSnapshot>>,
}

static STATE: LazyLock<Mutex<ManagerState>> = LazyLock::new(|| Mutex::new(ManagerState::default()));

static TASK_RUNNER: LazyLock<Mutex<TaskRunner>> =
    LazyLock::new(|| Mutex::new(Arc::new(run_task as fn(&Task))));

/// User-assist messages waiting to be injected (Go's `userAssistMessages`).
static USER_ASSIST: LazyLock<Mutex<HashMap<String, UserAssistMessage>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn lock_state() -> MutexGuard<'static, ManagerState> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn lock_user_assist() -> MutexGuard<'static, HashMap<String, UserAssistMessage>> {
    USER_ASSIST.lock().unwrap_or_else(|e| e.into_inner())
}

/// Replace the task runner (Go tests set `taskRunner = func(tsk *Task)`).
pub fn set_task_runner(runner: TaskRunner) {
    *TASK_RUNNER.lock().unwrap_or_else(|e| e.into_inner()) = runner;
}

/// Restore the default task runner.
pub fn reset_task_runner() {
    set_task_runner(Arc::new(run_task as fn(&Task)));
}

fn current_runner() -> TaskRunner {
    Arc::clone(&TASK_RUNNER.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Clear every task, the queue, the running slot, the subtask snapshots and
/// restore the default runner (the Go tests' `resetManagerForTest`).
pub fn reset_manager_for_test() {
    let mut st = lock_state();
    st.tasks.clear();
    st.task_id_counter = 0;
    st.task_queue.clear();
    st.running_task = None;
    st.subtasks.clear();
    drop(st);
    lock_user_assist().clear();
    reset_task_runner();
    set_cancel_grace(Duration::ZERO);
}

/// Whether a status is terminal (the task can no longer change).
pub fn is_terminal_status(status: &str) -> bool {
    status == STATUS_COMPLETED || status == STATUS_BROKEN || status == STATUS_CANCELED
}

/// Whether a status transition is allowed (`isValidTransition`).
pub fn is_valid_transition(from: &str, to: &str) -> bool {
    if from == to {
        return true;
    }
    if is_terminal_status(from) {
        return false;
    }
    if from == STATUS_IN_PROGRESS && to == STATUS_QUEUED {
        return false;
    }
    true
}

/// Completed/canceled tasks kept in memory (what `/execution-state` still
/// shows after they finish). Older terminal tasks — with their subtask
/// snapshots — are dropped when a task completes, so a long-running server
/// does not keep every task it ever ran. Running and queued tasks are never
/// pruned.
pub const MAX_TERMINAL_TASKS: usize = 200;

/// Drops the oldest terminal tasks beyond `MAX_TERMINAL_TASKS`. The caller
/// must hold the state lock (only `st.tasks` / `st.subtasks` are touched, so
/// there is no lock-order interaction with `USER_ASSIST`).
fn prune_terminal_tasks_locked(st: &mut ManagerState) {
    let counter_of = |id: &str| -> i64 {
        id.strip_prefix("task-")
            .and_then(|rest| rest.split('-').next())
            .and_then(|c| c.parse::<i64>().ok())
            .unwrap_or(0)
    };
    let mut terminal: Vec<(chrono::DateTime<Utc>, i64, String)> = st
        .tasks
        .values()
        .filter(|t| is_terminal_status(&t.status))
        .map(|t| (t.created_at, counter_of(&t.id), t.id.clone()))
        .collect();
    if terminal.len() <= MAX_TERMINAL_TASKS {
        return;
    }
    terminal.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let drop_n = terminal.len() - MAX_TERMINAL_TASKS;
    for (_, _, id) in terminal.into_iter().take(drop_n) {
        st.tasks.remove(&id);
        st.subtasks.remove(&id);
    }
}

/// The `taskUpdate` broadcast that carries the engine selection (the
/// `taskUpdate` map every create/start transition sends).
fn engine_update_payload(snapshot: &Task) -> Value {
    json!({
        "taskId": snapshot.id,
        "status": snapshot.status,
        "message": snapshot.message,
        "model": snapshot.model,
        "executionEngine": snapshot.execution_engine,
        "executionEngineVersion": snapshot.execution_engine_version,
        "sessionId": snapshot.session_id,
        "source": snapshot.source,
    })
}

/// Create a new task in `in-the-queue` status using the default execution
/// engine and notify clients in order.
pub fn create_task(
    message: &str,
    provider: &str,
    model: &str,
    thinking_level: &str,
    session_id: &str,
) -> Task {
    let info = registry::default_info();
    create_task_with_engine(
        message,
        provider,
        model,
        thinking_level,
        session_id,
        &info.name,
        &info.version,
        "",
    )
}

/// Create a new task in `in-the-queue` status for a specific execution engine
/// and notify clients in order.
#[allow(clippy::too_many_arguments)]
pub fn create_task_with_engine(
    message: &str,
    provider: &str,
    model: &str,
    thinking_level: &str,
    session_id: &str,
    engine_name: &str,
    engine_version: &str,
    source: &str,
) -> Task {
    let ctx = create_context();
    let now = Utc::now();

    let (snapshot, payload) = {
        let mut st = lock_state();
        st.task_id_counter += 1;
        let task_id = format!("task-{}-{}", st.task_id_counter, now.timestamp());

        // The request before this one (the same session's, else the latest)
        // is what a follow-up that names no subject is about.
        let mut previous: Option<String> = None;
        for p in st.tasks.values() {
            if p.session_id == session_id
                && previous
                    .as_ref()
                    .is_none_or(|prev| p.created_at > st.tasks[prev].created_at)
            {
                previous = Some(p.id.clone());
            }
        }
        if previous.is_none() {
            for p in st.tasks.values() {
                if previous
                    .as_ref()
                    .is_none_or(|prev| p.created_at > st.tasks[prev].created_at)
                {
                    previous = Some(p.id.clone());
                }
            }
        }
        let previous_id = previous.unwrap_or_default();
        let previous_message = match st.tasks.get(&previous_id) {
            Some(p) if !p.subject.is_empty() => p.subject.clone(),
            Some(p) => p.message.clone(),
            None => String::new(),
        };

        let task = Task {
            id: task_id.clone(),
            status: STATUS_QUEUED.to_string(),
            message: message.to_string(),
            subject: String::new(),
            previous_message,
            previous_task_id: previous_id,
            detail: String::new(),
            provider: provider.to_string(),
            model: model.to_string(),
            thinking_level: thinking_level.to_string(),
            execution_engine: engine_name.to_string(),
            execution_engine_version: engine_version.to_string(),
            session_id: session_id.to_string(),
            source: source.to_string(),
            created_at: now,
            ctx: Some(ctx),
        };
        let snapshot = task.clone();
        let payload = engine_update_payload(&snapshot);
        st.tasks.insert(task_id, task);
        (snapshot, payload)
    };

    // Emit the initial queued status synchronously before EnqueueTask can
    // transition to in-progress.
    broadcast::send_task_update(&snapshot);
    broadcast::send_execution_engine_update("taskUpdate", payload);
    snapshot
}

/// Update the status of a task if the transition is valid and notify clients.
pub fn update_task_status(task_id: &str, status: &str, message: &str) {
    let snapshot = {
        let mut st = lock_state();
        let Some(task) = st.tasks.get_mut(task_id) else {
            return;
        };
        if !is_valid_transition(&task.status, status) {
            eprintln!(
                "Ignoring invalid status transition for task {task_id}: {} -> {status}",
                task.status
            );
            return;
        }
        task.status = status.to_string();
        // The message shown on a task card is always the user's prompt. A
        // message that comes with a terminal status is the reason/summary and
        // is kept as the task's detail; progress messages of non-terminal
        // updates may still replace the message (legacy engines).
        if !message.is_empty() {
            if is_terminal_status(status) {
                if message != task.message {
                    task.detail = message.to_string();
                }
            } else {
                task.message = message.to_string();
            }
        }
        let snapshot = task.clone();
        if is_terminal_status(status) {
            prune_terminal_tasks_locked(&mut st);
        }
        snapshot
    };

    broadcast::send_task_update(&snapshot);
    broadcast::send_execution_engine_update(
        "taskUpdate",
        json!({
            "taskId": snapshot.id,
            "status": snapshot.status,
            "message": snapshot.message,
            "detail": snapshot.detail,
            "model": snapshot.model,
            "executionEngine": snapshot.execution_engine,
            "executionEngineVersion": snapshot.execution_engine_version,
        }),
    );
}

/// Retrieve a task by id (a snapshot copy).
pub fn get_task(task_id: &str) -> Option<Task> {
    lock_state().tasks.get(task_id).cloned()
}

/// Cancel a running or queued task.
pub fn cancel_task(task_id: &str) -> bool {
    let (snapshot, ctx) = {
        let mut st = lock_state();
        let Some(task) = st.tasks.get_mut(task_id) else {
            return false;
        };
        if task.status != STATUS_IN_PROGRESS && task.status != STATUS_QUEUED {
            return false;
        }
        let was_queued = task.status == STATUS_QUEUED;
        let ctx = task.ctx.clone();
        task.status = STATUS_CANCELED.to_string();
        task.detail = "Task canceled by user".to_string();
        let snapshot = task.clone();
        if was_queued {
            st.task_queue.retain(|id| id != task_id);
        }
        prune_terminal_tasks_locked(&mut st);
        (snapshot, ctx)
    };

    if let Some(ctx) = ctx {
        ctx.cancel();
    }
    // A canceled task must never keep the queue: an engine that does not
    // return promptly (stuck in a driver call, a deadlocked prober) is left
    // behind after a grace period and the next task starts without it.
    let id = task_id.to_string();
    std::thread::spawn(move || detach_if_stuck(&id));

    broadcast::send_task_update(&snapshot);
    broadcast::send_execution_engine_update(
        "taskUpdate",
        json!({
            "taskId": snapshot.id,
            "status": STATUS_CANCELED,
            "message": snapshot.message,
            "detail": snapshot.detail,
            "model": snapshot.model,
            "executionEngine": snapshot.execution_engine,
            "executionEngineVersion": snapshot.execution_engine_version,
        }),
    );
    true
}

/// Free the running slot when a canceled task's engine has not returned within
/// the grace period. The thread is left to itself: its later updates concern a
/// task that is already canceled.
fn detach_if_stuck(task_id: &str) {
    std::thread::sleep(cancel_grace());
    let has_more = {
        let mut st = lock_state();
        let is_stuck = st.running_task.as_deref() == Some(task_id)
            && st
                .tasks
                .get(task_id)
                .is_some_and(|t| t.status == STATUS_CANCELED);
        if !is_stuck {
            return;
        }
        eprintln!(
            "Task {task_id}: engine did not return {} after cancel; the queue moves on without it",
            cancel_grace().as_secs_f64()
        );
        st.running_task = None;
        !st.task_queue.is_empty()
    };
    if has_more {
        process_next_task();
    }
}

/// Add a task to the queue and start processing immediately if idle.
pub fn enqueue_task(task: &Task) {
    let should_start = {
        let mut st = lock_state();
        if is_terminal_status(&task.status) {
            return;
        }
        if !st.tasks.contains_key(&task.id) {
            st.tasks.insert(task.id.clone(), task.clone());
        }
        st.task_queue.push_back(task.id.clone());
        eprintln!("Task {} enqueued (queue length: {})", task.id, st.task_queue.len());
        st.running_task.is_none()
    };
    if should_start {
        process_next_task();
    }
}

/// Get the next task from the queue (removes it from the queue only).
pub fn dequeue_next_task() -> Option<Task> {
    let mut st = lock_state();
    loop {
        let id = st.task_queue.pop_front()?;
        let Some(task) = st.tasks.get(&id) else { continue };
        eprintln!("Task {} dequeued (remaining: {})", task.id, st.task_queue.len());
        return Some(task.clone());
    }
}

/// The current queue length.
pub fn get_queue_length() -> usize {
    lock_state().task_queue.len()
}

/// Whether a task is currently running.
pub fn is_task_running() -> bool {
    lock_state().running_task.is_some()
}

/// Dequeue the next non-canceled task, transition it to in-progress, and run
/// it.
pub fn process_next_task() {
    let (snapshot, payload) = {
        let mut st = lock_state();
        if st.running_task.is_some() {
            return;
        }
        let mut next: Option<Task> = None;
        while let Some(id) = st.task_queue.pop_front() {
            let terminal = st
                .tasks
                .get(&id)
                .filter(|c| is_terminal_status(&c.status))
                .map(|c| (c.id.clone(), c.status.clone()));
            if let Some((tid, status)) = terminal {
                eprintln!("Skipping already-terminal task {tid} (status: {status})");
                continue;
            }
            let Some(candidate) = st.tasks.get_mut(&id) else { continue };
            candidate.status = STATUS_IN_PROGRESS.to_string();
            let task = candidate.clone();
            st.running_task = Some(id);
            eprintln!(
                "Task {} dequeued and starting (remaining in queue: {})",
                task.id,
                st.task_queue.len()
            );
            next = Some(task);
            break;
        }
        let Some(snapshot) = next else { return };
        let payload = engine_update_payload(&snapshot);
        (snapshot, payload)
    };

    // Emit the in-progress status synchronously BEFORE launching the
    // execution thread.
    broadcast::send_task_update(&snapshot);
    broadcast::send_execution_engine_update("taskUpdate", payload);

    let runner = current_runner();
    std::thread::spawn(move || {
        runner(&snapshot);
        let has_more = {
            let mut st = lock_state();
            if st.running_task.as_deref() == Some(snapshot.id.as_str()) {
                st.running_task = None;
            }
            !st.task_queue.is_empty()
        };
        if has_more {
            process_next_task();
        }
    });
}

/// Create a new cancellation context (Go's `CreateContext`).
pub fn create_context() -> Ctx {
    Ctx::background().with_cancel()
}

/// Send a task update via the WebSocket broadcaster (Go's `SendTaskUpdate`).
pub fn send_task_update(task: &Task) {
    broadcast::send_task_update(task);
}

/// Broadcast an execution engine update (Go's
/// `BroadcastExecutionEngineUpdate`).
pub fn broadcast_execution_engine_update(update_type: &str, data: Value) {
    broadcast::send_execution_engine_update(update_type, data);
}

/// Add a user-assist message for a task.
pub fn add_user_assist_message(task_id: &str, message: &str) -> bool {
    let mut assist = lock_user_assist();

    let status = {
        let st = lock_state();
        st.tasks.get(task_id).map(|t| t.status.clone())
    };
    let Some(status) = status else {
        eprintln!("Task {task_id} not found, cannot add user-assist message");
        return false;
    };
    if status != STATUS_IN_PROGRESS {
        eprintln!(
            "Task {task_id} is not in progress (status: {status}), ignoring user-assist message"
        );
        return false;
    }
    if assist.get(task_id).is_some_and(|m| !m.injected) {
        eprintln!("Task {task_id} already has a pending user-assist message, replacing it");
    }
    assist.insert(
        task_id.to_string(),
        UserAssistMessage {
            task_id: task_id.to_string(),
            message: message.to_string(),
            created_at: Utc::now(),
            injected: false,
        },
    );
    eprintln!("Added user-assist message for task {task_id}: {message}");
    true
}

/// Get the next user-assist message for a task and mark it as injected.
pub fn get_user_assist_message(task_id: &str) -> Option<UserAssistMessage> {
    let mut assist = lock_user_assist();
    let msg = assist.get_mut(task_id)?;
    if msg.injected {
        return None;
    }
    msg.injected = true;
    let out = msg.clone();
    eprintln!(
        "Retrieved and marked user-assist message as injected for task {task_id}: {}",
        out.message
    );
    Some(out)
}

/// Remove user-assist messages for completed/canceled tasks.
pub fn cleanup_user_assist_messages(task_id: &str) {
    lock_user_assist().remove(task_id);
    eprintln!("Cleaned up user-assist messages for task {task_id}");
}

/// The current execution engine state.
pub fn get_execution_state() -> ExecutionState {
    let st = lock_state();

    let mut task_list: Vec<Task> = st.tasks.values().cloned().collect();
    // Go iterates a map (random order); sort for deterministic output.
    task_list.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));

    let running_task_id = st.running_task.clone().unwrap_or_default();
    let queued_tasks: Vec<String> = st.task_queue.iter().cloned().collect();

    let mut subtasks_out: BTreeMap<String, Vec<SubtaskSnapshot>> = BTreeMap::new();
    for (task_id, subs) in &st.subtasks {
        let Some(t) = st.tasks.get(task_id) else { continue };
        if subs.is_empty() {
            continue;
        }
        let mut cp = subs.clone();
        // Once a task is no longer running, no subtask can still be executing.
        if t.status != STATUS_IN_PROGRESS {
            for sub in cp.iter_mut() {
                if sub.is_active {
                    sub.is_active = false;
                    sub.is_completed = true;
                }
            }
        }
        subtasks_out.insert(task_id.clone(), cp);
    }

    ExecutionState {
        tasks: task_list,
        selected_task: String::new(),
        running_task: running_task_id,
        queued_tasks,
        subtasks: subtasks_out,
    }
}

/// Report a subtask with typed actions (Go's `UpdateSubtask`).
pub fn update_subtask(
    task_id: &str,
    subtask_id: i32,
    description: &str,
    is_active: bool,
    actions: &[th_action::Action],
) {
    update_subtask_maps(task_id, subtask_id, description, is_active, action_maps(actions));
}

/// Report a single typed action (Go's `UpdateAction`).
pub fn update_action(task_id: &str, subtask_id: i32, action_index: i32, action: &th_action::Action) {
    update_action_map(task_id, subtask_id, action_index, th_action::to_verbose_map(action));
}

/// Report a subtask whose actions are already generic maps. This is the
/// reporting entrypoint used by pluggable execution engines.
pub fn update_subtask_maps(
    task_id: &str,
    subtask_id: i32,
    description: &str,
    is_active: bool,
    actions: Vec<Map<String, Value>>,
) {
    let serializable_actions: Vec<Value> =
        actions.iter().cloned().map(Value::Object).collect();
    record_subtask_update_maps(task_id, subtask_id, description, is_active, actions);
    broadcast::send_subtask_update(
        task_id,
        subtask_id,
        description,
        is_active,
        serializable_actions,
    );
}

/// Report a single generic action payload.
pub fn update_action_map(
    task_id: &str,
    subtask_id: i32,
    action_index: i32,
    action: Map<String, Value>,
) {
    record_action_update_map(task_id, subtask_id, action_index, action.clone());
    broadcast::send_action_update(task_id, subtask_id, action_index, Value::Object(action));
}

/// Convert compact engine actions into generic action payloads.
fn action_maps(actions: &[th_action::Action]) -> Vec<Map<String, Value>> {
    actions.iter().map(th_action::to_verbose_map).collect()
}

/// Maintain the server-side subtask snapshot used by `/execution-state`.
pub fn record_subtask_update_maps(
    task_id: &str,
    subtask_id: i32,
    description: &str,
    is_active: bool,
    actions: Vec<Map<String, Value>>,
) {
    let mut st = lock_state();
    let list = st.subtasks.entry(task_id.to_string()).or_default();
    for sub in list.iter_mut() {
        if sub.id != subtask_id {
            continue;
        }
        let was_active = sub.is_active;
        sub.description = description.to_string();
        sub.is_active = is_active;
        if !is_active && was_active {
            sub.is_completed = true;
        }
        if !actions.is_empty() {
            sub.actions = actions;
        }
        return;
    }
    list.push(SubtaskSnapshot {
        id: subtask_id,
        description: description.to_string(),
        is_active,
        is_completed: false,
        actions,
    });
}

/// Maintain the server-side action snapshot used by `/execution-state`.
pub fn record_action_update_map(
    task_id: &str,
    subtask_id: i32,
    action_index: i32,
    action: Map<String, Value>,
) {
    let mut st = lock_state();
    let Some(list) = st.subtasks.get_mut(task_id) else { return };
    for sub in list.iter_mut() {
        if sub.id != subtask_id {
            continue;
        }
        let wanted = action_index.max(0) as usize + 1;
        while sub.actions.len() < wanted {
            sub.actions.push(Map::new());
        }
        sub.actions[action_index.max(0) as usize] = action;
        return;
    }
}

/// Execute a dequeued task on its selected execution engine and enforce the
/// engine contract: a task always ends in a terminal status.
pub fn run_task(t: &Task) {
    let mut engine_name = t.execution_engine.clone();
    let mut engine_version = t.execution_engine_version.clone();
    if engine_name.is_empty() {
        let info = registry::default_info();
        engine_name = info.name;
        engine_version = info.version;
    }

    let Some(engine) = registry::lookup(&engine_name, &engine_version) else {
        update_task_status(
            &t.id,
            STATUS_BROKEN,
            &format!("Unknown execution engine {engine_name:?}/{engine_version:?}"),
        );
        return;
    };

    eprintln!(
        "Task {} running on execution engine {}/{}",
        t.id, engine_name, engine_version
    );

    let deps = Dependencies {
        llm: Arc::new(LlmAccessImpl),
        session: Arc::new(SessionAccessImpl),
        reporter: Arc::new(EngineReporter),
    };
    let ctx = t.ctx.clone().unwrap_or_else(Ctx::background);
    let mut engine_task = EngineTask {
        id: t.id.clone(),
        message: t.message.clone(),
        previous_message: t.previous_message.clone(),
        previous_task_id: t.previous_task_id.clone(),
        subject: String::new(),
        provider: t.provider.clone(),
        model: t.model.clone(),
        thinking_level: t.thinking_level.clone(),
        session_id: t.session_id.clone(),
        ctx: ctx.clone(),
    };

    let err = run_engine_safely(engine.as_ref(), &ctx, &mut engine_task, &deps);
    if !engine_task.subject.is_empty() && engine_task.subject != t.message {
        // Keep how the engine read this request for the follow-up to come.
        let mut st = lock_state();
        if let Some(cur) = st.tasks.get_mut(&t.id) {
            cur.subject = engine_task.subject.clone();
        }
    }
    if let Some(err) = err {
        eprintln!(
            "Execution engine {}/{} failed for task {}: {err}",
            engine_name, engine_version, t.id
        );
        if !is_terminal_status(&task_status(&t.id)) {
            update_task_status(&t.id, STATUS_BROKEN, &format!("Execution engine error: {err}"));
        }
    }

    // Enforce the contract even if the engine returned normally without a
    // terminal report.
    if !is_terminal_status(&task_status(&t.id)) {
        update_task_status(
            &t.id,
            STATUS_BROKEN,
            "Execution engine exited without reporting a terminal state",
        );
    }
}

/// Invoke an engine and convert panics into errors.
fn run_engine_safely(
    engine: &dyn Engine,
    ctx: &Ctx,
    task: &mut EngineTask,
    deps: &Dependencies,
) -> Option<String> {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        engine.run(ctx, task, deps)
    }));
    match result {
        Ok(Ok(())) => None,
        Ok(Err(e)) => Some(e.to_string()),
        Err(payload) => {
            let msg = if let Some(s) = payload.downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = payload.downcast_ref::<String>() {
                s.clone()
            } else {
                "panic".to_string()
            };
            eprintln!("execution engine panicked: {msg}");
            Some(format!("execution engine panicked: {msg}"))
        }
    }
}

/// Read a task status under the manager lock.
pub fn task_status(task_id: &str) -> String {
    lock_state().tasks.get(task_id).map(|t| t.status.clone()).unwrap_or_default()
}

/// Exposes the configured LLM providers to execution engines.
struct LlmAccessImpl;

impl LlmAccess for LlmAccessImpl {
    fn client(
        &self,
        provider: &str,
        model: &str,
    ) -> Result<(Arc<dyn th_llm::Client>, String), th_llm::LlmError> {
        th_llm::get_client_for(provider, model)
    }
}

/// Exposes the local session screen and artifacts to engines.
struct SessionAccessImpl;

impl SessionAccess for SessionAccessImpl {
    fn capture_screenshot(&self, ctx: &Ctx) -> anyhow::Result<th_core::Frame> {
        if ctx.is_done() {
            anyhow::bail!("context canceled");
        }
        th_x11::capture_x11_frame(&th_config::display()).map_err(|e| anyhow::anyhow!(e))
    }

    fn cursor_position(&self) -> (i32, i32) {
        th_x11::get_cursor_position(&th_config::display())
    }

    fn cursor_position_json(&self) -> anyhow::Result<String> {
        th_x11::get_cursor_position_json(&th_config::display()).map_err(|e| anyhow::anyhow!(e))
    }

    fn windows_json(&self, ctx: &Ctx) -> anyhow::Result<String> {
        if ctx.is_done() {
            anyhow::bail!("context canceled");
        }
        th_x11::get_x11_windows_with_display(&th_config::display()).map_err(|e| anyhow::anyhow!(e))
    }

    fn prepare_artifacts_dir(&self, task_id: &str) -> anyhow::Result<String> {
        th_storage::get_task_artifacts_dir(task_id).map_err(|e| anyhow::anyhow!(e))
    }
}

/// Adapts the host's task state, UI events and statistics to the reporting
/// contract enforced for every execution engine.
struct EngineReporter;

impl Reporter for EngineReporter {
    fn update_task_status(&self, task_id: &str, status: &str, message: &str) {
        update_task_status(task_id, status, message);
    }

    fn update_subtask(
        &self,
        task_id: &str,
        subtask_id: i32,
        description: &str,
        is_active: bool,
        actions: Option<Vec<Map<String, Value>>>,
    ) {
        update_subtask_maps(task_id, subtask_id, description, is_active, actions.unwrap_or_default());
    }

    fn update_action(
        &self,
        task_id: &str,
        subtask_id: i32,
        action_index: i32,
        action: Map<String, Value>,
    ) {
        update_action_map(task_id, subtask_id, action_index, action);
    }

    fn emit(&self, update_type: &str, data: Value) {
        broadcast::send_execution_engine_update(update_type, data);
    }

    fn add_tokens(&self, tokens: i64) {
        token::add_tokens_and_send_update(tokens);
    }

    fn get_user_assist(&self, task_id: &str) -> Option<String> {
        get_user_assist_message(task_id).map(|m| m.message)
    }

    fn cleanup_user_assist(&self, task_id: &str) {
        cleanup_user_assist_messages(task_id);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::broadcast::Broadcaster;
    use crate::engine::{Engine, Info};

    /// Serialises the tests: the manager state, registry and runner are
    /// process-global like the Go package's globals.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    struct CollectBroadcaster {
        payloads: Mutex<Vec<Value>>,
    }

    impl Broadcaster for CollectBroadcaster {
        fn broadcast(&self, payload: Value) {
            self.payloads.lock().unwrap_or_else(|e| e.into_inner()).push(payload);
        }
    }

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    type TestRunFn = Arc<dyn Fn(&Ctx, &mut EngineTask, &Dependencies) -> anyhow::Result<()> + Send + Sync>;

    struct HostTestEngine {
        name: String,
        version: String,
        run: Option<TestRunFn>,
    }

    impl Engine for HostTestEngine {
        fn info(&self) -> Info {
            Info { name: self.name.clone(), version: self.version.clone(), ..Default::default() }
        }

        fn run(
            &self,
            ctx: &Ctx,
            task: &mut EngineTask,
            deps: &Dependencies,
        ) -> anyhow::Result<()> {
            match &self.run {
                Some(f) => f(ctx, task, deps),
                None => Ok(()),
            }
        }
    }

    fn wait_until<F: Fn() -> bool>(timeout: Duration, cond: F) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        cond()
    }

    /// Port of `TestGetExecutionStateIsJSONSerializableWithLiveSubtasks`.
    #[test]
    fn tasks_carry_their_source_and_session_in_state_and_updates() {
        let _guard = lock();
        reset_manager_for_test();
        let t = create_task_with_engine(
            "open a browser",
            "zai",
            "glm-5.3",
            "",
            "sess-tg",
            "Concept space",
            "1",
            "telegram",
        );
        assert_eq!(t.source, "telegram");
        let state = serde_json::to_value(get_execution_state()).unwrap();
        let row = state["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["id"] == t.id.as_str())
            .cloned()
            .expect("task in state");
        assert_eq!(row["source"], "telegram");
        assert_eq!(row["sessionId"], "sess-tg");
        let update = crate::broadcast::task_update_json(
            &t.id,
            &t.status,
            &t.message,
            &t.detail,
            &t.model,
            &t.thinking_level,
            &t.execution_engine,
            &t.execution_engine_version,
            &t.session_id,
            &t.source,
        );
        assert_eq!(update["source"], "telegram");
        assert_eq!(update["sessionId"], "sess-tg");
        // A task with no source (create_task) omits it.
        let plain = create_task("plain", "zai", "glm-5.3", "", "sess-1");
        let update = serde_json::to_value(&plain).unwrap();
        assert!(update.get("source").is_none());
    }

    #[test]
    fn get_execution_state_is_json_serializable_with_live_subtasks() {
        let _guard = lock();
        reset_manager_for_test();

        let ctx = create_context();
        let running = Task {
            id: "t-1".to_string(),
            status: STATUS_IN_PROGRESS.to_string(),
            message: "serialize me".to_string(),
            created_at: Utc::now(),
            ctx: Some(ctx),
            ..Default::default()
        };
        {
            let mut st = lock_state();
            st.tasks.insert("t-1".to_string(), running);
            st.running_task = Some("t-1".to_string());
        }

        update_subtask(
            "t-1",
            1,
            "first subtask",
            true,
            &[th_action::Action { seq: 1, code: "tp".to_string(), x: 10, y: 20, ..Default::default() }],
        );
        update_action(
            "t-1",
            1,
            0,
            &th_action::Action { seq: 1, code: "cl".to_string(), x: 5, y: 6, ..Default::default() },
        );

        let state = get_execution_state();
        let encoded = serde_json::to_string(&state).expect("execution state must be JSON serializable");
        let decoded: Value = serde_json::from_str(&encoded).expect("execution state JSON invalid");
        assert!(decoded.is_object());

        let subs = &state.subtasks["t-1"];
        assert_eq!(subs.len(), 1);
        assert!(subs[0].is_active, "expected active subtask");
        assert!(!subs[0].is_completed, "expected not-completed subtask");
        assert_eq!(subs[0].actions.len(), 1);

        // Terminal tasks can no longer report an actively-executing subtask.
        {
            let mut st = lock_state();
            st.tasks.get_mut("t-1").expect("t-1").status = STATUS_COMPLETED.to_string();
        }
        let state = get_execution_state();
        let subs = &state.subtasks["t-1"];
        assert_eq!(subs.len(), 1);
        assert!(!subs[0].is_active, "terminal task must not have an active subtask");
        assert!(subs[0].is_completed, "terminal task's subtask must be completed");

        reset_manager_for_test();
    }

    /// Port of `TestManager_SecondTaskTransitionsToInProgressAfterFirstCompletes`.
    #[test]
    fn manager_second_task_transitions_to_in_progress_after_first_completes() {
        let _guard = lock();
        reset_manager_for_test();

        let observed: Arc<Mutex<HashMap<String, Vec<String>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let done = Arc::new((Mutex::new(Vec::<String>::new()), std::sync::Condvar::new()));

        let observed_runner = Arc::clone(&observed);
        let done_runner = Arc::clone(&done);
        set_task_runner(Arc::new(move |tsk: &Task| {
            observed_runner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .entry(tsk.id.clone())
                .or_default()
                .push(tsk.status.clone());
            update_task_status(&tsk.id, STATUS_COMPLETED, &tsk.message);
            let (m, cv) = &*done_runner;
            m.lock().unwrap_or_else(|e| e.into_inner()).push(tsk.id.clone());
            cv.notify_all();
        }));

        fn wait_done(done: &(Mutex<Vec<String>>, std::sync::Condvar), timeout: Duration) -> String {
            let (m, cv) = done;
            let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
            let deadline = std::time::Instant::now() + timeout;
            while g.is_empty() {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    panic!("timed out waiting for task");
                }
                let (guard, _) = cv.wait_timeout(g, remaining).unwrap_or_else(|e| e.into_inner());
                g = guard;
            }
            g.remove(0)
        }

        let t1 = create_task("first task", "zai", "glm-5.3", "", "sess-1");
        enqueue_task(&t1);
        wait_done(&done, Duration::from_secs(2));

        // Wait briefly for task 1's thread to clear runningTask.
        assert!(wait_until(Duration::from_secs(2), || !is_task_running()));

        let t2 = create_task("second task", "zai", "glm-5.3", "", "sess-1");
        enqueue_task(&t2);
        wait_done(&done, Duration::from_secs(2));

        let states = observed.lock().unwrap_or_else(|e| e.into_inner());
        let t2_states = states.get(&t2.id).cloned().unwrap_or_default();
        assert_eq!(t2_states, vec![STATUS_IN_PROGRESS.to_string()]);
        drop(states);

        let got = get_task(&t2.id).expect("task 2");
        assert_eq!(got.status, STATUS_COMPLETED);

        // Let the runner's defer clear the running slot before the next test.
        assert!(wait_until(Duration::from_secs(2), || !is_task_running()));
        reset_manager_for_test();
    }

    /// Port of `TestManager_QueuedTaskStartsAutomaticallyWhenFirstCompletes`.
    #[test]
    fn manager_queued_task_starts_automatically_when_first_completes() {
        let _guard = lock();
        reset_manager_for_test();

        let release_t1 = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let t1_started = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let t2_started = Arc::new((Mutex::new(Option::<String>::None), std::sync::Condvar::new()));
        let t2_done = Arc::new((Mutex::new(false), std::sync::Condvar::new()));

        let release_runner = Arc::clone(&release_t1);
        let started_runner = Arc::clone(&t1_started);
        let t2_started_runner = Arc::clone(&t2_started);
        let t2_done_runner = Arc::clone(&t2_done);
        set_task_runner(Arc::new(move |tsk: &Task| {
            if tsk.message == "first" {
                {
                    let (m, cv) = &*started_runner;
                    *m.lock().unwrap_or_else(|e| e.into_inner()) = true;
                    cv.notify_all();
                }
                {
                    let (m, cv) = &*release_runner;
                    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
                    while !*g {
                        g = cv.wait(g).unwrap_or_else(|e| e.into_inner());
                    }
                }
                update_task_status(&tsk.id, STATUS_COMPLETED, &tsk.message);
                return;
            }
            {
                let (m, cv) = &*t2_started_runner;
                *m.lock().unwrap_or_else(|e| e.into_inner()) = Some(tsk.status.clone());
                cv.notify_all();
            }
            update_task_status(&tsk.id, STATUS_COMPLETED, &tsk.message);
            {
                let (m, cv) = &*t2_done_runner;
                *m.lock().unwrap_or_else(|e| e.into_inner()) = true;
                cv.notify_all();
            }
        }));

        let t1 = create_task("first", "zai", "glm-5.3", "", "sess-1");
        enqueue_task(&t1);
        {
            let (m, cv) = &*t1_started;
            let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
            while !*g {
                let (guard, _) = cv
                    .wait_timeout(g, Duration::from_secs(2))
                    .unwrap_or_else(|e| e.into_inner());
                g = guard;
                assert!(*g, "timed out waiting for t1 to start");
            }
        }

        let t2 = create_task("second", "zai", "glm-5.3", "", "sess-1");
        enqueue_task(&t2);

        // While t1 is running, t2 must remain in-the-queue.
        assert_eq!(get_task(&t2.id).expect("t2").status, STATUS_QUEUED);
        assert_eq!(get_queue_length(), 1);

        // Finish t1 -> t2 should automatically dequeue and transition to
        // in-progress.
        {
            let (m, cv) = &*release_t1;
            *m.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cv.notify_all();
        }

        {
            let (m, cv) = &*t2_started;
            let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while g.is_none() {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    panic!("timed out waiting for t2 to start");
                }
                let (guard, _) = cv.wait_timeout(g, remaining).unwrap_or_else(|e| e.into_inner());
                g = guard;
            }
            assert_eq!(g.as_deref(), Some(STATUS_IN_PROGRESS));
        }
        {
            let (m, cv) = &*t2_done;
            let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while !*g {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    panic!("timed out waiting for t2 to finish");
                }
                let (guard, _) = cv.wait_timeout(g, remaining).unwrap_or_else(|e| e.into_inner());
                g = guard;
            }
        }

        assert!(wait_until(Duration::from_secs(2), || !is_task_running()));
        reset_manager_for_test();
    }

    /// Port of `TestManager_TerminalStatusCannotBeOverwritten`.
    #[test]
    fn manager_terminal_status_cannot_be_overwritten() {
        let _guard = lock();
        reset_manager_for_test();

        let t1 = create_task("test", "zai", "glm-5.3", "", "sess-1");
        update_task_status(&t1.id, STATUS_IN_PROGRESS, &t1.message);
        update_task_status(&t1.id, STATUS_COMPLETED, &t1.message);

        // Stale/late non-terminal updates must be ignored.
        update_task_status(&t1.id, STATUS_QUEUED, &t1.message);
        update_task_status(&t1.id, STATUS_IN_PROGRESS, &t1.message);

        let got = get_task(&t1.id).expect("task");
        assert_eq!(got.status, STATUS_COMPLETED);

        reset_manager_for_test();
    }

    /// Port of `TestRunTask_EnforcesTerminalStatusWhenEngineReturnsSilently`.
    #[test]
    fn run_task_enforces_terminal_status_when_engine_returns_silently() {
        let _guard = lock();
        reset_manager_for_test();

        registry::register(Arc::new(HostTestEngine {
            name: "Silent".to_string(),
            version: "1".to_string(),
            run: None,
        }));

        let ctx = create_context();
        let tsk = Task {
            id: "t-silent".to_string(),
            status: STATUS_IN_PROGRESS.to_string(),
            message: "silent task".to_string(),
            execution_engine: "Silent".to_string(),
            execution_engine_version: "1".to_string(),
            ctx: Some(ctx),
            ..Default::default()
        };
        {
            let mut st = lock_state();
            st.tasks.insert(tsk.id.clone(), tsk.clone());
        }

        run_task(&tsk);

        assert_eq!(task_status(&tsk.id), STATUS_BROKEN);

        registry::reset_registry();
        reset_manager_for_test();
    }

    /// Port of `TestRunTask_ConvertsEnginePanicToBrokenStatus`.
    #[test]
    fn run_task_converts_engine_panic_to_broken_status() {
        let _guard = lock();
        reset_manager_for_test();

        registry::register(Arc::new(HostTestEngine {
            name: "Panicky".to_string(),
            version: "1".to_string(),
            run: Some(Arc::new(|_ctx, _task, _deps| panic!("boom"))),
        }));

        let ctx = create_context();
        let tsk = Task {
            id: "t-panicky".to_string(),
            status: STATUS_IN_PROGRESS.to_string(),
            message: "panicky task".to_string(),
            execution_engine: "Panicky".to_string(),
            execution_engine_version: "1".to_string(),
            ctx: Some(ctx),
            ..Default::default()
        };
        {
            let mut st = lock_state();
            st.tasks.insert(tsk.id.clone(), tsk.clone());
        }

        run_task(&tsk);

        assert_eq!(task_status(&tsk.id), STATUS_BROKEN);

        registry::reset_registry();
        reset_manager_for_test();
    }

    /// Port of `TestCancelDetachesStuckEngine`. The 5 second grace is scaled
    /// down (200 ms) so the test stays fast; the sequence is the same.
    #[test]
    fn cancel_detaches_stuck_engine() {
        let _guard = lock();
        reset_manager_for_test();
        let grace = Duration::from_millis(500);
        set_cancel_grace(grace);

        let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let ran = Arc::new((Mutex::new(Vec::<String>::new()), std::sync::Condvar::new()));
        let release_runner = Arc::clone(&release);
        let ran_runner = Arc::clone(&ran);
        set_task_runner(Arc::new(move |t: &Task| {
            {
                let (m, cv) = &*ran_runner;
                m.lock().unwrap_or_else(|e| e.into_inner()).push(t.id.clone());
                cv.notify_all();
            }
            if t.id == "stuck" {
                let (m, cv) = &*release_runner;
                let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
                while !*g {
                    g = cv.wait(g).unwrap_or_else(|e| e.into_inner());
                }
            }
            update_task_status(&t.id, STATUS_COMPLETED, "done");
        }));

        let stuck = Task {
            id: "stuck".to_string(),
            status: STATUS_QUEUED.to_string(),
            message: "x".to_string(),
            ..Default::default()
        };
        {
            let mut st = lock_state();
            st.tasks.insert(stuck.id.clone(), stuck.clone());
            st.tasks.insert(
                "next".to_string(),
                Task {
                    id: "next".to_string(),
                    status: STATUS_QUEUED.to_string(),
                    message: "y".to_string(),
                    ..Default::default()
                },
            );
        }
        enqueue_task(&stuck);

        let wait_ran = |timeout: Duration| -> Option<String> {
            let (m, cv) = &*ran;
            let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
            let deadline = std::time::Instant::now() + timeout;
            while g.is_empty() {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    return None;
                }
                let (guard, _) = cv.wait_timeout(g, remaining).unwrap_or_else(|e| e.into_inner());
                g = guard;
            }
            Some(g.remove(0))
        };

        assert_eq!(wait_ran(Duration::from_secs(2)).as_deref(), Some("stuck"), "the stuck task never started");
        enqueue_task(&Task {
            id: "next".to_string(),
            status: STATUS_QUEUED.to_string(),
            message: "y".to_string(),
            ..Default::default()
        });
        assert!(cancel_task("stuck"), "cancel refused");

        // Within the grace period the queue still waits for the stuck engine.
        assert_eq!(wait_ran(grace / 2), None, "next started before the grace period");
        // After the grace period the next task runs without the stuck one.
        match wait_ran(grace * 3) {
            Some(id) => assert_eq!(id, "next"),
            None => panic!("the queue stayed blocked by the stuck engine"),
        }

        // Let the runner finish before releasing the state.
        let (m, cv) = &*release;
        *m.lock().unwrap_or_else(|e| e.into_inner()) = true;
        cv.notify_all();
        assert!(wait_until(Duration::from_secs(2), || !is_task_running()));

        reset_manager_for_test();
    }

    /// Port of `TestUpdateTaskStatusKeepsPromptAndStoresDetail`.
    #[test]
    fn update_task_status_keeps_prompt_and_stores_detail() {
        let _guard = lock();
        reset_manager_for_test();

        let task = create_task("open the file manager", "", "", "", "session-detail");
        update_task_status(&task.id, STATUS_IN_PROGRESS, "");
        update_task_status(
            &task.id,
            STATUS_BROKEN,
            "no instance of file manager identified on screen",
        );
        let got = get_task(&task.id).expect("task missing");
        assert_eq!(got.message, "open the file manager");
        assert_eq!(got.detail, "no instance of file manager identified on screen");

        // A completed status that repeats the prompt adds no detail.
        let other = create_task("open applications menu", "", "", "", "session-detail");
        update_task_status(&other.id, STATUS_COMPLETED, "open applications menu");
        let got = get_task(&other.id).expect("task missing");
        assert_eq!(got.message, "open applications menu");
        assert_eq!(got.detail, "");

        reset_manager_for_test();
    }

    /// The in-memory task history is bounded: completing more than
    /// `MAX_TERMINAL_TASKS` tasks drops the oldest terminal ones (and their
    /// subtask snapshots) instead of keeping every task the server ever ran.
    #[test]
    fn terminal_task_history_is_bounded() {
        let _guard = lock();
        reset_manager_for_test();

        let total = MAX_TERMINAL_TASKS + 5;
        let mut ids = Vec::with_capacity(total);
        for i in 0..total {
            let t = create_task(&format!("task {i}"), "", "", "", "sess-cap");
            // Force distinct, increasing creation times so "oldest" is well
            // defined even if the loop runs within one clock tick.
            {
                let mut st = lock_state();
                if let Some(tt) = st.tasks.get_mut(&t.id) {
                    tt.created_at = t.created_at + chrono::Duration::milliseconds(i as i64);
                }
            }
            update_task_status(&t.id, STATUS_IN_PROGRESS, "");
            update_subtask(&t.id, 1, "step", true, &[]);
            update_task_status(&t.id, STATUS_COMPLETED, "done");
            ids.push(t.id);
        }

        let state = get_execution_state();
        assert_eq!(
            state.tasks.len(),
            MAX_TERMINAL_TASKS,
            "terminal history must be capped at {MAX_TERMINAL_TASKS}"
        );
        for gone in &ids[..5] {
            assert!(get_task(gone).is_none(), "oldest task {gone} should have been pruned");
            assert!(!state.subtasks.contains_key(gone), "subtasks of {gone} should be pruned");
        }
        for kept in &ids[5..] {
            assert!(get_task(kept).is_some(), "recent task {kept} must be kept");
        }

        // A running task is never pruned, however old it is.
        let running = create_task("long running", "", "", "", "sess-cap");
        {
            let mut st = lock_state();
            if let Some(tt) = st.tasks.get_mut(&running.id) {
                tt.created_at = running.created_at - chrono::Duration::days(1);
            }
        }
        update_task_status(&running.id, STATUS_IN_PROGRESS, "");
        for i in 0..3 {
            let t = create_task(&format!("extra {i}"), "", "", "", "sess-cap");
            update_task_status(&t.id, STATUS_IN_PROGRESS, "");
            update_task_status(&t.id, STATUS_COMPLETED, "done");
        }
        assert!(get_task(&running.id).is_some(), "an in-progress task must never be pruned");

        reset_manager_for_test();
    }

    #[test]
    fn broadcasts_carry_the_go_message_shape() {
        let _guard = lock();
        reset_manager_for_test();
        let collector = Arc::new(CollectBroadcaster { payloads: Mutex::new(Vec::new()) });
        crate::broadcast::set_broadcaster(Some(collector.clone()));

        let t = create_task("hello", "openai", "gpt-x", "high", "sess-1");
        update_task_status(&t.id, STATUS_IN_PROGRESS, "");
        update_task_status(&t.id, STATUS_COMPLETED, "done");
        update_subtask(&t.id, 1, "step", true, &[]);
        update_action_map(&t.id, 1, 0, Map::new());

        let payloads = collector.payloads.lock().unwrap_or_else(|e| e.into_inner()).clone();
        crate::broadcast::set_broadcaster(None);

        // create (taskUpdate + executionEngineUpdate), in-progress (2),
        // completed (2), subtask (1), action (1).
        let kinds: Vec<&str> = payloads
            .iter()
            .map(|p| p.get("type").and_then(Value::as_str).unwrap_or(""))
            .collect();
        assert_eq!(
            kinds,
            vec![
                "taskUpdate",
                "executionEngineUpdate",
                "taskUpdate",
                "executionEngineUpdate",
                "taskUpdate",
                "executionEngineUpdate",
                "subtaskUpdate",
                "actionUpdate",
            ]
        );
        let first = &payloads[0];
        assert_eq!(first["taskId"], t.id);
        assert_eq!(first["status"], STATUS_QUEUED);
        assert_eq!(first["message"], "hello");
        assert_eq!(first["model"], "gpt-x");
        assert_eq!(first["thinkingLevel"], "high");
        assert_eq!(first["executionEngine"], "");
        assert!(first.get("detail").is_none(), "detail omitted when empty");

        // The terminal taskUpdate carries the detail.
        let completed = &payloads[4];
        assert_eq!(completed["status"], STATUS_COMPLETED);
        assert_eq!(completed["detail"], "done");

        let subtask = &payloads[6];
        assert_eq!(subtask["subtaskId"], 1);
        assert_eq!(subtask["subtask"]["description"], "step");
        assert_eq!(subtask["subtask"]["isActive"], true);
        assert_eq!(subtask["subtask"]["actions"], json!([]));

        let action = &payloads[7];
        assert_eq!(action["subtaskId"], 1);
        assert_eq!(action["actionIndex"], 0);
        assert_eq!(action["action"], json!({}));

        reset_manager_for_test();
    }

    #[test]
    fn user_assist_only_for_in_progress_task() {
        let _guard = lock();
        reset_manager_for_test();

        let t = create_task("hello", "", "", "", "sess-u");
        assert!(!add_user_assist_message(&t.id, "note"), "queued task must refuse user assist");
        update_task_status(&t.id, STATUS_IN_PROGRESS, "");
        assert!(add_user_assist_message(&t.id, "note"));
        let msg = get_user_assist_message(&t.id).expect("message");
        assert_eq!(msg.message, "note");
        assert!(msg.injected);
        assert!(get_user_assist_message(&t.id).is_none(), "already injected");
        cleanup_user_assist_messages(&t.id);

        reset_manager_for_test();
    }

    #[test]
    fn status_transitions_and_terminal_statuses() {
        assert!(is_terminal_status(STATUS_COMPLETED));
        assert!(is_terminal_status(STATUS_BROKEN));
        assert!(is_terminal_status(STATUS_CANCELED));
        assert!(!is_terminal_status(STATUS_QUEUED));
        assert!(!is_terminal_status(STATUS_IN_PROGRESS));

        assert!(is_valid_transition(STATUS_QUEUED, STATUS_IN_PROGRESS));
        assert!(is_valid_transition(STATUS_IN_PROGRESS, STATUS_COMPLETED));
        assert!(!is_valid_transition(STATUS_IN_PROGRESS, STATUS_QUEUED));
        assert!(!is_valid_transition(STATUS_COMPLETED, STATUS_BROKEN));
        assert!(is_valid_transition(STATUS_COMPLETED, STATUS_COMPLETED));
    }

    #[test]
    fn token_tracker_reports_totals() {
        let _guard = lock();
        crate::token::reset_token_counter();
        assert_eq!(crate::token::get_total_tokens(), 0);
        crate::token::add_tokens_and_send_update(30);
        crate::token::add_tokens_and_send_update(12);
        assert_eq!(crate::token::get_total_tokens(), 42);
        let json = crate::token::create_token_update_json(42).expect("json");
        assert_eq!(String::from_utf8(json).expect("utf8"), r#"{"total":42,"type":"tokenUpdate"}"#);
        crate::token::reset_token_counter();
        assert_eq!(crate::token::get_total_tokens(), 0);
    }

    #[test]
    fn cancelled_task_removed_from_queue() {
        let _guard = lock();
        reset_manager_for_test();
        // Occupy the running slot so the queued task stays queued.
        let running = Task {
            id: "runner".to_string(),
            status: STATUS_IN_PROGRESS.to_string(),
            message: "busy".to_string(),
            ..Default::default()
        };
        {
            let mut st = lock_state();
            st.tasks.insert(running.id.clone(), running);
            st.running_task = Some("runner".to_string());
        }
        let t = create_task("queued", "", "", "", "");
        enqueue_task(&t);
        assert_eq!(get_queue_length(), 1);
        assert!(cancel_task(&t.id));
        assert_eq!(get_queue_length(), 0);
        assert_eq!(get_task(&t.id).expect("task").status, STATUS_CANCELED);
        assert_eq!(get_task(&t.id).expect("task").detail, "Task canceled by user");
        reset_manager_for_test();
        let _ = AtomicUsize::new(0).fetch_add(0, Ordering::SeqCst);
    }
}
