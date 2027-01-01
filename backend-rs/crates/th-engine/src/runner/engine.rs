//! Port of `backend/internal/execution-engine/concept-space/v1/engine.go`.
//!
//! The concept-space execution engine: the `Runner` drives one episode
//! (resolve, observe, recognize, act, verify, learn), the `Engine` entry point
//! wraps a task around it, and the host actuator performs primitive actions
//! through `th-x11`.

use crate::*;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde_json::{Map, Value};

// Task statuses (identical strings to th-task's STATUS_*).
/// The task finished successfully.
pub const STATUS_COMPLETED: &str = "completed";
/// The task failed.
pub const STATUS_BROKEN: &str = "broken";
/// The task was canceled.
pub const STATUS_CANCELED: &str = "canceled";

// ---------------------------------------------------------------------------
// The task host contract (engine side of the execution-engine interface)
// ---------------------------------------------------------------------------

/// The task an engine run works on (the engine's view of the task host's
/// task: this crate cannot depend on the task host, which depends on it).
#[derive(Clone, Debug, Default)]
pub struct Task {
    pub id: String,
    pub message: String,
    pub previous_message: String,
    pub previous_task_id: String,
    pub subject: String,
    pub provider: String,
    pub model: String,
    pub thinking_level: String,
    pub session_id: String,
}

/// The enforced reporting contract: progress, subtasks, events and token
/// statistics of one task.
pub trait Reporter: Send + Sync {
    /// Report a task status transition (terminal: completed, broken, canceled).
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
    fn update_action(&self, task_id: &str, subtask_id: i32, action_index: i32, action: Map<String, Value>);
    /// Broadcast an engine-defined progress event.
    fn emit(&self, update_type: &str, data: Value);
    /// Report token usage statistics.
    fn add_tokens(&self, tokens: i64);
    /// A user-assist message injected by the user while the task is running.
    fn get_user_assist(&self, task_id: &str) -> Option<String>;
    /// Drop the user-assist messages of a finished task.
    fn cleanup_user_assist(&self, task_id: &str);
}

/// The session (screen, window list, cursor, input) a task acts on.
pub trait Session: Send + Sync {
    /// The current screen image.
    fn capture_screenshot(&self, ctx: &Ctx) -> anyhow::Result<Arc<Frame>>;
    /// The session window list as JSON.
    fn windows_json(&self, ctx: &Ctx) -> anyhow::Result<String>;
    /// The cursor position, as the X server reports it.
    fn cursor_position(&self) -> (i32, i32);
    /// The actuator of a synthetic desktop (none on the real host).
    fn task_actuator(&self) -> Option<Arc<dyn Actuator>> {
        None
    }
    /// The (created) artifact directory of a task.
    fn prepare_artifacts_dir(&self, task_id: &str) -> anyhow::Result<String> {
        let _ = task_id;
        Ok(String::new())
    }
}

/// The host capabilities injected into an engine run.
#[derive(Clone, Default)]
pub struct Dependencies {
    pub llm: Option<Arc<dyn LlmAccess>>,
    pub session: Option<Arc<dyn Session>>,
    pub reporter: Option<Arc<dyn Reporter>>,
}

// ---------------------------------------------------------------------------
// Actuator: primitive desktop actions
// ---------------------------------------------------------------------------

/// Performs primitive actions on the desktop.
pub trait Actuator: Send + Sync {
    /// Move to (x, y) and left-click.
    fn click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()>;
    /// Move to (x, y) and double-click.
    fn double_click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()>;
    /// Move to (x, y) and right-click.
    fn right_click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()>;
    /// Move the cursor to (x, y).
    fn move_to(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()>;
    /// Type text.
    fn type_text(&self, ctx: &Ctx, text: &str) -> anyhow::Result<()>;
    /// Press a key with optional modifiers ("f4" with ["alt"]).
    fn tap_key(&self, ctx: &Ctx, key: &str, mods: Option<&[String]>) -> anyhow::Result<()>;
    /// Turn the wheel at (x, y); a negative amount scrolls down.
    fn scroll(&self, ctx: &Ctx, x: i32, y: i32, amount: i32) -> anyhow::Result<()>;
    /// Press at (x, y), drag in steps, release at (to_x, to_y).
    fn drag_to(&self, ctx: &Ctx, x: i32, y: i32, to_x: i32, to_y: i32) -> anyhow::Result<()>;
    /// Execute a command line on this computer, detached from the engine.
    fn run(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()>;
    /// Run a command to completion; a non-zero exit is an error.
    fn run_sync(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()>;
    /// Say a message on the desktop (a synthetic session may not support it).
    fn say(&self, ctx: &Ctx, text: &str, seconds: i32, x: i32, y: i32) -> anyhow::Result<()> {
        let _ = (ctx, text, seconds, x, y);
        Ok(())
    }
}

/// Performs primitive actions through XTEST (`th-x11`) and the shell.
#[derive(Clone, Debug, Default)]
pub struct HostActuator;

impl HostActuator {
    /// A host actuator (Go's `HostActuator{}`).
    pub fn new() -> HostActuator {
        HostActuator
    }
}

// ---------------------------------------------------------------------------
// RunnerDeps / Runner
// ---------------------------------------------------------------------------

/// The host capabilities and tunables of one engine run.
#[derive(Clone, Default)]
pub struct RunnerDeps {
    pub space: Option<Arc<Space>>,
    pub task_id: String,
    pub request: String,
    pub reporter: Option<Arc<dyn Reporter>>,
    pub llm: Option<Arc<dyn LlmAccess>>,
    pub provider: String,
    pub model: String,
    pub thinking: String,

    pub capture: Option<Arc<dyn Fn(&Ctx) -> anyhow::Result<Arc<Frame>> + Send + Sync>>,
    pub cursor: Option<Box<dyn Fn() -> Option<Point> + Send + Sync>>,
    pub windows: Option<Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync>>,
    pub actuator: Option<Arc<dyn Actuator>>,
    /// The time budget of a task: rounds of trying stop here.
    pub max_time: Duration,
    /// Do not start background entropy probing (tests).
    pub no_sentinel: bool,
    /// Run commands inside a terminal window when one is there.
    pub prefer_terminal: bool,
    /// Work without showing it (in the background): skip the human-observer filter.
    pub behind_the_scenes: bool,
    /// The step is the inverse of an action the user asked to take back.
    pub undo: bool,
    /// The whole request the clause Request belongs to.
    pub context: String,
    /// The user's message before this request (a follow-up's subject).
    pub previous: String,
    /// The appearance the request described: a soft prior for the visual probers.
    pub hints: Option<VisualHints>,

    /// First poll interval while verifying.
    pub poll_base: Duration,
    /// Largest poll interval.
    pub poll_max: Duration,
    /// Delay between recognition attempts.
    pub retry_delay: Duration,
    /// Instances tried per task.
    pub max_attempts: i32,
    /// Observations per recognition.
    pub recognize_attempts: i32,
    /// Snapshot sink (defaults to `Reporter.Emit`).
    pub emit: Option<Arc<dyn Fn(&Snapshot) + Send + Sync>>,
    /// Token accounting hook.
    pub llm_requests: Option<Arc<dyn Fn(i32) + Send + Sync>>,
}

/// Drives one episode: resolve, observe, recognize, act, verify, learn.
pub struct Runner {
    pub(crate) deps: RunnerDeps,
    pub(crate) ctx: Option<Ctx>,
    pub(crate) fs_step_res: Option<Resolution>,
    pub(crate) fs_step_wins_before: Vec<u32>,
    pub(crate) last_dialog_check: DateTime<Utc>,
    pub(crate) save_dialog_note: String,
    pub(crate) last_save_choice: String,
    pub(crate) saved_before_close: bool,
    pub(crate) discarded_before_close: bool,
    pub(crate) host_x11: bool,
    pub(crate) host_actuator: bool,
    pub(crate) last_action_at: DateTime<Utc>,
    pub(crate) s: Arc<Space>,
    pub(crate) ep: Episode,
    pub(crate) seq: i32,
    pub(crate) last_emit: DateTime<Utc>,
    pub(crate) failed: Vec<Rect>,
    pub(crate) recog_ref: Option<Arc<Observation>>,
    pub(crate) rep: Option<Arc<Instance>>,
    pub(crate) last_light_at: DateTime<Utc>,
    pub(crate) best_chain: Vec<Arc<ChainItem>>,
    pub(crate) best_post: f64,
    pub(crate) best_reason: String,
    pub(crate) selector_miss: String,
    pub(crate) before: Vec<Arc<Instance>>,
    pub(crate) seen: Vec<Arc<Instance>>,
    pub(crate) raw: Option<Arc<dyn Actuator>>,
    pub(crate) produced: HashMap<String, bool>,
    pub(crate) reached: HashMap<String, bool>,
    pub(crate) kind_names: HashMap<String, Vec<String>>,
    pub(crate) plan: Plan,
    pub(crate) category_tried: HashMap<Rect, bool>,
    pub(crate) parked_at: Point,
    pub(crate) last_acted: Rect,
    pub(crate) typed_ref: Option<Arc<Observation>>,
    pub(crate) act_ref: Option<Arc<Observation>>,
    pub(crate) typed_rect: Rect,
    pub(crate) open_baseline: i32,
    pub(crate) x11_before: Vec<X11Window>,
    pub(crate) term_owned: bool,
    pub(crate) last_session_dialog_check: DateTime<Utc>,
    pub(crate) site_shown_at: HashMap<String, DateTime<Utc>>,
    pub(crate) download_site_domain: String,
    pub(crate) download_site_name: String,
    pub(crate) interrupted: Option<interruption>,
    pub(crate) interrupt_dismissed: bool,
    pub(crate) last_geom: Option<windowGeom>,
    pub(crate) bg_hidden: Vec<u32>,
    pub(crate) verify_note: String,
}

impl Runner {
    /// The task's context (a background context when it was not kept).
    pub(crate) fn task_ctx(&self) -> Ctx {
        self.ctx.clone().unwrap_or_else(Ctx::background)
    }

    /// The runner's episode.
    pub fn episode(&self) -> &Episode {
        &self.ep
    }
}

/// An unexpected window or dialog that appeared during an action.
pub(crate) struct interruption {
    pub(crate) concept: String,
    pub(crate) rect: Rect,
    pub(crate) note: String,
}

/// Window geometry the window manager reached for the current action.
pub(crate) struct windowGeom {
    pub(crate) min_w: i32,
    pub(crate) min_h: i32,
}

/// A close-confirmation dialog found on screen.
#[derive(Clone, Debug, Default)]
pub struct CloseDialog {
    pub win: X11Window,
    pub title: String,
    pub text: String,
    pub caption: String,
}

/// Something in the way of a target on screen.
#[derive(Clone, Debug, Default)]
pub struct ScreenObstruction {
    pub kind: String,
    pub concept: String,
    pub rect: Rect,
    pub note: String,
}

impl std::fmt::Debug for Runner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runner").field("task_id", &self.deps.task_id).field("request", &self.deps.request).finish()
    }
}

/// The task is running now: the process-wide engine entry point (Go's
/// `Engine`). `run` executes a task on the default concept space.
#[derive(Clone, Copy, Debug, Default)]
pub struct Engine;

impl Engine {
    /// The Concept space engine (Go's `New()`).
    pub fn new() -> Engine {
        Engine
    }

    /// The engine identity.
    pub fn info() -> EngineInfo {
        EngineInfo {
            name: ENGINE_NAME.to_string(),
            full_name: ENGINE_FULL_NAME.to_string(),
            version: ENGINE_VERSION.to_string(),
        }
    }

    /// The engine description shown in the UI.
    pub fn description() -> &'static str {
        ENGINE_DESCRIPTION
    }

    /// The engine can run without any LLM credentials.
    pub fn llm_optional() -> bool {
        true
    }
}

/// Static write-once slot for the wait scale of the tests (Go's package var
/// `waitScale`).
static WAIT_SCALE_BITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Scale every wait the engine makes while verifying an action (1.0 in
/// production; the tests set `TH_TEST_TIME_SCALE` or a smaller value).
pub fn wait_scale() -> f64 {
    let bits = WAIT_SCALE_BITS.load(Ordering::SeqCst);
    if bits == 0 {
        return 1.0;
    }
    f64::from_bits(bits)
}

/// Set the wait scale (the tests' knob for `waitScale`).
pub fn set_wait_scale(v: f64) {
    WAIT_SCALE_BITS.store(v.to_bits(), Ordering::SeqCst);
}
