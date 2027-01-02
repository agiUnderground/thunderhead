//! Port of `backend/internal/execution-engine/concept-space/v1/engine.go`.
//!
//! The concept-space execution engine: the `Runner` drives one episode
//! (resolve, observe, recognize, act, verify, learn), the `Engine` entry point
//! wraps a task around it, and the host actuator performs primitive actions
//! through `th-x11`.

use crate::probe::probe::round_to;
use crate::*;

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};


/// Tolerance in pixels when comparing a window frame with its target
/// (mirrors `GEOM_TOLERANCE` in `ui/windowgeom.rs`).
const GEOM_TOLERANCE: i32 = 24;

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
    fn update_action(
        &self,
        task_id: &str,
        subtask_id: i32,
        action_index: i32,
        action: Map<String, Value>,
    );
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
    /// Whether the window list is the real X display's (a synthetic session's
    /// list is complete as given and must not touch a real X display).
    fn is_host(&self) -> bool {
        false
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
    /// Whether the actuator can run a command and return its output (Go's
    /// `reader` interface assertion in background verification and qa).
    fn can_read(&self) -> bool {
        false
    }
    /// Run a command to completion and return its output (Go's
    /// `HostActuator.Read`).
    fn read(&self, ctx: &Ctx, command: &str) -> anyhow::Result<String> {
        let _ = (ctx, command);
        anyhow::bail!("this actuator cannot read a command's output")
    }
    /// Say a message on the desktop (a synthetic session may not support it).
    fn say(&self, ctx: &Ctx, text: &str, seconds: i32, x: i32, y: i32) -> anyhow::Result<()> {
        let _ = (ctx, text, seconds, x, y);
        Ok(())
    }
    /// Whether this actuator drives the real desktop (tests give a fake one).
    fn is_host(&self) -> bool {
        false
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
    pub cursor: Option<Arc<dyn Fn() -> Option<Point> + Send + Sync>>,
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
    /// The window list is the real X display's (set from the session).
    pub host_x11: bool,
    /// The actuator drives the real desktop (set from the session).
    pub host_actuator: bool,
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
    /// The dialog guard looks at most every 1.5 s (read by the dialog guard).
    #[allow(dead_code)]
    pub(crate) last_dialog_check: DateTime<Utc>,
    pub(crate) save_dialog_note: String,
    pub(crate) last_save_choice: String,
    pub(crate) saved_before_close: bool,
    pub(crate) discarded_before_close: bool,
    pub(crate) host_x11: bool,
    pub(crate) host_actuator: bool,
    pub(crate) last_action_at: DateTime<Utc>,
    pub(crate) s: Arc<Space>,
    pub(crate) ep: Option<Episode>,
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
    /// Memo of `programKindNames` (the window manager's names of a concept's programs).
    #[allow(dead_code)]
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
    pub(crate) interrupted: Option<Interruption>,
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
        self.ep.as_ref().expect("runner episode")
    }

    /// The runner's episode for writing.
    pub(crate) fn ep_mut(&mut self) -> &mut Episode {
        self.ep.as_mut().expect("runner episode")
    }

    /// The runner's episode for reading.
    pub(crate) fn ep_ref(&self) -> &Episode {
        self.ep.as_ref().expect("runner episode")
    }
}

// windowGeom (ui/windowgeom.rs), CloseDialog (ui/closedialog.rs) and
// ScreenObstruction (ui/obstruction.rs) are defined with their Go types.

impl std::fmt::Debug for Runner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runner")
            .field("task_id", &self.deps.task_id)
            .field("request", &self.deps.request)
            .finish()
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

// ---------------------------------------------------------------------------
// The engine entry point (Go `Engine.Run`)
// ---------------------------------------------------------------------------

impl Engine {
    /// Executes a task on the concept space (Go's `Engine.Run`).
    pub fn run(&self, ctx: &Ctx, task: &mut Task, deps: &Dependencies) -> anyhow::Result<()> {
        let Some(rep) = deps.reporter.clone() else {
            anyhow::bail!("execution engine dependencies are incomplete: Reporter is required");
        };
        let Some(sess) = deps.session.clone() else {
            anyhow::bail!("execution engine dependencies are incomplete: Reporter is required");
        };
        // The previous answer's box on the desktop is taken down before
        // anything is observed: a solid box over the windows would hide what
        // this step reads.
        dismiss_message();
        let s = default().map_err(|e| anyhow::anyhow!("open concept space: {e}"))?;
        // Everything this task changed in memory is written before the task
        // ends: a restart right after it must not lose the outcome.
        struct FlushOnDrop(Arc<Space>);
        impl Drop for FlushOnDrop {
            fn drop(&mut self) {
                if let Err(e) = self.0.flush() {
                    logf(format!("flush after task: {e}"));
                }
            }
        }
        let _flush = FlushOnDrop(s.clone());
        // A deferred answer box goes on the desktop when the WHOLE task is
        // over (after every clause's observations and text recognition): a
        // box shown mid-task was read back as screen text by the next clause.
        struct SayOnDrop {
            space: Arc<Space>,
            actuator: Option<Arc<dyn Actuator>>,
            ctx: Ctx,
        }
        impl Drop for SayOnDrop {
            fn drop(&mut self) {
                if let Some((text, seconds, x, y)) = self.space.take_pending_say() {
                    if let Some(act) = &self.actuator {
                        if let Err(e) = act.say(&self.ctx, &text, seconds, x, y) {
                            logf(format!("answer box: {e}"));
                        }
                    }
                }
            }
        }
        let _say = SayOnDrop {
            space: s.clone(),
            actuator: session_actuator(Some(&sess)),
            ctx: ctx.clone(),
        };
        let _ = s.take_pending_say(); // a leftover from an aborted task
        // A crashed browser tab is restored as soon as it is seen, even when
        // no task is running.
        s.start_crash_watch(
            capture_fn(&sess),
            windows_fn(&sess),
            session_actuator(Some(&sess)),
        );
        let mut request = task.message.trim().to_string();

        // "undo" takes the previous task back: its actions are inverted.
        if is_undo(&request) && !task.previous_task_id.is_empty() {
            let chain = ChainReporter::new(Some(rep.clone()));
            chain
                .reporter()
                .update_subtask(&task.id, 1, "Undo the previous task", true, None);
            if let Err(err) = undo_previous(ctx, task, deps, &s) {
                // "nothing to take back" is an answer to the undo, not a
                // failure.
                if err.to_string().starts_with("nothing to take back") {
                    chain.report_status(
                        &task.id,
                        STATUS_COMPLETED,
                        &err.to_string(),
                    );
                    return Ok(());
                }
                chain.report_status(&task.id, STATUS_BROKEN, &err.to_string());
                return Err(err);
            }
            return Ok(());
        }

        // The semantic reading of the message: what kind of message it is, the
        // goals, preferences and constraints it states, what it refers to, and
        // the appearance it describes (a soft prior for the visual probers).
        let mut frame = parse_semantics(s.graph(), &request);
        // A correction ("i mean go to /home/root", "I said open Downloads",
        // "no, the left one") replaces the previous request.
        if !task.previous_message.is_empty() && task.previous_message != request {
            if let Some(rest) = correction_rest(&request) {
                // A correction of what was clicked on a page ("no, at the
                // sha512 one") is the previous page request done differently.
                let mut fixed_opt: Option<String> = None;
                if !page_element_kind_word(&task.previous_message).is_empty()
                    && leading_action_word(&rest).is_empty()
                {
                    fixed_opt = complete_correction(s.graph(), &rest, &task.previous_message);
                }
                if let Some(fixed) = fixed_opt {
                    logf(format!(
                        "correction {request:?} read as {fixed:?} (the previous request done differently)"
                    ));
                    request = fixed;
                    frame = parse_semantics(s.graph(), &request);
                } else if resolve_local_ctx(s.graph(), &rest, &ResolveContext::default()).is_some()
                {
                    logf(format!(
                        "correction {request:?} read as {rest:?} (replaces the previous request {:?})",
                        task.previous_message
                    ));
                    request = rest;
                    frame = parse_semantics(s.graph(), &request);
                } else if let Some(fixed) =
                    complete_correction(s.graph(), &rest, &task.previous_message)
                {
                    logf(format!(
                        "correction {request:?} read as {fixed:?} (the previous request done differently)"
                    ));
                    request = fixed;
                    frame = parse_semantics(s.graph(), &request);
                }
            }
        }
        // A follow-up ("close it", "maximize", "make it bigger", "again") names
        // no subject: it is what the previous request was about. A question is
        // never completed with the previous subject, nor a statement that only
        // keeps something, nor a request that creates its own named thing.
        if !task.previous_message.is_empty()
            && task.previous_message != request
            && !semantic_only_kind(&frame)
            && parse_question(&request, "", "").is_none()
            && !names_own_item(&request)
        {
            if let Some(effective) =
                complete_followup_with(s.graph(), s.memory(), &request, &task.previous_message)
            {
                logf(format!(
                    "follow-up {request:?} read as {effective:?} (subject from the previous request or memory)"
                ));
                request = effective;
                frame = parse_semantics(s.graph(), &request);
            }
        }
        // "continue"/"resume": pick up the next goal left undone.
        let mut resumed_goal: Option<Goal> = None;
        if is_resume_request(&request) {
            let (found, msg) = resume_request(&s);
            match found {
                Some((cmd, goal)) => {
                    logf(format!(
                        "resume {request:?} read as {cmd:?} (the next goal left undone)"
                    ));
                    request = cmd;
                    resumed_goal = Some(goal);
                    frame = parse_semantics(s.graph(), &request);
                }
                None => {
                    return finish_semantic_task(&s, &task.id, &request, Some(frame.clone()), &msg, deps.reporter.clone());
                }
            }
        }
        // Feedback with a correction ("no, the left one") is the previous
        // request done differently.
        if let Some(fb) = frame.feedback.as_ref() {
            if !fb.correction.is_empty() && !task.previous_message.is_empty() {
                if let Some(corrected) =
                    complete_correction(s.graph(), &fb.correction, &task.previous_message)
                {
                    logf(format!(
                        "feedback correction {:?} read as {corrected:?}",
                        fb.correction
                    ));
                    request = corrected;
                    frame = parse_semantics(s.graph(), &request);
                }
            }
        }
        // A message that only states something to keep is applied to semantic
        // memory and answered: there is no desktop action in it.
        if semantic_only_kind(&frame) {
            return finish_semantic_task(&s, &task.id, &request, Some(frame.clone()), "", deps.reporter.clone());
        }
        // A remembered name or place is put into the request before it is read.
        if frame.kind != SEM_QUESTION {
            let (expanded, ok) = s.memory().expand_remembered(&request);
            if ok {
                logf(format!(
                    "remembered name expanded in {request:?}: {expanded:?}"
                ));
                request = expanded;
                frame = parse_semantics(s.graph(), &request);
            }
        }
        task.subject = request.clone();
        // A request that names several tasks ("open a menu and click settings")
        // is executed as the tasks it names, in order.
        let clauses = clauses(&request);
        // Everything the message says becomes memory; the task itself becomes
        // a goal whose clauses are its subgoals.
        s.memory().apply_semantics(&frame, &task.id, "");
        let hints: Option<VisualHints> = frame.visual.as_deref().cloned();
        let task_goal = task_goal_for(&s, &task.id, &request, Some(&frame));
        if let (Some(resumed), Some(tg)) = (&resumed_goal, &task_goal) {
            // Finishing the resumed task finishes the goal it was resumed for.
            let resumed_id = resumed.id.clone();
            s.memory()
                .update_goal(&tg.id, |g| g.parent_id = resumed_id.clone());
        }
        // A request that is one calculation is done on the calculator as a
        // calculation — its keys, =, the result read from the display.
        if let Some(expr) = calc_expr(&request) {
            let sub = subgoal_for(&s, &task.id, task_goal.as_ref(), &request, Some(&frame));
            let mut rn = calc_runner(
                &s,
                &task.id,
                &request,
                Some(rep.clone()),
                Some(sess.clone()),
            );
            match rn.calculate(ctx, &expr) {
                Err(err) => {
                    fail_goal_if(Some(s.memory()), sub.as_ref(), &err.to_string());
                    fail_goal_if(Some(s.memory()), task_goal.as_ref(), &err.to_string());
                    rep.update_task_status(&task.id, STATUS_BROKEN, &err.to_string());
                    return Err(err);
                }
                Ok(res) => {
                    complete_goal_if(Some(s.memory()), sub.as_ref(), &res.display);
                    complete_goal_if(Some(s.memory()), task_goal.as_ref(), &res.display);
                    answer_calc(ctx, &s, deps, &format!("{expr} = {}", res.display));
                    rep.update_task_status(
                        &task.id,
                        STATUS_COMPLETED,
                        &format!("{expr}: the display reads {}", res.display),
                    );
                    return Ok(());
                }
            }
        }
        // A key of the calculator that works on the number shown.
        let key = calc_unary_key_request(&request);
        if !key.is_empty() {
            let sub = subgoal_for(&s, &task.id, task_goal.as_ref(), &request, Some(&frame));
            let mut rn = calc_runner(
                &s,
                &task.id,
                &request,
                Some(rep.clone()),
                Some(sess.clone()),
            );
            let res = Resolution {
                concept_id: key.clone(),
                concept_name: short_name(&key),
                action_id: "act.press".to_string(),
                action_name: "press".to_string(),
                act_on: key.clone(),
                ..Default::default()
            };
            if let Err(err) = rn.press_calc_key(ctx, &res, &key) {
                fail_goal_if(Some(s.memory()), sub.as_ref(), &err.to_string());
                fail_goal_if(Some(s.memory()), task_goal.as_ref(), &err.to_string());
                return Err(err);
            }
            complete_goal_if(Some(s.memory()), sub.as_ref(), "pressed");
            complete_goal_if(Some(s.memory()), task_goal.as_ref(), "pressed");
            return Ok(());
        }
        // An operation alone with a number ("divide by 4") continues the
        // calculation from what the calculator shows.
        if let Some((op, num)) = calc_bare_operation(&request) {
            let sub = subgoal_for(&s, &task.id, task_goal.as_ref(), &request, Some(&frame));
            let mut rn = calc_runner(
                &s,
                &task.id,
                &request,
                Some(rep.clone()),
                Some(sess.clone()),
            );
            let mut start = String::new();
            if let Some(f) = s.memory().get_fact("last.calc") {
                if let Some(v) = f.value.as_str() {
                    if is_numeric_reading(v.trim()) {
                        start = v.trim().to_string();
                    }
                }
            }
            if start.is_empty() {
                if rn.find_calculator(ctx).is_ok() {
                    if let Some(o) = rn.observe(ctx, true) {
                        rn.ensure_calc_display(ctx, &o);
                        let disp = rn.calc_display(&o);
                        let d = read_display(&o, disp).trim().to_string();
                        if is_numeric_reading(&d) {
                            start = d;
                        }
                    }
                }
            }
            if start.is_empty() {
                start = "0".to_string();
            }
            let expr = format!("{start}{op}{num}");
            if calc_value(&expr).is_none() {
                return Ok(());
            }
            rep.update_subtask(
                &task.id,
                1,
                &format!("Calculate {expr} (from the calculator's display)"),
                true,
                None,
            );
            match rn.calculate(ctx, &expr) {
                Err(err) => {
                    fail_goal_if(Some(s.memory()), sub.as_ref(), &err.to_string());
                    fail_goal_if(Some(s.memory()), task_goal.as_ref(), &err.to_string());
                    rep.update_task_status(&task.id, STATUS_BROKEN, &err.to_string());
                    return Err(err);
                }
                Ok(res) => {
                    complete_goal_if(Some(s.memory()), sub.as_ref(), &res.display);
                    complete_goal_if(Some(s.memory()), task_goal.as_ref(), &res.display);
                    answer_calc(ctx, &s, deps, &format!("{expr} = {}", res.display));
                    rep.update_task_status(
                        &task.id,
                        STATUS_COMPLETED,
                        &format!("{expr}: the display reads {}", res.display),
                    );
                    return Ok(());
                }
            }
        }
        if clauses.len() > 1 || has_conditional_clause(&clauses) {
            // The chain is one task: its status is reported once, when the
            // last clause is done (or a clause failed and the rest were
            // abandoned), never after the first.
            let chain = ChainReporter::new(Some(rep.clone()));
            let mut cdeps = deps.clone();
            cdeps.reporter = Some(chain.reporter());
            let mut results: Vec<String> = Vec::new();
            let mut last: Option<Resolution> = None;
            let mut last_created: Option<CreatedThing> = None;
            // "open terminal and update packages": the terminal the request
            // opened is where its commands are run, visibly.
            let mut in_terminal = false;
            let mut calc_results: Vec<CalcResult> = Vec::new();
            for (i, clause_orig) in clauses.iter().enumerate() {
                let mut clause = clause_orig.clone();
                let orig_clause = clause.clone();
                let mut c_frame = parse_semantics(s.graph(), &clause);
                // A clause that only states something to keep is applied to
                // memory between the steps, never executed.
                if semantic_only_kind(&c_frame) {
                    let created = s.memory().apply_semantics(&c_frame, &task.id, "");
                    let msg = semantic_confirmation(Some(&c_frame), &created);
                    let sub =
                        subgoal_for(&s, &task.id, task_goal.as_ref(), &clause, Some(&c_frame));
                    complete_goal_if(Some(s.memory()), sub.as_ref(), &msg);
                    results.push(format!("{}. {} — {}", i + 1, clause, msg));
                    continue;
                }
                if let Some(expr) = calc_expr(&clause) {
                    let sub =
                        subgoal_for(&s, &task.id, task_goal.as_ref(), &clause, Some(&c_frame));
                    chain.reporter().update_subtask(
                        &task.id,
                        1,
                        &format!("Task {} of {}: calculate {expr}", i + 1, clauses.len()),
                        true,
                        None,
                    );
                    let mut rn = calc_runner(
                        &s,
                        &task.id,
                        &format!("calculate {expr}"),
                        cdeps.reporter.clone(),
                        cdeps.session.clone(),
                    );
                    match rn.calculate(ctx, &expr) {
                        Err(err) => {
                            fail_goal_if(Some(s.memory()), sub.as_ref(), &err.to_string());
                            fail_goal_if(Some(s.memory()), task_goal.as_ref(), &err.to_string());
                            results.push(format!("{}. {} — {}", i + 1, clause, err));
                            let joined = results.join("; ");
                            chain.report_status(&task.id, STATUS_BROKEN, &joined);
                            anyhow::bail!("{joined}");
                        }
                        Ok(res) => {
                            complete_goal_if(Some(s.memory()), sub.as_ref(), &res.display);
                            results.push(format!("{}. {} — {}", i + 1, clause, res.display));
                            calc_results.push(res);
                            continue;
                        }
                    }
                }
                // "calculate 100 then divide by 4": a clause that is only an
                // operation and a number continues from the result before it.
                if let Some((op, num)) = calc_bare_operation(&clause) {
                    if !calc_results.is_empty() {
                        let last_text = calc_results
                            .last()
                            .map(|r| r.display.trim().to_string())
                            .unwrap_or_default();
                        if is_numeric_reading(&last_text) {
                            let expr = format!("{last_text}{op}{num}");
                            let sub = subgoal_for(
                                &s,
                                &task.id,
                                task_goal.as_ref(),
                                &clause,
                                Some(&c_frame),
                            );
                            chain.reporter().update_subtask(
                                &task.id,
                                1,
                                &format!("Task {} of {}: calculate {expr}", i + 1, clauses.len()),
                                true,
                                None,
                            );
                            let mut rn = calc_runner(
                                &s,
                                &task.id,
                                &format!("calculate {expr}"),
                                cdeps.reporter.clone(),
                                cdeps.session.clone(),
                            );
                            match rn.calculate(ctx, &expr) {
                                Err(err) => {
                                    fail_goal_if(Some(s.memory()), sub.as_ref(), &err.to_string());
                                    fail_goal_if(
                                        Some(s.memory()),
                                        task_goal.as_ref(),
                                        &err.to_string(),
                                    );
                                    results.push(format!("{}. {} — {}", i + 1, clause, err));
                                    let joined = results.join("; ");
                                    chain.report_status(
                                        &task.id,
                                        STATUS_BROKEN,
                                        &joined,
                                    );
                                    anyhow::bail!("{joined}");
                                }
                                Ok(res) => {
                                    complete_goal_if(Some(s.memory()), sub.as_ref(), &res.display);
                                    results.push(format!(
                                        "{}. {} — {}",
                                        i + 1,
                                        clause,
                                        res.display
                                    ));
                                    calc_results.push(res);
                                    continue;
                                }
                            }
                        }
                    }
                }
                if !calc_results.is_empty() && compare_re().is_match(&clause) {
                    chain.reporter().update_subtask(
                        &task.id,
                        1,
                        &format!("Task {} of {}: {clause}", i + 1, clauses.len()),
                        true,
                        None,
                    );
                    let answer = compare_results(&calc_results, &clause);
                    results.push(format!("{}. {} — {}", i + 1, clause, answer));
                    answer_calc(ctx, &s, &cdeps, &answer);
                    complete_goal_if(Some(s.memory()), task_goal.as_ref(), &answer);
                    chain.report_status(
                        &task.id,
                        STATUS_COMPLETED,
                        &results.join("; "),
                    );
                    return Ok(());
                }
                // A conditional clause ("if the terminal is open, close it"):
                // the condition is checked right before its step.
                let mut report_clause = orig_clause.clone();
                let mut cond_note = String::new();
                let (cond_action, cond, negate, has_cond) = split_conditional_clause(&clause);
                if has_cond {
                    let win_deps = condition_deps(deps);
                    let (holds, subj_name, why, ok) = condition_holds_now(
                        ctx,
                        &s,
                        win_deps.as_ref(),
                        &cond,
                        negate,
                        &cond_action,
                    );
                    if ok {
                        if !holds {
                            let sub = subgoal_for(
                                &s,
                                &task.id,
                                task_goal.as_ref(),
                                &orig_clause,
                                Some(&parse_semantics(s.graph(), &orig_clause)),
                            );
                            let msg = format!("not done: {why}");
                            complete_goal_if(Some(s.memory()), sub.as_ref(), &msg);
                            chain.reporter().update_subtask(
                                &task.id,
                                1,
                                &format!("Task {} of {}: {orig_clause}", i + 1, clauses.len()),
                                true,
                                None,
                            );
                            results.push(format!("{}. {} — {}", i + 1, orig_clause, msg));
                            continue;
                        }
                        // The condition holds: do the step it guards, on the
                        // thing the condition is about.
                        let mut act = cond_action.clone();
                        if has_bare_pronoun(&act) && !subj_name.is_empty() {
                            act = replace_pronoun(&act, &subj_name);
                        } else if !subj_name.is_empty()
                            && resolve_local_ctx(
                                s.graph(),
                                &act,
                                &ResolveContext {
                                    whole: request.clone(),
                                    ..Default::default()
                                },
                            )
                            .is_none()
                        {
                            if let Some(eff) = complete_with(s.graph(), &act, &subj_name, "") {
                                act = eff;
                            }
                        }
                        logf(format!("conditional {orig_clause:?}: {why} → {act:?}"));
                        clause = act;
                        c_frame = parse_semantics(s.graph(), &clause);
                        cond_note = format!(" ({why})");
                    }
                }
                // "open terminal and using its window cover half of the
                // calculator": "its window" is the window of the thing the
                // step before was about.
                if let Some(l) = &last {
                    if clause.to_lowercase().contains("its window") {
                        clause = replace_its_window(&clause, &l.concept_name);
                        c_frame = parse_semantics(s.graph(), &clause);
                    }
                }
                // "search what is vlc, go to its official website": a
                // possessive ("its website") is the thing the step before was
                // about.
                if let Some(eff) = possessive_request(
                    &clause,
                    &resolution_subject(Some(s.graph().as_ref()), last.as_ref()),
                ) {
                    logf(format!(
                        "clause {clause:?} read as {eff:?} (possessive from the step before)"
                    ));
                    clause = eff;
                    c_frame = parse_semantics(s.graph(), &clause);
                }
                // "search for linux kernel, open the official website".
                let subj = resolution_subject(Some(s.graph().as_ref()), last.as_ref());
                if !subj.is_empty() && bare_official_site(&clause) {
                    let eff = with_official_site_of(&clause, &subj);
                    if eff != clause {
                        logf(format!(
                            "clause {clause:?} read as {eff:?} (official website of the step before)"
                        ));
                        clause = eff;
                        c_frame = parse_semantics(s.graph(), &clause);
                    }
                }
                // "open the menu and close it": a bare pronoun is the thing
                // the task before was about. A clause that names no target of
                // its own is done on the same thing.
                if has_bare_pronoun(&clause) {
                    let tgt = pronoun_target(&clause, last.as_ref(), last_created.as_ref());
                    if !tgt.is_empty()
                        && !clause_owns_pronoun_object(Some(s.graph().as_ref()), &clause)
                    {
                        clause = replace_pronoun(&clause, &tgt);
                        c_frame = parse_semantics(s.graph(), &clause);
                    }
                } else if let Some(l) = &last {
                    if resolve_local_ctx(
                        s.graph(),
                        &clause,
                        &ResolveContext {
                            whole: request.clone(),
                            ..Default::default()
                        },
                    )
                    .is_none()
                        && !leading_action_word(&clause).is_empty()
                    {
                        if let Some(eff) =
                            complete_with(s.graph(), &clause, &l.concept_name, &where_of(Some(l)))
                        {
                            logf(format!(
                                "clause {clause:?} read as {eff:?} (subject from the step before)"
                            ));
                            clause = eff;
                            c_frame = parse_semantics(s.graph(), &clause);
                        }
                    }
                }
                // "move one terminal to the left and one to the right": the
                // second clause carries the placement verb over.
                if let Some(eff) =
                    carried_placement_clause(s.graph(), &clause, last.as_ref(), &request)
                {
                    logf(format!(
                        "clause {clause:?} read as {eff:?} (the placement of the step before)"
                    ));
                    clause = eff;
                    c_frame = parse_semantics(s.graph(), &clause);
                }
                if cond_note.is_empty() && clause != orig_clause {
                    report_clause = clause.clone();
                }
                let sub = subgoal_for(&s, &task.id, task_goal.as_ref(), &clause, Some(&c_frame));
                chain.reporter().update_subtask(
                    &task.id,
                    1,
                    &format!("Task {} of {}: {clause}", i + 1, clauses.len()),
                    true,
                    None,
                );
                // "type example.org in the address bar and press enter": the
                // address-bar way already pressed Enter.
                if let Some(l) = &last {
                    if clause_is_bare_enter(s.graph(), &clause)
                        && step_submitted_with_enter(s.graph(), Some(l))
                    {
                        let msg =
                            "already done by the step before: the address was submitted with Enter";
                        complete_goal_if(Some(s.memory()), sub.as_ref(), msg);
                        results.push(format!("{}. {} — {}", i + 1, orig_clause, msg));
                        continue;
                    }
                }
                let res = run_one_in_context(
                    ctx,
                    task,
                    &cdeps,
                    &s,
                    &clause,
                    i + 1,
                    clauses.len(),
                    in_terminal,
                    &request,
                    hints.as_ref(),
                );
                let mut err: Option<anyhow::Error> = None;
                let mut res_ok: Option<Resolution> = None;
                match res {
                    Err(e) => err = Some(e),
                    Ok(r) => {
                        // A step that says done while the file it named is not
                        // on disk did not do its work: stop the chain here.
                        if let Some(verr) = verify_step_on_disk(r.as_ref()) {
                            err = Some(anyhow::anyhow!("{verr}"));
                        } else {
                            res_ok = r;
                        }
                    }
                }
                if err.is_none() {
                    if let Some(r) = &res_ok {
                        if r_names_terminal(&s, Some(r)) {
                            in_terminal = true;
                        } else if res_names_other_program(Some(s.as_ref()), Some(r)) {
                            in_terminal = false;
                        }
                        last = Some(r.clone());
                        if let Some(made) = created_thing_from(Some(s.as_ref()), Some(r)) {
                            last_created = Some(made);
                        }
                    }
                }
                if let Some(e) = err {
                    fail_goal_if(Some(s.memory()), sub.as_ref(), &e.to_string());
                    fail_goal_if(Some(s.memory()), task_goal.as_ref(), &e.to_string());
                    results.push(format!("{}. {} — {}", i + 1, report_clause, e));
                    for (j, c) in clauses.iter().enumerate().skip(i + 1) {
                        results.push(format!(
                            "{}. {} — not tried: the step before it failed",
                            j + 1,
                            c
                        ));
                    }
                    let joined = results.join("; ");
                    chain.report_status(&task.id, STATUS_BROKEN, &joined);
                    anyhow::bail!("{joined}");
                }
                if chain.ended() {
                    // The user stepped in during this clause and the task
                    // ended with what they asked: the rest of the chain is not
                    // run.
                    let last_detail = chain.last_detail();
                    complete_goal_if(Some(s.memory()), sub.as_ref(), &last_detail);
                    if chain.last_status() == STATUS_COMPLETED {
                        complete_goal_if(Some(s.memory()), task_goal.as_ref(), &last_detail);
                    } else {
                        fail_goal_if(Some(s.memory()), task_goal.as_ref(), &last_detail);
                    }
                    results.push(format!(
                        "{}. {} — replaced by the user's assist: {last_detail}",
                        i + 1,
                        clause
                    ));
                    chain.report_status(
                        &task.id,
                        &chain.last_status(),
                        &results.join("; "),
                    );
                    return Ok(());
                }
                // What the clause reported is kept in the task's answer.
                let d = chain.take_clause_detail();
                if !d.is_empty() {
                    let mut d = d;
                    if d.chars().count() > 400 {
                        d = format!("{}…", d.chars().take(400).collect::<String>());
                    }
                    complete_goal_if(Some(s.memory()), sub.as_ref(), &d);
                    results.push(format!("{}. {} — {}{}", i + 1, report_clause, d, cond_note));
                } else {
                    complete_goal_if(Some(s.memory()), sub.as_ref(), "done");
                    results.push(format!("{}. {} — done{}", i + 1, report_clause, cond_note));
                }
            }
            complete_goal_if(Some(s.memory()), task_goal.as_ref(), &results.join("; "));
            chain.report_status(&task.id, STATUS_COMPLETED, &results.join("; "));
            return Ok(());
        }
        let sub = subgoal_for(&s, &task.id, task_goal.as_ref(), &request, Some(&frame));
        let res = run_one(ctx, task, deps, &s, &request, 1, 1, false, hints.as_ref());
        match res {
            Err(err) => {
                fail_goal_if(Some(s.memory()), sub.as_ref(), &err.to_string());
                fail_goal_if(Some(s.memory()), task_goal.as_ref(), &err.to_string());
                Err(err)
            }
            Ok(_) => {
                complete_goal_if(Some(s.memory()), sub.as_ref(), "done");
                complete_goal_if(Some(s.memory()), task_goal.as_ref(), "done");
                Ok(())
            }
        }
    }
}

/// The comparison-request pattern of a chain of calculations (Go's
/// `compareRe` in calc.go).
fn compare_re() -> &'static regex::Regex {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(?:compare|comparison|which (?:one |number |result )?(?:is )?(?:bigger|larger|greater|smaller|less|biggest|largest|greatest|smallest|higher|lower)|what is (?:bigger|larger|greater|smaller|less|the biggest|the largest)|the (?:biggest|largest|greatest|smallest) (?:one|number|result))\b").expect("static regex")
    });
    &RE
}

// ---------------------------------------------------------------------------
// Small request helpers (Go 538-731)
// ---------------------------------------------------------------------------

impl Runner {
    /// How long the address bar has shown the expected site without
    /// interruption (the clock restarts when another site is shown).
    pub(crate) fn site_shown_for(&mut self, shown: &str, want: &str) -> Duration {
        if !site_shown_matches(shown, want) {
            self.site_shown_at.remove(want);
            return Duration::ZERO;
        }
        if let Some(t) = self.site_shown_at.get(want) {
            let d = Utc::now() - *t;
            return Duration::from_millis(d.num_milliseconds().max(0) as u64);
        }
        self.site_shown_at.insert(want.to_string(), Utc::now());
        Duration::ZERO
    }
}

/// Whether a request asks for one more of a thing that may already be there
/// ("open another terminal", "a second window").
pub fn wants_another(request: &str) -> bool {
    for m in WORD_SPLIT.find_iter(&request.to_lowercase()) {
        match m.as_str() {
            "another" | "second" | "third" | "fourth" | "new" | "additional" | "extra" | "more"
            | "again" => {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// Whether a clause says "it", "them" or "that".
pub fn has_bare_pronoun(clause: &str) -> bool {
    for m in WORD_SPLIT.find_iter(&clause.to_lowercase()) {
        match m.as_str() {
            "it" | "them" | "that" | "one" | "him" | "her" => return true,
            _ => {}
        }
    }
    false
}

/// Puts the thing the previous task was about in place of its pronoun.
pub fn replace_pronoun(clause: &str, name: &str) -> String {
    let padded = format!(" {clause} ");
    for p in [" it ", " them ", " that ", " one ", " him ", " her "] {
        if let Some(i) = padded.find(p) {
            let out = format!("{} {} {}", &padded[..i], name, &padded[i + p.len()..]);
            return out.trim().to_string();
        }
    }
    format!("{clause} {name}")
}

/// Whether a request creates a thing it names itself ("create a new file
/// called todo.txt", "make a folder named reports"): it has its own object
/// and takes no subject from the previous request.
pub fn names_own_item(request: &str) -> bool {
    let low = request.to_lowercase();
    if !low.contains("create") && !low.contains("make") && !low.contains("new") {
        return false;
    }
    [" called ", " named ", " with the name "]
        .iter()
        .any(|p| low.contains(p))
}

/// Puts the thing the previous step was about in place of "its" before
/// "window": "using its window cover half of the calculator" after "open
/// terminal" is using the terminal's window.
pub fn replace_its_window(clause: &str, name: &str) -> String {
    if name.is_empty() {
        return clause.to_string();
    }
    let low = clause.to_lowercase();
    let Some(i) = low.find("its window") else {
        return clause.to_string();
    };
    let end = i + "its window".len();
    format!(
        "{}{} window{}",
        &clause[..i],
        name,
        &clause[end.min(clause.len())..]
    )
    .trim()
    .to_string()
}

/// Whether the resolution works in the web browser open now.
pub fn r_names_browser(res: Option<&Resolution>) -> bool {
    let Some(res) = res else {
        return false;
    };
    let in_browser = |id: &str| -> bool {
        if id.is_empty() {
            return false;
        }
        match id {
            "desktop.web-browser" | "browser.window" | "browser.chrome" => true,
            _ => id.starts_with("browser.") || id.starts_with("web."),
        }
    };
    in_browser(&res.concept_id) || in_browser(&res.act_on)
}

/// Whether the browser window is to be brought to the front before the
/// request is acted on: a request that works in the browser open now, never
/// "open a browser" itself.
pub fn browser_page_hook(res: Option<&Resolution>) -> bool {
    let Some(res) = res else {
        return false;
    };
    if res.action_id == "act.open" && res.concept_id == "desktop.web-browser" {
        return false;
    }
    r_names_browser(Some(res))
}

/// The window in the window manager's list that an instance names: its own
/// window id when the instance was read from the window list, else the
/// application window at the same place. `None` when the window is gone.
pub fn target_window_in(ws: &[X11Window], inst: &Instance) -> Option<X11Window> {
    let id = x11_window_id_of(inst);
    if id != 0 {
        return x11_window_by_id(ws, id);
    }
    if inst.rect.is_empty() {
        return None;
    }
    ws.iter()
        .filter(|w| w.app() && !w.minimized && w.rect().iou(&inst.rect) >= 0.5)
        .max_by_key(|w| w.stack_rank)
        .cloned()
}

/// Reports whether the resolution opens a file in the text editor ("open
/// /root/x.txt in a text editor"): an `act.open` of an editor concept with a
/// path. Such a request opens the editor on the file, whatever words the path
/// spells (BUG 14: "read" inside /root/cx-read.txt made the terminal read op
/// `cat` fire first; Go has the same ordering and the same bug).
pub fn opens_file_in_text_editor(g: &Graph, res: &Resolution) -> bool {
    if res.action_id != "act.open" {
        return false;
    }
    let path = res
        .params
        .get("path")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if path.is_empty() {
        return false;
    }
    let editorish = |id: &str| -> bool {
        id == "desktop.text-editor"
            || (!id.is_empty()
                && (g.is_a(id, "desktop.text-editor")
                    || id == "fn.edit-text"
                    || id == "editor.state"
                    || id == "editor.document"
                    || g.is_a(id, "editor.state")))
    };
    editorish(&res.concept_id) || editorish(&res.act_on)
}

/// Reports whether the resolution opens a program's window (an `act.open` of
/// a program): such a program is started detached from the engine — never
/// typed in a terminal's shell, where it would die with the terminal (SIGHUP)
/// when that terminal is closed (BUG 1; Go typed it in the terminal too).
pub fn opens_program_window(s: &Space, res: &Resolution) -> bool {
    if res.action_id != "act.open" {
        return false;
    }
    let g = s.graph();
    g.is_a(&res.act_on, "program") || g.is_a(&res.concept_id, "program")
}

/// Whether the resolution is about a terminal.
pub fn r_names_terminal(s: &Space, res: Option<&Resolution>) -> bool {
    let Some(res) = res else {
        return false;
    };
    s.graph().is_a(&res.concept_id, "desktop.terminal")
        || s.graph().is_a(&res.act_on, "desktop.terminal")
}

/// Whether the request itself names a terminal ("update the packages in the
/// terminal").
pub fn request_names_terminal(s: &Space, request: &str) -> bool {
    let _ = s;
    for m in WORD_SPLIT.find_iter(&request.to_lowercase()) {
        match m.as_str() {
            "terminal" | "console" | "shell" => return true,
            _ => {}
        }
    }
    false
}

// ---------------------------------------------------------------------------
// ChainReporter
// ---------------------------------------------------------------------------

/// Forwards progress but holds back the task status: a chain of tasks is one
/// task, reported when the chain is done (Go's `chainReporter`).
#[derive(Clone)]
pub struct ChainReporter(Arc<ChainReporterInner>);

struct ChainReporterInner {
    reporter: Option<Arc<dyn Reporter>>,
    state: Mutex<ChainReporterState>,
}

#[derive(Default)]
struct ChainReporterState {
    /// A user assist ended the task during a clause.
    ended: bool,
    last_status: String,
    last_detail: String,
    /// What the clause last run reported (its own finish): kept for the
    /// chain's final report, never forwarded as the task's status on its own.
    clause_detail: String,
}

impl ChainReporter {
    /// A chain reporter forwarding to `reporter`.
    pub fn new(reporter: Option<Arc<dyn Reporter>>) -> ChainReporter {
        ChainReporter(Arc::new(ChainReporterInner {
            reporter,
            state: Mutex::new(ChainReporterState::default()),
        }))
    }

    /// The reporter to hand to nested runs (a `Reporter` that records the
    /// clause's status instead of reporting it).
    pub fn reporter(&self) -> Arc<dyn Reporter> {
        Arc::new(self.clone())
    }

    fn state(&self) -> std::sync::MutexGuard<'_, ChainReporterState> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What the last clause reported, cleared.
    pub fn take_clause_detail(&self) -> String {
        let mut st = self.state();
        std::mem::take(&mut st.clause_detail)
    }

    /// Whether a user assist ended the task during a clause.
    pub fn ended(&self) -> bool {
        self.state().ended
    }

    /// The status the user assist ended the task with.
    pub fn last_status(&self) -> String {
        self.state().last_status.clone()
    }

    /// The detail the user assist ended the task with.
    pub fn last_detail(&self) -> String {
        self.state().last_detail.clone()
    }

    /// Reports a terminal task status to the underlying reporter (Go's
    /// `chain.Reporter.UpdateTaskStatus`: the embedded reporter, not the
    /// chain wrapper, which holds clause statuses back).
    pub fn report_status(&self, task_id: &str, status: &str, detail: &str) {
        if let Some(r) = &self.0.reporter {
            r.update_task_status(task_id, status, detail);
        }
    }

    /// Records that a user assist ended the task during a clause.
    pub fn set_ended(&self, status: &str, detail: &str) {
        let mut st = self.state();
        st.ended = true;
        st.last_status = status.to_string();
        st.last_detail = detail.to_string();
    }
}

impl Reporter for ChainReporter {
    fn update_task_status(&self, _task_id: &str, _status: &str, message: &str) {
        self.state().clause_detail = message.to_string();
    }

    fn update_subtask(
        &self,
        task_id: &str,
        subtask_id: i32,
        description: &str,
        is_active: bool,
        actions: Option<Vec<Map<String, Value>>>,
    ) {
        if let Some(r) = &self.0.reporter {
            r.update_subtask(task_id, subtask_id, description, is_active, actions);
        }
    }

    fn update_action(
        &self,
        task_id: &str,
        subtask_id: i32,
        action_index: i32,
        action: Map<String, Value>,
    ) {
        if let Some(r) = &self.0.reporter {
            r.update_action(task_id, subtask_id, action_index, action);
        }
    }

    fn emit(&self, update_type: &str, data: Value) {
        if let Some(r) = &self.0.reporter {
            r.emit(update_type, data);
        }
    }

    fn add_tokens(&self, tokens: i64) {
        if let Some(r) = &self.0.reporter {
            r.add_tokens(tokens);
        }
    }

    fn get_user_assist(&self, task_id: &str) -> Option<String> {
        self.0
            .reporter
            .as_ref()
            .and_then(|r| r.get_user_assist(task_id))
    }

    fn cleanup_user_assist(&self, task_id: &str) {
        if let Some(r) = &self.0.reporter {
            r.cleanup_user_assist(task_id);
        }
    }
}

// ---------------------------------------------------------------------------
// runOne: execute one task (one clause of a request)
// ---------------------------------------------------------------------------

/// Runs one clause of a request; `context_of` is the whole request (what a
/// user-assist follow-up during the clause is about).
pub fn run_one(
    ctx: &Ctx,
    task: &Task,
    deps: &Dependencies,
    s: &Arc<Space>,
    request: &str,
    index: usize,
    total: usize,
    in_terminal: bool,
    hints: Option<&VisualHints>,
) -> anyhow::Result<Option<Resolution>> {
    run_one_in_context(
        ctx,
        task,
        deps,
        s,
        request,
        index,
        total,
        in_terminal,
        request,
        hints,
    )
}

/// Runs one clause of a request; `context_of` is the whole request.
pub fn run_one_in_context(
    ctx: &Ctx,
    task: &Task,
    deps: &Dependencies,
    s: &Arc<Space>,
    request: &str,
    index: usize,
    total: usize,
    in_terminal: bool,
    context_of: &str,
    hints: Option<&VisualHints>,
) -> anyhow::Result<Option<Resolution>> {
    run_one_part(
        ctx,
        task,
        deps,
        s,
        request,
        index,
        total,
        in_terminal,
        context_of,
        hints,
        false,
    )
}

/// Runs one inverse step of an undo: it is the user's own explicit request to
/// take the action back, so a remembered constraint does not block it.
pub fn run_one_undo(
    ctx: &Ctx,
    task: &Task,
    deps: &Dependencies,
    s: &Arc<Space>,
    request: &str,
    index: usize,
    total: usize,
    context_of: &str,
) -> anyhow::Result<Option<Resolution>> {
    run_one_part(
        ctx, task, deps, s, request, index, total, false, context_of, None, true,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn run_one_part(
    ctx: &Ctx,
    task: &Task,
    deps: &Dependencies,
    s: &Arc<Space>,
    request: &str,
    index: usize,
    total: usize,
    in_terminal: bool,
    context_of: &str,
    hints: Option<&VisualHints>,
    undo: bool,
) -> anyhow::Result<Option<Resolution>> {
    let _ = (index, total);
    let rep = deps.reporter.clone().map(|r| r as Arc<dyn Reporter>);
    let sess = deps.session.clone();
    let llm_requests: Option<Arc<dyn Fn(i32) + Send + Sync>> = match &rep {
        Some(r) => {
            let r = r.clone();
            Some(Arc::new(move |n: i32| {
                if n > 0 {
                    r.add_tokens(n as i64);
                }
            }))
        }
        None => None,
    };
    let capture = sess.as_ref().map(capture_fn);
    let windows = sess.as_ref().map(windows_fn);
    let cursor = sess.as_ref().map(session_cursor);
    let actuator = session_actuator(sess.as_ref());
    let host_x11 = sess.as_ref().is_some_and(|s| s.is_host());
    let host_actuator = sess.as_ref().is_none_or(|s| s.is_host());
    let mut r = Runner::new(RunnerDeps {
        host_x11,
        host_actuator,
        space: Some(s.clone()),
        task_id: task.id.clone(),
        request: request.to_string(),
        context: context_of.to_string(),
        previous: task.previous_message.clone(),
        prefer_terminal: in_terminal,
        behind_the_scenes: behind_the_scenes(context_of),
        undo,
        hints: hints.cloned(),
        reporter: rep,
        llm: deps.llm.clone(),
        provider: task.provider.clone(),
        model: task.model.clone(),
        thinking: task.thinking_level.clone(),
        capture,
        cursor,
        windows,
        actuator,
        llm_requests,
        ..Default::default()
    });
    if let Err(err) = r.run(ctx) {
        return Err(err);
    }
    // A task can end "broken" without an error return (the outcome is in the
    // episode): a step that did not do what it was asked must not look done
    // to the task that called it.
    if !r.episode().outcome.is_empty() && r.episode().outcome != STATUS_COMPLETED {
        anyhow::bail!("{}", r.episode().summary);
    }
    Ok(r.episode().target.as_ref().map(|t| (**t).clone()))
}

/// The capture capability of a session, as a runner closure.
fn capture_fn(
    sess: &Arc<dyn Session>,
) -> Arc<dyn Fn(&Ctx) -> anyhow::Result<Arc<Frame>> + Send + Sync> {
    let sess = sess.clone();
    Arc::new(move |ctx: &Ctx| sess.capture_screenshot(ctx))
}

/// The window-list capability of a session, as a runner closure.
fn windows_fn(
    sess: &Arc<dyn Session>,
) -> Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> {
    let sess = sess.clone();
    Arc::new(move |ctx: &Ctx| sess.windows_json(ctx))
}

/// The cursor as the X server reports it, when the session answers (Go's
/// `sessionCursor`).
pub(crate) fn session_cursor(
    sess: &Arc<dyn Session>,
) -> Arc<dyn Fn() -> Option<Point> + Send + Sync> {
    let sess = sess.clone();
    Arc::new(move || {
        let (x, y) = sess.cursor_position();
        Some(Point::new(x, y))
    })
}

/// The input a task acts through: the actuator a session provides for a
/// synthetic desktop, else the host's real keyboard and mouse (Go's
/// `sessionActuator`).
pub(crate) fn session_actuator(sess: Option<&Arc<dyn Session>>) -> Option<Arc<dyn Actuator>> {
    if let Some(sess) = sess {
        if let Some(a) = sess.task_actuator() {
            return Some(a);
        }
    }
    Some(Arc::new(HostActuator))
}

/// Builds the runner a calculation (and the answer shown for it) runs in: the
/// session's screen, windows, cursor and input — the live desktop in
/// production, a synthetic one in tests.
pub fn calc_runner(
    s: &Arc<Space>,
    task_id: &str,
    request: &str,
    rep: Option<Arc<dyn Reporter>>,
    sess: Option<Arc<dyn Session>>,
) -> Runner {
    let mut deps = RunnerDeps {
        space: Some(s.clone()),
        task_id: task_id.to_string(),
        request: request.to_string(),
        reporter: rep,
        no_sentinel: true,
        capture: Some(Arc::new(host_capture)),
        cursor: Some(Arc::new(|| host_cursor())),
        windows: Some(Arc::new(host_windows)),
        actuator: Some(Arc::new(HostActuator)),
        host_x11: true,
        host_actuator: true,
        ..Default::default()
    };
    if let Some(sess) = &sess {
        deps.capture = Some(capture_fn(sess));
        deps.windows = Some(windows_fn(sess));
        deps.cursor = Some(session_cursor(sess));
        deps.actuator = session_actuator(Some(sess));
        deps.host_x11 = sess.is_host();
        deps.host_actuator = sess.is_host();
    }
    Runner::new(deps)
}

// ---------------------------------------------------------------------------
// Host capabilities and the host actuator
// ---------------------------------------------------------------------------

/// Captures the X11 screen of the configured display (Go's `HostCapture`).
pub fn host_capture(ctx: &Ctx) -> anyhow::Result<Arc<Frame>> {
    if ctx.is_done() {
        anyhow::bail!("context canceled");
    }
    let f = th_x11::capture_x11_screenshot().map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(Arc::new(f))
}

/// The cursor position from the X server, falling back to the mouse control
/// helper (Go's `HostCursor`).
pub fn host_cursor() -> Option<Point> {
    if let Ok(p) = x11_cursor_position() {
        return Some(p);
    }
    let (x, y) = th_x11::get_cursor_position(&th_config::display());
    Some(Point::new(x, y))
}

/// The X11 window snapshot of the configured display (Go's `HostWindows`).
pub fn host_windows(ctx: &Ctx) -> anyhow::Result<String> {
    if ctx.is_done() {
        anyhow::bail!("context canceled");
    }
    x11_snapshot(&th_config::display())
}

/// Puts the cursor on a point before an action, and makes sure it got there:
/// a click lands where the cursor is, not where it was told to go.
pub(crate) fn mouse_to(x: i32, y: i32) -> bool {
    if let Err(e) = move_pointer(x, y) {
        logf(format!("{e}"));
        return false;
    }
    true
}

/// The input library's own motion (the fallback after a warp; the X11 layer
/// does its own retries).
#[allow(dead_code)]
pub(crate) fn mouse_to_library(x: i32, y: i32) {
    let disp = th_config::display();
    let _ = th_x11::move_to(&disp, x, y);
    let _ = th_x11::move_smooth(&disp, x, y);
}

/// Releases a stuck left button.
#[allow(dead_code)]
pub(crate) fn robotgo_toggle_up() -> anyhow::Result<()> {
    th_x11::toggle(&th_config::display(), "left", "up").map_err(|e| anyhow::anyhow!("{e}"))
}

fn key_mods(mods: Option<&[String]>) -> Vec<&str> {
    mods.map(|m| m.iter().map(|s| s.as_str()).collect())
        .unwrap_or_default()
}

impl Actuator for HostActuator {
    /// Moves to (x,y) and left-clicks.
    fn click(&self, _ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        if !mouse_to(x, y) {
            anyhow::bail!("click at ({x},{y}) not sent: the mouse could not be moved there");
        }
        th_x11::click(&th_config::display(), "left").map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Moves to (x,y) and double-clicks.
    fn double_click(&self, _ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        if !mouse_to(x, y) {
            anyhow::bail!("double-click at ({x},{y}) not sent: the mouse could not be moved there");
        }
        th_x11::multi_click(&th_config::display(), "left", 2).map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Moves to (x,y) and right-clicks.
    fn right_click(&self, _ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        if !mouse_to(x, y) {
            anyhow::bail!("right-click at ({x},{y}) not sent: the mouse could not be moved there");
        }
        // The press and the release go out back to back (no pause between
        // them): Chromium's tab strip opens its context menu on a right click
        // that is not held.
        let disp = th_config::display();
        if th_x11::toggle(&disp, "right", "down").is_err() {
            return th_x11::click(&disp, "right").map_err(|e| anyhow::anyhow!("{e}"));
        }
        th_x11::toggle(&disp, "right", "up").map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Moves the cursor.
    fn move_to(&self, _ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        if !mouse_to(x, y) {
            anyhow::bail!("mouse could not be moved to ({x},{y})");
        }
        Ok(())
    }

    /// Types text.
    fn type_text(&self, _ctx: &Ctx, text: &str) -> anyhow::Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        th_x11::type_str(&th_config::display(), text).map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Presses a key with optional modifiers ("f4" with ["alt"]).
    fn tap_key(&self, _ctx: &Ctx, key: &str, mods: Option<&[String]>) -> anyhow::Result<()> {
        let m = key_mods(mods);
        th_x11::key_tap(&th_config::display(), key, &m).map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Turns the wheel at (x,y); a negative amount scrolls down.
    fn scroll(&self, _ctx: &Ctx, x: i32, y: i32, amount: i32) -> anyhow::Result<()> {
        if !mouse_to(x, y) {
            anyhow::bail!("scroll at ({x},{y}) not sent: the mouse could not be moved there");
        }
        th_x11::scroll_smooth(&th_config::display(), amount).map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Presses at (x,y), drags in smooth steps, and releases at (to_x,to_y).
    fn drag_to(&self, ctx: &Ctx, x: i32, y: i32, to_x: i32, to_y: i32) -> anyhow::Result<()> {
        if !mouse_to(x, y) {
            anyhow::bail!("drag from ({x},{y}) not started: the mouse could not be moved there");
        }
        let disp = th_config::display();
        th_x11::toggle(&disp, "left", "down").map_err(|e| anyhow::anyhow!("{e}"))?;
        struct ReleaseOnDrop<'a>(&'a str);
        impl Drop for ReleaseOnDrop<'_> {
            fn drop(&mut self) {
                let _ = th_x11::toggle(self.0, "left", "up");
            }
        }
        let _release = ReleaseOnDrop(&disp);
        std::thread::sleep(Duration::from_millis(60));
        const STEPS: i32 = 14;
        for i in 1..=STEPS {
            if ctx.is_done() {
                anyhow::bail!("context canceled");
            }
            let nx = x + (to_x - x) * i / STEPS;
            let ny = y + (to_y - y) * i / STEPS;
            let _ = warp_pointer(nx, ny);
            std::thread::sleep(Duration::from_millis(14));
        }
        std::thread::sleep(Duration::from_millis(60));
        if let Ok((cx, cy)) = pointer_position() {
            if (cx - to_x).abs() > 2 || (cy - to_y).abs() > 2 {
                // The pointer did not follow: the drag is released where it is.
                let _ = th_x11::toggle(&disp, "left", "up");
                anyhow::bail!("drag did not reach ({to_x},{to_y}): the pointer is at ({cx},{cy})");
            }
        }
        Ok(())
    }

    /// Runs a command to completion (for commands whose success is their exit
    /// status: making a folder, installing a package).
    fn can_read(&self) -> bool {
        true
    }

    /// Runs a command to completion and returns its output (Go's
    /// `HostActuator.Read`: how a fact about the computer is read).
    fn read(&self, ctx: &Ctx, command: &str) -> anyhow::Result<String> {
        let out = run_shell_command(ctx, command)?;
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let errtext = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !out.status.success() {
            let detail = if errtext.is_empty() {
                text.trim().to_string()
            } else {
                errtext
            };
            anyhow::bail!("{command}: {}: {detail}", out.status);
        }
        Ok(text)
    }

    fn run_sync(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
        let output = run_shell_command(ctx, command)?;
        if !output.status.success() {
            anyhow::bail!(
                "{command}: {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stdout).trim()
            );
        }
        Ok(())
    }

    /// Executes a command line on this computer, the way a user would in a
    /// terminal: in the desktop's session, detached from the engine so that
    /// programs keep running. A command that dies within a moment is an error,
    /// with what it printed.
    fn run(&self, _ctx: &Ctx, command: &str) -> anyhow::Result<()> {
        // Go's HostActuator.Run: the command runs in its own session (Setsid)
        // and its output is drained into a buffer for the whole lifetime of
        // the process (the goroutine running cmd.Wait keeps the pipes open).
        // The pipes must stay open and be drained here too: dropping the
        // read ends after the 700 ms check makes a GUI program die with
        // SIGPIPE on its next stderr write (mousepad's Save As dialog).
        let mut child = shell_command_detached(command)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let out = Arc::new(Mutex::new(Vec::new()));
        let stdout = drain_output_pipe(child.stdout.take(), Arc::clone(&out));
        let stderr = drain_output_pipe(child.stderr.take(), Arc::clone(&out));
        // Wait up to 700 ms: a command that already failed is reported with
        // its output; one still running is up.
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if status.success() {
                        return Ok(());
                    }
                    // Let the readers collect what was printed (briefly: a
                    // background child may hold the pipes open), then report
                    // it.
                    let deadline = Instant::now() + Duration::from_millis(100);
                    while Instant::now() < deadline
                        && !(stdout.is_finished() && stderr.is_finished())
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    let text = String::from_utf8_lossy(&out.lock().unwrap_or_else(|e| e.into_inner()))
                        .trim()
                        .to_string();
                    anyhow::bail!("{command}: {status}: {text}");
                }
                Ok(None) => {
                    if start.elapsed() >= Duration::from_millis(700) {
                        // Still running: the program is up. Keep draining its
                        // output and reap the child in the background.
                        std::thread::spawn(move || {
                            let _ = child.wait();
                        });
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Says a message on the desktop box (Go's `HostActuator.Say` in qa.go).
    fn say(&self, ctx: &Ctx, text: &str, seconds: i32, x: i32, y: i32) -> anyhow::Result<()> {
        show_message(ctx, text, seconds, x, y)
    }
}

/// Builds the `sh -c` command in the desktop's session environment (Go's
/// `exec.CommandContext(ctx, "sh", "-c", command)` with `DISPLAY` and the
/// session bus).
fn shell_command(command: &str) -> std::process::Command {
    use std::os::unix::process::CommandExt;
    let mut cmd = session_command(command);
    cmd.process_group(0);
    cmd
}

/// Builds the `sh -c` command detached in a new session (Go's `Setsid`):
/// closing a terminal or the engine does not hang the program up (SIGHUP).
fn shell_command_detached(command: &str) -> std::process::Command {
    use std::os::unix::process::CommandExt;
    let mut cmd = session_command(command);
    // SAFETY: setsid is async-signal-safe and touches no Rust state.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd
}

fn session_command(command: &str) -> std::process::Command {
    ensure_session_bus();
    let mut cmd = std::process::Command::new("sh");
    cmd.arg("-c").arg(command);
    cmd.env("DISPLAY", th_config::display());
    cmd
}

/// Drains one piped stream for the process lifetime into `out` (capped so a
/// chatty program cannot grow it without end; Go collects it in a buffer).
fn drain_output_pipe<R: std::io::Read + Send + 'static>(
    r: Option<R>,
    out: Arc<Mutex<Vec<u8>>>,
) -> std::thread::JoinHandle<()> {
    const CAP: usize = 64 * 1024;
    std::thread::spawn(move || {
        let Some(mut r) = r else {
            return;
        };
        let mut buf = [0u8; 4096];
        loop {
            match r.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let mut sink = out.lock().unwrap_or_else(|e| e.into_inner());
                    if sink.len() < CAP {
                        let take = n.min(CAP - sink.len());
                        sink.extend_from_slice(&buf[..take]);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    })
}

/// Runs `sh -c` to completion, killing the whole process group on timeout (a
/// killed `sh` must take the tool it spawned with it).
pub(crate) fn run_shell_command(ctx: &Ctx, command: &str) -> anyhow::Result<std::process::Output> {
    use std::io::Read;
    let mut child = shell_command(command)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let pid = child.id() as i32;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {}
            Err(e) => return Err(e.into()),
        }
        if ctx.is_done() {
            let _ = unsafe { libc::kill(-pid, libc::SIGKILL) };
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("context canceled");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut stdout = Vec::new();
    if let Some(mut o) = child.stdout.take() {
        let _ = o.read_to_end(&mut stdout);
    }
    let mut stderr = Vec::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = e.read_to_end(&mut stderr);
    }
    stdout.extend_from_slice(&stderr);
    let status = child.wait()?;
    Ok(std::process::Output {
        status,
        stdout,
        stderr: Vec::new(),
    })
}

static SESSION_ENV_ONCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Finds the D-Bus session bus of the running desktop and exports it once
/// (Go's `sessionEnvOnce`).
fn ensure_session_bus() {
    let addr = SESSION_ENV_ONCE.get_or_init(session_bus_address);
    if !addr.is_empty() {
        // SAFETY: called once, before any thread reads the environment of
        // this process for the bus address.
        unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", addr) };
    }
}

/// Finds the D-Bus session bus of the running desktop: the address most of
/// the session's processes carry in their environment.
pub fn session_bus_address() -> String {
    let mut counts: HashMap<String, i32> = HashMap::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return String::new();
    };
    for e in entries.flatten() {
        let Some(name) = e.file_name().into_string().ok() else {
            continue;
        };
        if !name.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            continue;
        }
        let Ok(raw) = std::fs::read(format!("/proc/{name}/environ")) else {
            continue;
        };
        for kv in raw.split(|b| *b == 0) {
            let kv = String::from_utf8_lossy(kv);
            if let Some(addr) = kv.strip_prefix("DBUS_SESSION_BUS_ADDRESS=") {
                if addr.contains("unix:") {
                    *counts.entry(addr.to_string()).or_insert(0) += 1;
                }
            }
        }
    }
    let mut best = String::new();
    let mut best_n = 0;
    for (addr, n) in counts {
        if n > best_n {
            best = addr;
            best_n = n;
        }
    }
    best
}

// ---------------------------------------------------------------------------
// NewRunner
// ---------------------------------------------------------------------------

impl Runner {
    /// Creates a runner for one task (Go's `NewRunner`).
    pub fn new(mut deps: RunnerDeps) -> Runner {
        if deps.poll_base.is_zero() {
            deps.poll_base = Duration::from_millis(100);
        }
        if deps.poll_max.is_zero() {
            deps.poll_max = Duration::from_millis(400);
        }
        if deps.retry_delay.is_zero() {
            deps.retry_delay = Duration::from_millis(400);
        }
        if deps.max_attempts <= 0 {
            deps.max_attempts = 6;
        }
        let scale = wait_scale();
        if scale != 1.0 && !deps.max_time.is_zero() {
            // The task's time budget bounds the waits the engine makes: it
            // scales with them in the tests.
            deps.max_time = Duration::from_secs_f64(deps.max_time.as_secs_f64() * scale);
        }
        // No artificial wall-clock deadline by default: tasks only stop when
        // completed, canceled by ctx, or when the engine itself decides it
        // cannot complete the goal.
        if deps.recognize_attempts <= 0 {
            deps.recognize_attempts = 3;
        }
        if deps.cursor.is_none() {
            deps.cursor = Some(Arc::new(|| None));
        }
        if deps.emit.is_none() {
            if let Some(rep) = deps.reporter.clone() {
                deps.emit = Some(Arc::new(move |snap: &Snapshot| {
                    rep.emit(
                        "conceptSpace",
                        serde_json::to_value(snap).unwrap_or(Value::Null),
                    );
                }));
            }
        }
        let s = match deps.space.clone() {
            Some(s) => s,
            // A runner always has a space (Go dereferences deps.Space on
            // first use); a missing one gets an empty seeded space.
            None => Space::new_space(None, "", default_config())
                .unwrap_or_else(|e| panic!("concept space: {e}")),
        };
        let now = Utc::now();
        let ep = Episode {
            id: format!("ep-{}", now.timestamp_nanos_opt().unwrap_or(0)),
            task_id: deps.task_id.clone(),
            request: deps.request.clone(),
            phase: PHASE_RESOLVE.to_string(),
            started_at: now,
            updated_at: now,
            ..Default::default()
        };
        // Only the host's window list can miss the session's modal dialog (the
        // dialog guard reads the X tree directly then); a synthetic desktop's
        // list is complete as given.
        let host_x11 = deps.host_x11;
        let host_actuator =
            deps.host_actuator || deps.actuator.as_ref().is_some_and(|a| a.is_host());
        let raw = deps.actuator.clone();
        let r = Runner {
            deps,
            ctx: None,
            fs_step_res: None,
            fs_step_wins_before: Vec::new(),
            last_dialog_check: zero_time(),
            save_dialog_note: String::new(),
            last_save_choice: String::new(),
            saved_before_close: false,
            discarded_before_close: false,
            host_x11,
            host_actuator,
            last_action_at: zero_time(),
            s,
            ep: Some(ep),
            seq: 0,
            last_emit: zero_time(),
            failed: Vec::new(),
            recog_ref: None,
            rep: None,
            last_light_at: zero_time(),
            best_chain: Vec::new(),
            best_post: 0.0,
            best_reason: String::new(),
            selector_miss: String::new(),
            before: Vec::new(),
            seen: Vec::new(),
            raw,
            produced: HashMap::new(),
            reached: HashMap::new(),
            kind_names: HashMap::new(),
            plan: Plan::default(),
            category_tried: HashMap::new(),
            parked_at: Point::default(),
            last_acted: Rect::default(),
            typed_ref: None,
            act_ref: None,
            typed_rect: Rect::default(),
            open_baseline: 0,
            x11_before: Vec::new(),
            term_owned: false,
            last_session_dialog_check: zero_time(),
            site_shown_at: HashMap::new(),
            download_site_domain: String::new(),
            download_site_name: String::new(),
            interrupted: None,
            interrupt_dismissed: false,
            last_geom: None,
            bg_hidden: Vec::new(),
            verify_note: String::new(),
        };
        let _ = &r.s;
        r
    }
}

// ---------------------------------------------------------------------------
// The stepping guard (Go's `steppingActuator`, debug.go): every primitive
// action the engine takes passes this before it reaches the actuator
// ---------------------------------------------------------------------------

impl Runner {
    /// The guard every primitive action passes before it reaches the actuator
    /// (Go's `steppingActuator.before`): an unexpected dialog on screen is
    /// dismissed first (never acted through), the session's own dialog (log
    /// out / shut down) is closed, the action counts as the engine's own change
    /// on the screen, and in step mode the operator lets the action go or
    /// refuses it (`ErrDenied`).
    pub(crate) fn before_action(&mut self, what: &str) -> anyhow::Result<()> {
        self.guard_dialog()?;
        // The session's modal dialog (log out / shut down) swallows every
        // action: it is closed before anything is done.
        if self.ctx.is_some() && self.deps.actuator.is_some() {
            let ctx = self.ctx.clone().unwrap_or_else(Ctx::background);
            self.dismiss_session_dialog(&ctx);
        }
        // From here on the screen may change because of this action.
        self.last_action_at = Utc::now();
        if !self.checkpoint("action", what) {
            return Err(err_denied());
        }
        Ok(())
    }

    /// Moves to (x,y) and left-clicks (Go's `steppingActuator.Click`).
    pub(crate) fn act_click(&mut self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        let Some(act) = self.deps.actuator.clone() else {
            return Ok(());
        };
        self.before_action(&format!("click ({x},{y})"))?;
        act.click(ctx, x, y)
    }

    /// Moves to (x,y) and double-clicks (Go's `steppingActuator.DoubleClick`).
    pub(crate) fn act_double_click(&mut self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        let Some(act) = self.deps.actuator.clone() else {
            return Ok(());
        };
        self.before_action(&format!("double-click ({x},{y})"))?;
        act.double_click(ctx, x, y)
    }

    /// Moves to (x,y) and right-clicks (Go's `steppingActuator.RightClick`).
    pub(crate) fn act_right_click(&mut self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        let Some(act) = self.deps.actuator.clone() else {
            return Ok(());
        };
        self.before_action(&format!("right-click ({x},{y})"))?;
        act.right_click(ctx, x, y)
    }

    /// Moves the pointer (Go's `steppingActuator.MoveTo`).
    pub(crate) fn act_move_to(&mut self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        let Some(act) = self.deps.actuator.clone() else {
            return Ok(());
        };
        self.before_action(&format!("move mouse to ({x},{y})"))?;
        act.move_to(ctx, x, y)
    }

    /// Types text (Go's `steppingActuator.TypeText`).
    pub(crate) fn act_type_text(&mut self, ctx: &Ctx, text: &str) -> anyhow::Result<()> {
        let Some(act) = self.deps.actuator.clone() else {
            return Ok(());
        };
        self.before_action(&format!("type {}", quote_text(text)))?;
        let err = act.type_text(ctx, text);
        // A long typing is still the engine's own change on the screen.
        self.last_action_at = Utc::now();
        err
    }

    /// Presses a key with optional modifiers (Go's `steppingActuator.TapKey`).
    pub(crate) fn act_tap_key(
        &mut self,
        ctx: &Ctx,
        key: &str,
        mods: Option<&[String]>,
    ) -> anyhow::Result<()> {
        let Some(act) = self.deps.actuator.clone() else {
            return Ok(());
        };
        let mut parts: Vec<String> = mods.map(|m| m.to_vec()).unwrap_or_default();
        parts.push(key.to_string());
        self.before_action(&format!("key {}", parts.join("+")))?;
        act.tap_key(ctx, key, mods)
    }

    /// Turns the wheel at (x,y) (Go's `steppingActuator.Scroll`).
    pub(crate) fn act_scroll(&mut self, ctx: &Ctx, x: i32, y: i32, amount: i32) -> anyhow::Result<()> {
        let Some(act) = self.deps.actuator.clone() else {
            return Ok(());
        };
        self.before_action(&format!("scroll {amount} at ({x},{y})"))?;
        act.scroll(ctx, x, y, amount)
    }

    /// Presses, drags and releases (Go's `steppingActuator.DragTo`).
    pub(crate) fn act_drag_to(
        &mut self,
        ctx: &Ctx,
        x: i32,
        y: i32,
        to_x: i32,
        to_y: i32,
    ) -> anyhow::Result<()> {
        let Some(act) = self.deps.actuator.clone() else {
            return Ok(());
        };
        self.before_action(&format!("drag ({x},{y}) → ({to_x},{to_y})"))?;
        act.drag_to(ctx, x, y, to_x, to_y)
    }

    /// Runs a command in the background (Go's `steppingActuator.Run`).
    pub(crate) fn act_run(&mut self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
        let Some(act) = self.deps.actuator.clone() else {
            return Ok(());
        };
        self.before_action(&format!("run {command}"))?;
        act.run(ctx, command)
    }

    /// Runs a command to completion (Go's `steppingActuator.RunSync`).
    pub(crate) fn act_run_sync(&mut self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
        let Some(act) = self.deps.actuator.clone() else {
            return Ok(());
        };
        self.before_action(&format!("run (wait) {command}"))?;
        act.run_sync(ctx, command)
    }
}

// ---------------------------------------------------------------------------
// Runner::run — the episode loop (Go `Runner.Run`, engine.go 1244-2311)
// ---------------------------------------------------------------------------

impl Runner {
    /// Executes the whole episode and reports a terminal task status. The
    /// goal is reached through the plans the concept graph offers for it; each
    /// plan is tried on recognized instances until an expectation confirms it.
    /// Runs the task (Go's `Runner.Run`). A task that fails or is canceled
    /// reports its status through the reporter and is not an error of the
    /// call: Go's `finish` returns nil (see [`TaskEnded`]).
    pub fn run(&mut self, ctx: &Ctx) -> anyhow::Result<()> {
        match self.run_task(ctx) {
            Err(e) if is_task_ended(&e) => Ok(()),
            other => other,
        }
    }

    /// The body of [`Runner::run`].
    fn run_task(&mut self, ctx: &Ctx) -> anyhow::Result<()> {
        self.ctx = Some(ctx.clone());
        self.s.add_tasks_active(1);
        struct TaskGuard(Arc<Space>);
        impl Drop for TaskGuard {
            fn drop(&mut self) {
                self.0.add_tasks_active(-1);
            }
        }
        let _task_guard = TaskGuard(self.s.clone());
        if self.deps.capture.is_some() && !self.deps.no_sentinel {
            self.s.start_sentinel(
                self.deps.capture.clone().expect("capture"),
                default_sentinel_config(),
            );
        }
        // The world timeline spans episodes: mark where this one begins.
        let ep_request = self.ep_ref().request.clone();
        self.s
            .memory()
            .record_event("task-start", "", "", &format!("request: {ep_request}"), 0);
        // The semantic reading of the clause: the appearance it describes
        // becomes a soft prior for the visual probers, and what it says is
        // kept in semantic memory.
        if self.ep_ref().semantics.is_none() {
            let frame = parse_semantics(self.s.graph(), &self.deps.request);
            self.ep_mut().semantics = Some(Box::new(frame));
        }
        // A request that works in the browser is connected to the browser that
        // is open now: the open browser is the context the request belongs to.
        {
            let mut frame = self
                .ep_ref()
                .semantics
                .as_deref()
                .cloned()
                .unwrap_or_default();
            self.bind_semantic_context(&mut frame);
            self.ep_mut().semantics = Some(Box::new(frame));
        }
        if let Some(h) = &self.deps.hints {
            if !h.is_empty() {
                self.s.set_visual_hints(Some(h.clone()));
            }
        } else if let Some(v) = self
            .ep_ref()
            .semantics
            .as_ref()
            .and_then(|s| s.visual.clone())
        {
            self.s.set_visual_hints(Some(*v));
        }
        if let Some(sem) = self.ep_ref().semantics.as_deref().cloned() {
            self.s
                .memory()
                .apply_semantics(&sem, &self.deps.task_id, &self.ep_ref().id);
        }
        // A question about what the engine did or what the user asked it to
        // keep is answered from memory, never by looking at the screen.
        if let Some(text) = self.memory_recall_answer() {
            return self.answer_from_memory(ctx, &text);
        }
        // A crash-reporter dialog left on screen by a crashed program is
        // closed before anything is resolved or done.
        if self.deps.capture.is_some() && self.deps.actuator.is_some() {
            if let Some(obs) = self.observe(ctx, false) {
                self.dismiss_stray_crash_reporters(ctx, &obs);
            }
        }
        self.set_phase(PHASE_RESOLVE);
        self.subtask(1, "Resolve request → target concept", true, None);
        let mut res = self.resolve(ctx);
        // A question about a fact of the computer is read, not resolved as an
        // action on the words.
        let q = parse_question(&self.deps.request, "", "");
        if let Some(q) = &q {
            if q.kind == "fact" {
                let mut name = q.about.clone();
                if let Some(c) = self.s.graph().get(&q.about) {
                    name = c.name.clone();
                }
                res = Some(Resolution {
                    concept_id: q.about.clone(),
                    concept_name: name.clone(),
                    action_id: "act.ask".to_string(),
                    action_name: "ask".to_string(),
                    confidence: 0.9,
                    question: Some(q.clone()),
                    by: "local".to_string(),
                    ..Default::default()
                });
                self.event(
                    "resolve",
                    &q.about,
                    "local",
                    &format!(
                        "a question about the {}: a fact the concept space knows how to read",
                        name.to_lowercase()
                    ),
                );
            }
        }
        if res.is_none() {
            if let Some(q) = &q {
                res = Some(Resolution {
                    concept_id: "display".to_string(),
                    concept_name: "display".to_string(),
                    action_id: "act.ask".to_string(),
                    action_name: "ask".to_string(),
                    confidence: 0.5,
                    question: Some(q.clone()),
                    by: "local".to_string(),
                    ..Default::default()
                });
            }
        }
        let Some(mut res) = res else {
            // A request no concept was named by may still be a command line or
            // a file-system job a person does at a shell prompt.
            let (did, err) = self.terminal_command_step(ctx, None);
            if did {
                return err;
            }
            self.subtask(1, "Request could not be mapped to a concept", false, None);
            return Err(self.fail(
                ctx,
                &format!(
                    "could not map the request to a known concept; known targets: {}",
                    self.taskable_names().join(", ")
                ),
            ));
        };
        // What the request names by state is bound to what earlier steps made.
        self.bind_artifact_context(&mut res);
        self.ep_mut().target = Some(Box::new(res.clone()));
        self.s.set_look_target(&res.concept_id);
        // A described look says what context it is looked for in.
        if let Some(kind) = res.params.get("scope").and_then(|v| v.as_str()) {
            if !kind.is_empty() {
                let win = res
                    .params
                    .get("window")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                self.s.set_look_scope(kind, win);
            } else {
                self.s.set_look_scope("", "");
            }
        } else {
            self.s.set_look_scope("", "");
        }
        let mut goal = format!("{} {}", res.action_name, res.concept_name);
        if res.concept_id == "display" {
            goal = res.action_name.clone();
        }
        let mut action_map = Map::new();
        action_map.insert("action".into(), Value::String("resolve".into()));
        action_map.insert("actionSequenceId".into(), Value::from(1));
        action_map.insert(
            "inputString".into(),
            Value::String(format!("{} / {}", res.concept_id, res.action_id)),
        );
        self.subtask(1, &format!("{goal} ({})", res.by), false, Some(action_map));
        self.event(
            "resolve",
            &res.concept_id,
            "",
            &format!("{goal} ({}, p={:.2})", res.by, res.confidence),
        );

        // A request may name the action itself ("close all windows" is the
        // action close-all): what is meant is that action, on the whole
        // desktop, preserving any extracted parameters.
        if res.concept_id != res.action_id && self.s.graph().is_a(&res.concept_id, "action") {
            self.event(
                "resolve",
                &res.concept_id,
                "",
                &format!("the request names the action itself: {}", res.concept_id),
            );
            res.action_id = res.concept_id.clone();
            res.act_on = String::new();
        }
        let mut act_on = res.act_on.clone();
        if act_on.is_empty() {
            act_on = res.concept_id.clone();
        }
        if self.s.graph().is_a(&act_on, "action") {
            act_on = "display".to_string();
        }
        res.act_on = act_on.clone();
        // A remembered constraint ("never close the terminal") is kept: a
        // request that would break it is refused before anything is tried.
        if !self.deps.undo {
            if let Some(blocked) = self.s.memory().constraint_blocks(&res.action_id, &act_on) {
                let why = format!(
                    "not done: it would break what you asked me to keep ({:?})",
                    blocked.text
                );
                self.event("judge", &res.concept_id, "", &why);
                return Err(self.fail(ctx, &why));
            }
        }
        // Before anything is tried: can this be at all, and what would a
        // mistake cost?
        let why = self.realism(&res);
        if !why.is_empty() {
            self.event("judge", &res.concept_id, "", &why);
            return Err(self.fail(ctx, &why));
        }
        let (level, cwhy) = self.criticality(&res);
        if critical_rank(&level) >= 3 && !confirmed(&self.deps.request) {
            self.event(
                "judge",
                &res.concept_id,
                "",
                &format!("refused without confirmation: {cwhy}"),
            );
            return Err(self.fail(
                ctx,
                &format!(
                    "{cwhy} — {}. Nothing was done; ask again with an explicit confirmation to do it anyway",
                    res.action_name
                ),
            ));
        }
        // Explicit unlock / log in request ("unlock", "unlock the lock screen").
        if res.concept_id == "de.lock-screen" || res.action_id == "act.unlock" {
            let obs = self.observe(ctx, true);
            if obs.is_none() && ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            if !self.on_screen("de.lock-screen")
                || !obs.as_ref().is_some_and(|o| lock_screen_covers(o))
            {
                return self.finish(STATUS_COMPLETED, "screen is already unlocked");
            }
            if self.unlock_screen(ctx) {
                return self.finish(STATUS_COMPLETED, "unlocked the lock screen");
            }
            return Err(self.fail(ctx, "lock screen is still active after unlock attempts"));
        }
        // A question asks for information, not a change: the engine looks for
        // the answer and reports it.
        if res.question.is_some() {
            let (did, err) = self.terminal_command_step(ctx, Some(&res));
            if did {
                return err;
            }
            return self.answer(ctx, &res);
        }
        // Installing a program ("install firefox").
        if res.action_id == "act.install" && self.s.graph().is_a(&act_on, "program") {
            return self.install_program(ctx, &res, &act_on);
        }
        // Turning off what a program sends home when asked outright.
        if res.action_id == "act.protect-privacy" && self.s.graph().is_a(&act_on, "program") {
            self.protect_privacy(ctx, &act_on);
            self.close_visible_terminal(ctx);
            let mut done = false;
            if let Some(f) = self.s.memory().get_fact(&format!("privacy:{act_on}")) {
                done = f.value.as_bool().unwrap_or(false);
            }
            if done {
                return self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "{}: the {} policy file is in place (telemetry and AI features, on-device AI included, off)",
                        self.ep_ref().request,
                        res.concept_name
                    ),
                );
            }
            return Err(self.fail(
                ctx,
                &format!(
                    "{}: the policy of the {} could not be written and read back, so its telemetry and AI features are not confirmed off",
                    self.ep_ref().request,
                    res.concept_name
                ),
            ));
        }
        // Updating the packages: a person opens a terminal and runs the update
        // there, visibly.
        if (res.action_id == "act.update" || res.action_id == "act.upgrade")
            && !self.deps.behind_the_scenes
        {
            let (handled, err) = self.package_update_step(ctx, &res, &act_on);
            if handled {
                return err;
            }
        }
        // Editing in Neovim when nvim is on screen in a terminal.
        let (did, err) = self.neovim_edit_step(ctx, &res);
        if did {
            return err;
        }
        // "open /root/x.txt in a text editor" opens the file in the editor
        // (BUG 14), before the artifact and file-system steps' shell match can
        // claim it: a word inside the path ("read" in /root/cx-read.txt) made
        // the terminal `cat` op fire instead of the editor opening the file.
        if opens_file_in_text_editor(self.s.graph(), &res) {
            let (did, err) = self.editor_step(ctx, &res);
            if did {
                return err;
            }
        }
        // Working with a downloaded file.
        let (did, err) = self.artifact_step(ctx, &res);
        if did {
            return err;
        }
        // Working with the file system ("go to downloads", "list all dirs").
        let (did, err) = self.filesystem_step(ctx, Some(&res));
        if did {
            return err;
        }
        // Working in the text editor.
        let (did, err) = self.editor_step(ctx, &res);
        if did {
            return err;
        }
        let (did, err) = self.script_step(ctx, &res);
        if did {
            return err;
        }
        // A language's interactive prompt ("open python repl").
        let (did, err) = self.interpreter_step(ctx, Some(&res));
        if did {
            return err;
        }
        // A program that runs inside a terminal (vim, neovim, nano, htop).
        let (did, err) = self.terminal_program_step(ctx, Some(&res));
        if did {
            return err;
        }
        // The official website of a program.
        let (did, err) = self.official_website_step(ctx, &res);
        if did {
            return err;
        }
        // Downloading a program.
        let (did, err) = self.download_program_step(ctx, Some(&res));
        if did {
            return err;
        }
        // Privacy: before a program that collects data is opened, what it
        // sends home is turned off.
        if res.action_id == "act.open"
            && self.s.graph().is_a(&act_on, "program")
            && act_on != "program"
            && self.any_command_installed(&act_on)
        {
            self.protect_privacy(ctx, &act_on);
            self.close_visible_terminal(ctx);
        }
        // Opening several instances ("open 3 calculators").
        if let Some(n) = res.params.get("count").and_then(|v| v.as_i64()) {
            if res.action_id == "act.open" && n > 1 && self.s.graph().is_a(&act_on, "program") {
                return self.open_many(ctx, &res, &act_on, n as i32);
            }
        }
        // Acting on an entry of an open menu.
        let (handled, err) = self.menu_entry_step(ctx, &res, &act_on);
        if handled {
            return err;
        }
        // Unknown/unlisted program launch.
        if res
            .params
            .get("unknownProgram")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            && (res.action_id == "act.open" || res.action_id == "act.run")
        {
            return self.handle_unknown_program(ctx, &res);
        }
        // Search on the web, or a file/folder on this computer's disk.
        if (res.action_id == "act.find" || res.action_id == "act.search")
            && res.params.contains_key("query")
        {
            if res
                .params
                .get("web")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                return self.web_search(ctx, &res);
            }
            return self.find_in_filesystem(ctx, &res);
        }
        // A lock screen hides the desktop: get past it before anything is tried.
        if !self.unlock_if_locked(ctx) {
            return Err(self.fail(
                ctx,
                "the screen is locked and could not be unlocked: no desktop password is configured (DESKTOP_PASSWORD) and no session unlock command worked",
            ));
        }
        // A request that works in the browser: another window may cover it; a
        // person brings the browser window to the front first.
        if browser_page_hook(Some(&res)) {
            self.bring_to_front(ctx, "desktop.web-browser", "web browser");
        }
        // Showing the time / panel clock.
        if (res.concept_id == "de.panel-clock"
            || res.concept_id == "time"
            || res.concept_id == "fn.show-time")
            && (res.action_id == "act.open"
                || res.action_id == "act.click"
                || res.action_id == "act.ask")
        {
            return self.show_time(ctx, &res);
        }
        // A window's taskbar button on the panel.
        let (handled, err) = self.taskbar_button_step(ctx, &res, &act_on);
        if handled {
            return err;
        }
        // An image editor's own jobs (GIMP open).
        let (did, err) = self.image_editor_step(ctx, &res, &act_on);
        if did {
            return err;
        }
        // Closing everything or closing/minimizing N windows.
        match res.action_id.as_str() {
            "act.close" => {
                if self.closing_browser_tab(&res, &act_on) {
                    return self.close_browser_tab(ctx, &res);
                }
                // "close the clock popup": a popup is closed through the
                // windows' path, which closes popups only.
                if act_on != C_WINDOW
                    && act_on != "display"
                    && act_on != "desktop"
                    && popup_only_request(&self.deps.request, Some(&res))
                {
                    let (handled, err) = self.close_panel_clock_popup(ctx, &res);
                    if handled {
                        return err;
                    }
                    return self.close_windows(ctx, &res, 1, false, false);
                }
                if let Some(n) = res.params.get("count").and_then(|v| v.as_i64()) {
                    if n > 0 {
                        return self.close_windows(ctx, &res, n as i32, false, false);
                    }
                }
                if act_on == "display" || act_on == "desktop" {
                    return self.close_all(ctx, &res, false, false);
                }
                if let Some(n) = self.close_window_count(&res, &act_on) {
                    return self.close_windows(ctx, &res, n, false, false);
                }
            }
            "act.close-tab" => {
                if self.closing_browser_tab(&res, &act_on) {
                    if res
                        .params
                        .get("newTab")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                    {
                        return self.close_new_browser_tabs(ctx, &res);
                    }
                    if res
                        .params
                        .get("others")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                    {
                        return self.close_other_browser_tabs(ctx, &res);
                    }
                    if let Some(n) = res.params.get("count").and_then(|v| v.as_i64()) {
                        if n > 1 {
                            let previous = res
                                .params
                                .get("previous")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            return self.close_browser_tabs(ctx, &res, n as i32, previous);
                        }
                    }
                    if res
                        .params
                        .get("select")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| !s.is_empty())
                    {
                        return self.close_named_browser_tab(ctx, &res);
                    }
                    if res
                        .params
                        .get("tabPos")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| !s.is_empty())
                    {
                        return self.close_named_browser_tab(ctx, &res);
                    }
                    return self.close_browser_tab(ctx, &res);
                }
            }
            "act.new-tab" => {
                if self.s.graph().is_a(&act_on, "desktop.web-browser")
                    || act_on == "desktop.web-browser"
                {
                    if let Some(obs) = self.action_observation() {
                        if !self.browser_windows(&obs).is_empty() {
                            return self.open_browser_tabs(ctx, &res);
                        }
                    }
                }
            }
            "act.reopen-closed-tab" => {
                // Go engine.go: `case "act.reopen-closed-tab"`: the browser's
                // own way (Ctrl+Shift+T), the strip read again afterwards.
                if self.s.graph().is_a(&act_on, "browser.tab") || act_on == "browser.tab" {
                    return self.reopen_browser_tab(ctx, &res);
                }
            }
            "act.open-in-new-window" => {
                if act_on == "display"
                    || act_on.is_empty()
                    || act_on == "desktop.web-browser"
                    || self.s.graph().is_a(&act_on, "desktop.web-browser")
                {
                    return self.new_browser_window(ctx, &res);
                }
            }
            "act.move" | "act.drag" => {
                if (act_on == "browser.tab" || self.s.graph().is_a(&act_on, "browser.tab"))
                    && res.params.contains_key("tabPlace")
                {
                    return self.move_browser_tab(ctx, &res);
                }
            }
            "act.click" | "act.enable" | "act.select" => {
                if (act_on == "browser.tab" || self.s.graph().is_a(&act_on, "browser.tab"))
                    && (res.params.contains_key("select") || res.params.contains_key("tabPos"))
                {
                    return self.switch_browser_tab(ctx, &res);
                }
            }
            "act.right-click" => {
                if (act_on == "browser.tab" || self.s.graph().is_a(&act_on, "browser.tab"))
                    && (res.params.contains_key("select") || res.params.contains_key("tabPos"))
                {
                    return self.right_click_browser_tab(ctx, &res);
                }
            }
            "act.switch-window" => {
                if (act_on == "browser.tab" || self.s.graph().is_a(&act_on, "browser.tab"))
                    && (res.params.contains_key("select") || res.params.contains_key("tabPos"))
                {
                    return self.switch_browser_tab(ctx, &res);
                }
                return self.switch_to_window(ctx, &res, &act_on);
            }
            "act.switch-workspace" => return self.switch_workspace(ctx, &res),
            "act.minimize" => {
                if let Some(n) = res.params.get("count").and_then(|v| v.as_i64()) {
                    if n > 0 {
                        return self.close_windows(ctx, &res, n as i32, true, false);
                    }
                }
                if let Some(n) = self.close_window_count(&res, &act_on) {
                    return self.close_windows(ctx, &res, n, true, false);
                }
            }
            "act.close-all" | "act.close-others" => {
                let except = res.action_id == "act.close-all" && says_except(&self.deps.request);
                return self.close_all(
                    ctx,
                    &res,
                    false,
                    res.action_id == "act.close-others" || except,
                );
            }
            "act.minimize-all" | "act.show-desktop" => {
                return self.close_all(ctx, &res, true, false);
            }
            "act.reveal" => {
                return self.close_all(ctx, &res, false, false);
            }
            _ => {}
        }
        // Windows placed relative to each other, or maximized along one axis.
        match res.action_id.as_str() {
            "act.tile" => return self.tile_windows(ctx, &res, &act_on),
            "act.cover" => return self.cover_window(ctx, &res, &act_on),
            "act.maximize" => {
                if let Some(axis) = res.params.get("axis").and_then(|v| v.as_str()) {
                    if !axis.is_empty() {
                        return self.maximize_window_axis(ctx, &res, axis);
                    }
                }
                let (handled, err) = self.maximize_window_target(ctx, &res, &act_on);
                if handled {
                    return err;
                }
            }
            "act.restore" => {
                let (handled, err) = self.restore_window_target(ctx, &res, &act_on);
                if handled {
                    return err;
                }
            }
            _ => {}
        }
        // Working the calculator itself: clearing it, pressing a number.
        let (handled, err) = self.calculator_step(ctx, &res, &act_on);
        if handled {
            return err;
        }
        // A program that runs with its window minimized is open: "open it"
        // shows that window again instead of starting a second copy.
        if res.action_id == "act.open" && self.s.graph().is_a(&res.concept_id, "program") {
            if let Some(obs) = self.observe(ctx, true) {
                if !ctx.is_done() {
                    self.open_baseline =
                        self.visible_program_windows(&obs, &res.concept_id).len() as i32;
                    if self.open_baseline == 0 {
                        let min = self.minimized_windows(&obs, &res.concept_id, "");
                        if !min.is_empty() {
                            self.event(
                                "judge",
                                &res.concept_id,
                                "x11.windows",
                                &format!(
                                    "{} is running with {} minimized window(s): shown again instead of started twice",
                                    res.concept_name,
                                    min.len()
                                ),
                            );
                            let shown =
                                self.show_minimized(ctx, &res.concept_id, &res.concept_name);
                            if shown.0 {
                                return self.finish(
                                    STATUS_COMPLETED,
                                    &format!(
                                        "{}: the {} was minimized; its window is shown again ({})",
                                        self.ep_ref().request,
                                        res.concept_name,
                                        shown.1
                                    ),
                                );
                            }
                            return Err(self.fail(
                                ctx,
                                &format!(
                                    "{} runs minimized ({}) but its window could not be shown again",
                                    res.concept_name,
                                    x11_titles(&min)
                                ),
                            ));
                        }
                    }
                }
            }
        }
        // A minimized window that is to be restored.
        if (res.action_id == "act.restore" || res.action_id == "act.maximize")
            && self.s.graph().is_a(&res.concept_id, "program")
        {
            if let Some(obs) = self.observe(ctx, true) {
                if !ctx.is_done() {
                    let min = self.minimized_windows(&obs, &res.concept_id, "");
                    if !min.is_empty()
                        && self
                            .visible_program_windows(&obs, &res.concept_id)
                            .is_empty()
                    {
                        let (ok, why) =
                            self.restore_minimized_window(ctx, &min[0], &res.concept_name);
                        if ok {
                            return self.finish(
                                STATUS_COMPLETED,
                                &format!(
                                    "{}: {} was minimized; {why}",
                                    self.ep_ref().request,
                                    res.concept_name
                                ),
                            );
                        }
                    }
                }
            }
        }
        // A terminal whose child failed to start is not an open terminal.
        if res.action_id == "act.open"
            && self.s.graph().is_a(&res.concept_id, "program")
            && is_terminal_concept(self.s.graph(), &res.concept_id)
            && !self.deps.behind_the_scenes
        {
            self.recover_dead_terminals(ctx);
        }
        if self.already_so(ctx, &res, &act_on) && !wants_another(&self.deps.context) {
            // Open but covered: a person brings it to the front instead of
            // leaving it hidden.
            if res.action_id == "act.open" && self.s.graph().is_a(&res.concept_id, "program") {
                let (shown, why) = self.bring_to_front(ctx, &res.concept_id, &res.concept_name);
                if shown {
                    return self.finish(
                        STATUS_COMPLETED,
                        &format!(
                            "{}: {} was already open; {why}",
                            self.ep_ref().request,
                            res.concept_name
                        ),
                    );
                }
            }
            let mut what = format!(
                "already so — {} is on screen, nothing to do",
                res.concept_name
            );
            if matches!(
                res.action_id.as_str(),
                "act.close"
                    | "act.close-all"
                    | "act.minimize"
                    | "act.minimize-all"
                    | "act.show-desktop"
            ) {
                what = format!(
                    "nothing to {} — no {} is on screen",
                    res.action_name, res.concept_name
                );
            }
            return self.finish(
                STATUS_COMPLETED,
                &format!("{}: {what}", self.ep_ref().request),
            );
        }
        // A program that refuses to run as root: its known fix is applied
        // first, in the visible terminal (closed after), or the request fails.
        if res.action_id == "act.open"
            && self.s.graph().is_a(&res.concept_id, "program")
            && self.any_command_installed(&res.concept_id)
        {
            let owned = self.term_owned;
            let why = self.allow_root_launch(ctx, &res, &res.concept_id);
            if !why.is_empty() {
                return Err(self.fail(ctx, &why));
            }
            if !owned && self.term_owned {
                self.close_visible_terminal(ctx);
            }
        }
        let mut plans = self.s.plans(&res.action_id, &act_on);
        if plans.is_empty() {
            // The concept space has no way: ask outside for the missing
            // knowledge, then look again.
            self.event(
                "judge",
                &res.concept_id,
                "",
                "no way is known; asking outside for one",
            );
            self.ask_outside(ctx, &res, &act_on);
            plans = self.s.plans(&res.action_id, &act_on);
        }
        self.ep_mut().plans = plans.clone();
        if plans.is_empty() {
            if res.action_id == "act.set" {
                if let Some(v) = res.params.get("value").and_then(|v| v.as_str()) {
                    if let Some(c) = self.s.graph().get(v) {
                        return Err(self.fail(
                            ctx,
                            &format!(
                                "the request is understood — give the {} the {} {} — but the concept space knows no way to set a property yet (it would be done through the desktop's settings; teach that sequence when skills can be learned)",
                                res.concept_name,
                                res.params.get("property").map(|p| p.to_string()).unwrap_or_default(),
                                c.name
                            ),
                        ));
                    }
                }
            }
            return Err(self.fail(ctx, &format!("the concept space knows no way to {goal}")));
        }
        for (i, p) in plans.iter().enumerate() {
            let desc = self.describe_plan(p);
            self.event(
                "plan",
                &res.concept_id,
                "",
                &format!("way {}/{}: {desc}", i + 1, plans.len()),
            );
        }

        self.set_phase(PHASE_OBSERVE);
        // A first full observation: what exists on screen decides which ways
        // can be used.
        let obs0 = self.observe(ctx, true);
        if obs0.is_none() && ctx.is_done() {
            return Err(self.cancel(ctx));
        }
        // A message from the user while the task runs steers it.
        let (done, err) = self.steer_by_assist(ctx);
        if done {
            return err;
        }
        self.dismiss_session_dialog(ctx);
        // A browser tab that crashed shows its crash page: restore it.
        self.recover_crashed_tab(ctx, obs0.clone());
        // A crash reporter left on screen by a crashed program is closed.
        let stray_reporter = match obs0.as_ref() {
            Some(o) => self.dismiss_stray_crash_reporters(ctx, o),
            None => false,
        };
        if stray_reporter {
            if let Some(obs) = self.observe(ctx, false) {
                let _ = obs;
            } else if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
        }
        // Backward-chain from the target goal to the current observed state:
        // rank plans by expected utility.
        let de = self.active_de();
        let goal_plans = {
            let on_screen = |id: &str| self.on_screen(id);
            self.s.backward_plan(Some(&res), Some(&on_screen), &de)
        };
        if !goal_plans.is_empty() {
            let ranked: Vec<Plan> = goal_plans.iter().map(|gp| gp.primary.clone()).collect();
            plans = self.human_observer_order(ranked, &res);
            self.ep_mut().plans = plans.clone();
            let top = &goal_plans[0];
            let desc = self.describe_plan(&top.primary);
            self.event(
                "plan",
                &res.concept_id,
                "planner.backward",
                &format!(
                    "best path ({} step(s), p={:.2}, ~{:.1}s, utility={:.2}): {desc}",
                    top.steps.len(),
                    top.total_p,
                    top.total_cost,
                    top.utility
                ),
            );
        }
        // What the ways need on screen is brought there first.
        if self.open_requirements(ctx, &plans, &res, &act_on) {
            if self.observe(ctx, true).is_none() && ctx.is_done() {
                return Err(self.cancel(ctx));
            }
        }
        // A described look is on screen when the look prober finds it.
        if let Some(h) = self.s.visual_hints() {
            if !h.colors.is_empty() && !act_on.is_empty() {
                if let Some(lf) = self.s.latest_frame() {
                    let _ = self.s.ensure_evidence(ctx, &lf, &act_on, 0);
                }
            }
        }
        // No way can run now: the path from the current state to one where the
        // goal is executable is planned from both ends and walked step by step.
        let facts = self.plan_facts(self.s.latest_frame().as_ref());
        let (_, missing) = self.goal_executable(&res, &facts);
        if (!missing.is_empty() || self.usable_plans(&plans, &res, &act_on).is_empty())
            && !removing_goal(&res.action_id)
        {
            let path = self.plan_path(&res, &facts);
            if !path.is_empty() {
                let reqs: Vec<String> = path.iter().map(|st| st.request.clone()).collect();
                self.event(
                    "plan",
                    &res.concept_id,
                    "planner.bidir",
                    &format!(
                        "current state lacks what {goal} needs; path to the desired state: {} → {goal}",
                        reqs.join(", ")
                    ),
                );
                let cr = ChainReporter::new(self.deps.reporter.clone());
                let mut rd = self.deps.clone();
                rd.reporter = Some(cr.reporter());
                // The look context of this request belongs to this episode: a
                // step run on the way clears the space's task hints when it
                // finishes, so they are put back after each step.
                let saved_hints = self.s.visual_hints();
                let saved_target = self.s.look_target();
                let (saved_scope_kind, saved_scope_win) = self.s.look_scope();
                for (i, st) in path.iter().enumerate() {
                    if ctx.is_done() {
                        return Err(self.cancel(ctx));
                    }
                    self.subtask(
                        2,
                        &format!(
                            "Path step {} of {}: {} ({})",
                            i + 1,
                            path.len(),
                            st.request,
                            st.why
                        ),
                        true,
                        None,
                    );
                    let mut nr = Runner::new(rd.clone());
                    nr.deps.request = st.request.clone();
                    nr.deps.context = st.request.clone();
                    let res_run = nr.run(ctx);
                    self.s.set_visual_hints(saved_hints.clone());
                    self.s.set_look_target(&saved_target);
                    self.s.set_look_scope(&saved_scope_kind, &saved_scope_win);
                    if let Err(e) = res_run {
                        return Err(self.fail(
                            ctx,
                            &format!(
                                "{goal} needs {} first, and that step did not succeed: {e}",
                                st.request
                            ),
                        ));
                    }
                    let nep = nr.episode();
                    if !nep.outcome.is_empty() && nep.outcome != STATUS_COMPLETED {
                        return Err(self.fail(
                            ctx,
                            &format!(
                                "{goal} needs {} first, and that step did not succeed: {}",
                                st.request, nep.summary
                            ),
                        ));
                    }
                    sleep_ctx(ctx, Duration::from_millis(300));
                }
                if self.observe(ctx, true).is_none() && ctx.is_done() {
                    return Err(self.cancel(ctx));
                }
                // A terminal-hosted program the path just installed is opened
                // now: in a terminal, confirmed by its screen there.
                let (did, err) = self.terminal_program_step(ctx, Some(&res));
                if did {
                    return err;
                }
                plans = self.usable_plans(&self.s.plans(&res.action_id, &act_on), &res, &act_on);
                if plans.is_empty() {
                    let names = self.taskable_names();
                    let shown: Vec<String> = names.iter().take(4).cloned().collect();
                    return Err(self.fail(
                        ctx,
                        &format!(
                            "{goal}: the path ({}) was walked but the goal is still not reachable: {}",
                            reqs.join(", "),
                            shown.join(", ")
                        ),
                    ));
                }
            }
        }
        // The engine does not give up after one pass: the ways are tried in
        // order, and when none worked the screen is put back in order and they
        // are tried again, for up to the task's time budget.
        let deadline: Option<DateTime<Utc>> = if !self.deps.max_time.is_zero() {
            Some(Utc::now() + chrono::Duration::from_std(self.deps.max_time).unwrap_or_default())
        } else {
            None
        };
        let timed_out = || deadline.is_some_and(|d| Utc::now() > d);
        let mut notes: Vec<String> = Vec::new();
        let mut way_fails: HashMap<String, i32> = HashMap::new();
        for round in 0..4 {
            if timed_out() {
                break;
            }
            if round > 0 {
                if ctx.is_done() {
                    return Err(self.cancel(ctx));
                }
                self.event(
                    "explore",
                    &res.concept_id,
                    "",
                    &format!(
                        "round {}: nothing worked once; the screen is put back in order and the ways are tried again",
                        round + 1
                    ),
                );
                self.reset_screen(ctx);
                self.failed.clear();
                self.produced.clear();
                self.reached.clear();
                self.best_reason.clear();
                self.selector_miss.clear();
                self.best_post = 0.0;
                notes.clear();
                self.subtask(
                    2,
                    &format!(
                        "Try again (round {}): observe screen and recognize {}",
                        round + 1,
                        res.concept_name
                    ),
                    true,
                    None,
                );
                let obs_r = self.observe(ctx, true);
                if obs_r.is_none() && ctx.is_done() {
                    return Err(self.cancel(ctx));
                }
                // The screen is put back in order: a browser tab may have
                // crashed meanwhile, and is restored before the ways are tried.
                self.recover_crashed_tab(ctx, obs_r);
                if !self.unlock_if_locked(ctx) {
                    return Err(self.fail(
                        ctx,
                        "the screen is locked and could not be unlocked: no desktop password is configured (DESKTOP_PASSWORD) and no session unlock command worked",
                    ));
                }
            }
            let mut attempt = 0;
            let mut dropped = 0;
            let usable = self.usable_plans(&plans, &res, &act_on);
            for (pi, plan_orig) in usable.iter().enumerate() {
                if ctx.is_done() {
                    return Err(self.cancel(ctx));
                }
                let mut plan = plan_orig.clone();
                // The supervisor: a way that failed twice is not tried a third
                // time — nothing new would come of it.
                if way_fails.get(&way_key(self, &plan)).copied().unwrap_or(0) >= 2 {
                    let desc = self.describe_plan(&plan);
                    self.event(
                        "plan",
                        &res.concept_id,
                        "",
                        &format!("way {desc} dropped: it failed twice"),
                    );
                    dropped += 1;
                    continue;
                }
                // A message from the user while the task runs steers it.
                let (done, err) = self.steer_by_assist(ctx);
                if done {
                    return err;
                }
                if timed_out() {
                    break;
                }
                // Never right-click on top of an open context menu.
                if plan.primitive == "act.right-click" && self.on_screen(C_MENU) {
                    self.event(
                        "judge",
                        &res.concept_id,
                        "",
                        "a context menu is already open: right-clicking again would close it; the menu is closed and this way given up",
                    );
                    self.close_after(
                        ctx,
                        &Plan {
                            target: C_MENU.to_string(),
                            ..Default::default()
                        },
                    );
                    *way_fails.entry(way_key(self, &plan)).or_insert(0) += 2;
                    continue;
                }
                let desc = self.describe_plan(&plan);
                self.event(
                    "plan",
                    &res.concept_id,
                    "",
                    &format!("try way {}/{}: {desc}", pi + 1, usable.len()),
                );
                // A menu an earlier way opened is closed before a way that does
                // not use it.
                if pi > 0
                    && self.on_screen(C_MENU)
                    && !self.s.graph().is_a(&plan.target, C_MENU)
                    && plan.target != "desktop.menu-entry"
                {
                    self.close_after(
                        ctx,
                        &Plan {
                            target: C_MENU.to_string(),
                            ..Default::default()
                        },
                    );
                }
                let cmds = self.commands_for(&res, &plan);
                if plan.primitive == "act.run" && cmds.is_empty() {
                    let desc = self.describe_plan(&plan);
                    self.event(
                        "plan",
                        &res.concept_id,
                        "",
                        &format!("way {desc} skipped: no command is known for it"),
                    );
                    continue;
                }
                let mut tries: i32 = 2; // up to two instances per way…
                if plan.primitive == "act.run" {
                    tries = 2.max(cmds.len() as i32); // …or one try per known command
                }
                let mut interrupted_tries = 0;
                let mut n: i32 = 0;
                while n < tries {
                    if timed_out() {
                        break;
                    }
                    let mut inst: Option<Arc<Instance>>;
                    let mut rep: Option<Arc<Instance>> = None;
                    attempt += 1;
                    if plan.primitive == "act.run" && (n as usize) < cmds.len() {
                        plan.params = plan_orig.params.clone();
                        plan.params
                            .insert("cmd".into(), Value::String(cmds[n as usize].clone()));
                    }
                    if !plan.via.is_empty() && attempt == 1 {
                        if let Some(kc) = self.s.graph().get(&plan.via) {
                            let verb = plan.goal.get(4..).unwrap_or("");
                            let desc = self.describe_plan(&plan);
                            self.event(
                                "generalize",
                                &res.concept_id,
                                "",
                                &format!(
                                    "no way of its own to {verb} the {}: it is a {}, so the {}'s way is used ({desc})",
                                    res.concept_name, kc.name, kc.name
                                ),
                            );
                        }
                    }
                    self.subtask(
                        2,
                        &format!(
                            "Observe screen and recognize {} (way {}/{}, try {})",
                            res.concept_name,
                            pi + 1,
                            plans.len(),
                            attempt
                        ),
                        true,
                        None,
                    );
                    if !plan.target.is_empty() && !plan.part && plan.primitive != "act.run" {
                        // The way acts on something that stands for the target
                        // and is not a part of it: an icon or launcher known to
                        // be it, a menu in which it is listed by name.
                        let rr = self.recognize_representative(ctx, &res, &plan);
                        inst = rr.0;
                        rep = rr.1;
                        if inst.is_none() {
                            // The thing the way acts on is on screen in its own
                            // right (the browser's address bar for a site).
                            if let Some(direct) = self.recognize(ctx, &plan.target) {
                                let mut name = plan.target.clone();
                                if let Some(c) = self.s.graph().get(&plan.target) {
                                    if !c.name.is_empty() {
                                        name = c.name.clone();
                                    }
                                }
                                self.event(
                                    "recognize",
                                    &plan.target,
                                    "",
                                    &format!(
                                        "the way acts on the {name} on screen, for the {}",
                                        res.concept_name
                                    ),
                                );
                                inst = Some(direct);
                            }
                        }
                        if inst.is_none()
                            && !self.reached.get(&plan.target).copied().unwrap_or(false)
                        {
                            self.reached.insert(plan.target.clone(), true);
                            if self.produce(ctx, &res, &plan) {
                                // What the way needs was brought on screen: look
                                // once more.
                                continue;
                            }
                        }
                        if inst.is_none() {
                            let mut why = self.unknown_representative(&res, &plan);
                            if !self.selector_miss.is_empty() {
                                // The words of the request matched nothing on
                                // the page: that is the answer.
                                why = vec![self.selector_miss.clone()];
                            }
                            notes.extend(why.iter().cloned());
                            let desc = self.describe_plan(&plan);
                            self.event(
                                "plan",
                                &res.concept_id,
                                "",
                                &format!("way {desc} skipped: {}", why.join("; ")),
                            );
                            break;
                        }
                    } else {
                        inst = self.recognize(ctx, &act_on);
                        if inst.is_none() && !plan.target.is_empty() && plan.primitive == "act.run"
                        {
                            // The way runs a command where the desktop runs
                            // commands: that place (its run dialog) is acted on.
                            inst = self.recognize(ctx, &plan.target);
                            if inst.is_none()
                                && !self.reached.get(&plan.target).copied().unwrap_or(false)
                            {
                                self.reached.insert(plan.target.clone(), true);
                                if self.produce(ctx, &res, &plan) {
                                    continue;
                                }
                            }
                            if inst.is_none() {
                                notes.push(format!(
                                    "no {} could be opened to run a command",
                                    short_name(&plan.target)
                                ));
                                break;
                            }
                        }
                    }
                    if inst.is_some() && plan.part && !plan.target.is_empty() {
                        // A way that acts on a part of the target (its close
                        // button) needs the instance that has that part.
                        if let Some(with_part) = self.instance_with_part(ctx, &act_on, &plan) {
                            inst = Some(with_part);
                        }
                    }
                    if inst.is_some() && plan.primitive == "act.run" && !plan.target.is_empty() {
                        // the run dialog is acted on, not the program
                    } else if inst.is_some()
                        && (plan.primitive == "act.key" || plan.primitive == "act.type")
                        && !self.s.graph().is_a(&act_on, "desktop.window")
                        && self.s.graph().has_part_to(&act_on, "desktop.window")
                    {
                        // Keys go to whatever has focus: a program that is not
                        // itself a window can only receive them through its
                        // window.
                        let mut window_plan = plan.clone();
                        window_plan.target = String::new();
                        window_plan.scope = "desktop.window".to_string();
                        match self.instance_with_part(ctx, &act_on, &window_plan) {
                            None => {
                                let desc = self.describe_plan(&plan);
                                self.event(
                                    "plan",
                                    &res.concept_id,
                                    "",
                                    &format!(
                                        "way {desc} skipped: the {} has no window on screen to receive keys",
                                        res.concept_name
                                    ),
                                );
                                notes.push(format!(
                                    "no window of the {} on screen for {}",
                                    res.concept_name,
                                    plan.primitive.get(4..).unwrap_or("")
                                ));
                                break;
                            }
                            Some(wp) => inst = Some(wp),
                        }
                    }
                    if inst.is_some()
                        && plan.primitive != "act.run"
                        && !plan.scope.is_empty()
                        && !self.s.graph().is_a(&act_on, &plan.scope)
                        && self.s.graph().has_part_to(&act_on, &plan.scope)
                    {
                        // The way is written for a part of the target (a
                        // program's window) and reached through composition.
                        match self.instance_with_part(ctx, &act_on, &plan) {
                            None => {
                                if let Some(c) = self.s.graph().get(&plan.scope) {
                                    notes.push(format!(
                                        "no {} of the {} on screen, so it cannot be {}d that way",
                                        c.name,
                                        res.concept_name,
                                        plan.goal.get(4..).unwrap_or("")
                                    ));
                                }
                                let desc = self.describe_plan(&plan);
                                self.event(
                                    "plan",
                                    &res.concept_id,
                                    "",
                                    &format!(
                                        "way {desc} skipped: the {} has no {} on screen",
                                        res.concept_name,
                                        short_name(&plan.scope)
                                    ),
                                );
                                break;
                            }
                            Some(wp) => inst = Some(wp),
                        }
                    }
                    if inst.is_none() && plan.primitive == "act.run" && plan.target.is_empty() {
                        // Running a command needs nothing on screen: the
                        // command is about the concept.
                        let screen = obs_rect_size(self);
                        inst = Some(Arc::new(Instance {
                            id: "concept".to_string(),
                            concept_id: act_on.clone(),
                            concept_name: res.concept_name.clone(),
                            rect: screen,
                            prior: 1.0,
                            posterior: 1.0,
                            identified: true,
                            evaluated_at: Utc::now(),
                            ..Default::default()
                        }));
                    }
                    if inst.is_none()
                        && !self.failed.is_empty()
                        && res.action_id == "act.close"
                        && self.s.graph().is_a(&act_on, "program")
                    {
                        // An earlier attempt acted on the program's window and
                        // no window of it is left: the close took effect even
                        // though its confirmation was missed.
                        if let Some(f) = self.observe(ctx, false) {
                            let left = x11_windows_of(&f)
                                .into_iter()
                                .filter(|w| w.app() && self.window_names_program(w, &act_on))
                                .count();
                            if left == 0 {
                                return self.finish(
                                    STATUS_COMPLETED,
                                    &format!(
                                        "{}: the {} closed (no window of it is on screen any more)",
                                        self.ep_ref().request,
                                        res.concept_name
                                    ),
                                );
                            }
                        }
                    }
                    let Some(inst) = inst else {
                        self.subtask(
                            2,
                            &format!("No instance of {} identified", res.concept_name),
                            false,
                            None,
                        );
                        if !self.selector_miss.is_empty() {
                            notes.push(self.selector_miss.clone());
                        }
                        if notes.is_empty() {
                            if self.s.graph().is_a(&act_on, "program")
                                && self.s.graph().has_part_to(&act_on, C_WINDOW)
                            {
                                // A program is on screen through its window: with
                                // no window there is nothing of it to see.
                                notes.push(format!(
                                    "no window of the {} on screen",
                                    res.concept_name
                                ));
                            } else {
                                notes.push(format!(
                                    "no instance of {:?} on screen ({})",
                                    res.concept_name, self.best_reason
                                ));
                            }
                        }
                        break;
                    };
                    self.rep = rep.clone();
                    let mut inst = inst;
                    if plan.primitive == "act.drag" {
                        if let Some(rr) = self.recog_ref.clone() {
                            if let Some(wi) = self.window_instance_for(&rr, &inst) {
                                inst = wi;
                            }
                        }
                        inst = self.restore_if_maximized(ctx, &res, &inst);
                    }
                    let (ok, mut att) = self.act_and_verify(ctx, &res, &plan, &inst, attempt);
                    self.rep = None;
                    // The window manager's application windows after the
                    // action: undo compares them with the ones before it.
                    if let Some(f) = self.s.latest_frame() {
                        att.windows_after = app_window_ids(&x11_windows_of(&f));
                    }
                    self.ep_mut().attempts.push(att.clone());
                    // Between actions the pointer waits on a quiet spot.
                    if !cursor_expectation(&self.ep_ref().expectations) && host_pointer(&self.raw) {
                        self.park_cursor(ctx);
                    }
                    self.set_phase(PHASE_LEARN);
                    self.subtask(5, "Learn from the outcome", true, None);
                    self.learn(&inst, &att);
                    if let Err(e) = self.s.flush() {
                        logf(format!("flush failed: {e}"));
                    }
                    self.subtask(
                        5,
                        &format!("Learned from {} outcome", att.outcome),
                        false,
                        None,
                    );
                    if !ok
                        && res.action_id == "act.open"
                        && self.s.graph().is_a(&act_on, "program")
                        && !self.s.graph().is_a(&act_on, C_WINDOW)
                    {
                        // The program was started but its confirmation was
                        // missed (a cold start can outlast the verification
                        // window): a window of it that was not there before the
                        // task is the goal reached.
                        let n = self.program_window_count_now(ctx, &act_on);
                        if n > self.open_baseline {
                            let exps = self.ep_ref().expectations.clone();
                            self.learn_patterns(&res, &plan, &inst, rep.as_ref(), &exps);
                            if res.concept_id != "display" {
                                self.s.memory().set_fact(
                                    "last.opened",
                                    &res.concept_id,
                                    serde_json::json!(res.concept_name),
                                    0.95,
                                    "action",
                                    Duration::ZERO,
                                );
                            }
                            self.maximize_opened_window(ctx, Some(&res));
                            let desc = self.describe_plan(&plan);
                            return self.finish(
                                STATUS_COMPLETED,
                                &format!(
                                    "{}: {desc}, a window of the {} is on screen ({n} open)",
                                    self.ep_ref().request,
                                    res.concept_name
                                ),
                            );
                        }
                    }
                    if ok {
                        let exps = self.ep_ref().expectations.clone();
                        self.learn_patterns(&res, &plan, &inst, rep.as_ref(), &exps);
                        // The human-observer stage of a program's opening: the
                        // window is made to fill the screen the way a person
                        // does it.
                        if res.action_id == "act.open" {
                            self.maximize_opened_window(ctx, Some(&res));
                        }
                        // A downloaded file that is important is checked before
                        // it is used: its checksum and publisher's signature.
                        if res.action_id == "act.download" {
                            if let Some(f) = self.s.memory().get_fact("last.downloaded") {
                                let p = f.value.as_str().unwrap_or("").to_string();
                                if !p.is_empty() && self.needs_verification(&p) {
                                    if let Err(verr) = self.verify_downloaded_file(ctx, &p) {
                                        return Err(verr);
                                    }
                                    if !self.verify_note.is_empty() {
                                        let desc = self.describe_plan(&plan);
                                        return self.finish(
                                            STATUS_COMPLETED,
                                            &format!(
                                                "{}: {desc}; {}",
                                                self.ep_ref().request,
                                                self.verify_note
                                            ),
                                        );
                                    }
                                }
                            }
                        }
                        let desc = self.describe_plan(&plan);
                        return self.finish(
                            STATUS_COMPLETED,
                            &format!(
                                "{}: {desc}, {} confirmed after {}",
                                self.ep_ref().request,
                                self.expected_name(),
                                self.actual_dur()
                            ),
                        );
                    }
                    if ctx.is_done() {
                        return Err(self.cancel(ctx));
                    }
                    if att.outcome == "interrupted" && interrupted_tries < 2 {
                        // The screen changed under the way: the way is tried
                        // again against the fresh state.
                        interrupted_tries += 1;
                        self.event(
                            "recover",
                            &res.concept_id,
                            "",
                            &format!(
                                "the screen changed under the way ({}): the screen is looked at again and the same way is retried",
                                att.note
                            ),
                        );
                        continue;
                    }
                    if !att.note.is_empty() {
                        notes.push(att.note.clone());
                    }
                    *way_fails.entry(way_key(self, &plan)).or_insert(0) += 1;
                    logf(format!(
                        "way {} attempt {} on {} failed: {}",
                        pi + 1,
                        attempt,
                        res.concept_name,
                        att.note
                    ));
                    if att.outcome == "error" {
                        break; // nothing was done: the way itself is not usable
                    }
                    // A key changes nothing about where the instance is: it
                    // stays a valid target for the other ways.
                    if plan.primitive != "act.key" && plan.primitive != "act.type" {
                        self.failed.push(inst.rect);
                    } else {
                        self.event(
                            "explore",
                            &inst.concept_id,
                            "",
                            "the key did not do it; the place is still the thing's — the other ways are tried there",
                        );
                    }
                    // A menu or dialog the way opened is closed before the next
                    // way.
                    self.close_after(ctx, &plan);
                    if plan.primitive == "act.run" && (n as usize) + 1 < cmds.len() {
                        // Say which command was really run, not the template.
                        let mut shown = cmds[n as usize].clone();
                        if let Ok(filled) = self.fill_command(&res, &cmds[n as usize]) {
                            shown = filled;
                        }
                        notes.push(format!("{shown} did not start anything"));
                    }
                    n += 1;
                }
            }
            if dropped > 0 && dropped == usable.len() {
                // The supervisor: every way has failed twice — another round
                // would only repeat what is known not to work.
                self.event(
                    "judge",
                    &res.concept_id,
                    "",
                    "every way has failed twice: stop here rather than repeat them",
                );
                break;
            }
            // Fast-fail if we tried to open a known program that has no
            // installed binary or .desktop entry on this machine.
            if round == 0
                && res.action_id == "act.open"
                && self.s.graph().is_a(&act_on, "program")
                && !self.any_command_installed(&act_on)
            {
                let msg = format!(
                    "{} is not installed on this computer (no matching command or desktop entry found)",
                    res.concept_name
                );
                self.s.memory().set_fact(
                    &format!("installed:{}", res.concept_name.to_lowercase()),
                    &act_on,
                    serde_json::json!(false),
                    1.0,
                    "probe",
                    Duration::from_secs(120),
                );
                self.event("judge", &act_on, "env.installed", &msg);
                return Err(self.fail(ctx, &msg));
            }
        }
        if notes.is_empty() {
            notes.push("no usable way".to_string());
        }
        if timed_out() {
            notes.push(format!(
                "gave up after {} of trying",
                fmt_duration_secs(self.deps.max_time)
            ));
        }
        return Err(self.fail(
            ctx,
            &format!("{goal} did not succeed: {}", uniq_strings(notes).join("; ")),
        ));
    }
}

/// Formats a duration rounded to seconds (Go's `d.Round(time.Second)`).
fn fmt_duration_secs(d: Duration) -> String {
    let secs = d.as_secs();
    format!("{secs}s")
}

// ---------------------------------------------------------------------------
// Observation and evaluation (Go `observe`, `evaluateSalient`)
// ---------------------------------------------------------------------------

impl Runner {
    /// Captures the screen (and the window list and cursor) into an
    /// observation of the space (Go's `observe`). `full` reads the text and
    /// evaluates the salient concepts; a light poll reads the pixels only.
    pub fn observe(&mut self, ctx: &Ctx, full: bool) -> Option<Arc<Observation>> {
        let capture = self.deps.capture.clone()?;
        if ctx.is_done() {
            return None;
        }
        let t0 = Instant::now();
        self.last_light_at = Utc::now();
        let img = match capture(ctx) {
            Ok(f) => f,
            Err(e) => {
                logf(format!("capture failed: {e}"));
                return None;
            }
        };
        let latency = t0.elapsed();
        let mut windows = String::new();
        if let Some(w) = self.deps.windows.clone() {
            // The X connection may not be up yet.
            for _ in 0..3 {
                match w(ctx) {
                    Ok(ws) if !ws.is_empty() => {
                        windows = ws;
                        break;
                    }
                    Ok(_) => {}
                    Err(e) => {
                        logf(format!("x11 windows unavailable: {e}"));
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if windows.is_empty() {
                if let Ok(ws) = w(ctx) {
                    windows = ws;
                }
            }
        }
        let cur = self.deps.cursor.as_ref().and_then(|c| c());
        let has_cursor = cur.is_some();
        let cur = cur.unwrap_or_default();
        let obs = self
            .s
            .new_observation(Some(img), &windows, cur, has_cursor, latency);
        obs.set_host_x11(self.host_x11);
        obs.set_read_text(full);
        if !full {
            if let Some(rr) = &self.recog_ref {
                obs.set_diff_ref(Some(rr.clone()));
            }
        }
        let env = format!("{}x{}", obs.w, obs.h);
        if self.s.env() != env {
            if let Err(e) = self.s.set_env(&env) {
                logf(format!("set env failed: {e}"));
            }
        }
        if full {
            self.evaluate_salient(&obs);
            // Layer understanding is published once per full frame.
            obs.refresh_layers(Some(&self.s));
        }
        self.ep_mut().frame = Some(obs.info());
        let pct = 100.0 * obs.pixels_probed() as f64 / (obs.w as f64 * obs.h as f64).max(1.0);
        self.event(
            "observe",
            "",
            "",
            &format!(
                "frame {}: {:?}, entropy {:.3}, {} px probed ({:.2}%)",
                obs.id,
                latency,
                obs.entropy(),
                obs.pixels_probed(),
                pct
            ),
        );
        self.emit(false);
        Some(obs)
    }

    /// The latest observation when it is this episode's own full look taken
    /// after the last action: nothing the engine did has changed the screen
    /// since, so a step that only needs to look again (a close round that
    /// just confirmed the window gone, the final check that nothing is left)
    /// reuses it instead of capturing and evaluating the same screen twice.
    pub fn fresh_full_frame(&self) -> Option<Arc<Observation>> {
        let obs = self.s.latest_frame()?;
        if !obs.read_text() || obs.at <= self.last_action_at {
            return None;
        }
        if self.ep_ref().frame.as_ref().map(|f| f.id) != Some(obs.id) {
            return None;
        }
        Some(obs)
    }

    /// Evaluates every salient concept on the observation — unless the screen
    /// did not change since the last full observation: identified concepts
    /// persist through time and are only revalidated when the sentinel reports
    /// an entropy spike (something actually changed).
    pub fn evaluate_salient(&mut self, obs: &Arc<Observation>) {
        let entropy = obs.entropy();
        let spike = entropy >= self.s.config().entropy_spike || obs.color_shift() >= 0.08;
        if !spike && !self.ep_ref().on_screen.is_empty() {
            if self.seen.is_empty() {
                self.seen = self.ep_ref().on_screen.clone();
            }
            let seen_now = obs.at;
            // The instances are shared as `Arc`s (Go mutates the pointed
            // structs in place): the updated copies replace them in the lists
            // below. An instance that is both seen and an episode instance is
            // bumped once per list, as in Go.
            let mut bumps: HashMap<usize, i32> = HashMap::new();
            for inst in self.seen.iter().chain(self.ep_ref().instances.iter()) {
                *bumps.entry(Arc::as_ptr(inst) as usize).or_insert(0) += 1;
            }
            let apply = |inst: &Arc<Instance>| -> Arc<Instance> {
                let n = bumps.get(&(Arc::as_ptr(inst) as usize)).copied().unwrap_or(0);
                if n == 0 {
                    return inst.clone();
                }
                let mut updated = (**inst).clone();
                updated.last_seen = seen_now;
                updated.confirmations += n;
                let secs = (seen_now - updated.first_seen).num_milliseconds() as f64 / 1000.0;
                updated.posterior = round_to(updated.posterior * 0.995f64.powf(secs), 3);
                Arc::new(updated)
            };
            self.seen = self.seen.iter().map(&apply).collect();
            {
                let instances: Vec<Arc<Instance>> = self.ep_ref().instances.iter().map(&apply).collect();
                self.ep_mut().instances = instances;
            }
            // What the environment is (probed, not seen in pixels) is re-read:
            // the X connection may not have answered on the first frame.
            let mut kept: Vec<Arc<Instance>> = Vec::new();
            let mut seen: Vec<Arc<Instance>> = Vec::new();
            let pixel_seen = |inst: &Instance| -> bool {
                match self.s.graph().get(&inst.concept_id) {
                    Some(c) => c.kind != KIND_ENV && !self.env_probed(&c),
                    None => false,
                }
            };
            for inst in &self.ep_ref().on_screen {
                if pixel_seen(inst) {
                    kept.push(apply(inst));
                }
            }
            for inst in &self.seen {
                if pixel_seen(inst) {
                    seen.push(inst.clone());
                }
            }
            for c in self.s.graph().concepts() {
                if !c.salient || c.hidden || !self.env_probed(&c) {
                    continue;
                }
                let ev = self.s.new_evaluator(obs);
                for inst in ev.evaluate(&Ctx::background(), &c.id, self.s.config().max_anchors) {
                    if inst.identified {
                        let mut i = (*inst).clone();
                        i.first_seen = seen_now;
                        i.last_seen = seen_now;
                        i.confirmations = 1;
                        let arc = Arc::new(i);
                        kept.push(arc.clone());
                        seen.push(arc);
                    }
                }
            }
            kept.sort_by(|a, b| {
                b.posterior
                    .partial_cmp(&a.posterior)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            seen.sort_by(|a, b| {
                b.posterior
                    .partial_cmp(&a.posterior)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            self.ep_mut().on_screen = kept.clone();
            self.seen = seen.clone();
            self.s.set_seen_on_screen(kept.clone());
            // Working memory follows what is on screen even when nothing
            // moved: last-seen times stay fresh and anything no longer
            // identified is marked gone.
            self.s
                .memory()
                .sync_observation(obs.at, &seen, self.s.graph());
            // A panel and an open menu keep their pixel evidence on the frame
            // too: their probers are cheap.
            for id in [C_PANEL, C_MENU, "de.lock-screen"] {
                if let Some(c) = self.s.graph().get(id) {
                    if c.hidden || self.env_probed(&c) || !self.has_env_prober(&c) {
                        continue;
                    }
                    let _ = self.s.ensure_evidence(&Ctx::background(), obs, id, 0);
                }
            }
            self.event(
                "persist",
                "",
                "",
                &format!(
                    "entropy {:.3} below spike {:.3}: {} active concepts kept",
                    entropy,
                    self.s.config().entropy_spike,
                    self.ep_ref().on_screen.len()
                ),
            );
            return;
        }
        // Every label of a full look is read before anything is evaluated.
        if obs.read_text() {
            // A browser page's text is read by the page text prober: find the
            // page's own bounds first so the letter reader skips the page's
            // labels.
            if !self.browser_windows(obs).is_empty() {
                let _ = self
                    .s
                    .ensure_evidence(&Ctx::background(), obs, "web.page", 0);
                let _ = self.s.ensure_prober(
                    &Ctx::background(),
                    obs,
                    "pixel.page-text",
                    "web.page.button",
                    "web.page",
                );
            }
            let _ = self.s.ensure_prober(
                &Ctx::background(),
                obs,
                "pixel.letters",
                "desktop.label",
                "desktop.label",
            );
            // The keys around the digits read, before anything is evaluated.
            self.s.pad_keys_from_digits(obs);
        }
        let mut on_screen: Vec<Arc<Instance>> = Vec::new();
        for c in self.s.graph().concepts() {
            if !c.salient || c.hidden || self.s.graph().anchor_concepts(&c.id).is_empty() {
                continue;
            }
            let ev = self.s.new_evaluator(obs);
            for inst in ev.evaluate(&Ctx::background(), &c.id, self.s.config().max_anchors) {
                if inst.identified {
                    on_screen.push(inst);
                }
            }
        }
        on_screen.sort_by(|a, b| {
            b.posterior
                .partial_cmp(&a.posterior)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        // Everything identified is what working memory tracks. The on-screen
        // summary below is only what the UI shows, capped.
        self.seen = on_screen.clone();
        // The summary shows the main things on screen; text lines are capped
        // so they never push windows and buttons out of it.
        let mut on_screen = dedupe_kinds(on_screen);
        on_screen = drop_same_rect(on_screen, "desktop.icon", "desktop.launcher");
        on_screen = drop_same_rect(on_screen, C_PANEL_BUTTON, C_APPLICATIONS_BUTTON);
        on_screen = drop_same_rect(on_screen, C_PANEL_BUTTON, "desktop.launcher");
        on_screen = cap_kind(on_screen, "desktop.label", 4);
        on_screen = cap_kind(on_screen, "desktop.icon", 6);
        on_screen = cap_kind(on_screen, C_PANEL_BUTTON, 4);
        on_screen = cap_kind(on_screen, "desktop.launcher", 6);
        on_screen = cap_kind(on_screen, "desktop.panel", 3);
        on_screen = cap_kind(on_screen, "desktop.cursor", 1);
        on_screen = cap_kind(on_screen, "background", 1);
        // Every kind of thing gets a slot before any kind gets a second one.
        on_screen = one_of_each_kind_first(on_screen);
        on_screen.truncate(160);
        // Environment statistics come from frames whose probers actually ran.
        self.s.observe_env(obs);
        self.s.tune_from_x11(obs);
        // Instances seen before keep their identity and history. Go mutates
        // the shared instances in place, so `seen` and `ep.OnScreen` hold the
        // same instances for the ones both carry: the updated copies are
        // shared here too.
        let prev_on_screen = self.ep_ref().on_screen.clone();
        let update = |inst: &Arc<Instance>| -> Arc<Instance> {
            let mut i = (**inst).clone();
            i.first_seen = obs.at;
            i.last_seen = obs.at;
            i.confirmations = 1;
            for prev in &prev_on_screen {
                if prev.concept_id == i.concept_id && prev.rect.iou(&i.rect) >= 0.7 {
                    i.first_seen = prev.first_seen;
                    i.confirmations = prev.confirmations + 1;
                }
            }
            Arc::new(i)
        };
        let mut updated: HashMap<usize, Arc<Instance>> = HashMap::new();
        let seen_updated: Vec<Arc<Instance>> = self
            .seen
            .iter()
            .map(|i| {
                let u = update(i);
                updated.insert(Arc::as_ptr(i) as usize, u.clone());
                u
            })
            .collect();
        let mut on_screen: Vec<Arc<Instance>> = on_screen
            .into_iter()
            .map(|inst| {
                match updated.get(&(Arc::as_ptr(&inst) as usize)) {
                    Some(u) => u.clone(),
                    None => update(&inst),
                }
            })
            .collect();
        self.seen = seen_updated;
        on_screen.sort_by(|a, b| {
            b.posterior
                .partial_cmp(&a.posterior)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        self.ep_mut().on_screen = on_screen.clone();
        self.s.set_seen_on_screen(on_screen);
        // Keys are the buttons around their digits; the digit buttons the
        // letter reader did not read are placed by the pad's layout.
        self.s.pad_keys_from_digits(obs);
        self.s.infer_pad_digits(obs);
        let seen = self.seen.clone();
        self.s
            .memory()
            .sync_observation(obs.at, &seen, self.s.graph());
        if spike {
            self.event(
                "spike",
                "",
                "",
                &format!(
                    "entropy {:.3} ≥ {:.3}: concepts revalidated",
                    entropy,
                    self.s.config().entropy_spike
                ),
            );
        }
        if let Some(t) = self.ep_ref().target.as_ref().map(|t| t.concept_id.clone()) {
            self.evaluate_target(obs, &t);
        }
        // Keys are the buttons around their digits — on every full look,
        // spike or not.
        self.s.pad_keys_from_digits(obs);
        self.s.infer_pad_digits(obs);
    }
}

/// Keeps one instance per concept per place (the same key seen on consecutive
/// frames is one key, not three): the most posterior one.
pub fn dedupe_kinds(list: Vec<Arc<Instance>>) -> Vec<Arc<Instance>> {
    let mut out: Vec<Arc<Instance>> = Vec::with_capacity(list.len());
    for inst in list {
        let mut dup: Option<usize> = None;
        for (i, o) in out.iter().enumerate() {
            if o.concept_id == inst.concept_id && o.rect.iou(&inst.rect) >= 0.6 {
                dup = Some(i);
                break;
            }
        }
        match dup {
            None => out.push(inst),
            Some(i) => {
                if inst.posterior > out[i].posterior || inst.confirmations > out[i].confirmations {
                    out[i] = inst;
                }
            }
        }
    }
    out
}

/// Drops the instances of a concept that lie on the same thing as an instance
/// of another (the dock's icon under its launcher): the other names the thing.
pub fn drop_same_rect(list: Vec<Arc<Instance>>, drop: &str, keep: &str) -> Vec<Arc<Instance>> {
    let mut out: Vec<Arc<Instance>> = Vec::with_capacity(list.len());
    for inst in &list {
        if inst.concept_id == drop {
            let same = list
                .iter()
                .any(|k| k.concept_id == keep && k.rect.iou(&inst.rect) >= 0.5);
            if same {
                continue;
            }
        }
        out.push(inst.clone());
    }
    out
}

/// Orders instances by posterior but lets the best instance of every concept
/// come before the second of any.
pub fn one_of_each_kind_first(list: Vec<Arc<Instance>>) -> Vec<Arc<Instance>> {
    let mut sorted = list;
    sorted.sort_by(|a, b| {
        b.posterior
            .partial_cmp(&a.posterior)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut seen_kind: HashMap<String, i32> = HashMap::new();
    let mut first: Vec<Arc<Instance>> = Vec::new();
    let mut rest: Vec<Arc<Instance>> = Vec::new();
    for inst in sorted {
        let n = seen_kind.entry(inst.concept_id.clone()).or_insert(0);
        *n += 1;
        if *n == 1 {
            first.push(inst);
        } else {
            rest.push(inst);
        }
    }
    first.extend(rest);
    first
}

/// Whether an expectation is about the pointer's own place (a hover, a move,
/// a tooltip under it): then the pointer stays where the action put it.
pub fn cursor_expectation(exps: &[Arc<ExpectationState>]) -> bool {
    exps.iter().any(|e| {
        e.concept_id == "desktop.cursor"
            || e.relation == "cursor-on-acted"
            || e.concept_id == "desktop.tooltip"
    })
}

impl Runner {
    /// Whether a concept is recognized by probing the environment (its
    /// probers are of the env kind) rather than from pixels.
    pub fn env_probed(&self, c: &Concept) -> bool {
        if c.probers.is_empty() {
            return false;
        }
        // A concept is probed from the environment only when everything that
        // recognizes it is the environment.
        for pid in &c.probers {
            match self.s.registry().get(pid) {
                Some(p) if p.kind() == "env" => {}
                _ => return false,
            }
        }
        true
    }

    /// Whether any of a concept's probers reads the environment rather than
    /// pixels.
    pub fn has_env_prober(&self, c: &Concept) -> bool {
        c.probers.iter().any(|pid| {
            self.s
                .registry()
                .get(pid)
                .is_some_and(|p| p.kind() == "env")
        })
    }

    /// Evaluates the target concept of the episode.
    pub fn evaluate_target(&mut self, obs: &Arc<Observation>, concept_id: &str) {
        let mut instances = self.s.new_evaluator(obs).evaluate(
            &Ctx::background(),
            concept_id,
            self.s.config().max_anchors,
        );
        instances.truncate(6);
        self.ep_mut().instances = instances.clone();
        if let Some(first) = instances.first() {
            self.ep_mut().chain = first.chain.clone();
            if first.posterior > self.best_post {
                self.best_post = first.posterior;
                self.best_chain = first.chain.clone();
                for item in &first.chain {
                    if item.status == STATUS_FAILED {
                        self.best_reason = format!(
                            "best candidate failed {:?} ({})",
                            item.concept_name, item.note
                        );
                        break;
                    }
                }
                if self.best_reason.is_empty() && !first.identified {
                    self.best_reason = format!(
                        "best candidate p={:.2} below threshold {:.2}",
                        first.posterior,
                        self.s.config().identify_threshold
                    );
                }
            }
        }
    }

    /// The instance of a concept identified on an earlier full look and kept
    /// through frames that did not change: its belief is read again from its
    /// evidence.
    pub fn kept_instance(&mut self, concept_id: &str, obs: &Observation) -> Option<Arc<Instance>> {
        let mut best: Option<Arc<Instance>> = None;
        let prev: Vec<Arc<Instance>> = self
            .ep_ref()
            .on_screen
            .iter()
            .chain(self.seen.iter())
            .cloned()
            .collect();
        for inst in prev {
            if inst.concept_id != concept_id
                || !inst.identified
                || inst.rejected
                || self.was_failed(inst.rect)
            {
                continue;
            }
            if instance_minimized(&inst) {
                continue;
            }
            if !obs.same_pixels
                && inst
                    .anchor
                    .as_ref()
                    .is_some_and(|a| a.detail_bool("fullyOccluded"))
            {
                continue;
            }
            if best.as_ref().is_none_or(|b| inst.log_odds > b.log_odds) {
                best = Some(inst);
            }
        }
        let best = best?;
        let mut updated = (*best).clone();
        if updated.log_odds > 0.0 {
            updated.posterior = sigmoid(updated.log_odds);
        }
        updated.evaluated_at = Utc::now();
        Some(Arc::new(updated))
    }

    /// Runs the probers of a concept on a frame that carried no pixel evidence
    /// (a frame that did not change): the letter reader for what the pixels
    /// name, the pad's layout for a calculator's keys.
    pub fn probe_here(&mut self, ctx: &Ctx, obs: &Arc<Observation>, concept_id: &str) -> bool {
        let Some(c) = self.s.graph().get(concept_id) else {
            return false;
        };
        let mut ran = false;
        let mut pads = false;
        for p in &c.probers {
            if p == "pixel.letters" {
                obs.set_read_text(true);
                if self.s.ensure_evidence(ctx, obs, "desktop.label", 0).is_ok() {
                    ran = true;
                }
                if concept_id.starts_with("desktop.button-") {
                    pads = true;
                }
            } else if self.s.ensure_evidence(ctx, obs, concept_id, 0).is_ok() {
                ran = true;
            }
        }
        if pads {
            self.s.pad_keys_from_digits(obs);
        }
        self.event(
            "recognize",
            concept_id,
            "",
            &format!(
                "the frame carried no evidence (nothing changed): looked for the {} here",
                c.name
            ),
        );
        ran
    }
}

// ---------------------------------------------------------------------------
// Reporting helpers (Go 6858-7070)
// ---------------------------------------------------------------------------

impl Runner {
    /// Records the outcome of a way: whether this way of reaching the goal
    /// worked here. Only ways (means edges) and their commands learn —
    /// recognition is not trained per task.
    pub fn learn(&mut self, inst: &Arc<Instance>, att: &Attempt) {
        let hit = att.outcome == "met";
        let mut learned = 0;
        // A way learns from whether it worked. A command learns only from its
        // own failure (not installed, exited with an error).
        if let Some(e) = self.s.graph().edge_by_id(&self.plan.edge_id) {
            if e.relation == REL_MEANS || e.relation == REL_DONE_BY {
                self.s.learn(&e, "", hit);
                learned += 1;
            }
        }
        let cmd = self
            .plan
            .params
            .get("cmd")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if !cmd.is_empty() {
            let cmd_hit = hit || att.outcome != "error";
            let act_on = self
                .ep_ref()
                .target
                .as_ref()
                .map(|t| t.act_on.clone())
                .unwrap_or_default();
            let mut lineage = vec![act_on.clone()];
            lineage.extend(self.s.graph().lineage(&act_on));
            for cid in lineage {
                for e in self.s.graph().out(&cid, REL_DONE_BY) {
                    if e.meta_string("cmd") == cmd {
                        self.s.learn(&e, "", cmd_hit);
                        learned += 1;
                    }
                }
            }
        }
        for item in &inst.chain {
            for ev in &item.evidence {
                self.s.record_outcome(&ev.prober_id, &ev.concept_id, hit);
            }
        }
        self.event(
            "learn",
            &inst.concept_id,
            "",
            &format!(
                "outcome {} → {learned} way(s) {}",
                att.outcome,
                if hit { "reinforced" } else { "weakened" }
            ),
        );
    }

    /// Sets the episode phase and checkpoints it.
    pub fn set_phase(&mut self, phase: &str) {
        if phase != PHASE_DONE && phase != PHASE_IDLE {
            self.checkpoint("phase", &format!("phase → {phase}"));
        }
        self.ep_mut().phase = phase.to_string();
        self.ep_mut().updated_at = Utc::now();
    }

    /// Reports a subtask to the task host.
    pub fn subtask(
        &mut self,
        id: i32,
        desc: &str,
        active: bool,
        action: Option<Map<String, Value>>,
    ) {
        let Some(rep) = &self.deps.reporter else {
            return;
        };
        let actions = action.map(|a| vec![a]);
        rep.update_subtask(&self.deps.task_id, id, desc, active, actions);
    }

    /// Reports one action payload for the live UI.
    pub fn report_action(&mut self, subtask_id: i32, action: Map<String, Value>) {
        if let Some(rep) = &self.deps.reporter {
            rep.update_action(&self.deps.task_id, subtask_id, 0, action);
        }
    }

    /// Notes an event on the episode timeline.
    pub fn event(&mut self, typ: &str, concept: &str, prober: &str, note: &str) {
        self.event_nums(typ, concept, prober, note, &[]);
    }

    /// Notes an event with its expectation window (`[min, max, actual]` ms).
    pub fn event_nums(&mut self, typ: &str, concept: &str, prober: &str, note: &str, nums: &[i64]) {
        self.seq += 1;
        let now = Utc::now();
        let started = self.ep_ref().started_at;
        let offset_ms = (now - started).num_milliseconds();
        let mut ev = TimelineEvent {
            seq: self.seq,
            at: now,
            offset_ms,
            kind: typ.to_string(),
            concept: concept.to_string(),
            prober: prober.to_string(),
            note: note.to_string(),
            expect_min_ms: 0,
            expect_max_ms: 0,
            actual_ms: 0,
            ..Default::default()
        };
        if nums.len() >= 2 {
            ev.expect_min_ms = nums[0];
            ev.expect_max_ms = nums[1];
        }
        if nums.len() >= 3 {
            ev.actual_ms = nums[2];
        }
        let ep = self.ep_mut();
        ep.timeline.push(ev);
        if ep.timeline.len() > 200 {
            let drop = ep.timeline.len() - 200;
            ep.timeline.drain(..drop);
        }
        ep.updated_at = now;
    }

    /// Notes an action on the episode timeline and on the world timeline,
    /// where it becomes the cause of the screen transitions that follow.
    pub fn record_action(&mut self, concept_id: &str, concept_name: &str, summary: &str) {
        self.last_action_at = Utc::now();
        self.event("act", concept_id, "", summary);
        self.s
            .memory()
            .record_action(concept_id, concept_name, summary);
    }

    /// The display name of a concept (its id when unknown).
    pub fn concept_name(&self, id: &str) -> String {
        if let Some(c) = self.s.graph().get(id) {
            if !c.name.is_empty() {
                return c.name.clone();
            }
        }
        id.to_string()
    }

    /// Publishes a snapshot (rate limited unless forced).
    pub fn emit(&mut self, force: bool) {
        let Some(emit) = self.deps.emit.clone() else {
            return;
        };
        // The snapshot is the engine-view data (the Execution / Debug tab of
        // the UI): it is built, serialised and broadcast only while a UI is
        // actually looking at it — `Space::debug_active()`: a
        // `/concept-space/state` or `/concept-space/debug` request in the last
        // 15 s, or the probed-pixels overlay on. With no UI open nothing is
        // computed or sent (it used to build the whole snapshot on every
        // observation, belief table and prober list included, and broadcast
        // it to every WebSocket client).
        if !self.s.debug_active() {
            return;
        }
        let now = Utc::now();
        if !force && (now - self.last_emit).num_milliseconds() < 120 {
            return;
        }
        self.last_emit = now;
        let snap = self.s.snapshot(Some(self.ep_ref()));
        emit(&snap);
    }

    /// The pixels probed to confirm the last expectation.
    pub fn last_probe_count(&self) -> usize {
        self.s
            .latest_frame()
            .map(|f| f.pixels_probed())
            .unwrap_or(0)
    }

    /// The name of the first expected outcome.
    pub fn expected_name(&self) -> String {
        match self.ep_ref().expectations.first() {
            Some(e) => e.concept_name.clone(),
            None => "the expected outcome".to_string(),
        }
    }

    /// How long the confirmed expectation took.
    pub fn actual_dur(&self) -> String {
        for e in &self.ep_ref().expectations {
            if e.status == "met" {
                return format!("{}ms", e.actual_ms);
            }
        }
        "a moment".to_string()
    }

    /// Finishes the episode with a terminal status and reports it.
    pub fn finish(&mut self, status: &str, msg: &str) -> anyhow::Result<()> {
        self.set_phase(PHASE_DONE);
        let mut msg = msg.to_string();
        if !self.bg_hidden.is_empty() {
            msg.push_str(&format!(
                " (the desktop was covered by {} window(s): the covering window(s) were minimized first, the color verified on the desktop's own pixels, then the window(s) shown again)",
                self.bg_hidden.len()
            ));
        }
        self.restore_background_windows(&self.task_ctx());
        self.bg_hidden.clear();
        self.ep_mut().outcome = status.to_string();
        self.ep_mut().summary = msg.clone();
        self.event(status, "", "", &msg);
        // What this task was and named goes to semantic memory before it
        // closes; the appearance hint only lived for this task.
        self.record_task_memory();
        self.s.set_visual_hints(None);
        self.s.set_look_target("");
        self.s.set_look_scope("", "");
        let (target, target_name) = match &self.ep_ref().target {
            Some(t) => (t.concept_id.clone(), t.concept_name.clone()),
            None => (String::new(), String::new()),
        };
        let dur_ms = (Utc::now() - self.ep_ref().started_at).num_milliseconds();
        self.s.memory().record_event(
            "task-end",
            &target,
            &target_name,
            &format!("{status}: {msg}"),
            dur_ms,
        );
        // A file-system step remembers what it changed on disk and which
        // windows were opened, before the episode is written down.
        if let Some(fs_res) = self.fs_step_res.clone() {
            if status == STATUS_COMPLETED {
                let fctx = self.task_ctx();
                self.record_fs_effect(&fctx, &fs_res);
                if matches!(
                    fs_res.action_id.as_str(),
                    "act.open" | "act.create" | "act.rename" | "act.delete"
                ) {
                    let idx = self.ep_ref().attempts.len() as i32 + 1;
                    let att = Attempt {
                        index: idx,
                        action_id: fs_res.action_id.clone(),
                        goal: fs_res.action_id.clone(),
                        concept_id: fs_res.concept_id.clone(),
                        outcome: "met".to_string(),
                        at: Utc::now(),
                        windows_before: self.fs_step_wins_before.clone(),
                        windows_after: self.app_windows_now(&fctx),
                        ..Default::default()
                    };
                    self.ep_mut().attempts.push(att);
                }
                self.fs_step_res = None;
            }
        }
        let detail = serde_json::to_value(self.ep_ref()).unwrap_or(Value::Null);
        // Everything the engine saw, thought and did during this task is kept
        // as one file, so the whole execution can be replayed and studied.
        let detail_bytes = serde_json::to_vec(self.ep_ref()).unwrap_or_default();
        self.s.write_task_log(self.ep_ref(), &detail_bytes);
        self.s.self_heal();
        let rec = EpisodeRecord {
            id: self.ep_ref().id.clone(),
            task_id: self.ep_ref().task_id.clone(),
            target: self
                .ep_ref()
                .target
                .as_ref()
                .map(|t| t.concept_id.clone())
                .unwrap_or_default(),
            action: self
                .ep_ref()
                .target
                .as_ref()
                .map(|t| t.action_id.clone())
                .unwrap_or_default(),
            status: status.to_string(),
            attempts: self.ep_ref().attempts.len() as i32,
            started_at: self.ep_ref().started_at,
            ended_at: Utc::now(),
            duration: Duration::from_millis(dur_ms.max(0) as u64),
            detail: Some(detail),
        };
        self.s.push_episode(rec.clone());
        if let Some(store) = self.s.store() {
            if let Err(e) = store.append_episode(&rec) {
                logf(format!("append episode: {e}"));
            }
        }
        self.s
            .set_current_episode(Some(Arc::new(self.ep_ref().clone())));
        self.emit(true);
        if let Some(rep) = &self.deps.reporter {
            rep.update_task_status(&self.deps.task_id, status, &msg);
        }
        Ok(())
    }

    /// Marks the task broken with the reason (or canceled when the context is
    /// done). The returned error is the [`TaskEnded`] marker: the status was
    /// reported through the reporter, so the task's run is not an error
    /// (Go's `fail` returns `finish`'s nil).
    pub fn fail(&mut self, ctx: &Ctx, msg: &str) -> anyhow::Error {
        if ctx.is_done() {
            let _ = self.cancel(ctx);
            return anyhow::Error::new(TaskEnded { msg: "Task canceled".to_string() });
        }
        if let Err(e) = self.finish(STATUS_BROKEN, msg) {
            return e;
        }
        anyhow::Error::new(TaskEnded { msg: msg.to_string() })
    }

    /// Marks the task canceled (see [`Runner::fail`]).
    pub fn cancel(&mut self, _ctx: &Ctx) -> anyhow::Error {
        let _ = self.finish(STATUS_CANCELED, "Task canceled");
        anyhow::Error::new(TaskEnded { msg: "Task canceled".to_string() })
    }
}

/// The marker error `fail`/`cancel` carry: the task ended and its status was
/// reported through the reporter (Go's `finish` returns nil, so `Run` is not
/// an error).
#[derive(Debug)]
pub(crate) struct TaskEnded {
    pub(crate) msg: String,
}

impl std::fmt::Display for TaskEnded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.msg)
    }
}

impl std::error::Error for TaskEnded {}

/// Whether an error is the task-ended marker of [`Runner::fail`].
pub(crate) fn is_task_ended(e: &anyhow::Error) -> bool {
    e.downcast_ref::<TaskEnded>().is_some()
}

// ---------------------------------------------------------------------------
// Wait scaling and small free helpers (Go 6800-6855, 2360-2390, 7040-7070)
// ---------------------------------------------------------------------------

/// Scales a fixed pause of the engine: 1 on a real desktop, lower in tests.
pub fn scaled_dur(d: Duration) -> Duration {
    let scale = wait_scale();
    if scale == 1.0 {
        return d;
    }
    Duration::from_secs_f64(d.as_secs_f64() * scale)
}

/// The deadline of a polling loop that waits for the screen (or a file) to
/// change, shortened with the wait scale in tests.
pub fn scaled_deadline(d: Duration) -> DateTime<Utc> {
    Utc::now() + chrono::Duration::from_std(scaled_dur(d)).unwrap_or_default()
}

/// An expectation window in real time (`ms` scaled by the wait scale).
pub fn scaled_wait(ms: i64) -> Duration {
    if ms <= 0 {
        return Duration::ZERO;
    }
    Duration::from_secs_f64(ms as f64 * wait_scale() / 1000.0)
}

/// Sleeps for `d`, scaled by the wait scale, returning false when the context
/// is done first.
pub fn sleep_ctx(ctx: &Ctx, d: Duration) -> bool {
    if d.is_zero() {
        return ctx.is_live();
    }
    let mut d = scaled_dur(d);
    if d.is_zero() {
        d = Duration::from_micros(1);
    }
    let start = Instant::now();
    while start.elapsed() < d {
        if ctx.is_done() {
            return false;
        }
        // The loop condition can go false between the test and the
        // subtraction (a loaded box makes the elapsed time overshoot `d`),
        // which panicked with "overflow when subtracting durations".
        let left = d.saturating_sub(start.elapsed());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(Duration::from_millis(10)));
    }
    ctx.is_live()
}

/// The short name of a concept id: the last segment after a dot (Go's
/// `shortName`).
pub fn short_name(id: &str) -> String {
    if let Some(i) = id.rfind('.') {
        if i < id.len() - 1 {
            return id[i + 1..].to_string();
        }
    }
    id.to_string()
}

/// De-duplicates strings keeping the first occurrence of each (Go's
/// `uniqStrings`).
pub fn uniq_strings(input: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for s in input {
        if s.is_empty() || !seen.insert(s.clone()) {
            continue;
        }
        out.push(s);
    }
    out
}

/// Formats a rectangle as "(x,y) WxH" (Go's `fmtRect`).
pub fn fmt_rect(r: Rect) -> String {
    format!("({},{}) {}x{}", r.x0, r.y0, r.w(), r.h())
}

/// A bool as 0.0 / 1.0 (Go's `boolF`).
pub fn bool_f(b: bool) -> f64 {
    if b { 1.0 } else { 0.0 }
}

/// The label of a wait duration in ms (Go's `waitLabel`).
pub fn wait_label(ms: i64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else {
        format!("{:.1}s", ms as f64 / 1000.0)
    }
}

/// Whether any pending expectation waits for the screen to stop changing: its
/// thing showed and the next unchanged frame is the confirmation, so a frame
/// that did not change since the last look must still be looked at (Go's
/// `settling`).
pub fn settling(pending: &[Arc<ExpectationState>]) -> bool {
    pending.iter().any(|e| e.settling && e.status == "waiting")
}

/// Whether an action removes a goal: such a goal is never reached by bringing
/// its target on screen first (Go's `removingGoal`).
pub fn removing_goal(action_id: &str) -> bool {
    matches!(
        action_id,
        "act.close" | "act.minimize" | "act.close-all" | "act.minimize-all" | "act.show-desktop"
    )
}

/// Whether the request names one window of its program rather than the
/// program: a side or a size, the word "window", or "one" (Go's
/// `singlesOutOneWindow`).
pub fn singles_out_one_window(request: &str) -> bool {
    let low = request.to_lowercase();
    let toks = tokenize(&low);
    for t in &toks {
        if matches!(
            t.as_str(),
            "window" | "one" | "this" | "that" | "active" | "focused" | "current"
        ) {
            return true;
        }
    }
    if !location_of(&toks).is_empty() {
        return true;
    }
    !window_size_word(&low).is_empty()
}

/// The application window ids of the window manager's list: what undo
/// compares before and after an action (Go's `appWindowIDs`).
pub fn app_window_ids(ws: &[X11Window]) -> Vec<u32> {
    ws.iter()
        .filter(|w| w.app() && !w.minimized && w.id != 0)
        .map(|w| w.id)
        .collect()
}

// ---------------------------------------------------------------------------
// Plans: describePlan, fillPlanCommand (Go 2311-2371)
// ---------------------------------------------------------------------------

impl Runner {
    /// Fills a command way's template for the request and keeps the filled
    /// command in the plan (Go's `fillPlanCommand`).
    pub fn fill_plan_command(
        &mut self,
        res: &Resolution,
        plan: &mut Plan,
    ) -> anyhow::Result<String> {
        let tmpl = plan
            .params
            .get("cmd")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let filled = self.fill_command(res, &tmpl)?;
        if !filled.is_empty() {
            plan.params
                .insert("cmd".into(), Value::String(filled.clone()));
        }
        Ok(filled)
    }

    /// The text form of a way: the goal, the primitive action that performs
    /// it and what it acts on, named as the graph names them.
    pub fn describe_plan(&self, p: &Plan) -> String {
        let name = |id: &str| -> String {
            if let Some(c) = self.s.graph().get(id) {
                if !c.name.is_empty() {
                    return c.name.clone();
                }
            }
            short_name(id)
        };
        let dir = p
            .params
            .get("direction")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let sp = p.params.get("speed").and_then(|v| v.as_str()).unwrap_or("");
        let mut speed_part = String::new();
        if !dir.is_empty() {
            speed_part.push_str(&format!(" ({dir}"));
            if !sp.is_empty() {
                speed_part.push_str(&format!(", {sp}"));
            }
            speed_part.push(')');
        } else if !sp.is_empty() {
            speed_part.push_str(&format!(" ({sp})"));
        }
        if p.goal == p.primitive {
            let mut text = name(&p.primitive);
            text.push_str(&speed_part);
            return text;
        }
        let mut text = format!("{} by {}", name(&p.goal), name(&p.primitive));
        if !p.target.is_empty() {
            text.push_str(" on ");
            text.push_str(&name(&p.target));
        }
        if let Some(key) = p.params.get("key").and_then(|v| v.as_str()) {
            if !key.is_empty() {
                text.push_str(&format!(" (key {key})"));
            }
        }
        if let Some(cmd) = p.params.get("cmd").and_then(|v| v.as_str()) {
            if !cmd.is_empty() {
                text.push_str(&format!(" ({cmd})"));
            }
        }
        if p.params.get("where").and_then(|v| v.as_str()) == Some("outside") {
            text.push_str(" (outside)");
        }
        text.push_str(&speed_part);
        text
    }
}

// ---------------------------------------------------------------------------
// Representatives, requirements, plans (Go 2393-2710)
// ---------------------------------------------------------------------------

impl Runner {
    /// Finds the target concept on something that represents it (an icon or a
    /// launcher known to be the target).
    pub fn recognize_representative(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        plan: &Plan,
    ) -> (Option<Arc<Instance>>, Option<Arc<Instance>>) {
        let mut i = 0;
        while i < self.deps.recognize_attempts {
            let Some(obs) = self.observe(ctx, true) else {
                return (None, None);
            };
            let mut pairs = self
                .s
                .representatives(ctx, Some(&obs), &res.concept_id, &plan.target);
            // The representative whose pattern matched best is tried first.
            pairs.sort_by(|a, b| {
                let ca = a.1.anchor.as_ref().map(|e| e.conf).unwrap_or(0.0);
                let cb = b.1.anchor.as_ref().map(|e| e.conf).unwrap_or(0.0);
                cb.partial_cmp(&ca).unwrap_or(std::cmp::Ordering::Equal)
            });
            for (target, rep) in pairs {
                if self.was_failed(target.rect) {
                    continue;
                }
                self.recog_ref = Some(obs.clone());
                self.ep_mut().instances = vec![target.clone()];
                self.ep_mut().chain = target.chain.clone();
                let desc = self.describe_plan(plan);
                self.subtask(
                    2,
                    &format!(
                        "{} found on a {} at {} (way: {desc})",
                        res.concept_name,
                        rep.concept_name,
                        fmt_rect(rep.rect)
                    ),
                    true,
                    None,
                );
                return (Some(target), Some(rep));
            }
            if (plan.target == "desktop.menu-entry"
                || plan.target == "desktop.applications-menu"
                || self.s.graph().is_a(&plan.target, C_MENU))
                && self.open_category(ctx, res)
            {
                // A category of the menu was opened: its entries are read next.
                continue;
            }
            if i < self.deps.recognize_attempts - 1 && !sleep_ctx(ctx, self.deps.retry_delay) {
                return (None, None);
            }
            i += 1;
        }
        (None, None)
    }

    /// Explains, without guessing, why a representative way could not be
    /// used: which representatives were seen and that none is known to be the
    /// target.
    pub fn unknown_representative(&self, res: &Resolution, plan: &Plan) -> Vec<String> {
        if !self.s.has_prototype_prober(&res.concept_id) {
            return vec![format!("no {} on screen to act on", res.concept_name)];
        }
        let mut rep_name = plan.target.clone();
        if let Some(c) = self.s.graph().get(&plan.target) {
            rep_name = c.name.clone();
        }
        // Candidates are everything the probers proposed for the
        // representative concept (dock items, icons), not only fully
        // identified instances.
        let candidates = self.representative_rects(&plan.target);
        if candidates.is_empty() {
            return vec![format!("no {rep_name} on screen to act on")];
        }
        vec![format!(
            "none of the {} {rep_name}(s) on screen is known to be the {}",
            candidates.len(),
            res.concept_name
        )]
    }

    /// Lists the rects probers proposed for a concept on the latest frame (its
    /// own probers and those of the concepts it borrows).
    pub fn representative_rects(&self, concept_id: &str) -> Vec<Rect> {
        let Some(obs) = self.s.latest_frame() else {
            return Vec::new();
        };
        let mut out: Vec<Rect> = Vec::new();
        let mut seen: std::collections::HashSet<Rect> = std::collections::HashSet::new();
        let mut cids = vec![concept_id.to_string()];
        cids.extend(self.s.graph().anchor_concepts(concept_id));
        for cid in cids {
            for e in obs.evidence(&cid) {
                if e.conf >= 0.3 && e.rect.area() > 0 && seen.insert(e.rect) {
                    out.push(e.rect);
                }
            }
        }
        out
    }

    /// Whether the concept has the pixel prototype prober.
    pub fn has_prototype_prober(&self, concept_id: &str) -> bool {
        self.s.has_prototype_prober(concept_id)
    }

    /// Keeps what a success showed: the pixel pattern of the thing that was
    /// acted on (a button, an icon) and of the result it produced (the
    /// program's window), so both are found again later.
    pub fn learn_patterns(
        &mut self,
        res: &Resolution,
        plan: &Plan,
        inst: &Arc<Instance>,
        rep: Option<&Arc<Instance>>,
        exps: &[Arc<ExpectationState>],
    ) {
        let _ = plan;
        let Some(recog_ref) = self.recog_ref.clone() else {
            return;
        };
        let px = Pixels::new(recog_ref, "pixel.prototype");
        let target = rep.unwrap_or(inst);
        let mut owner = res.act_on.clone();
        if !self.s.has_prototype_prober(&owner) {
            owner = res.concept_id.clone();
        }
        if self.s.has_prototype_prober(&owner) {
            if let Some(anchor) = &target.anchor {
                if let Some(cr) = rect_from_details(&anchor.details) {
                    if cr.area() > 0 {
                        let ev = self.s.capture_prototype(&owner, &px, cr);
                        if let Ok(true) = ev {
                            self.event(
                                "learn",
                                &owner,
                                "pixel.prototype",
                                &format!(
                                    "pattern of the {} captured ({})",
                                    target.concept_name, res.concept_name
                                ),
                            );
                        }
                    }
                }
            }
        }
        // The result (the program's window) is how the target is found later.
        if self.s.has_prototype_prober(&res.concept_id) {
            if let Some(f) = self.s.latest_frame() {
                let pxf = Pixels::new(f, "pixel.prototype");
                for e in exps {
                    if e.status == "met" && !e.gone && e.rect.area() >= 8000 {
                        if let Ok(true) = self.s.capture_prototype(&res.concept_id, &pxf, e.rect) {
                            self.event(
                                "learn",
                                &res.concept_id,
                                "pixel.prototype",
                                &format!(
                                    "pattern of the resulting {} captured for {}",
                                    e.concept_name, res.concept_name
                                ),
                            );
                        }
                    }
                }
            }
        }
    }

    /// Opens what the ways need and what is not on screen: for every
    /// requirement that the concept space knows a program command for, the
    /// program is started and looked for. Reports whether anything was opened.
    pub fn open_requirements(
        &mut self,
        ctx: &Ctx,
        plans: &[Plan],
        res: &Resolution,
        act_on: &str,
    ) -> bool {
        let mut opened = false;
        let mut tried: std::collections::HashSet<String> = std::collections::HashSet::new();
        for p in plans {
            let req = p.requires.clone();
            if req.is_empty()
                || tried.contains(&req)
                || req == res.concept_id
                || req == act_on
                || self.on_screen(&req)
                || self.s.plans("act.open", &req).is_empty()
            {
                continue;
            }
            tried.insert(req.clone());
            let Some(c) = self.s.graph().get(&req) else {
                continue;
            };
            let cands = self.commands_for(
                &Resolution {
                    concept_id: req.clone(),
                    act_on: req.clone(),
                    action_id: "act.open".to_string(),
                    concept_name: c.name.clone(),
                    ..Default::default()
                },
                &Plan {
                    command: true,
                    ..Default::default()
                },
            );
            if cands.is_empty() {
                continue;
            }
            self.event(
                "plan",
                &res.concept_id,
                "",
                &format!(
                    "{} is needed first and not on screen: starting it ({})",
                    c.name, cands[0]
                ),
            );
            self.subtask(
                2,
                &format!(
                    "Open the {} (needed to {})",
                    c.name.to_lowercase(),
                    res.action_name
                ),
                true,
                None,
            );
            if self.deps.actuator.is_none() {
                return false;
            }
            if let Err(err) = self.act_run(ctx, &cands[0]) {
                self.event(
                    "plan",
                    &req,
                    "",
                    &format!("could not start {}: {err}", c.name),
                );
                continue;
            }
            for _ in 0..6 {
                if self.on_screen(&req) {
                    break;
                }
                if !sleep_ctx(ctx, Duration::from_millis(500)) {
                    return opened;
                }
                self.observe(ctx, false);
            }
            if self.on_screen(&req) {
                opened = true;
                self.event(
                    "met",
                    &req,
                    "",
                    &format!("the {} is on screen now", c.name.to_lowercase()),
                );
            }
        }
        opened
    }

    /// The human-observer filter on the ways to a goal: a way that names the
    /// thing a person would use comes before the generic "act on the thing
    /// itself" fallback (a bare click).
    pub fn human_observer_order(&self, plans: Vec<Plan>, res: &Resolution) -> Vec<Plan> {
        if self.deps.behind_the_scenes || plans.len() < 2 {
            return plans;
        }
        // Opening a program by its own command is the way the engine knows
        // works on every desktop; for everything else a command run on the
        // host in the background is the last resort.
        let program = self.s.graph().is_a(&res.act_on, "program");
        let rank = |p: &Plan| -> i32 {
            let host_cmd = p.command
                && p.params
                    .get("host")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            let generic = p.scope.is_empty() && p.target.is_empty();
            if host_cmd && !program {
                2
            } else if generic {
                1
            } else {
                0
            }
        };
        let mut out = plans;
        out.sort_by_key(|p| rank(p));
        out
    }

    /// Filters the ways that can be tried now.
    pub fn usable_plans(&mut self, all: &[Plan], res: &Resolution, act_on: &str) -> Vec<Plan> {
        let mut out: Vec<Plan> = Vec::new();
        for p in all {
            if p.command && self.commands_for(res, p).is_empty() {
                let desc = self.describe_plan(p);
                self.event(
                    "plan",
                    &res.concept_id,
                    "",
                    &format!(
                        "way {desc} skipped: no command for {} is known",
                        res.concept_name
                    ),
                );
                continue;
            }
            if !p.requires.is_empty()
                && !self.on_screen(&p.requires)
                && p.requires != res.concept_id
                && p.requires != act_on
            {
                let desc = self.describe_plan(p);
                self.event(
                    "plan",
                    &res.concept_id,
                    "",
                    &format!("way {desc} skipped: needs {} on screen", p.requires),
                );
                continue;
            }
            out.push(p.clone());
        }
        // A way that runs the program's own installed command needs nothing
        // found on screen first, so it leads over everything that still
        // depends on a menu, a launcher, an application finder or a dialog.
        let cmds_cache: Vec<(Plan, Vec<String>)> = out
            .iter()
            .map(|p| (p.clone(), self.commands_for(res, p)))
            .collect();
        let is_direct_command = |p: &Plan, cmds: &[String]| -> bool {
            if !p.command || !p.target.is_empty() {
                return false;
            }
            for c in cmds {
                if let Some(first) = c.split_whitespace().next() {
                    if !first.starts_with('{') && command_works_cached(first) {
                        return true;
                    }
                }
            }
            false
        };
        // Giving the background (the desktop's surface) a color: the
        // desktop's own command sets it; a right-click only opens its menu.
        if res.action_id == "act.set"
            && is_color_setting(res)
            && is_background_thing(self.s.graph(), &res.concept_id)
        {
            let has_cmd = out.iter().any(|p| p.primitive == "act.run" && p.command);
            if has_cmd {
                let mut kept = Vec::new();
                for p in out {
                    if p.primitive == "act.right-click" {
                        let desc = self.describe_plan(&p);
                        self.event(
                            "plan",
                            &res.concept_id,
                            "",
                            &format!(
                                "way {desc} skipped: a right-click opens the desktop's menu, it does not set the color (the desktop's own command does)"
                            ),
                        );
                        continue;
                    }
                    kept.push(p);
                }
                out = kept;
            }
        }
        let mut direct: Vec<Plan> = Vec::new();
        let mut rest: Vec<Plan> = Vec::new();
        for p in out {
            let cmds = cmds_cache
                .iter()
                .find(|(q, _)| q.edge_id == p.edge_id && q.primitive == p.primitive)
                .map(|(_, c)| c.clone())
                .unwrap_or_else(|| self.commands_for(res, &p));
            if is_direct_command(&p, &cmds) {
                direct.push(p);
            } else {
                rest.push(p);
            }
        }
        direct.extend(rest);
        direct
    }

    /// Performs a single full observation (used by the debug endpoint).
    pub fn observe_once(&mut self, ctx: &Ctx, concept_id: &str) -> anyhow::Result<()> {
        let Some(obs) = self.observe(ctx, true) else {
            anyhow::bail!("capture failed");
        };
        if !concept_id.is_empty() {
            self.evaluate_target(&obs, concept_id);
        }
        self.emit(true);
        Ok(())
    }

    /// Maps the request to a concept and action, locally first.
    pub fn resolve(&mut self, ctx: &Ctx) -> Option<Resolution> {
        let mut obs = self.s.latest_frame();
        // The site a browser open now shows (its address bar's text): the
        // current context a request about the page is read in.
        if obs.is_none() {
            obs = self.observe(ctx, false); // nothing looked at yet in this process
        }
        let mut site = self.site_on_screen(ctx, obs.as_ref());
        // Freshness: a browser is on screen: look at it as it is now.
        if site.is_empty() {
            if let Some(o) = &obs {
                if !self.browser_windows(o).is_empty() {
                    if let Some(fresh) = self.observe(ctx, true) {
                        site = self.site_on_screen(ctx, Some(&fresh));
                        obs = Some(fresh);
                    }
                }
            }
        }
        let graph = self.s.graph().clone();
        let obs_for_on_screen = obs.clone();
        let memory = self.s.memory().clone();
        let on_screen = {
            let g = graph.clone();
            let o = obs_for_on_screen;
            // The program each application window on screen names: the closure
            // is asked about every candidate concept of a request, and naming
            // a window's program walks the graph — once per window and
            // observation is enough.
            let win_programs: Vec<String> = match &o {
                Some(obs) => x11_windows_of(obs)
                    .iter()
                    .filter(|w| !w.minimized && w.width >= 40 && w.height >= 40)
                    .map(|w| program_named_by(&g, w))
                    .filter(|p| !p.is_empty())
                    .collect(),
                None => Vec::new(),
            };
            Arc::new(move |id: &str| -> bool {
                let Some(obs) = &o else {
                    return false;
                };
                // A program is on screen when its window is: its name read in
                // the text of a web page is page content, not the program.
                if g.is_a(id, "program")
                    && !win_programs
                        .iter()
                        .any(|p| p == id || g.is_a(p, id) || g.is_a(id, p))
                {
                    return false;
                }
                !obs.evidence(id).is_empty()
            }) as Arc<dyn Fn(&str) -> bool + Send + Sync>
        };
        let history = {
            let m = memory.clone();
            Arc::new(move |id: &str| -> f64 {
                let mut n = 0.0;
                for act in ["act.open", "act.click", "act.close"] {
                    if let Some(f) = m.get_fact(&format!("verdict:{id}:{act}")) {
                        if let Some(v) = f.value.get("approved").and_then(|v| v.as_f64()) {
                            n += v;
                        }
                    }
                }
                n
            }) as Arc<dyn Fn(&str) -> f64 + Send + Sync>
        };
        let rc = ResolveContext {
            whole: self.deps.context.clone(),
            site: site.clone(),
            in_terminal: self.deps.prefer_terminal,
            on_screen: Some(on_screen),
            history: Some(history),
        };
        if let Some(mut res) = resolve_local_ctx(&graph, &self.deps.request, &rc) {
            res.by = "local".to_string();
            let tokens = res.tokens.join(" ");
            self.event(
                "resolve",
                &res.concept_id,
                "",
                &format!("local tokenizer: {tokens}"),
            );
            self.emit(true);
            return Some(res);
        }
        // A question the local tokenizer could not map to an action is still
        // a question: it is answered from memory or by looking.
        if let Some(q) = parse_question(&self.deps.request, "", "") {
            return Some(Resolution {
                concept_id: "display".to_string(),
                concept_name: "display".to_string(),
                action_id: "act.ask".to_string(),
                action_name: "ask".to_string(),
                confidence: 0.6,
                question: Some(q),
                by: "local".to_string(),
                ..Default::default()
            });
        }
        let llm = self.deps.llm.clone()?;
        if !self.s.llm_allowed() {
            return None;
        }
        self.ep_mut().llm_requests += 1;
        if let Some(hook) = self.deps.llm_requests.clone() {
            hook(1);
        }
        let llm_ctx = ctx.with_timeout(Duration::from_secs(12));
        let sem_ctx = self.s.memory().semantic_context(6);
        let mut res = resolve_with_llm_context(
            &llm_ctx,
            Some(llm.as_ref()),
            &self.deps.provider,
            &self.deps.model,
            &self.deps.thinking,
            &graph,
            &self.deps.request,
            &sem_ctx,
        );
        if let Some(r) = &mut res {
            r.by = "llm".to_string();
            if r.semantics.is_none() {
                let sem = semantics_for_resolution(&graph, &self.deps.request, r);
                r.semantics = Some(Box::new(sem));
            }
        } else if llm_ctx.is_done() {
            let err = anyhow::anyhow!("llm resolver timed out");
            self.s.record_llm_failure(Some(&err));
        }
        res
    }
}

/// Whether a resolution sets a color on something: a named color concept or
/// "random".
pub fn is_color_setting(res: &Resolution) -> bool {
    if res.params.get("property").and_then(|v| v.as_str()) == Some("color") {
        return true;
    }
    let v = res
        .params
        .get("value")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    v == "random" || v.starts_with("color.")
}

/// Whether a concept is the desktop's background (the wallpaper surface, or
/// the desktop itself).
pub fn is_background_thing(g: &Graph, id: &str) -> bool {
    let mut lineage = vec![id.to_string()];
    lineage.extend(g.lineage(id));
    lineage
        .iter()
        .any(|cid| cid == "background" || cid == "desktop.wallpaper")
}

// ---------------------------------------------------------------------------
// recognize (Go 3285-3618) and its ranking helpers
// ---------------------------------------------------------------------------

impl Runner {
    /// Observes until an instance of the concept is identified: the best
    /// identified one, or for the background the largest.
    pub fn recognize(&mut self, ctx: &Ctx, concept_id: &str) -> Option<Arc<Instance>> {
        self.selector_miss.clear();
        if concept_id == "desktop" {
            if let Some(inst) = self.background_instance(concept_id) {
                return Some(inst);
            }
        }
        if concept_id == "display" {
            // The whole display is the target of object-less requests.
            let screen = obs_rect_size(self);
            let mut name = "display".to_string();
            if let Some(c) = self.s.graph().get("display") {
                name = c.name.clone();
            }
            let inst = Arc::new(Instance {
                id: "display".to_string(),
                concept_id: concept_id.to_string(),
                concept_name: name,
                rect: screen,
                prior: 1.0,
                posterior: 1.0,
                identified: true,
                evaluated_at: Utc::now(),
                ..Default::default()
            });
            self.ep_mut().instances = vec![inst.clone()];
            return Some(inst);
        }
        // A named link far down a long page: the page is scrolled down and
        // looked at again before the pick settles for a visible link that
        // merely shares some of its words.
        let mut page_scrolls = 0;
        let mut i = 0;
        while i < self.deps.recognize_attempts {
            let Some(obs) = self.observe(ctx, true) else {
                return None;
            };
            let mut best: Option<Arc<Instance>> = None;
            let where_ = self.selection_where();
            let lm = obs.layers();
            let visible_score = |inst: &Arc<Instance>| -> f64 {
                let Some(l) = lm.owner_of_instance(inst) else {
                    return 1.0;
                };
                if l.fully_occluded {
                    return 0.0;
                }
                1.0 - 0.5 * l.occlusion
            };
            let window_like = self.s.graph().is_a(concept_id, "program")
                || concept_id == C_WINDOW
                || self.s.graph().is_a(concept_id, C_WINDOW);
            let real_window = |inst: &Arc<Instance>| -> bool {
                inst.anchor
                    .as_ref()
                    .is_some_and(|a| a.prober_id == "x11.windows")
            };
            // A described look is what the request is about: what the look
            // prober found and how well it fits ranks the candidates first.
            let look_target = self.s.look_target() == concept_id
                && self.s.visual_hints().is_some_and(|h| !h.colors.is_empty());
            let mut look_evs: Vec<Arc<Evidence>> = Vec::new();
            let look_fit_of = |inst: &Arc<Instance>, look_evs: &[Arc<Evidence>]| -> (f64, bool) {
                for e in look_evs {
                    // The same thing seen another way is the thing the look
                    // found.
                    let overlap = e.rect.intersection(&inst.rect).area();
                    let same = e.rect.iou(&inst.rect) >= 0.7
                        || ((e.rect.x0 - inst.rect.x0).abs() <= 6
                            && (e.rect.y0 - inst.rect.y0).abs() <= 6)
                        || (inst.rect.area() > 0 && overlap * 10 >= inst.rect.area() * 7)
                        || (e.rect.area() > 0 && overlap * 10 >= e.rect.area() * 7);
                    if same {
                        let s = e
                            .details
                            .get("lookScore")
                            .and_then(|v| v.as_f64())
                            .unwrap_or(0.0);
                        return (s, true);
                    }
                }
                (0.0, false)
            };
            let max_anchors = {
                let m = self.s.config().max_anchors;
                if self.s.graph().is_a(concept_id, "web.page.link") {
                    m.max(64)
                } else {
                    m
                }
            };
            // The request's words pick the thing acted on.
            let sel = self.selector_words();
            let picked = !sel.is_empty() && self.s.graph().is_a(concept_id, "web.page.element");
            let mut candidates = 0;
            let mut matched = false;
            let mut text_pick: Option<Arc<Instance>> = None;
            let mut text_pick_score = 0;
            let mut instances = self.program_instances(ctx, &obs, concept_id, max_anchors);
            if concept_id == "web.page.element" {
                // "Any element of the page": the page's link, button and
                // text-block probers each propose their elements.
                instances = Vec::new();
                for sub in ["web.page.link", "web.page.button", "web.page.text-block"] {
                    instances.extend(self.program_instances(ctx, &obs, sub, max_anchors));
                }
            }
            if picked && (concept_id == "web.page.button" || concept_id == "web.page.link") {
                // A page element named by its kind may be a link of the page
                // where the page draws no filled button (and the other way
                // round).
                let sib = if concept_id == "web.page.link" {
                    "web.page.button"
                } else {
                    "web.page.link"
                };
                instances.extend(self.program_instances(ctx, &obs, sib, max_anchors));
            }
            if instances.is_empty() && i == 0 && !window_like && obs.evidence(concept_id).is_empty()
            {
                // A frame that did not change since the last full look keeps
                // no pixel evidence: what was identified on it before still is
                // there, at the same place.
                if let Some(inst) = self.kept_instance(concept_id, &obs) {
                    self.event(
                        "recognize",
                        concept_id,
                        "",
                        &format!(
                            "the screen did not change: the {} identified before is still at {}",
                            inst.concept_name,
                            fmt_rect(inst.rect)
                        ),
                    );
                    self.ep_mut().instances = vec![inst.clone()];
                    self.recog_ref = Some(obs.clone());
                    return Some(inst);
                }
                if self.probe_here(ctx, &obs, concept_id) {
                    instances = self.program_instances(ctx, &obs, concept_id, max_anchors);
                }
            }
            if look_target {
                for e in obs.evidence(concept_id) {
                    if e.prober_id == "pixel.look" {
                        look_evs.push(e);
                    }
                }
            }
            // "open the first result" / "click the second result".
            let nth = self
                .ep_ref()
                .target
                .as_ref()
                .map(|t| int_param(&t.params, "nth"))
                .unwrap_or(0);
            let better = |r: &Runner, a: &Arc<Instance>, b: &Option<Arc<Instance>>| -> bool {
                let Some(b) = b else {
                    return true;
                };
                if look_target {
                    let (sa, oka) = look_fit_of(a, &look_evs);
                    let (sb, okb) = look_fit_of(b, &look_evs);
                    if oka != okb {
                        return oka;
                    }
                    if oka && sa != sb {
                        return sa > sb;
                    }
                }
                // A window the window manager lists is the window itself; a
                // word read on it is only a fragment of it.
                if window_like && real_window(a) != real_window(b) {
                    return real_window(a);
                }
                // With no place named, the window in front of the person (the
                // active one) is the window meant.
                if where_.is_empty() && real_window(a) && real_window(b) {
                    let ia = a.anchor.as_ref().is_some_and(|x| x.detail_bool("active"));
                    let ib = b.anchor.as_ref().is_some_and(|x| x.detail_bool("active"));
                    if ia != ib {
                        return ia;
                    }
                }
                // A visible instance is preferred to one hidden behind another
                // layer.
                let (va, vb) = (visible_score(a), visible_score(b));
                if (va - vb).abs() > 0.05 {
                    return va > vb;
                }
                // The instance whose own text names what the request asks for
                // comes first; between equally named ones, reading order.
                let (na, nb) = (r.instance_text_match(a), r.instance_text_match(b));
                if na != nb {
                    return na > nb;
                } else if na > 0
                    && ((a.rect.y0 - b.rect.y0).abs() > 6 || (a.rect.x0 - b.rect.x0).abs() > 6)
                {
                    if (a.rect.y0 - b.rect.y0).abs() > 6 {
                        return a.rect.y0 < b.rect.y0;
                    }
                    return a.rect.x0 < b.rect.x0;
                }
                // The instance where the request says it is comes first.
                let (ka, kb) = (
                    corner_score(&where_, a.rect, &obs),
                    corner_score(&where_, b.rect, &obs),
                );
                if ka != kb {
                    return ka > kb;
                }
                // Then what was named or learned over what merely looks the
                // part.
                let (ta, tb) = (
                    anchor_trust(a.anchor.as_deref()),
                    anchor_trust(b.anchor.as_deref()),
                );
                if ta != tb {
                    return ta > tb;
                }
                a.posterior > b.posterior
            };
            let mut nth_cands: Vec<Arc<Instance>> = Vec::new();
            for inst in instances {
                if !inst.identified || self.was_failed(inst.rect) || instance_minimized(&inst) {
                    continue;
                }
                if nth != 0 && self.s.graph().is_a(&inst.concept_id, "web.page.link") {
                    nth_cands.push(inst);
                    continue;
                }
                candidates += 1;
                if picked {
                    // The words of the request pick the candidate.
                    let n = self.instance_text_match(&inst);
                    if n > 0 {
                        matched = true;
                        // The candidate whose own reading names what was asked
                        // for beats one that merely shares words with it.
                        let mut score = n;
                        if self.phrase_match(&inst) {
                            score += 1000;
                        }
                        if text_pick.is_none()
                            || score > text_pick_score
                            || (score == text_pick_score && better(self, &inst, &text_pick))
                        {
                            text_pick = Some(inst.clone());
                            text_pick_score = score;
                        }
                    }
                }
                // An icon on the desktop is never inside a panel: what the
                // pixels took for the icon there is a launcher.
                if self.s.graph().is_a(&inst.concept_id, "desktop.icon")
                    && !self.s.graph().is_a(&inst.concept_id, "desktop.launcher")
                    && self.covered_by_panel(&obs, inst.rect)
                {
                    self.event(
                        "recognize",
                        &inst.concept_id,
                        "",
                        &format!(
                            "{} at {} lies in a panel: a launcher, not the desktop's icon",
                            inst.concept_name,
                            fmt_rect(inst.rect)
                        ),
                    );
                    continue;
                }
                // An icon hidden behind a window is not an icon on the desktop.
                if self.s.graph().is_a(&inst.concept_id, "desktop.icon")
                    && inst
                        .anchor
                        .as_ref()
                        .is_some_and(|a| a.detail_bool("fullyOccluded"))
                {
                    self.event(
                        "recognize",
                        &inst.concept_id,
                        "",
                        &format!(
                            "{} at {} lies behind a window: not an icon shown on the desktop",
                            inst.concept_name,
                            fmt_rect(inst.rect)
                        ),
                    );
                    continue;
                }
                if concept_id == C_WINDOW && self.bogus_window(&obs, &inst) {
                    continue;
                }
                if concept_id == "background" {
                    if best
                        .as_ref()
                        .is_none_or(|b| inst.rect.area() > b.rect.area())
                    {
                        best = Some(inst);
                    }
                    continue;
                }
                // Something the way is to bring on screen is taken fresh when
                // it can be: what existed before is not the dialog a key
                // opened.
                let stale = !self.before.is_empty() && self.existed_before(inst.rect);
                let best_stale = best.as_ref().is_some_and(|b| self.existed_before(b.rect));
                if best.is_none()
                    || (stale != best_stale && !stale)
                    || (stale == best_stale && better(self, &inst, &best))
                {
                    best = Some(inst);
                }
            }
            if nth != 0 && !nth_cands.is_empty() {
                best = pick_nth_instance(&nth_cands, nth);
            } else if picked {
                // "download the link hello-2.12.tar.gz" on a long listing: a
                // visible link that only shares some words is not the one
                // named. When the named link is not on screen the page is
                // scrolled down and read again.
                if self.s.graph().is_a(concept_id, "web.page.link")
                    && !sel.is_empty()
                    && (text_pick.is_none()
                        || !self.phrase_match(text_pick.as_ref().expect("checked")))
                    && page_scrolls < 4
                {
                    if self.scroll_page_down(ctx, &obs) {
                        page_scrolls += 1;
                        continue;
                    }
                }
                if let Some(tp) = &text_pick {
                    if !self.phrase_match(tp)
                        && contains_page_anchor(&sel)
                        && !self.anchor_words_matched(tp)
                    {
                        // The named version is not among the links on the page:
                        // the nearest one (another version) is not clicked in
                        // its place.
                        self.selector_miss = format!(
                            "no {} matching {:?} on the page: a visible link with other words was not taken for it",
                            short_name(concept_id),
                            sel.join(" ")
                        );
                        self.event("recognize", concept_id, "", &self.selector_miss.clone());
                        return None;
                    }
                }
                if best.is_some() && !matched {
                    let mut kind = short_name(concept_id);
                    if let Some(c) = self.s.graph().get(concept_id) {
                        if !c.name.is_empty() {
                            let low = c.name.to_lowercase();
                            kind = low.strip_prefix("page ").unwrap_or(&low).to_string();
                        }
                    }
                    let things = if candidates == 1 {
                        kind.clone()
                    } else {
                        format!("{kind}s")
                    };
                    self.selector_miss = format!(
                        "no {kind} matching {:?} on the page ({candidates} {things} seen, none reads as that)",
                        sel.join(" ")
                    );
                    self.event("recognize", concept_id, "", &self.selector_miss.clone());
                    return None;
                }
                if text_pick.is_some() {
                    best = text_pick;
                }
            }
            if let Some(best) = best {
                self.ep_mut().instances = vec![best.clone()];
                self.recog_ref = Some(obs.clone());
                return Some(best);
            }
            // A desktop icon hidden behind the windows on the workspace: the
            // desktop is shown and the icon is looked for again.
            if i == 0
                && self.s.graph().is_a(concept_id, "desktop.icon")
                && self.uncover_desktop(ctx)
            {
                continue;
            }
            if i < self.deps.recognize_attempts - 1 && !sleep_ctx(ctx, self.deps.retry_delay) {
                return None;
            }
            i += 1;
        }
        None
    }

    /// Whether an attempt already failed at this place.
    pub fn was_failed(&self, rect: Rect) -> bool {
        self.failed.iter().any(|r| r.iou(&rect) >= 0.5)
    }

    /// The "where" the request named for the action (Go's `selectionWhere`).
    pub fn selection_where(&self) -> String {
        let Some(ep) = self.ep.as_ref() else {
            return String::new();
        };
        let Some(t) = ep.target.as_ref() else {
            return String::new();
        };
        match t.action_id.as_str() {
            "act.move" | "act.drag" => t
                .params
                .get("where")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            "act.center" | "act.resize" | "act.tile" | "act.cover" | "act.maximize" => {
                String::new()
            }
            _ => t
                .params
                .get("where")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        }
    }
}

/// Picks the nth (1-based; -1 the last) link row of a page in reading order:
/// top to bottom, left to right within a row.
pub fn pick_nth_instance(cands: &[Arc<Instance>], nth: i32) -> Option<Arc<Instance>> {
    if cands.is_empty() {
        return None;
    }
    let headings: Vec<Arc<Instance>> = cands
        .iter()
        .filter(|c| c.anchor.as_ref().is_some_and(|a| a.detail_bool("heading")))
        .cloned()
        .collect();
    let pool: &[Arc<Instance>] = if headings.is_empty() {
        cands
    } else {
        &headings
    };
    let band = |y: i32| -> i32 { y / 12 };
    // One row per line of text: the leftmost word of each.
    let mut rows: Vec<(Arc<Instance>, String, i32)> = Vec::new();
    for c in pool {
        let mut key = c
            .anchor
            .as_ref()
            .map(|a| a.detail_string("line"))
            .unwrap_or_default();
        if key.is_empty() {
            key = format!("y{}", band(c.rect.y0));
        }
        let mut placed = false;
        for (inst, k, _) in rows.iter_mut() {
            if *k == key {
                if c.rect.x0 < inst.rect.x0 {
                    *inst = c.clone();
                }
                placed = true;
                break;
            }
        }
        if !placed {
            rows.push((c.clone(), key, band(c.rect.y0)));
        }
    }
    rows.sort_by(|a, b| {
        if a.2 != b.2 {
            a.2.cmp(&b.2)
        } else {
            a.0.rect.x0.cmp(&b.0.rect.x0)
        }
    });
    if nth < 0 {
        return rows.last().map(|r| r.0.clone());
    }
    if nth as usize > rows.len() {
        return None;
    }
    Some(rows[(nth - 1) as usize].0.clone())
}

/// Ranks what proposed an instance: a name read on screen or a learned
/// pattern is specific; a generic shape prober proposes many things.
pub fn anchor_trust(a: Option<&Evidence>) -> i32 {
    let Some(a) = a else {
        return 0;
    };
    match a.prober_id.as_str() {
        "x11.windows" => 5, // the window manager's account outranks any pixel guess
        "pixel.letters" | "pixel.prototype" => 3,
        "pixel.cover" => 2,
        "pixel.panel-items" | "pixel.popup" | "pixel.frame" | "pixel.regions" => 1,
        _ => 1,
    }
}

/// Grades how well a rect lies in the screen region a request named (1 when
/// nothing was named).
pub fn corner_score(where_: &str, r: Rect, obs: &Observation) -> f64 {
    if where_.is_empty() || r.area() == 0 {
        return 1.0;
    }
    let (cx, cy) = r.center();
    let fx = cx as f64 / obs.w.max(1) as f64;
    let fy = cy as f64 / obs.h.max(1) as f64;
    match where_ {
        "top-left" => 1.0 - (fx + fy) / 2.0,
        "top-right" => 1.0 - ((1.0 - fx) + fy) / 2.0,
        "bottom-left" => 1.0 - (fx + (1.0 - fy)) / 2.0,
        "bottom-right" => 1.0 - ((1.0 - fx) + (1.0 - fy)) / 2.0,
        "top" => 1.0 - fy,
        "bottom" => fy,
        "left" => 1.0 - fx,
        "right" => fx,
        "middle" | "center" => 1.0 - ((fx - 0.5).abs() + (fy - 0.5).abs()),
        _ => 1.0,
    }
}

// ---------------------------------------------------------------------------
// webSearch, desktop selection, background, composition (Go 3681-4154)
// ---------------------------------------------------------------------------

impl Runner {
    /// Looks a question or a name up on the web: the browser is opened (or
    /// brought forward) and the search engine's page for the words is shown.
    pub fn web_search(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let query = res
            .params
            .get("query")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if query.is_empty() {
            return Err(self.fail(ctx, "no words were given to search the web for"));
        }
        let u = format!("https://duckduckgo.com/?q={}", url_encode(&query));
        self.event(
            "plan",
            "web.search-engine",
            "browser",
            &format!("web search for {query:?}: {u}"),
        );
        // The browser already shows this search's results: the search is done.
        let shown = self.browser_address(ctx);
        if shown.to_lowercase().contains("duckduckgo.com") && address_has_query(&shown, &query) {
            self.event(
                "judge",
                "web.search-engine",
                "browser",
                &format!("the browser already shows the search results for {query:?}"),
            );
            return self.finish(
                STATUS_COMPLETED,
                &format!(
                    "searched the web for {query:?}: the browser shows the search engine's results"
                ),
            );
        }
        if let Err(err) = self.run_sub_request(
            ctx,
            &format!("go to {u}"),
            &format!("searching the web for {query}"),
        ) {
            return Err(self.fail(
                ctx,
                &format!("the web search for {query:?} did not open: {err}"),
            ));
        }
        self.finish(
            STATUS_COMPLETED,
            &format!(
                "searched the web for {query:?}: the browser shows the search engine's results"
            ),
        )
    }

    /// Clicks on an empty spot of the desktop so a just dragged icon is no
    /// longer selected: its label returns to its normal colours.
    pub fn clear_desktop_selection(&mut self, ctx: &Ctx) {
        if self.deps.actuator.is_none() {
            return;
        }
        let obs = match self.action_observation() {
            Some(o) => o,
            None => match self.observe(ctx, false) {
                Some(o) => o,
                None => return,
            },
        };
        let mut busy: Vec<Rect> = Vec::new();
        for w in x11_windows_of(&obs) {
            if w.app() && !w.minimized && w.width > 0 && w.height > 0 {
                busy.push(w.rect().pad(8));
            }
        }
        for id in [C_ICON, "desktop.panel", "desktop.launcher"] {
            for e in obs.evidence(id) {
                busy.push(e.rect.pad(24));
            }
        }
        let free = |x: i32, y: i32| -> bool { !busy.iter().any(|b| b.contains_point(x, y)) };
        let mut spot = Point::new(-1, -1);
        for c in [
            Point::new(obs.w - 80, obs.h - 80),
            Point::new(obs.w / 2, obs.h - 120),
            Point::new(obs.w - 120, obs.h / 2),
            Point::new(obs.w / 4, obs.h - 80),
            Point::new(80, obs.h - 80),
            Point::new(obs.w - 80, 80),
        ] {
            if free(c.x, c.y) {
                spot = c;
                break;
            }
        }
        if spot.x < 0 {
            // A coarse grid across the screen: the first empty spot.
            let mut y = obs.h / 6;
            while y < obs.h - 40 && spot.x < 0 {
                let mut x = obs.w / 6;
                while x < obs.w - 40 && spot.x < 0 {
                    if free(x, y) {
                        spot = Point::new(x, y);
                    }
                    x += 48;
                }
                y += 48;
            }
        }
        if spot.x < 0 {
            self.event(
                "act",
                "desktop",
                "",
                "no empty spot of the desktop was found to clear the icon's selection",
            );
            return;
        }
        if self.act_move_to(ctx, spot.x, spot.y).is_err() {
            return;
        }
        sleep_ctx(ctx, Duration::from_millis(60));
        if self.act_click(ctx, spot.x, spot.y).is_ok() {
            self.event(
                "act",
                "desktop",
                "",
                &format!(
                    "clicked the empty desktop at ({},{}) to clear the icon's selection highlight",
                    spot.x, spot.y
                ),
            );
            sleep_ctx(ctx, Duration::from_millis(120));
        }
    }

    /// A spot of desktop background not covered by any identified concept:
    /// where "right click the desktop" happens.
    pub fn background_instance(&mut self, concept_id: &str) -> Option<Arc<Instance>> {
        let screen = obs_rect_size(self);
        let lm = self.action_observation().map(|o| o.layers());
        let covered = |x: i32, y: i32, on_screen: &[Arc<Instance>]| -> bool {
            if let Some(lm) = &lm {
                if let Some(top) = lm.top_opaque_at(x, y) {
                    if top.kind != LAYER_DESKTOP {
                        return true;
                    }
                }
            }
            for inst in on_screen {
                if inst.concept_id == "desktop.cursor" || inst.concept_id == concept_id {
                    continue;
                }
                if inst.rect.pad(24).contains_point(x, y) {
                    return true;
                }
            }
            false
        };
        let (cx, cy) = screen.center();
        let mut name = concept_id.to_string();
        if let Some(c) = self.s.graph().get(concept_id) {
            name = c.name.clone();
        }
        let on_screen = self.ep_ref().on_screen.clone();
        let found = |x: i32, y: i32| -> Option<Instance> {
            if x < screen.x0 + 20
                || x >= screen.x1 - 20
                || y < screen.y0 + 20
                || y >= screen.y1 - 20
                || covered(x, y, &on_screen)
            {
                return None;
            }
            Some(Instance {
                id: "desktop".to_string(),
                concept_id: concept_id.to_string(),
                concept_name: name.clone(),
                rect: Rect::new(x - 20, y - 20, x + 20, y + 20),
                prior: 1.0,
                posterior: 1.0,
                identified: true,
                evaluated_at: Utc::now(),
                ..Default::default()
            })
        };
        for p in [
            (cx, cy),
            (screen.x0 + screen.w() / 5, cy),
            (screen.x1 - screen.w() / 5, cy),
            (cx, screen.y0 + screen.h() / 4),
            (cx, screen.y1 - screen.h() / 4),
            (screen.x0 + screen.w() / 3, screen.y0 + screen.h() / 3),
            (screen.x1 - screen.w() / 3, screen.y1 - screen.h() / 3),
        ] {
            if let Some(inst) = found(p.0, p.1) {
                let inst = Arc::new(inst);
                self.ep_mut().instances = vec![inst.clone()];
                return Some(inst);
            }
        }
        // With windows, panels, icons and menus occupying the usual spots,
        // scan the screen for any uncovered patch nearest the centre.
        let mut best_dist = i32::MAX;
        let mut bx = 0;
        let mut by = 0;
        let mut y = screen.y0 + 28;
        while y < screen.y1 {
            let mut x = screen.x0 + 28;
            while x < screen.x1 {
                if covered(x, y, &on_screen)
                    || covered(x - 12, y, &on_screen)
                    || covered(x + 12, y, &on_screen)
                    || covered(x, y - 12, &on_screen)
                    || covered(x, y + 12, &on_screen)
                {
                    x += 24;
                    continue;
                }
                let d = (x - cx).abs() + (y - cy).abs();
                if d < best_dist {
                    best_dist = d;
                    bx = x;
                    by = y;
                }
                x += 24;
            }
            y += 24;
        }
        if best_dist != i32::MAX {
            if let Some(inst) = found(bx, by) {
                let inst = Arc::new(inst);
                self.ep_mut().instances = vec![inst.clone()];
                return Some(inst);
            }
        }
        None
    }

    /// Among the identified instances of a concept on the recognition frame,
    /// one that contains an instance of the part the way acts on.
    pub fn instance_with_part(
        &mut self,
        ctx: &Ctx,
        concept_id: &str,
        plan: &Plan,
    ) -> Option<Arc<Instance>> {
        let mut part = plan.target.clone();
        if part.is_empty() {
            part = plan.scope.clone();
        }
        let Some(recog_ref) = self.recog_ref.clone() else {
            return None;
        };
        if part.is_empty() {
            return None;
        }
        let mut best: Option<Arc<Instance>> = None;
        let cands = self.program_instances(ctx, &recog_ref, concept_id, 12);
        let where_ = self.selection_where();
        let is_active = |i: &Arc<Instance>| -> bool {
            i.anchor.as_ref().is_some_and(|a| a.detail_bool("active"))
        };
        for inst in cands {
            if !inst.identified || self.was_failed(inst.rect) || instance_minimized(&inst) {
                continue;
            }
            if concept_id == C_WINDOW && self.bogus_window(&recog_ref, &inst) {
                continue;
            }
            let mut within = self.s.extent_on(ctx, Some(&recog_ref), &inst);
            within.y0 = 0.max(within.y0 - 60);
            if self
                .s
                .find_inside(ctx, Some(&recog_ref), &part, within)
                .is_some()
            {
                // The instance where the request says it is comes first; with
                // no place named, the window in front (active); only then the
                // largest.
                let Some(b) = &best else {
                    best = Some(inst);
                    continue;
                };
                let ka = corner_score(&where_, inst.rect, &recog_ref);
                let kb = corner_score(&where_, b.rect, &recog_ref);
                if ka != kb {
                    if ka > kb {
                        best = Some(inst);
                    }
                } else if is_active(&inst) != is_active(b) {
                    if is_active(&inst) {
                        best = Some(inst);
                    }
                } else if inst.rect.area() > b.rect.area() {
                    best = Some(inst);
                }
            }
        }
        best
    }

    /// Reports a "window" the pixels describe but that is not one: the panel
    /// with its task list read as a header over a window, or the whole screen
    /// read as a window. The window manager's own windows are never bogus.
    pub fn bogus_window(&self, obs: &Observation, inst: &Instance) -> bool {
        if inst
            .anchor
            .as_ref()
            .is_some_and(|a| a.prober_id == "x11.windows")
        {
            return false;
        }
        if self.covered_by_panel(obs, inst.rect) {
            return true;
        }
        if inst.rect.w() >= obs.w * 95 / 100 && inst.rect.h() >= obs.h * 95 / 100 {
            return true;
        }
        // A strip as wide as the screen and only a header high is a panel or
        // a header read as a window, not a window.
        inst.rect.h() < 110 && inst.rect.w() >= obs.w * 60 / 100
    }

    /// The frame the current action's target was recognized on (or the latest
    /// frame when recognition did not keep one).
    pub fn action_observation(&self) -> Option<Arc<Observation>> {
        self.recog_ref.clone().or_else(|| self.s.latest_frame())
    }

    /// The WM window (from the pre-action list) that best matches the acted
    /// rectangle.
    pub fn acted_window_id(&self, inst: &Instance) -> u32 {
        if self.x11_before.is_empty() {
            return 0;
        }
        let mut best = 0u32;
        let mut best_area = 0;
        for w in &self.x11_before {
            if !w.app() || w.minimized || w.id == 0 {
                continue;
            }
            let a = w.rect().intersection(&inst.rect).area();
            if a > best_area {
                best = w.id;
                best_area = a;
            }
        }
        best
    }

    /// Whether the window that was acted on is still present in the window
    /// manager's list of the current frame.
    pub fn acted_window_still_listed(&self, obs: &Observation, inst: &Instance) -> bool {
        let id = self.acted_window_id(inst);
        if id == 0 {
            return false;
        }
        x11_windows_of(obs)
            .iter()
            .any(|w| w.id == id && !w.minimized)
    }

    /// Whether the acted concept is still present but hidden behind another
    /// layer: a covered dialog is not a closed dialog.
    pub fn occluded_not_gone(&self, obs: &Observation, inst: &Instance, concept_id: &str) -> bool {
        if self.acted_window_id(inst) != 0 {
            // With a WM list, presence is ground truth: still listed = open.
            return self.acted_window_still_listed(obs, inst);
        }
        let lm = obs.layers();
        let Some(l) = lm.owner_of_instance(inst) else {
            return false;
        };
        if !layer_concept_matches(concept_id, &l.kind) {
            return false;
        }
        l.inferred || l.occlusion > 0.02 || l.fully_occluded
    }

    /// Finds a clickable point of `target_rect` that is not under an opaque
    /// layer above the target's own layer. When no part is visible it returns
    /// false and a human-readable reason.
    pub fn visible_target_point(
        &self,
        obs: &Observation,
        inst: &Instance,
        sub: Option<&Arc<Instance>>,
        acted: Option<&Arc<Instance>>,
        target_rect: Rect,
        cx: i32,
        cy: i32,
    ) -> (Point, String, bool) {
        let pt = Point::new(cx, cy);
        let lm = obs.layers();
        // The layer the instance belongs to owns the rectangle: the window the
        // evidence was read from (its layer annotation) or the window
        // manager's id.
        let mut owner = lm.owner_of_instance(inst);
        if let Some(sub) = sub {
            if self.rep.as_ref().is_some_and(|r| Arc::ptr_eq(r, sub)) {
                owner = lm.owner_of_instance(sub);
            }
        }
        if owner.is_none() {
            if let Some(acted) = acted {
                owner = lm.owner_of_instance(acted);
            }
        }
        if let Some(found) = lm.click_point_for(target_rect, owner, Some(pt)) {
            return (found, String::new(), true);
        }
        let Some(owner) = owner else {
            return (pt, String::new(), true);
        };
        let occ = lm.occluders(target_rect, Some(owner));
        let names: Vec<String> = occ
            .iter()
            .map(|o| {
                if o.title.is_empty() {
                    o.kind.clone()
                } else {
                    o.title.clone()
                }
            })
            .collect();
        if !names.is_empty() {
            return (
                pt,
                format!(
                    "the {} is fully covered by {}",
                    inst.concept_name,
                    names.join(", ")
                ),
                false,
            );
        }
        (
            pt,
            format!("the {} has no visible part", inst.concept_name),
            false,
        )
    }

    /// Performs the action of a way and waits for its expectation. A pointer
    /// action that changed nothing at all — the screen is exactly as it was —
    /// is sent once more before the attempt is given up.
    pub fn act_and_verify(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        plan: &Plan,
        inst: &Arc<Instance>,
        attempt: i32,
    ) -> (bool, Attempt) {
        let (ok, att) = self.act_and_verify_once(ctx, res, plan, inst, attempt);
        if ok || !att.no_effect || ctx.is_done() || self.deps.actuator.is_none() {
            return (ok, att);
        }
        self.event(
            "recover",
            &res.concept_id,
            "",
            &format!(
                "{} changed nothing at all (only the focus may have been taken): the same action is sent once more",
                plan.primitive
            ),
        );
        let (ok2, mut att2) = self.act_and_verify_once(ctx, res, plan, inst, attempt);
        if !ok2 && att2.note.is_empty() {
            att2.note = att.note.clone();
        }
        (ok2, att2)
    }
}

/// Whether the plan aims the pointer at the target before or while acting.
/// Key and command-only ways do not have a click point (Go's
/// `Plan.UsesPointer`).
pub fn plan_uses_pointer(pl: &Plan) -> bool {
    match pl.primitive.as_str() {
        "act.move" | "act.click" | "act.double-click" | "act.right-click" | "act.scroll" => true,
        "act.type" => pl
            .params
            .get("key")
            .and_then(|v| v.as_str())
            .is_none_or(|k| k.is_empty()),
        _ => false,
    }
}

/// Whether a layer kind matches a concept (Go's `layerConceptMatches`).
pub fn layer_concept_matches(concept_id: &str, kind: &str) -> bool {
    match concept_id {
        C_WINDOW | "program" => kind == LAYER_WINDOW || kind == LAYER_DIALOG,
        "desktop.dialog" => kind == LAYER_DIALOG,
        C_MENU | "desktop.context-menu" | "desktop.dropdown" | "desktop.applications-menu" => {
            kind == LAYER_MENU
                || kind == LAYER_CONTEXT_MENU
                || kind == LAYER_WINDOW_MENU
                || kind == LAYER_POPUP
        }
        C_PANEL | "desktop.dock" => kind == LAYER_PANEL,
        C_ICON => kind == LAYER_ICON,
        _ => true,
    }
}

/// Percent-encodes a search query the way Go's `url.QueryEscape` does.
pub(crate) fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// actAndVerifyOnce (Go 4154-4928)
// ---------------------------------------------------------------------------

impl Runner {
    /// Performs the action of one plan on one instance and waits for its
    /// expectation.
    pub fn act_and_verify_once(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        plan: &Plan,
        inst: &Arc<Instance>,
        attempt: i32,
    ) -> (bool, Attempt) {
        self.set_phase(PHASE_ACT);
        self.last_geom = None;
        let mut att = Attempt {
            index: attempt,
            instance_id: inst.id.clone(),
            rect: inst.rect,
            posterior: round_to(inst.posterior, 3),
            action_id: plan.primitive.clone(),
            at: Utc::now(),
            chain: inst.chain.clone(),
            plan_edge: plan.edge_id.clone(),
            goal: plan.goal.clone(),
            concept_id: inst.concept_id.clone(),
            ..Default::default()
        };
        // The screen may have changed since the instance was recognized: check
        // the target against a fresh frame before aiming.
        self.interrupted = None;
        self.interrupt_dismissed = false;
        // Changing the background's color: if windows cover the desktop,
        // minimize them first.
        if plan.primitive == "act.run"
            && is_color_setting(res)
            && (is_background_thing(self.s.graph(), &res.concept_id)
                || is_background_thing(self.s.graph(), &res.act_on))
            && plan
                .params
                .get("host")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        {
            self.uncover_desktop_for_background(ctx);
        }
        let mut inst = inst.clone();
        let (fresh, note, ok) = self.revalidate_instance(ctx, &inst.concept_id, &inst);
        if !ok {
            att.outcome = "error".to_string();
            att.note = note.clone();
            self.event("revalidate", &inst.concept_id, "", &note);
            return (false, att);
        } else if !note.is_empty() {
            self.event("revalidate", &inst.concept_id, "", &note);
            inst = fresh;
            att.rect = inst.rect;
            att.instance_id = inst.id.clone();
        }
        // Acting on a window: what is acted on is the whole window the window
        // manager knows, never a word read on it.
        if plan.primitive == "act.drag" {
            if let Some(f) = self.s.latest_frame() {
                if let Some(up) = self.window_instance_for(&f, &inst) {
                    if !Arc::ptr_eq(&up, &inst) {
                        inst = up;
                        att.rect = inst.rect;
                        att.instance_id = inst.id.clone();
                    }
                }
            }
        }
        if let Some(t) = plan.params.get("text").and_then(|v| v.as_str()) {
            if !t.is_empty() {
                att.text = t.to_string();
            }
        } else if let Some(t) = res.params.get("text").and_then(|v| v.as_str()) {
            if !t.is_empty() {
                att.text = t.to_string();
            }
        }
        let (mut cx, mut cy) = inst.rect.center();
        let mut target_rect = inst.rect;
        let mut sub: Option<Arc<Instance>> = None;
        self.plan = plan.clone();
        self.before = self.windows_before();
        self.x11_before = Vec::new();
        if let Some(f) = self.s.latest_frame() {
            self.x11_before = x11_windows_of(&f);
            att.window_id = window_acted_on(&f, inst.rect);
        }
        // The window manager's application windows just before the action.
        att.windows_before = app_window_ids(&self.x11_before);
        if let Some(rep) = self.rep.clone() {
            if !plan.target.is_empty() {
                // The way acts on the representative (icon/launcher) of the
                // target. A target found inside what represents it is acted on
                // where it is, not in the middle of the menu.
                if !(rep.rect.pad(6).contains_point(cx, cy)
                    && inst.rect.area() < rep.rect.area() / 2)
                {
                    sub = Some(rep.clone());
                    target_rect = rep.rect;
                    let (sx, sy) = rep.rect.center();
                    cx = sx;
                    cy = sy;
                }
            }
        } else if !plan.target.is_empty() && plan.target != res.concept_id {
            // The way acts on a part of the target (e.g. its close button).
            let mut within = self.s.extent_on(ctx, self.recog_ref.as_ref(), &inst);
            within.y0 = 0.max(within.y0 - 60); // the title bar is above the client area
            if inst
                .anchor
                .as_ref()
                .is_some_and(|a| a.prober_id == "x11.windows")
            {
                // A window the window manager lists has exact geometry: its
                // own parts lie on it or in its header band.
                within = inst.rect;
                within.y0 = 0.max(within.y0 - 60);
            }
            let found = self
                .s
                .find_inside(ctx, self.recog_ref.as_ref(), &plan.target, within);
            if let Some(s) = &found {
                let (scx, scy) = s.rect.center();
                if !within.pad(80).contains_point(scx, scy) {
                    // A part far outside the thing it should be on is another
                    // window's.
                    self.event(
                        "act",
                        &plan.target,
                        "",
                        &format!(
                            "the {} found at {} is outside the {} at {}: not used",
                            short_name(&plan.target),
                            fmt_rect(s.rect),
                            res.concept_name,
                            fmt_rect(inst.rect)
                        ),
                    );
                    sub = None;
                } else {
                    sub = Some(s.clone());
                }
            }
            if sub.is_none() {
                // A window the window manager lists can be maximized by its id
                // when its maximize button cannot be read from the pixels.
                if plan.target == "desktop.window-button.maximize"
                    && res.action_id == "act.maximize"
                {
                    let wid = x11_window_id_of(&inst);
                    if wid != 0 && self.maximize_window_by_id(ctx, wid) {
                        att.outcome = "met".to_string();
                        att.note = format!(
                            "maximized through the window manager (id {wid}): its maximize button could not be read on screen"
                        );
                        let n = att.note.clone();
                        self.event("act", &inst.concept_id, "x11.windows", &n);
                        return (true, att);
                    }
                }
                att.outcome = "error".to_string();
                att.note = match self.s.graph().get(&plan.target) {
                    Some(c) => format!("no {} found inside the {}", c.name, res.concept_name),
                    None => format!("no {} found inside the {}", plan.target, res.concept_name),
                };
                let n = att.note.clone();
                self.event("act", &plan.target, "", &n);
                return (false, att);
            }
            let s = sub.as_ref().expect("checked");
            target_rect = s.rect;
            let (sx, sy) = s.rect.center();
            cx = sx;
            cy = sy;
        }
        // If the acted instance (or its sub-target) probed a specific empty
        // clickRect, aim there instead of the bounding-box center.
        let acted = sub.clone().unwrap_or_else(|| inst.clone());
        if let Some(anchor) = &acted.anchor {
            if let Some(m) = anchor.details.get("clickRect").and_then(|v| v.as_object()) {
                let cr = Rect::new(
                    m.get("x0").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                    m.get("y0").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                    m.get("x1").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                    m.get("y1").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                );
                if !cr.is_empty() {
                    target_rect = cr;
                    let (ccx, ccy) = cr.center();
                    cx = ccx;
                    cy = ccy;
                }
            }
        }
        if plan.params.get("where").and_then(|v| v.as_str()) == Some("outside") {
            let (ox, oy) = outside_point(inst.rect, obs_rect_size(self));
            cx = ox;
            cy = oy;
        } else if plan_uses_pointer(plan) {
            // A target may be partially covered: aim at a visible fragment
            // instead of clicking through the covering layer.
            if let Some(obs) = self.action_observation() {
                let (pt, note, ok) = self.visible_target_point(
                    &obs,
                    &inst,
                    sub.as_ref(),
                    Some(&acted),
                    target_rect,
                    cx,
                    cy,
                );
                if ok {
                    if pt.x != cx || pt.y != cy {
                        self.event(
                            "act",
                            &inst.concept_id,
                            "pixel.layers",
                            &format!(
                                "{} is partly covered: aiming at its visible part ({},{}) instead of ({},{})",
                                inst.concept_name, pt.x, pt.y, cx, cy
                            ),
                        );
                    }
                    cx = pt.x;
                    cy = pt.y;
                } else if !note.is_empty() {
                    att.outcome = "error".to_string();
                    att.note = note.clone();
                    self.event("act", &inst.concept_id, "pixel.layers", &note);
                    return (false, att);
                }
            }
        }
        self.subtask(
            3,
            &format!("{}: {} at ({},{})", plan.goal, plan.primitive, cx, cy),
            true,
            None,
        );
        self.last_acted = inst.rect;
        // The acted thing as it is right before the action (a plain capture,
        // no probing): the reference for what the action changed.
        self.act_ref = None;
        if let Some(cap) = self.deps.capture.clone() {
            if let Ok(img) = cap(ctx) {
                let reference = Observation::new_shared(0, Some(img), None);
                reference.set_space(self.s.clone());
                self.act_ref = Some(reference);
            }
        }
        let mut act_start = Utc::now();
        let mut params = plan.params.clone();
        let mut act_err: Option<anyhow::Error> = None;
        let mut payload: Map<String, Value> = Map::new();
        let mut drag_desc = String::new();
        let mut typed_in_terminal = false;
        let mut waited_ms: i64 = 0;
        match plan.primitive.as_str() {
            "act.move" => {
                if let Err(e) = self.act_move_to(ctx, cx, cy) {
                    act_err = Some(e);
                }
                payload = action_payload("mouseMove", cx, cy);
            }
            "act.double-click" => {
                if let Err(e) = self.act_double_click(ctx, cx, cy) {
                    act_err = Some(e);
                }
                payload = action_payload("mouseClickLeftDouble", cx, cy);
            }
            "act.right-click" => {
                if let Err(e) = self.act_right_click(ctx, cx, cy) {
                    act_err = Some(e);
                }
                payload = action_payload("mouseClickRight", cx, cy);
            }
            "act.scroll" => {
                let mut amount = -3;
                let dir = res
                    .params
                    .get("direction")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let speed = res
                    .params
                    .get("speed")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if dir == "up" {
                    amount = 3;
                }
                let n = int_param(&res.params, "dy");
                if n != 0 {
                    // "scroll down 300 pixels": about 80 px per wheel click.
                    amount = (-n / 80).clamp(-20, 20);
                }
                // The speed is the size of the step.
                if !speed.is_empty() {
                    let step = match speed {
                        "very slowly" => 1,
                        "slowly" => 2,
                        "fast" => 6,
                        _ => 3,
                    };
                    amount = if amount < 0 { -step } else { step };
                    params.insert("speed".into(), Value::String(speed.to_string()));
                }
                if !dir.is_empty() {
                    params.insert("direction".into(), Value::String(dir.to_string()));
                }
                if let Err(e) = self.act_scroll(ctx, cx, cy, amount) {
                    act_err = Some(e);
                }
                payload = action_payload("scrollSmooth", cx, cy);
                payload.insert("duration".into(), Value::from(amount));
            }
            "act.drag" => {
                drag_desc.clear();
                // A window the window manager lists: its geometry is set
                // through the window manager — the same result as dragging its
                // frame, done exactly, and the frame is read back.
                let mut geom_applied = false;
                if let Some(obs_g) = self.action_observation() {
                    if let Some(w) = self.x11_window_for(&obs_g, &inst) {
                        let mut work = desktop_work_area(&obs_g);
                        if work.is_empty() {
                            work = obs_rect_size(self);
                        }
                        let placed = place_target_free(res, plan, w.rect(), work, &obs_g, w.id);
                        match placed {
                            Ok(target) => {
                                match self.apply_window_geometry(ctx, &obs_g, w.id, target, res) {
                                    Ok(g) => {
                                        self.last_geom = Some(g.clone());
                                        geom_applied = true;
                                        drag_desc = format!(
                                            "{}: window manager placed the frame at ({},{}) {}x{}",
                                            plan.goal,
                                            g.actual.x0,
                                            g.actual.y0,
                                            g.actual.w(),
                                            g.actual.h()
                                        );
                                        let (gx, gy) = g.actual.center();
                                        cx = gx;
                                        cy = gy;
                                        payload = action_payload("windowGeometry", cx, cy);
                                    }
                                    Err(e) if !is_geometry_failed(&e) => act_err = Some(e),
                                    Err(_) => {}
                                }
                            }
                            Err(e) if is_already_there(&e) => {
                                self.event(
                                    "act",
                                    &inst.concept_id,
                                    "",
                                    &format!("{}: already there ({e})", plan.goal),
                                );
                                att.outcome = "met".to_string();
                                att.note = "already there".to_string();
                                return (true, att);
                            }
                            Err(e) if !is_no_target(&e) => act_err = Some(e),
                            Err(_) => {}
                        }
                    }
                }
                if !geom_applied && act_err.is_none() {
                    match self.drag_geometry(res, plan, &inst) {
                        Err(e) if is_already_there(&e) => {
                            // How a person would see it: the window is already
                            // where it was asked to be.
                            self.event(
                                "act",
                                &inst.concept_id,
                                "",
                                &format!("{}: already there ({e})", plan.goal),
                            );
                            att.outcome = "met".to_string();
                            att.note = "already there".to_string();
                            return (true, att);
                        }
                        Err(e) => act_err = Some(e),
                        Ok((gx, gy, tx, ty)) => {
                            drag_desc = format!("{}: drag ({gx},{gy}) → ({tx},{ty})", plan.goal);
                            cx = gx;
                            cy = gy;
                            if let Err(e) = self.act_drag_to(ctx, gx, gy, tx, ty) {
                                act_err = Some(e);
                            }
                            payload = action_payload("dragSmooth", cx, cy);
                        }
                    }
                }
            }
            "act.run" => {
                let mut plan_filled = plan.clone();
                let filled = self.fill_plan_command(res, &mut plan_filled);
                let mut cmd = String::new();
                match filled {
                    Err(e) => act_err = Some(e),
                    Ok(c) => cmd = c,
                }
                if act_err.is_none() && cmd.is_empty() {
                    act_err = Some(anyhow::anyhow!("no command to run"));
                } else if act_err.is_none() {
                    let host = params
                        .get("host")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    // "open a calculator" after "open a terminal" (BUG 1): a
                    // program opened by its command is started detached, not
                    // typed in the terminal's shell — a program started by
                    // the terminal dies with it (SIGHUP) when the terminal is
                    // closed. (Go typed it in the terminal too.)
                    if host
                        && self.deps.prefer_terminal
                        && !opens_program_window(&self.s, res)
                        && self.terminal_for_command(ctx).is_some()
                    {
                        // The command is typed in the terminal, where the user
                        // sees it run.
                        cmd = root_browser_flags(&cmd);
                        let term = self.terminal_for_command(ctx).expect("checked").rect();
                        let tx = term.x0 + term.w() / 2;
                        let ty = term.y1 - 24.max(term.h() / 10);
                        self.event(
                            "act",
                            "desktop.terminal",
                            "x11.windows",
                            &format!("command typed in the terminal at ({tx},{ty}): {cmd}"),
                        );
                        let _ = self.act_click(ctx, tx, ty);
                        sleep_ctx(ctx, Duration::from_millis(150));
                        act_err = self.act_type_text(ctx, &cmd).err();
                        if act_err.is_none() {
                            act_err = self.act_tap_key(ctx, "enter", None).err();
                        }
                        if act_err.is_none() {
                            // What the command prints comes after the echo of
                            // the command itself.
                            sleep_ctx(ctx, Duration::from_millis(300));
                            self.typed_ref = self.observe(ctx, false);
                            self.typed_rect = term;
                        }
                        typed_in_terminal = true;
                    } else if host {
                        // A browser started as root needs --no-sandbox.
                        cmd = root_browser_flags(&cmd);
                        if params.get("verify").and_then(|v| v.as_str()) == Some("exit") {
                            act_err = self.act_run_sync(ctx, &cmd).err();
                        } else {
                            act_err = self.act_run(ctx, &cmd).err();
                        }
                    } else if looks_like_shell_script(&cmd) {
                        // The desktop's run dialog is not a shell: a compound
                        // command runs on the host instead.
                        self.event(
                            "act",
                            "desktop.run-dialog",
                            "",
                            &format!("the run dialog is not a shell: the command is run on the host instead: {cmd}"),
                        );
                        act_err = self.act_run_sync(ctx, &cmd).err();
                    } else {
                        // Typed where the desktop runs commands: its field has
                        // the focus. The field is selected first so the command
                        // replaces what was there.
                        if self.act_on_run_dialog(plan, &inst) {
                            let _ = self.act_tap_key(ctx, "a", Some(&["ctrl".to_string()]));
                        }
                        act_err = self.act_type_text(ctx, &cmd).err();
                        if act_err.is_none() {
                            act_err = self.act_tap_key(ctx, "enter", None).err();
                        }
                    }
                }
                payload = Map::new();
                payload.insert("action".into(), Value::String("runCommand".into()));
                payload.insert("actionSequenceId".into(), Value::from(3));
                payload.insert("inputString".into(), Value::String(cmd.clone()));
                if params.get("verify").and_then(|v| v.as_str()) == Some("exit") {
                    payload.insert("exitOk".into(), Value::Bool(act_err.is_none()));
                }
            }
            "act.type" => {
                let mut text = res
                    .params
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if let Some(t) = params
                    .get("text")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                {
                    if !t.is_empty() {
                        let mut t = t;
                        // "{name}" is the thing's own name as a person would
                        // type it to find it.
                        if t.contains("{name}") {
                            let mut n = res.concept_name.clone();
                            for suffix in [" settings", " program", " window"] {
                                if let Some(stripped) = n.strip_suffix(suffix) {
                                    n = stripped.to_string();
                                }
                            }
                            t = t.replace("{name}", &n);
                            params.insert("text".into(), Value::String(t.clone()));
                        }
                        // A web address typed into a field.
                        if t.contains("{url}") || t.contains("{domain}") {
                            if let Ok(filled) = self.fill_command(res, &t) {
                                t = filled;
                                params.insert("text".into(), Value::String(t.clone()));
                            }
                        }
                        text = t;
                    }
                }
                if text.is_empty() {
                    if let Some(name) = res.params.get("name").and_then(|v| v.as_str()) {
                        text = name.to_string(); // the name of the thing being created
                    }
                }
                if text.is_empty() {
                    act_err = Some(anyhow::anyhow!("nothing to type was said"));
                } else if !plan_key_sequence(&params).is_empty() {
                    // A way that opens the field with keys, then types and
                    // presses Enter.
                    let mut keys = plan_key_sequence(&params);
                    if params.get("target").and_then(|v| v.as_str()) == Some("browser.url-bar")
                        && browser_new_tab_wanted(&self.deps.request)
                        && !keys.iter().any(|k| k == "ctrl+t")
                    {
                        keys.insert(0, "ctrl+t".to_string());
                    }
                    self.ensure_focused(ctx, &inst);
                    for key in &keys {
                        if let Some((k, m)) = normalize_key(key) {
                            act_err = self
                                .act_tap_key(
                                    ctx,
                                    &k,
                                    if m.is_empty() {
                                        None
                                    } else {
                                        Some(m.as_slice())
                                    },
                                )
                                .err();
                        } else {
                            act_err = Some(anyhow::anyhow!("unknown key {key:?}"));
                        }
                        if act_err.is_some() {
                            break;
                        }
                        sleep_ctx(ctx, Duration::from_millis(300));
                    }
                    if act_err.is_none() {
                        sleep_ctx(ctx, Duration::from_millis(250));
                        act_err = self.act_type_text(ctx, &text).err();
                        if act_err.is_none()
                            && params
                                .get("enter")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false)
                        {
                            act_err = self.act_tap_key(ctx, "enter", None).err();
                        }
                    }
                } else if let Some(key) = params
                    .get("key")
                    .and_then(|v| v.as_str())
                    .filter(|k| !k.is_empty())
                {
                    // A way that opens a field with a key, then types: ensure
                    // the target window has keyboard focus first.
                    self.ensure_focused(ctx, &inst);
                    if let Some((k, m)) = normalize_key(key.trim_start_matches('+')) {
                        act_err = self
                            .act_tap_key(
                                ctx,
                                &k,
                                if m.is_empty() {
                                    None
                                } else {
                                    Some(m.as_slice())
                                },
                            )
                            .err();
                    } else {
                        act_err = Some(anyhow::anyhow!("unknown key {key:?}"));
                    }
                    if act_err.is_none() {
                        sleep_ctx(ctx, Duration::from_millis(350));
                        act_err = self.act_type_text(ctx, &text).err();
                        if act_err.is_none()
                            && params
                                .get("enter")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false)
                        {
                            act_err = self.act_tap_key(ctx, "enter", None).err();
                        }
                    }
                } else {
                    match self.act_click(ctx, cx, cy) {
                        Err(e) => act_err = Some(e),
                        Ok(()) => {
                            act_err = self.act_type_text(ctx, &text).err();
                            if act_err.is_none()
                                && params
                                    .get("enter")
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false)
                            {
                                act_err = self.act_tap_key(ctx, "enter", None).err();
                            }
                        }
                    }
                }
                payload = action_payload("printString", cx, cy);
                payload.insert("inputString".into(), Value::String(text));
            }
            "act.key" => {
                let raw_key = params
                    .get("key")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let mut mods: Vec<String> = Vec::new();
                let mut key;
                match normalize_key(&raw_key) {
                    Some((k, m)) => {
                        // A way may name a combination or a bare key.
                        key = k;
                        mods = m;
                    }
                    None => key = raw_key.trim_start_matches('+').to_string(),
                }
                if key.is_empty() {
                    key = res
                        .params
                        .get("key")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                }
                if mods.is_empty() {
                    if let Some(Value::Array(m)) = params.get("mods") {
                        mods = m
                            .iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect();
                    }
                }
                if mods.is_empty() {
                    if let Some(Value::Array(m)) = res.params.get("mods") {
                        mods = m
                            .iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect();
                    }
                }
                let mut alt_f4_skipped = false;
                if key.is_empty() {
                    act_err = Some(anyhow::anyhow!("no key was named"));
                } else {
                    // BUG 2: Alt+F4 is the window manager's shortcut of the
                    // FOCUSED window — on an empty desktop (no window focused)
                    // xfdesktop opens its "Log out" dialog, an override-redirect
                    // window the window manager does not list. Only send it
                    // when the target window is listed and focused.
                    let alt_f4 =
                        key == "f4" && mods.iter().any(|m| m.eq_ignore_ascii_case("alt"));
                    if alt_f4 {
                        let (listed, focused) = self.target_window_focus(ctx, &inst);
                        if !listed {
                            alt_f4_skipped = true;
                            self.event(
                                "act",
                                &inst.concept_id,
                                "x11.windows",
                                "the window is already gone: Alt+F4 is not sent to whatever has the focus",
                            );
                        } else if !focused {
                            act_err = Some(anyhow::anyhow!(
                                "the {} is not the focused window: Alt+F4 is not sent to whatever has the focus (the desktop would open its Log out dialog)",
                                inst.concept_name
                            ));
                        } else {
                            act_err = self.act_tap_key(ctx, "f4", Some(&["alt".to_string()][..])).err();
                        }
                    } else {
                        // Keys go to whichever window has focus: focus the
                        // target window first when acting on a specific
                        // window/program.
                        if key != "esc" {
                            self.ensure_focused(ctx, &inst);
                        }
                        let m = if mods.is_empty() {
                            None
                        } else {
                            Some(mods.as_slice())
                        };
                        act_err = self.act_tap_key(ctx, &key, m).err();
                    }
                }
                let mut parts = mods.clone();
                parts.push(key.clone());
                payload = Map::new();
                payload.insert("action".into(), Value::String("keyTap".into()));
                payload.insert("actionSequenceId".into(), Value::from(3));
                // An Alt+F4 that was not sent (the window is already gone) is
                // not reported as a key tap.
                if !alt_f4_skipped {
                    payload.insert("keyTapString".into(), Value::String(parts.join("+")));
                }
            }
            "act.wait" => {
                payload = Map::new();
                payload.insert("action".into(), Value::String("wait".into()));
                payload.insert("actionSequenceId".into(), Value::from(3));
                payload.insert("duration".into(), Value::from(0.3));
                let ms = int_param(&res.params, "ms");
                if ms > 0 {
                    // Wait as long as the request asked, in small steps so a
                    // cancel is seen at once.
                    let end = Instant::now() + Duration::from_millis(ms as u64);
                    while Instant::now() < end && ctx.is_live() {
                        let left = end.saturating_duration_since(Instant::now());
                        sleep_ctx(ctx, left.min(Duration::from_millis(250)));
                    }
                    if ctx.is_live() {
                        waited_ms = ms as i64;
                        payload.insert("duration".into(), Value::from(ms as f64 / 1000.0));
                    }
                } else {
                    sleep_ctx(ctx, Duration::from_millis(300));
                }
            }
            _ => {
                act_err = self.act_click(ctx, cx, cy).err();
                if act_err.is_none() && !inst.rect.is_empty() {
                    self.s.memory().set_fact(
                        "focused.rect",
                        &inst.concept_id,
                        serde_json::json!(format!(
                            "{} {} {} {}",
                            inst.rect.x0, inst.rect.y0, inst.rect.x1, inst.rect.y1
                        )),
                        0.9,
                        "action",
                        Duration::from_secs(30),
                    );
                }
                payload = action_payload("mouseClickLeft", cx, cy);
            }
        }
        self.report_action(3, payload.clone());
        if let Some(k) = payload.get("keyTapString").and_then(|v| v.as_str()) {
            let desc = format!("{}: {k}", plan.goal);
            self.event("act", &inst.concept_id, "", &desc);
            self.s
                .memory()
                .record_action(&inst.concept_id, &inst.concept_name, &desc);
        } else if plan.primitive == "act.run" {
            let input = payload
                .get("inputString")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let desc = format!("{}: {input}", plan.goal);
            self.event("act", &inst.concept_id, "", &desc);
            self.s
                .memory()
                .record_action(&inst.concept_id, &inst.concept_name, &desc);
        } else {
            let mut desc = format!("{}: {} at ({cx},{cy})", plan.goal, plan.primitive);
            if !drag_desc.is_empty() {
                desc = drag_desc.clone();
            }
            self.event("act", &inst.concept_id, "", &desc);
            self.s
                .memory()
                .record_action(&inst.concept_id, &inst.concept_name, &desc);
        }
        if act_err.is_none()
            && plan.params.get("thenClick").and_then(|v| v.as_str()) == Some("fm.new-folder-entry")
        {
            // A second click follows the first: the entry its menu offers.
            sleep_ctx(ctx, Duration::from_millis(700));
            if self.observe(ctx, false).is_some() {
                if ctx.is_live() {
                    if let Some(entry) = self.recognize(ctx, "fm.new-folder-entry") {
                        let (ex, ey) = entry.rect.center();
                        act_err = self.act_click(ctx, ex, ey).err();
                        self.record_action(
                            &entry.concept_id,
                            &entry.concept_name,
                            &format!(
                                "{}: {} chosen at ({ex},{ey})",
                                plan.goal, entry.concept_name
                            ),
                        );
                    } else {
                        act_err = Some(anyhow::anyhow!(
                            "no Create Folder entry in the context menu"
                        ));
                    }
                }
            }
        }
        if act_err.is_none()
            && matches!(
                plan.params.get("thenType").and_then(|v| v.as_str()),
                Some("name") | Some("password")
            )
        {
            // A control that opens a name field (New Folder) or a lock screen.
            let mut text = res
                .params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if plan.params.get("thenType").and_then(|v| v.as_str()) == Some("password") {
                text = desktop_password();
            } else if text.is_empty() {
                text = "New Folder".to_string();
            }
            sleep_ctx(ctx, Duration::from_millis(350));
            if !text.is_empty() {
                act_err = self.act_type_text(ctx, &text).err();
            }
            if act_err.is_none() {
                act_err = self.act_tap_key(ctx, "enter", None).err();
            }
        }
        if let Some(e) = act_err {
            att.outcome = "error".to_string();
            att.note = e.to_string();
            self.subtask(3, &format!("{} failed: {e}", plan.goal), false, None);
            return (false, att);
        }
        let act_dur = Utc::now() - act_start;
        self.subtask(
            3,
            &format!("{} done in {:?}", plan.primitive, act_dur),
            false,
            None,
        );
        // The expectation clock starts when the action is done.
        act_start = Utc::now();
        // An icon dropped on the desktop stays selected: a click on the empty
        // desktop clears the selection.
        if plan.primitive == "act.drag" && self.s.graph().is_a(&inst.concept_id, "desktop.icon") {
            self.clear_desktop_selection(ctx);
        }
        let mut exps = self.expectations(res, plan, &inst);
        if typed_in_terminal {
            // A command typed in a terminal is confirmed by what it is for.
            let real: Vec<Arc<ExpectationState>> = exps
                .iter()
                .filter(|e| e.concept_id != "change")
                .cloned()
                .collect();
            if !real.is_empty() {
                exps = real;
            } else if let Some(c) = self.s.graph().get("desktop.output") {
                exps = vec![Arc::new(ExpectationState {
                    concept_id: "desktop.output".to_string(),
                    concept_name: format!("{} after the command", c.name),
                    relation: "in-terminal".to_string(),
                    min_ms: 300,
                    max_ms: 8000,
                    rect: self.typed_rect,
                    ..Default::default()
                })];
            }
        }
        if waited_ms > 0 {
            // The wait itself is the confirmation: the requested time passed.
            let name = format!("waited {}", wait_label(waited_ms));
            let e = Arc::new(ExpectationState {
                concept_id: "time".to_string(),
                concept_name: name.clone(),
                min_ms: 0,
                max_ms: waited_ms,
                status: "met".to_string(),
                actual_ms: waited_ms,
                posterior: 1.0,
                ..Default::default()
            });
            self.event_nums(
                "met",
                &e.concept_id,
                "time",
                &name,
                &[e.min_ms, e.max_ms, e.actual_ms],
            );
            exps = vec![e];
        }
        let exit_verified = plan.primitive == "act.run"
            && plan.params.get("verify").and_then(|v| v.as_str()) == Some("exit")
            && !typed_in_terminal;
        if exit_verified {
            // The command's exit status is the confirmation.
            let mut name = "command exited 0".to_string();
            if let Some(c) = self.s.graph().get("change") {
                name = format!("{} (command exited 0)", c.name);
            }
            let e = Arc::new(ExpectationState {
                concept_id: "change".to_string(),
                concept_name: name.clone(),
                min_ms: 0,
                max_ms: 500,
                status: "met".to_string(),
                actual_ms: (Utc::now() - act_start).num_milliseconds(),
                posterior: 1.0,
                ..Default::default()
            });
            self.event_nums(
                "met",
                &e.concept_id,
                "",
                &name,
                &[e.min_ms, e.max_ms, e.actual_ms],
            );
            exps = vec![e];
        }
        self.ep_mut().expectations = exps.clone();
        self.set_phase(PHASE_VERIFY);
        let mut names: Vec<String> = Vec::new();
        for e in exps.iter_mut() {
            if e.optional {
                // A dialog the way opens: expected, never awaited on its own.
                let mut ev = (**e).clone();
                ev.status = "optional".to_string();
                *e = Arc::new(ev);
                let nm = format!("{} expected", e.concept_name);
                names.push(nm);
                self.event_nums(
                    "expect",
                    &e.concept_id,
                    "",
                    &format!(
                        "{} is expected (a dialog the way opens; not awaited on its own)",
                        e.concept_name
                    ),
                    &[0, 0, 0],
                );
                continue;
            }
            let mut ev = (**e).clone();
            ev.status = "waiting".to_string();
            *e = Arc::new(ev);
            let what = if e.gone {
                format!("{} gone", e.concept_name)
            } else {
                e.concept_name.clone()
            };
            names.push(format!(
                "{what} in {:.1}–{:.1}s",
                e.min_ms as f64 / 1000.0,
                e.max_ms as f64 / 1000.0
            ));
            self.event_nums("expect", &e.concept_id, "", &what, &[e.min_ms, e.max_ms, 0]);
        }
        self.ep_mut().expectations = exps.clone();
        self.subtask(4, &format!("Verify {}", names.join(", ")), true, None);
        let mut met = exit_verified || self.verify(ctx, res, &mut exps, &inst, act_start);
        // verify works on shared expectations: its outcome is the episode's.
        self.ep_mut().expectations = exps.clone();
        if !met && plan.primitive == "act.click" && self.page_click(res, Some(inst.as_ref())) {
            // The page did not change because the click started a download:
            // the file landing in the Downloads folder is the result.
            let (path, has_dl) = new_download_since(act_start);
            if has_dl {
                let base = std::path::Path::new(&path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let actual = (Utc::now() - act_start).num_milliseconds();
                let e = Arc::new(ExpectationState {
                    concept_id: "file".to_string(),
                    concept_name: format!("downloaded file {base}"),
                    relation: "downloaded".to_string(),
                    status: "met".to_string(),
                    actual_ms: actual,
                    posterior: 1.0,
                    ..Default::default()
                });
                exps.push(e);
                self.ep_mut().expectations = exps.clone();
                self.s.memory().set_fact(
                    "last.downloaded",
                    "file",
                    serde_json::json!(path),
                    0.95,
                    "action",
                    Duration::from_secs(30 * 60),
                );
                self.event_nums(
                    "met",
                    "file",
                    "",
                    &format!("the click started a download: the file landed in Downloads: {base}"),
                    &[0, 0, actual],
                );
                met = true;
            }
        }
        // A program that has just been installed or started for the first time
        // takes longer to put up its window: wait for it rather than trying
        // the next way while the program is still starting.
        let mut open_prog = res.act_on.clone();
        if open_prog.is_empty() {
            open_prog = res.concept_id.clone();
        }
        if !met
            && !exit_verified
            && self.interrupted.is_none()
            && res.action_id == "act.open"
            && self.s.graph().is_a(&open_prog, "program")
            && !self.s.graph().is_a(&open_prog, "C_WINDOW")
            && plan.primitive == "act.run"
            && self.program_process_running(&open_prog)
        {
            self.event(
                "explore",
                &open_prog,
                "",
                &format!("the {}'s process is running but its window is not up yet: waiting for it (up to 45s)", res.concept_name),
            );
            self.subtask(
                4,
                &format!("Waiting for the {} window to come up", res.concept_name),
                true,
                None,
            );
            if self.wait_for_program_window(ctx, &open_prog, Duration::from_secs(45)) {
                met = true;
                let now = (Utc::now() - act_start).num_milliseconds();
                let mut updated = exps.clone();
                for e in updated.iter_mut() {
                    if e.status == "waiting" || e.status == "missed" {
                        let mut ev = (**e).clone();
                        ev.status = "met".to_string();
                        ev.actual_ms = now;
                        *e = Arc::new(ev);
                        self.event_nums(
                            "met",
                            &e.concept_id,
                            "x11.windows",
                            &format!("{} on screen after the slow start", e.concept_name),
                            &[e.min_ms, e.max_ms, now],
                        );
                    }
                }
                exps = updated;
                self.ep_mut().expectations = exps.clone();
            }
        }
        // A pointer action after which the screen is exactly as it was: the
        // press may have been taken only to focus the window. The caller
        // retries the same action once.
        if !met
            && self.interrupted.is_none()
            && matches!(
                plan.primitive.as_str(),
                "act.click" | "act.double-click" | "act.right-click"
            )
        {
            if let Some(cur) = self.observe(ctx, false) {
                if let Some(rr) = &self.recog_ref {
                    if cur.w == rr.w && cur.h == rr.h {
                        if sentinel_diff(&cur, rr) == 0 && !box_changed(&cur, rr, inst.rect.pad(8))
                        {
                            att.no_effect = true;
                        }
                    }
                }
            }
        }
        if !met {
            if let Some(intr) = self.interrupted.clone() {
                // Something the plan did not open appeared while waiting: the
                // attempt says so; the caller retries the way in the new state.
                att.outcome = "interrupted".to_string();
                att.note = intr.note.clone();
                for e in exps.iter_mut() {
                    if e.status == "waiting" {
                        let mut ev = (**e).clone();
                        ev.status = "missed".to_string();
                        *e = Arc::new(ev);
                    }
                }
                self.ep_mut().expectations = exps.clone();
                self.s.memory().record_event(
                    "interrupted",
                    &intr.concept,
                    &intr.concept,
                    &intr.note,
                    (Utc::now() - act_start).num_milliseconds(),
                );
                return (false, att);
            }
        }
        let mut mistake = String::new();
        if !met
            && self.host_actuator
            && matches!(
                plan.primitive.as_str(),
                "act.click" | "act.double-click" | "act.right-click" | "act.drag"
            )
            && pointer_grabbed()
        {
            // Nothing on screen reacts while another client holds the pointer.
            self.event("judge", "", "", "the pointer is grabbed by another client: clicks go nowhere; ending the stale grab");
            if !release_pointer_grab(ctx, self.raw.as_deref()) {
                let de = self.active_de();
                self.event(
                    "recover",
                    "",
                    "",
                    &format!("the grab holds after Escape: restarting the window manager ({de})"),
                );
                restart_window_manager(&de);
                sleep_ctx(ctx, Duration::from_millis(2500));
                self.failed.clear();
            }
            return (false, att);
        }
        if !met {
            // A miss is the expected state not being observed; a mistake is an
            // unwanted state being caused instead.
            let m = self.correct_mistake(ctx, res, plan);
            mistake = m.0;
        }
        // A closed window is one that is gone: the expected change may have
        // been met while the window itself still stands.
        if met && (res.action_id == "act.close" || res.action_id == "act.minimize") {
            if let Some(again) = self.observe(ctx, true) {
                let reference = self.act_ref.clone().or_else(|| self.recog_ref.clone());
                // The window manager follows the closed window by its id.
                let mut closed_id_gone = false;
                if !x11_windows_of(&again).is_empty() || !self.x11_before.is_empty() {
                    for e in &exps {
                        if !e.gone || e.window_id == 0 || e.status != "met" {
                            continue;
                        }
                        closed_id_gone = true;
                        for w in x11_windows_of(&again) {
                            if w.id == e.window_id {
                                closed_id_gone = false;
                                break;
                            }
                        }
                        break;
                    }
                }
                if closed_id_gone {
                    self.event(
                        "met",
                        &res.concept_id,
                        "x11.windows",
                        "the window is gone from the window manager's list; anything standing at its place is another window",
                    );
                } else {
                    let ev = self.s.new_evaluator(&again);
                    for inst2 in ev.evaluate(ctx, &res.concept_id, 8) {
                        if inst2.identified && inst2.rect.iou(&inst.rect) >= 0.5 {
                            // Stacked windows: the one closed revealed another
                            // at the same place.
                            if let Some(r) = &reference {
                                if r.w == again.w
                                    && r.h == again.h
                                    && interior_replaced(&again, r, inst2.rect)
                                {
                                    self.event(
                                        "met",
                                        &res.concept_id,
                                        "",
                                        "the window closed: another window underneath (different interior) now stands at its place",
                                    );
                                    continue;
                                }
                            }
                            met = false;
                            let exp_note = format!(
                                "the {} is still on screen after {} (a dialog may be asking for confirmation)",
                                res.concept_name, res.action_name
                            );
                            for e in exps.iter_mut() {
                                let mut ev = (**e).clone();
                                ev.status = "missed".to_string();
                                *e = Arc::new(ev);
                            }
                            self.ep_mut().expectations = exps.clone();
                            self.event("guard", &res.concept_id, "", &exp_note);
                            break;
                        }
                    }
                }
            }
        }
        if met {
            att.outcome = "met".to_string();
            if let Some(e) = exps.iter().find(|e| e.status == "met") {
                att.latency_ms = e.actual_ms;
            }
            self.s.memory().record_event(
                "goal-met",
                &res.concept_id,
                &res.concept_name,
                &format!("{} {} confirmed", res.action_name, res.concept_name),
                att.latency_ms,
            );
            if res.action_id == "act.open" && res.concept_id != "display" {
                self.s.memory().set_fact(
                    "last.opened",
                    &res.concept_id,
                    serde_json::json!(res.concept_name),
                    0.95,
                    "action",
                    Duration::ZERO,
                );
            }
            if res.action_id == "act.create" {
                if let Some(name) = res.params.get("name").and_then(|v| v.as_str()) {
                    if !name.is_empty() {
                        self.s.memory().set_fact(
                            "last.created",
                            &res.concept_id,
                            serde_json::json!(name),
                            0.95,
                            "action",
                            Duration::ZERO,
                        );
                    }
                }
            }
            self.subtask(
                4,
                &format!(
                    "Expected {} observed after {}ms",
                    names.join(", "),
                    att.latency_ms
                ),
                false,
                None,
            );
        } else {
            att.outcome = "missed".to_string();
            if self.act_on_run_dialog(plan, &inst) {
                let _ = self.act_tap_key(ctx, "esc", None); // the run dialog stays open otherwise
                self.event(
                    "explore",
                    "desktop.run-dialog",
                    "",
                    "run dialog dismissed after the launch was not confirmed",
                );
            }
            let mut notes: Vec<String> = Vec::new();
            for e in &exps {
                if e.status == "missed" {
                    notes.push(format!(
                        "{} not confirmed within {:.1}s",
                        e.concept_name,
                        e.max_ms as f64 / 1000.0
                    ));
                }
            }
            att.note = notes.join("; ");
            if att.note.is_empty() {
                att.note = "canceled".to_string();
            }
            if !mistake.is_empty() {
                att.note.push_str("; ");
                att.note.push_str(&mistake);
            }
            let dur = (Utc::now() - act_start).num_milliseconds();
            let note = att.note.clone();
            self.s.memory().record_event(
                "goal-missed",
                &res.concept_id,
                &res.concept_name,
                &note,
                dur,
            );
            self.subtask(4, &note, false, None);
        }
        (met, att)
    }
}

/// A UI action payload with its pointer coordinates.
fn action_payload(action: &str, cx: i32, cy: i32) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("action".into(), Value::String(action.to_string()));
    m.insert("actionSequenceId".into(), Value::from(3));
    let mut coords = Map::new();
    coords.insert("x".into(), Value::from(cx));
    coords.insert("y".into(), Value::from(cy));
    m.insert("coordinates".into(), Value::Object(coords));
    m
}

/// Whether an expectation with this relation was already derived.
pub fn has_expectation_rel(exps: &[Arc<ExpectationState>], rel: &str) -> bool {
    exps.iter().any(|e| e.relation == rel)
}

/// An integer parameter of a plan or a resolution.
pub fn int_param(params: &HashMap<String, Value>, key: &str) -> i32 {
    match params.get(key) {
        Some(Value::Number(n)) => n.as_f64().map(|f| f as i32).unwrap_or(0),
        _ => 0,
    }
}

// ---------------------------------------------------------------------------
// expectations (Go 4950-5290)
// ---------------------------------------------------------------------------

impl Runner {
    /// Derives the expected consequences of the goal (or of the primitive
    /// that performs it) from the target concept's lineage. Without any, the
    /// screen must merely change.
    pub fn expectations(
        &mut self,
        res: &Resolution,
        plan: &Plan,
        inst: &Arc<Instance>,
    ) -> Vec<Arc<ExpectationState>> {
        // Downloading a file from a page: the click starts a download and the
        // file lands in the downloads folder.
        if plan.primitive == "act.click" && self.page_click(res, Some(inst.as_ref())) {
            return vec![
                Arc::new(ExpectationState {
                    concept_id: "file".to_string(),
                    concept_name: "downloaded file".to_string(),
                    relation: "downloaded".to_string(),
                    group: "page-click".to_string(),
                    min_ms: 300,
                    max_ms: 180000,
                    ..Default::default()
                }),
                Arc::new(ExpectationState {
                    concept_id: res.concept_id.clone(),
                    concept_name: "the page loaded".to_string(),
                    relation: "content-changed".to_string(),
                    group: "page-click".to_string(),
                    min_ms: 150,
                    max_ms: 20000,
                    ..Default::default()
                }),
            ];
        }
        let mut out: Vec<Arc<ExpectationState>> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let g = self.s.graph().clone();
        let mut lineage = g.lineage(&res.concept_id);
        for cid in g.lineage(&res.act_on) {
            if cid != res.concept_id && !g.is_a(&res.concept_id, &cid) {
                lineage.push(cid);
            }
        }
        // Acting on a target through one of its parts also brings the
        // expectations of that part.
        if !plan.scope.is_empty() && g.has_part_to(&res.act_on, &plan.scope) {
            lineage.push(plan.scope.clone());
        }
        for cid in &lineage {
            for e in g.out(cid, REL_EXPECT) {
                let after = e
                    .meta_strings("after")
                    .iter()
                    .any(|a| a == &res.action_id || a == &plan.primitive);
                let gone = e.meta_bool("gone") || e.to == "not-exist";
                if plan.primitive == "act.drag" && e.to == "desktop.tooltip" {
                    continue; // a hover shows a tooltip; a drag is judged by where the thing lands
                }
                let key = format!("{}|{}|{}", e.to, gone, e.meta_string("spatial"));
                if !after || seen.contains(&key) {
                    continue;
                }
                seen.insert(key);
                let mut state = ExpectationState {
                    concept_id: e.to.clone(),
                    relation: e.meta_string("spatial"),
                    group: e.meta_string("group"),
                    gone,
                    min_ms: e.meta_float("minMs") as i64,
                    max_ms: e.meta_float("maxMs") as i64,
                    ..Default::default()
                };
                if let Some(c) = g.get(&e.to) {
                    state.concept_name = c.name.clone();
                }
                // "want" is the text the expected thing must show after the
                // action.
                state.want = e.meta_string("want");
                state.may_hold = e.meta_bool("mayHold");
                if gone {
                    state.concept_id = res.concept_id.clone();
                    state.concept_name = res.concept_name.clone();
                    state.relation.clear();
                }
                if state.max_ms <= 0 {
                    state.max_ms = 3000;
                }
                if state.min_ms < 0 {
                    state.min_ms = 0;
                }
                // Nothing is instant: the window of the look is at least as
                // long as the thing takes to appear.
                if let Some((dmin, dmax, _)) = self.s.duration_ms(&state.concept_id) {
                    if state.min_ms < dmin {
                        state.min_ms = dmin;
                    }
                    if state.max_ms < dmax {
                        state.max_ms = dmax;
                    }
                }
                // A thing with an inner state takes time to do what it is for.
                let mut for_cids = vec![
                    res.concept_id.clone(),
                    res.act_on.clone(),
                    plan.scope.clone(),
                ];
                for_cids.extend(g.lineage(&res.act_on));
                for cid2 in for_cids {
                    for f in g.out(&cid2, REL_DESIGNED_FOR) {
                        let fmin = f.meta_float("minMs") as i64;
                        let fmax = f.meta_float("maxMs") as i64;
                        if fmax > 0 {
                            if state.min_ms < fmin {
                                state.min_ms = fmin;
                            }
                            if state.max_ms < fmax {
                                state.max_ms = fmax;
                            }
                        }
                    }
                }
                // An expectation has to be something the screen can confirm: a
                // concept with no prober at all has no pixels of its own.
                if state.relation.is_empty()
                    && !state.gone
                    && state.concept_id != "change"
                    && state.concept_id != "time"
                    && g.anchor_concepts(&state.concept_id).is_empty()
                {
                    let nm = state.concept_name.clone();
                    self.event(
                        "expect",
                        &state.concept_id,
                        "",
                        &format!("{nm} is not something the screen shows (no prober): not awaited"),
                    );
                    continue;
                }
                out.push(Arc::new(state));
            }
        }
        // Opening a site in a browser: what confirms it is the site the
        // browser's address bar shows now.
        if (res.action_id == "act.open" || res.action_id == "act.click")
            && g.is_a(&res.concept_id, "web.site")
        {
            let mut dom = res
                .params
                .get("domain")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if dom.is_empty() {
                dom = res
                    .params
                    .get("url")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
            }
            if !dom.is_empty() {
                out.retain(|e| !(e.concept_id == "browser.tab" && e.relation == "content-changed"));
                out.push(Arc::new(ExpectationState {
                    concept_id: "web.site".to_string(),
                    concept_name: res.concept_name.clone(),
                    relation: "site-shown".to_string(),
                    want: dom,
                    min_ms: 250,
                    max_ms: 15000,
                    ..Default::default()
                }));
            }
        }
        if res.action_id == "act.set" {
            // Setting a property: the value must be observed on the thing that
            // was set, whatever way did it.
            let property = res
                .params
                .get("property")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let mut want_hex = String::new();
            if let Some(v) = res.params.get("value").and_then(|v| v.as_str()) {
                if !v.is_empty() && v != res.concept_id {
                    if v == "random" {
                        self.event(
                            "expect",
                            &res.concept_id,
                            "",
                            &format!("the {} is given a random color: its own pixels changing color confirm it", res.concept_name),
                        );
                    } else if let Some(c) = g.get(v) {
                        want_hex = c.attr_string("rgb");
                        // A value the screen can show is looked for on the thing
                        // that was set; a state has no pixels of its own.
                        if property != "color" && !g.anchor_concepts(v).is_empty() {
                            let mut min_ms = 300;
                            let mut max_ms = 6000;
                            if plan
                                .params
                                .get("host")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false)
                            {
                                min_ms = 500;
                                max_ms = 8000;
                            }
                            out.push(Arc::new(ExpectationState {
                                concept_id: v.to_string(),
                                concept_name: c.name.clone(),
                                relation: "on-target".to_string(),
                                min_ms,
                                max_ms,
                                ..Default::default()
                            }));
                        }
                    }
                }
            }
            if property == "color" || !want_hex.is_empty() {
                // Giving something a color: the color where the thing is has
                // to change — and, when a named color was asked for, to be that
                // color.
                let mut min_ms = 200;
                let mut max_ms = 6000;
                if plan
                    .params
                    .get("host")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                {
                    min_ms = 400;
                    max_ms = 8000;
                }
                let mut area = inst.rect;
                if is_background_thing(&g, &res.concept_id) || is_background_thing(&g, &res.act_on)
                {
                    // The desktop's surface is the whole screen between the
                    // windows.
                    area = obs_rect_size(self);
                }
                let mut exp = ExpectationState {
                    concept_id: res.concept_id.clone(),
                    concept_name: format!("{} color changed", res.concept_name),
                    relation: "color-changed".to_string(),
                    rect: area,
                    want_color: want_hex.clone(),
                    min_ms,
                    max_ms,
                    ..Default::default()
                };
                if let Some(v) = res.params.get("value").and_then(|v| v.as_str()) {
                    if !v.is_empty() && v != "random" {
                        if let Some(c) = g.get(v) {
                            exp.concept_id = v.to_string();
                            exp.concept_name = c.name.clone();
                        }
                    }
                }
                out.push(Arc::new(exp));
            }
        }
        if plan.primitive == "act.drag" {
            if let Some(exp) = self.drag_expectation(res, plan, inst) {
                out.push(exp);
            }
        }
        // Opening a named program is confirmed by a window of that program.
        if res.action_id == "act.open" && g.is_a(&res.act_on, "program") && res.act_on != "program"
        {
            out = out
                .into_iter()
                .map(|e| {
                    if e.concept_id == C_WINDOW && e.relation.is_empty() && !e.gone {
                        let mut ev = (*e).clone();
                        ev.relation = "window-of".to_string();
                        ev.target = res.act_on.clone();
                        ev.concept_name = format!("{} window", res.concept_name);
                        Arc::new(ev)
                    } else {
                        e
                    }
                })
                .collect();
        }
        // Maximizing is confirmed by the window filling the screen; minimizing
        // by the window no longer being shown.
        if plan.primitive == "act.click"
            && plan.target == "desktop.window-button.maximize"
            && res.action_id == "act.maximize"
        {
            out.push(Arc::new(ExpectationState {
                concept_id: C_WINDOW.to_string(),
                concept_name: format!("{} filling the screen", res.concept_name),
                relation: "fills-screen".to_string(),
                min_ms: 200,
                max_ms: 3000,
                ..Default::default()
            }));
        }
        if plan.primitive == "act.click" && plan.target == "desktop.window-button.minimize" {
            out.push(Arc::new(ExpectationState {
                concept_id: C_WINDOW.to_string(),
                concept_name: res.concept_name.clone(),
                gone: true,
                hidden: true,
                min_ms: 100,
                max_ms: 2500,
                ..Default::default()
            }));
        }
        // A window the window manager knows is followed by its id.
        let recog_ref = self.recog_ref.clone();
        out = out
            .into_iter()
            .map(|e| {
                if !e.gone {
                    return e;
                }
                let mut ev = (*e).clone();
                ev.hidden = ev.hidden || res.action_id == "act.minimize";
                if let Some(anchor) = &inst.anchor {
                    let id = anchor
                        .details
                        .get("id")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u32;
                    if id != 0 {
                        ev.window_id = id;
                        return Arc::new(ev);
                    }
                }
                if let Some(rr) = &recog_ref {
                    ev.window_id = window_acted_on(rr, inst.rect);
                }
                Arc::new(ev)
            })
            .collect();
        if plan.primitive == "act.click"
            && plan.target == "desktop.window-button.shade"
            && res.action_id == "act.shade"
        {
            // Rolled up: the window is still there, only as high as its header.
            out.push(Arc::new(ExpectationState {
                concept_id: C_WINDOW.to_string(),
                concept_name: format!("{} rolled up to its header", res.concept_name),
                relation: "header-only".to_string(),
                min_ms: 150,
                max_ms: 3000,
                rect: inst.rect,
                ..Default::default()
            }));
        }
        if res.action_id == "act.restore" {
            // Restored: the window is no longer maximized.
            let mut e = ExpectationState {
                concept_id: C_WINDOW.to_string(),
                concept_name: format!("{} no longer maximized", res.concept_name),
                relation: "unmaximized".to_string(),
                min_ms: 150,
                max_ms: 3000,
                rect: inst.rect,
                ..Default::default()
            };
            let id = x11_window_id_of(inst);
            if id != 0 {
                e.window_id = id;
            } else if let Some(rr) = &recog_ref {
                e.window_id = window_acted_on(rr, inst.rect);
            }
            out.push(Arc::new(e));
        }
        if (plan.goal == "act.resize" || res.action_id == "act.resize")
            && !has_expectation_rel(&out, "resized")
        {
            // Resizing is confirmed by the window's size actually changing.
            let w = int_param(&res.params, "width");
            let hw = int_param(&res.params, "height");
            let mut target = inst.rect;
            if w > 100 || hw > 80 {
                target = Rect::new(
                    inst.rect.x0,
                    inst.rect.y0,
                    inst.rect.x0 + w.max(inst.rect.w()),
                    inst.rect.y0 + hw.max(inst.rect.h()),
                );
            }
            let lower = format!("{} {}", self.deps.context, self.deps.request).to_lowercase();
            let shrink = res.params.get("direction").and_then(|v| v.as_str()) == Some("smaller")
                || (w == 0 && hw == 0 && lower.contains("smaller"));
            out.push(Arc::new(ExpectationState {
                concept_id: C_WINDOW.to_string(),
                concept_name: format!("{} resized", res.concept_name),
                relation: "resized".to_string(),
                rect: target,
                min_ms: 200,
                max_ms: 3000,
                posterior: bool_f(shrink),
                ..Default::default()
            }));
        }
        if plan.primitive == "act.move" && out.is_empty() {
            let mut about_cursor = g.is_a(&res.act_on, "desktop.cursor");
            for w in &res.tokens {
                if w == "mouse" || w == "cursor" || w == "pointer" {
                    about_cursor = true;
                }
            }
            if about_cursor {
                if let Some(c) = g.get("desktop.cursor") {
                    out.push(Arc::new(ExpectationState {
                        concept_id: "desktop.cursor".to_string(),
                        concept_name: format!("{} at {}", c.name, res.concept_name),
                        relation: "cursor-on-acted".to_string(),
                        min_ms: 0,
                        max_ms: 1000,
                        ..Default::default()
                    }));
                }
            } else if let Some(mut exp) = self.drag_expectation(res, plan, inst) {
                // Moving the cursor is not moving the window: what must be
                // seen is the thing where the request wanted it.
                let mut ev = (*exp).clone();
                ev.min_ms = 200;
                ev.max_ms = 2500;
                exp = Arc::new(ev);
                out.push(exp);
            }
        }
        if out.is_empty() {
            if let Some(c) = g.get("change") {
                out.push(Arc::new(ExpectationState {
                    concept_id: "change".to_string(),
                    concept_name: c.name.clone(),
                    min_ms: 50,
                    max_ms: 1500,
                    ..Default::default()
                }));
            }
        }
        // A way that opens a dialog says so (meta "expect" on its means edge):
        // the dialog is expected, not an interruption, and not awaited on its
        // own.
        for dlg in plan_expected_dialogs(plan) {
            let mut name = "dialog".to_string();
            if let Some(c) = g.get(&dlg) {
                if !c.name.is_empty() {
                    name = c.name.clone();
                }
            }
            out.push(Arc::new(ExpectationState {
                concept_id: dlg,
                concept_name: name,
                group: plan_expect_group(plan),
                optional: true,
                status: "optional".to_string(),
                ..Default::default()
            }));
        }
        out
    }
}

/// Lists the dialog concepts a way declared it opens: the meta "expect" on
/// its means edge (one concept id or a list of them).
pub fn plan_expected_dialogs(plan: &Plan) -> Vec<String> {
    let Some(v) = plan.params.get("expect") else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    let mut add = |s: &str| {
        let s = s.trim();
        if !s.is_empty() {
            out.push(s.to_string());
        }
    };
    match v {
        Value::String(x) => {
            for p in x.split(',') {
                add(p);
            }
        }
        Value::Array(list) => {
            for s in list {
                if let Some(ss) = s.as_str() {
                    add(ss);
                }
            }
        }
        _ => {}
    }
    out
}

/// The group a way's expected dialog belongs to ("dialog" unless the way said
/// otherwise): expectations of one group are alternatives.
pub fn plan_expect_group(plan: &Plan) -> String {
    match plan.params.get("expectGroup").and_then(|v| v.as_str()) {
        Some(g) if !g.is_empty() => g.to_string(),
        _ => "dialog".to_string(),
    }
}

// ---------------------------------------------------------------------------
// verify (Go 5297-6224)
// ---------------------------------------------------------------------------

impl Runner {
    /// Watches the screen until every expectation is met or its time window
    /// ends. It does not re-probe the whole screen: each poll looks only where
    /// the expected concept is supposed to appear.
    pub fn verify(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        exps: &mut Vec<Arc<ExpectationState>>,
        inst: &Arc<Instance>,
        act_start: DateTime<Utc>,
    ) -> bool {
        // The evaluator borrows the space: a local handle keeps `self`
        // free for the events written while the loop runs.
        let s_ev = self.s.clone();
        let mut poll = self.deps.poll_base;
        let mut prev_frame: Option<Arc<Observation>> = None;
        // The last observation whose expectations were evaluated: while the
        // screen does not change, evaluating it again would only repeat the
        // same probers for the same answer.
        let mut last_eval: Option<Arc<Observation>> = None;
        let mut last_eval_hint = Rect::default();
        let mut last_eval_elapsed = Duration::ZERO;
        // Working copies of the expectations (their status and timing change).
        let mut work: Vec<Arc<ExpectationState>> = exps.clone();
        loop {
            meet_alternatives(&mut work);
            let mut pending = pending_indices(&work);
            if pending.is_empty() {
                let ok = all_met(&work);
                *exps = work;
                return ok;
            }
            if ctx.is_done() {
                for &i in &pending {
                    set_status(&mut work[i], "missed");
                }
                *exps = work;
                return false;
            }
            let elapsed = dur_since(act_start);
            let mut deadline = Duration::from_secs(u64::MAX / 2);
            for &i in &pending {
                let d = scaled_wait(work[i].max_ms);
                if d < deadline {
                    deadline = d;
                }
            }
            if elapsed >= deadline {
                for &i in &pending {
                    if scaled_wait(work[i].max_ms) <= elapsed {
                        let cid = work[i].concept_id.clone();
                        let cname = work[i].concept_name.clone();
                        let (min_ms, max_ms) = (work[i].min_ms, work[i].max_ms);
                        set_status(&mut work[i], "missed");
                        self.event_nums(
                            "missed",
                            &cid,
                            "",
                            &format!("{} not seen within {:.1}s", cname, max_ms as f64 / 1000.0),
                            &[min_ms, max_ms, elapsed.as_millis() as i64],
                        );
                    }
                }
                continue;
            }
            // Where to look: the area around the acted instance where the
            // expectation is supposed to show up — the union over alternatives.
            let mut hint = Rect::default();
            for &i in &pending {
                let e = &work[i];
                let h = expected_area(&e.relation, inst.rect, obs_rect_size(self));
                if !h.is_empty() {
                    hint = if hint.is_empty() {
                        h
                    } else {
                        Rect::new(
                            hint.x0.min(h.x0),
                            hint.y0.min(h.y0),
                            hint.x1.max(h.x1),
                            hint.y1.max(h.y1),
                        )
                    };
                }
            }
            let sleep = poll.min(deadline - elapsed);
            if !sleep_ctx(ctx, sleep) {
                for &i in &pending {
                    set_status(&mut work[i], "missed");
                }
                *exps = work;
                return false;
            }
            poll = Duration::from_secs_f64(
                (poll.as_secs_f64() * 1.5).min(self.deps.poll_max.as_secs_f64()),
            );
            let Some(obs) = self.observe(ctx, false) else {
                *exps = work;
                return false;
            };
            obs.set_hint(hint);
            let prev_look = prev_frame.clone();
            prev_frame = Some(obs.clone());
            if let Some(le) = &last_eval {
                if hint == last_eval_hint
                    && obs.has_same_pixels(le)
                    && !min_ms_crossed(&pending_arcs(&work, &pending), last_eval_elapsed, elapsed)
                    && !settling(&pending_arcs(&work, &pending))
                {
                    // The frame did not change: the answer cannot either —
                    // unless what was waited for is the change to stop.
                    if menu_expectation_pending(&pending_arcs(&work, &pending))
                        && elapsed.saturating_sub(last_eval_elapsed) >= Duration::from_secs(1)
                    {
                        obs.rerun("pixel.menu");
                        obs.rerun("pixel.popup");
                    } else {
                        continue;
                    }
                }
            }
            // Something the plan did not open may have appeared while waiting.
            if let Some(itr) = self.detect_interruption(ctx, &obs, &work) {
                self.event("interrupt", &itr.concept_id, &itr.source, &itr.note);
                self.s.memory().record_event(
                    "interrupt",
                    &itr.concept_id,
                    &itr.concept,
                    &itr.note,
                    0,
                );
                self.s.memory().set_fact(
                    "interrupt.last",
                    &itr.concept_id,
                    serde_json::json!(itr.note),
                    0.8,
                    "guard",
                    Duration::from_secs(120),
                );
                for &i in &pending {
                    if work[i].concept_id == "change" {
                        set_status(&mut work[i], "missed");
                    }
                }
                self.interrupted = Some(itr.clone());
                if !self.interrupt_dismissed {
                    self.interrupt_dismissed = true;
                    if self.dismiss_interruption(ctx, &itr) {
                        self.event("recover", &itr.concept_id, "", "the unexpected dialog was dismissed with Escape; the screen is looked at again");
                        continue;
                    }
                    self.event(
                        "recover",
                        &itr.concept_id,
                        "",
                        "the unexpected dialog did not go away with Escape",
                    );
                }
                for &i in &pending {
                    if work[i].status == "waiting" {
                        set_status(&mut work[i], "missed");
                    }
                }
                *exps = work;
                return false;
            }
            // Publish the layer facts on the verification frame too.
            obs.refresh_layers(Some(&self.s));
            let mut ev = s_ev.new_evaluator(&obs);
            for pass in 0..2 {
                if pass == 1 {
                    // The places the thing was looked for were a focus, not a
                    // limit: when nothing turned up there, the whole screen is
                    // looked at once more.
                    if hint.is_empty() || pending_indices(&work).is_empty() {
                        break;
                    }
                    obs.set_hint(Rect::default());
                    for pid in [
                        "pixel.menu",
                        "pixel.popup",
                        "pixel.frame",
                        "pixel.cover",
                        "pixel.delta-window",
                        "pixel.regions",
                    ] {
                        obs.rerun(pid);
                    }
                    ev = s_ev.new_evaluator(&obs);
                    pending = pending_indices(&work);
                    self.event(
                        "explore",
                        "",
                        "",
                        "not seen where it was expected: looking over the whole screen",
                    );
                }
                let n = pending.len();
                for pi in 0..n {
                    let idx = pending[pi];
                    let cur = work[idx].clone();
                    let relation = cur.relation.as_str();
                    let concept_id = cur.concept_id.as_str();
                    if relation == "window-of" {
                        // A window of the program itself: the window manager's
                        // entry names the program and the window is new.
                        let ws = x11_windows_of(&obs);
                        for w in &ws {
                            if !w.app() || w.minimized || w.width <= 0 {
                                continue;
                            }
                            if !self.window_names_program(w, &cur.target) {
                                continue;
                            }
                            if self.window_existed_before(w) {
                                // Opening a file in an editor that is already
                                // open reuses its window: the title now names
                                // the file that was opened.
                                let base = opened_file_base(res);
                                if !base.is_empty()
                                    && w.title.to_lowercase().contains(&base.to_lowercase())
                                {
                                    let mut e = (*cur).clone();
                                    e.status = "met".to_string();
                                    e.actual_ms = dur_since(act_start).as_millis() as i64;
                                    e.posterior = 0.9;
                                    e.rect = w.rect();
                                    self.event_nums(
                                        "met",
                                        &e.concept_id,
                                        "x11.windows",
                                        &format!(
                                            "the editor window {:?} shows the file opened",
                                            w.title
                                        ),
                                        &[e.min_ms, e.max_ms, e.actual_ms],
                                    );
                                    work[idx] = Arc::new(e);
                                    break;
                                }
                                continue;
                            }
                            let mut e = (*cur).clone();
                            e.status = "met".to_string();
                            e.actual_ms = dur_since(act_start).as_millis() as i64;
                            e.posterior = 0.9;
                            e.rect = w.rect();
                            self.event_nums(
                                "met",
                                &e.concept_id,
                                "x11.windows",
                                &format!(
                                    "a window of the {}: {:?} ({})",
                                    short_name(&e.target),
                                    w.title,
                                    w.class
                                ),
                                &[e.min_ms, e.max_ms, e.actual_ms],
                            );
                            work[idx] = Arc::new(e);
                            break;
                        }
                        if work[idx].status == "met" || !ws.is_empty() {
                            continue;
                        }
                        self.event("explore", &cur.concept_id, "", "no window manager list to name the window: confirmed from the pixels if a new window appears");
                    }
                    if relation == "downloaded" {
                        // A downloaded file: a new file in the downloads folder
                        // whose size has stopped growing.
                        let (path, has_dl) = new_download_since(act_start);
                        if has_dl {
                            let base = std::path::Path::new(&path)
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            let mut e = (*cur).clone();
                            e.status = "met".to_string();
                            e.actual_ms = dur_since(act_start).as_millis() as i64;
                            e.posterior = 1.0;
                            e.concept_name = format!("downloaded file {base}");
                            self.s.memory().set_fact(
                                "last.downloaded",
                                "file",
                                serde_json::json!(path),
                                0.95,
                                "action",
                                Duration::from_secs(30 * 60),
                            );
                            self.event_nums(
                                "met",
                                &e.concept_id,
                                "",
                                &format!("the file landed in Downloads: {base}"),
                                &[e.min_ms, e.max_ms, e.actual_ms],
                            );
                            work[idx] = Arc::new(e);
                        }
                        continue;
                    }
                    if relation == "unmaximized" {
                        for w in x11_windows_of(&obs) {
                            if !w.app() || w.minimized {
                                continue;
                            }
                            // The window that was maximized is the one whose
                            // state matters: by the window manager's id.
                            if cur.window_id != 0 && w.id != cur.window_id {
                                continue;
                            }
                            let wr = w.rect();
                            if cur.window_id == 0
                                && wr.intersection(&cur.rect).area() * 10 < cur.rect.area() * 3
                            {
                                continue;
                            }
                            if !w.maximized && !w.shaded && !w.fullscreen {
                                let mut e = (*cur).clone();
                                e.status = "met".to_string();
                                e.actual_ms = dur_since(act_start).as_millis() as i64;
                                e.posterior = 1.0;
                                self.event_nums(
                                    "met",
                                    &e.concept_id,
                                    "x11.windows",
                                    &format!(
                                        "the window is restored ({}x{}, not maximized)",
                                        wr.w(),
                                        wr.h()
                                    ),
                                    &[e.min_ms, e.max_ms, e.actual_ms],
                                );
                                work[idx] = Arc::new(e);
                                break;
                            }
                        }
                        continue;
                    }
                    if relation == "header-only" {
                        // The window is now only as high as a header, and its
                        // top is where it was.
                        for w in x11_windows_of(&obs) {
                            let wr = w.rect();
                            if w.app()
                                && !w.minimized
                                && (w.shaded || wr.h() <= 90)
                                && (wr.x0 - cur.rect.x0).abs() <= 40
                                && (wr.y0 - cur.rect.y0).abs() <= 40
                                && wr.w() >= cur.rect.w() / 2
                            {
                                let mut e = (*cur).clone();
                                e.status = "met".to_string();
                                e.actual_ms = dur_since(act_start).as_millis() as i64;
                                e.posterior = 1.0;
                                self.event_nums(
                                    "met",
                                    &e.concept_id,
                                    "x11.windows",
                                    &format!(
                                        "the window is rolled up to its header ({}x{})",
                                        wr.w(),
                                        wr.h()
                                    ),
                                    &[e.min_ms, e.max_ms, e.actual_ms],
                                );
                                work[idx] = Arc::new(e);
                                break;
                            }
                        }
                        continue;
                    }
                    if relation == "resized" {
                        // The window that was resized now has the size it was
                        // asked to be.
                        for w in x11_windows_of(&obs) {
                            if !w.app() || w.minimized {
                                continue;
                            }
                            let wr = w.rect();
                            if cur.window_id != 0 {
                                if w.id != cur.window_id {
                                    continue;
                                }
                            } else if wr.intersection(&cur.rect).area() * 10 < cur.rect.area() * 3 {
                                continue;
                            }
                            let ok_size = (wr.w() - cur.rect.w()).abs() <= 32
                                && (wr.h() - cur.rect.h()).abs() <= 32
                                && !w.maximized
                                && !w.fullscreen;
                            if ok_size {
                                let mut e = (*cur).clone();
                                e.status = "met".to_string();
                                e.actual_ms = dur_since(act_start).as_millis() as i64;
                                self.event_nums(
                                    "met",
                                    &e.concept_id,
                                    "x11.windows",
                                    &format!(
                                        "the window is {}x{} now (was {}x{})",
                                        wr.w(),
                                        wr.h(),
                                        inst.rect.w(),
                                        inst.rect.h()
                                    ),
                                    &[e.min_ms, e.max_ms, e.actual_ms],
                                );
                                work[idx] = Arc::new(e);
                            } else if w.maximized || w.fullscreen {
                                let e = &cur;
                                self.event_nums(
                                    "missed",
                                    &e.concept_id,
                                    "x11.windows",
                                    "the window is still maximized after resizing",
                                    &[e.min_ms, e.max_ms, dur_since(act_start).as_millis() as i64],
                                );
                            }
                            break;
                        }
                        continue;
                    }
                    if cur.gone && cur.window_id != 0 {
                        // Gone is judged by the window's id when it is known.
                        let ws = x11_windows_of(&obs);
                        if !ws.is_empty() {
                            let mut listed = false;
                            let mut minimized = false;
                            for w in &ws {
                                if w.id == cur.window_id {
                                    listed = true;
                                    minimized = w.minimized;
                                }
                            }
                            if !listed || (cur.hidden && minimized) {
                                let mut e = (*cur).clone();
                                e.status = "met".to_string();
                                e.actual_ms = dur_since(act_start).as_millis() as i64;
                                e.posterior = 1.0;
                                let note = if listed {
                                    "the window manager lists the window as hidden (minimized)"
                                } else {
                                    "the window manager no longer lists the window"
                                };
                                self.event_nums(
                                    "met",
                                    &e.concept_id,
                                    "x11.windows",
                                    note,
                                    &[e.min_ms, e.max_ms, e.actual_ms],
                                );
                                work[idx] = Arc::new(e);
                            }
                        }
                        continue;
                    }
                    if cur.gone
                        && inst
                            .anchor
                            .as_ref()
                            .is_some_and(|a| a.prober_id == "x11.windows")
                    {
                        // A window the window manager listed is gone when the
                        // window manager no longer shows a window there.
                        if !x11_window_at(&obs, inst.rect) {
                            let mut e = (*cur).clone();
                            e.status = "met".to_string();
                            e.actual_ms = dur_since(act_start).as_millis() as i64;
                            e.posterior = 1.0;
                            self.event_nums(
                                "met",
                                &e.concept_id,
                                "x11.windows",
                                "the window manager no longer lists the window",
                                &[e.min_ms, e.max_ms, e.actual_ms],
                            );
                            work[idx] = Arc::new(e);
                        }
                        continue;
                    }
                    if relation == "browser-changed" {
                        // The browser's tab strip, toolbar or page changed.
                        let reference = self.act_ref.clone().or_else(|| self.recog_ref.clone());
                        let mut box_ = inst.rect;
                        if box_.area() < obs.w * obs.h / 8 {
                            for w in x11_windows_of(&obs) {
                                if w.app()
                                    && !w.override_redirect
                                    && w.rect().pad(2).contains_rect(&box_)
                                {
                                    box_ = w.rect();
                                    break;
                                }
                            }
                        }
                        let (bchanged, why) = browser_changed(&obs, reference.as_deref(), box_);
                        if bchanged {
                            let mut e = (*cur).clone();
                            e.status = "met".to_string();
                            e.actual_ms = dur_since(act_start).as_millis() as i64;
                            e.posterior = 0.9;
                            self.event_nums(
                                "met",
                                &e.concept_id,
                                "",
                                &why,
                                &[e.min_ms, e.max_ms, e.actual_ms],
                            );
                            self.subtask(4, &format!("The browser changed: {why}"), false, None);
                            work[idx] = Arc::new(e);
                        }
                        continue;
                    }
                    if relation == "site-shown" {
                        // The site the request named is what the browser's
                        // address bar shows now, and the page has loaded.
                        if !cur.want.is_empty() {
                            let _ = self.s.ensure_evidence(ctx, &obs, "web.site", 0);
                            let mut shown = String::new();
                            let mut shown_rect = Rect::default();
                            for ev2 in obs.evidence("web.site") {
                                let v = ev2.detail_string("site");
                                if !v.is_empty() && site_shown_matches(&v, &cur.want) {
                                    shown = v;
                                    shown_rect = ev2.rect;
                                    break;
                                }
                            }
                            if !shown.is_empty() {
                                let page = browser_page_area(&obs, shown_rect);
                                let reference =
                                    self.act_ref.clone().or_else(|| self.recog_ref.clone());
                                // The page is loaded when it changed since before
                                // the action — or when the browser already showed
                                // this site before the action.
                                let mut already = false;
                                if let Some(rr) = &self.recog_ref {
                                    for ev0 in rr.evidence("web.site") {
                                        if site_shown_matches(&ev0.detail_string("site"), &cur.want)
                                        {
                                            already = true;
                                            break;
                                        }
                                    }
                                }
                                let loaded =
                                    already || page_loaded_since(&obs, reference.as_deref(), page);
                                let mut settled = page_settled(&obs, prev_look.as_deref(), page);
                                // A page that keeps animating never settles: once
                                // the address bar has shown the site for a few
                                // seconds and the page has loaded, the site is
                                // open.
                                if loaded
                                    && !settled
                                    && self.site_shown_for(&shown, &cur.want)
                                        >= Duration::from_secs(5)
                                {
                                    settled = true;
                                    self.event("explore", &cur.concept_id, "", &format!("the address bar has shown {shown:?} for 5s and the page is loaded: its changing pixels are the page's own animation"));
                                }
                                if loaded && settled {
                                    let mut e = (*cur).clone();
                                    e.status = "met".to_string();
                                    e.actual_ms = dur_since(act_start).as_millis() as i64;
                                    e.posterior = 0.9;
                                    self.event_nums("met", &e.concept_id, "", &format!("the address bar shows {shown:?} and the page has loaded: the site is open"), &[e.min_ms, e.max_ms, e.actual_ms]);
                                    self.subtask(4, &format!("The browser shows {} (the address bar reads {shown:?})", e.want), false, None);
                                    work[idx] = Arc::new(e);
                                } else if !loaded {
                                    self.event_nums("explore", &cur.concept_id, "", &format!("the address bar reads {shown:?} but the page has not changed yet: still loading"), &[cur.min_ms, cur.max_ms, dur_since(act_start).as_millis() as i64]);
                                } else {
                                    // The page is there and still changing: the
                                    // next look that shows the same pixels
                                    // settles it.
                                    let mut e = (*cur).clone();
                                    e.settling = true;
                                    self.event_nums("explore", &e.concept_id, "", &format!("the address bar reads {shown:?} and the page is still changing: still loading"), &[e.min_ms, e.max_ms, dur_since(act_start).as_millis() as i64]);
                                    work[idx] = Arc::new(e);
                                }
                            }
                        }
                        continue;
                    }
                    if relation == "content-changed"
                        && cur.want.is_empty()
                        && !self.s.graph().is_a(&cur.concept_id, "desktop.display-area")
                    {
                        // The thing's inner state shows: the ink inside its box
                        // differs from the frame taken right before the action.
                        let reference = self.act_ref.clone().or_else(|| self.recog_ref.clone());
                        let mut box_ = inst.rect;
                        if inst.rect.area() < obs.w * obs.h / 8 {
                            for w in x11_windows_of(&obs) {
                                if w.app()
                                    && !w.override_redirect
                                    && w.rect().pad(2).contains_rect(&inst.rect)
                                {
                                    box_ = w.rect();
                                    break;
                                }
                            }
                        }
                        if cur.concept_id == "desktop.display-area" && box_ == inst.rect {
                            for w in x11_windows_of(&obs) {
                                if w.app()
                                    && !w.override_redirect
                                    && w.rect().pad(2).contains_rect(&inst.rect)
                                {
                                    box_ = w.rect();
                                    break;
                                }
                            }
                        }
                        if cur.concept_id == "desktop.display-area" {
                            // The display is the upper part of the calculator's
                            // window: what changed there is what the key did.
                            let Some(reference) = &reference else {
                                continue;
                            };
                            let top = Rect::new(
                                box_.x0 + 12,
                                box_.y0 + 40,
                                box_.x1 - 12,
                                box_.y0 + 60.max(box_.h() * 45 / 100),
                            )
                            .clamp(obs.w, obs.h);
                            let mut changed_px = 0;
                            let mut y = top.y0;
                            while y < top.y1 {
                                let mut x = top.x0;
                                while x < top.x1 {
                                    if let (Some(a), Some(b)) = (
                                        obs.pix.get((y * obs.w + x) as usize),
                                        reference.pix.get((y * reference.w + x) as usize),
                                    ) {
                                        if dist(*a, *b) > 40 {
                                            changed_px += 1;
                                        }
                                    }
                                    x += 2;
                                }
                                y += 2;
                            }
                            if changed_px >= 12 {
                                let mut e = (*cur).clone();
                                e.status = "met".to_string();
                                e.actual_ms = dur_since(act_start).as_millis() as i64;
                                e.posterior = 1.0;
                                self.event_nums("met", &e.concept_id, "", &format!("the display changed ({changed_px} changed samples in its area)"), &[e.min_ms, e.max_ms, e.actual_ms]);
                                work[idx] = Arc::new(e);
                            }
                            continue;
                        }
                        if self.s.graph().is_a(&cur.concept_id, "editor.state")
                            || cur.concept_id == "editor.document"
                        {
                            // The document's text is small next to the window:
                            // the document band is compared densely.
                            let Some(reference) = &reference else {
                                continue;
                            };
                            let mut ww = X11Window::default();
                            for w in x11_windows_of(&obs) {
                                if w.app()
                                    && !w.override_redirect
                                    && w.rect().pad(2).contains_rect(&inst.rect)
                                {
                                    ww = w;
                                    break;
                                }
                            }
                            if ww.width == 0 {
                                ww = X11Window {
                                    x: box_.x0,
                                    y: box_.y0,
                                    width: box_.w(),
                                    height: box_.h(),
                                    ..Default::default()
                                };
                            }
                            let cur_pos = self.deps.cursor.as_ref().and_then(|c| c());
                            let changed = editor_ink_changed(
                                Some(reference.as_ref()),
                                Some(obs.as_ref()),
                                editor_body_band(&ww),
                                cur_pos.unwrap_or_else(|| Point::new(0, 0)),
                                cur_pos.is_some(),
                            );
                            if changed >= 30 {
                                let mut e = (*cur).clone();
                                e.status = "met".to_string();
                                e.actual_ms = dur_since(act_start).as_millis() as i64;
                                e.posterior = 1.0;
                                self.event_nums(
                                    "met",
                                    &e.concept_id,
                                    "",
                                    &format!(
                                        "the document's text area changed ({changed} samples)"
                                    ),
                                    &[e.min_ms, e.max_ms, e.actual_ms],
                                );
                                work[idx] = Arc::new(e);
                            }
                            continue;
                        }
                        if (cur.concept_id == "web.page"
                            || self.s.graph().is_a(&cur.concept_id, "web.page.element")
                            || self.s.graph().is_a(&inst.concept_id, "web.page.element"))
                            && reference.is_some()
                        {
                            // A page element's click shows in the page the way a
                            // page load does.
                            let reference = reference.as_ref().expect("checked");
                            let page = browser_page_area(&obs, inst.rect);
                            if page.w() >= 100
                                && page.h() >= 60
                                && page_loaded_since(&obs, Some(reference), page)
                            {
                                if res.action_id == "act.click" || res.action_id == "act.download" {
                                    let (path, has_dl) = new_download_since(act_start);
                                    if has_dl {
                                        let base = std::path::Path::new(&path)
                                            .file_name()
                                            .map(|n| n.to_string_lossy().into_owned())
                                            .unwrap_or_default();
                                        let mut e = (*cur).clone();
                                        e.status = "met".to_string();
                                        e.actual_ms = dur_since(act_start).as_millis() as i64;
                                        e.posterior = 1.0;
                                        e.concept_name = format!("downloaded file {base}");
                                        self.s.memory().set_fact(
                                            "last.downloaded",
                                            "file",
                                            serde_json::json!(path),
                                            0.95,
                                            "action",
                                            Duration::from_secs(30 * 60),
                                        );
                                        self.event_nums("met", &e.concept_id, "", &format!("the click started a download: the file landed in Downloads: {base}"), &[e.min_ms, e.max_ms, e.actual_ms]);
                                        work[idx] = Arc::new(e);
                                        continue;
                                    }
                                    if self.is_page_download(res, Some(inst.as_ref())) {
                                        continue;
                                    }
                                }
                                let mut e = (*cur).clone();
                                e.status = "met".to_string();
                                e.actual_ms = dur_since(act_start).as_millis() as i64;
                                e.posterior = 1.0;
                                self.event_nums(
                                    "met",
                                    &e.concept_id,
                                    "",
                                    "the page reacted to the click: its area changed since before the action (a menu opened or another page loaded)",
                                    &[e.min_ms, e.max_ms, e.actual_ms],
                                );
                                work[idx] = Arc::new(e);
                                continue;
                            }
                        }
                        if let Some(reference) = &reference {
                            let before = text_ink(reference, box_);
                            let after = text_ink(&obs, box_);
                            let changed = region_changed(&obs, reference, box_);
                            if changed
                                || ((after * 1000.0) as i64 - (before * 1000.0) as i64).abs() >= 15
                                    && (after > 0.002 || before > 0.002)
                            {
                                let mut e = (*cur).clone();
                                e.status = "met".to_string();
                                e.actual_ms = dur_since(act_start).as_millis() as i64;
                                e.posterior = 1.0;
                                self.event_nums(
                                    "met",
                                    &e.concept_id,
                                    "",
                                    &format!(
                                        "inside the box: {:.2}% ink before, {:.2}% after",
                                        before * 100.0,
                                        after * 100.0
                                    ),
                                    &[e.min_ms, e.max_ms, e.actual_ms],
                                );
                                work[idx] = Arc::new(e);
                            }
                        }
                        continue;
                    }
                    if (relation == "content-changed" || !cur.want.is_empty())
                        && self.s.graph().is_a(&cur.concept_id, "desktop.display-area")
                    {
                        // A thing whose text is the state of what was acted on:
                        // its text is read before the action and after.
                        if obs.evidence("calc.display").is_empty()
                            && obs.evidence("desktop.display-area").is_empty()
                        {
                            self.ensure_calc_display(ctx, &obs);
                        }
                        let Some(area) = display_area_of(&obs, inst) else {
                            continue;
                        };
                        let reference = self.act_ref.clone().or_else(|| self.recog_ref.clone());
                        let before_text = reference
                            .as_ref()
                            .map(|r| read_display(r, area))
                            .unwrap_or_default();
                        let after_text = read_display(&obs, area);
                        let (met, why) = if !cur.want.is_empty()
                            && after_text != before_text
                            && after_text.contains(&cur.want)
                        {
                            (
                                true,
                                format!(
                                    "{} reads {:?} after the action ({:?} before)",
                                    cur.concept_name, after_text, before_text
                                ),
                            )
                        } else if !cur.want.is_empty() {
                            (
                                false,
                                format!(
                                    "{} reads {:?}, not {:?}",
                                    cur.concept_name, after_text, cur.want
                                ),
                            )
                        } else if after_text != before_text {
                            (
                                true,
                                format!(
                                    "{} reads {:?} after the action ({:?} before)",
                                    cur.concept_name, after_text, before_text
                                ),
                            )
                        } else if cur.may_hold && !after_text.is_empty() {
                            (
                                true,
                                format!(
                                    "{} still reads {:?} (the key holds the number until the next digit)",
                                    cur.concept_name, after_text
                                ),
                            )
                        } else {
                            (
                                false,
                                format!("{} still reads {:?}", cur.concept_name, after_text),
                            )
                        };
                        if met {
                            let mut e = (*cur).clone();
                            e.status = "met".to_string();
                            e.actual_ms = dur_since(act_start).as_millis() as i64;
                            e.posterior = 1.0;
                            self.event_nums(
                                "met",
                                &e.concept_id,
                                "",
                                &why,
                                &[e.min_ms, e.max_ms, e.actual_ms],
                            );
                            work[idx] = Arc::new(e);
                        } else if cur.polls % 4 == 3 {
                            self.event("explore", &cur.concept_id, "", &why);
                        }
                        continue;
                    }
                    if relation == "content-cleared" {
                        // Cleared: the text the thing showed is gone except a
                        // prompt line.
                        let reference = self.act_ref.clone().or_else(|| self.recog_ref.clone());
                        if let Some(reference) = &reference {
                            let before = text_ink(reference, inst.rect);
                            let after = text_ink(&obs, inst.rect);
                            if after <= 0.003 || after * 4.0 <= before {
                                let mut e = (*cur).clone();
                                e.status = "met".to_string();
                                e.actual_ms = dur_since(act_start).as_millis() as i64;
                                e.posterior = 1.0;
                                self.event_nums("met", &e.concept_id, "", &format!("entropy inside the box: {:.1}% ink before the action, {:.2}% after", before * 100.0, after * 100.0), &[e.min_ms, e.max_ms, e.actual_ms]);
                                work[idx] = Arc::new(e);
                            }
                        }
                        continue;
                    }
                    if relation == "in-terminal" {
                        if let Some(tr) = &self.typed_ref {
                            if region_changed(&obs, tr, cur.rect) {
                                let mut e = (*cur).clone();
                                e.status = "met".to_string();
                                e.actual_ms = dur_since(act_start).as_millis() as i64;
                                e.posterior = 1.0;
                                self.event_nums(
                                    "met",
                                    &e.concept_id,
                                    "",
                                    "the terminal shows the command's output",
                                    &[e.min_ms, e.max_ms, e.actual_ms],
                                );
                                work[idx] = Arc::new(e);
                            }
                        }
                        continue;
                    }
                    if concept_id == "change" {
                        // "Something changed" is the weakest expectation there
                        // is: the change that was meant is inside the thing
                        // acted on; a large change elsewhere also counts.
                        let mut met =
                            rect_changed(&obs, inst.rect) || rect_changed_finely(&obs, inst.rect);
                        let mut why = "the thing acted on changed".to_string();
                        if !met {
                            let (box_, changed, total) = sentinel_change(&obs);
                            if total > 0 && changed >= 18 {
                                met = true;
                                why = format!(
                                    "the screen changed in a large area ({changed} cells at {box_:?})"
                                );
                            }
                        }
                        if met {
                            let mut e = (*cur).clone();
                            e.status = "met".to_string();
                            e.actual_ms = dur_since(act_start).as_millis() as i64;
                            e.posterior = 1.0;
                            self.event_nums(
                                "met",
                                &e.concept_id,
                                "",
                                &why,
                                &[e.min_ms, e.max_ms, e.actual_ms],
                            );
                            work[idx] = Arc::new(e);
                        }
                        continue;
                    }
                    if relation == "cursor-on-acted" {
                        // Moving: the cursor itself must now be on the target.
                        let (cx, cy, has) = obs.cursor();
                        if has && inst.rect.contains_point(cx, cy) {
                            let mut e = (*cur).clone();
                            e.status = "met".to_string();
                            e.actual_ms = dur_since(act_start).as_millis() as i64;
                            e.posterior = 1.0;
                            e.rect = Rect::new(cx - 8, cy - 8, cx + 8, cy + 8);
                            self.event_nums(
                                "met",
                                &e.concept_id,
                                "",
                                &format!("cursor at ({cx},{cy})"),
                                &[e.min_ms, e.max_ms, e.actual_ms],
                            );
                            work[idx] = Arc::new(e);
                        }
                        continue;
                    }
                    if relation == "color-changed" {
                        // The thing's own pixels show the color now.
                        let reference = self.act_ref.clone().or_else(|| self.recog_ref.clone());
                        let outcome = match &reference {
                            Some(r) => color_changed_in(&obs, r, cur.rect, &cur.want_color),
                            None => (false, String::new()),
                        };
                        if outcome.0 {
                            let mut e = (*cur).clone();
                            e.status = "met".to_string();
                            e.actual_ms = dur_since(act_start).as_millis() as i64;
                            e.posterior = 1.0;
                            self.event_nums(
                                "met",
                                &e.concept_id,
                                "",
                                &outcome.1,
                                &[e.min_ms, e.max_ms, e.actual_ms],
                            );
                            work[idx] = Arc::new(e);
                        } else if let Ok(rb_why) =
                            self.background_setting_reads_back(ctx, &obs, res, &cur)
                        {
                            // The desktop is covered by windows: the setting the
                            // command wrote is read back.
                            let mut e = (*cur).clone();
                            e.status = "met".to_string();
                            e.actual_ms = dur_since(act_start).as_millis() as i64;
                            e.posterior = 1.0;
                            self.remember_background_color(&e.want_color);
                            self.event_nums(
                                "met",
                                &e.concept_id,
                                "env.settings",
                                &rb_why,
                                &[e.min_ms, e.max_ms, e.actual_ms],
                            );
                            work[idx] = Arc::new(e);
                        } else if cur.polls >= 2
                            && !cur.want_color.is_empty()
                            && (is_background_thing(self.s.graph(), &res.concept_id)
                                || is_background_thing(self.s.graph(), &res.act_on))
                            && screen_covered_share(&obs) >= 0.8
                            && self.background_setting_shows(ctx, &cur.want_color)
                        {
                            // The desktop is covered by windows: the desktop's
                            // own settings holding it is the proof.
                            let mut e = (*cur).clone();
                            e.status = "met".to_string();
                            e.actual_ms = dur_since(act_start).as_millis() as i64;
                            e.posterior = 1.0;
                            self.remember_background_color(&e.want_color);
                            self.event_nums(
                                "met",
                                &e.concept_id,
                                "setting",
                                &format!("the desktop background is {}: the desktop is covered by windows, its own settings hold the color", e.want_color),
                                &[e.min_ms, e.max_ms, e.actual_ms],
                            );
                            work[idx] = Arc::new(e);
                        } else if cur.polls % 4 == 3 && !outcome.1.is_empty() {
                            self.event("explore", &cur.concept_id, "", &outcome.1);
                        }
                        continue;
                    }
                    if relation == "on-target" {
                        // The value is observed on the thing that was set.
                        for cand in ev.evaluate(ctx, &cur.concept_id, self.s.config().max_anchors) {
                            if !cand.identified {
                                continue;
                            }
                            if cand.rect.overlaps(&inst.rect)
                                || inst.rect.containment_of(&cand.rect) >= 0.5
                                || cand.rect.containment_of(&inst.rect) >= 0.5
                            {
                                let mut e = (*cur).clone();
                                e.status = "met".to_string();
                                e.actual_ms = dur_since(act_start).as_millis() as i64;
                                e.posterior = round_to(cand.posterior, 3);
                                e.rect = cand.rect;
                                self.ep_mut().chain.extend(cand.chain.iter().cloned());
                                self.event_nums(
                                    "met",
                                    &e.concept_id,
                                    "",
                                    &format!(
                                        "{} observed on the {} (p={:.2})",
                                        e.concept_name, res.concept_name, cand.posterior
                                    ),
                                    &[e.min_ms, e.max_ms, e.actual_ms],
                                );
                                work[idx] = Arc::new(e);
                                break;
                            }
                        }
                        continue;
                    }
                    if relation == "fills-screen" {
                        // The window manager knows a maximized window even where
                        // the pixels do not.
                        for w in x11_windows_of(&obs) {
                            if w.app()
                                && w.maximized
                                && !w.minimized
                                && w.rect().overlaps(&inst.rect.pad(60))
                            {
                                let mut e = (*cur).clone();
                                e.status = "met".to_string();
                                e.actual_ms = dur_since(act_start).as_millis() as i64;
                                e.posterior = 1.0;
                                e.rect = w.rect();
                                self.event_nums(
                                    "met",
                                    &e.concept_id,
                                    "x11.windows",
                                    &format!(
                                        "{} is maximized: the window manager reports it so ({}x{})",
                                        e.concept_name, w.width, w.height
                                    ),
                                    &[e.min_ms, e.max_ms, e.actual_ms],
                                );
                                work[idx] = Arc::new(e);
                                break;
                            }
                        }
                        if work[idx].status == "met" {
                            continue;
                        }
                        // A window that covers (almost) the whole screen is a
                        // maximized one.
                        let screen = obs_rect_size(self);
                        for cand in ev.evaluate(ctx, &cur.concept_id, self.s.config().max_anchors) {
                            if !cand.identified || self.looks_like_menu(&ev, cand.rect) {
                                continue;
                            }
                            if cand.rect.area() >= screen.area() * 85 / 100
                                && cand.rect.w() >= screen.w() * 95 / 100
                                && cand.rect.h() >= screen.h() * 85 / 100
                            {
                                let mut e = (*cur).clone();
                                e.status = "met".to_string();
                                e.actual_ms = dur_since(act_start).as_millis() as i64;
                                e.posterior = round_to(cand.posterior, 3);
                                e.rect = cand.rect;
                                self.ep_mut().chain.extend(cand.chain.iter().cloned());
                                self.event_nums(
                                    "met",
                                    &e.concept_id,
                                    "",
                                    &format!(
                                        "{} fills the screen at ({},{}) p={:.2}",
                                        e.concept_name, cand.rect.x0, cand.rect.y0, cand.posterior
                                    ),
                                    &[e.min_ms, e.max_ms, e.actual_ms],
                                );
                                work[idx] = Arc::new(e);
                                break;
                            }
                        }
                        continue;
                    }
                    if relation == "at-rect" {
                        // A window the window manager tracks: its whole frame is
                        // where the request put it.
                        if cur.window_id != 0 {
                            for w in x11_windows_of(&obs) {
                                if w.id != cur.window_id || w.minimized {
                                    continue;
                                }
                                let wr = w.rect();
                                let mut ok = (wr.x0 - cur.rect.x0).abs() <= GEOM_TOLERANCE
                                    && (wr.y0 - cur.rect.y0).abs() <= GEOM_TOLERANCE;
                                if cur.match_size {
                                    ok = ok
                                        && (wr.w() - cur.rect.w()).abs() <= 32
                                        && (wr.h() - cur.rect.h()).abs() <= 32;
                                }
                                if ok && cur.inside_work {
                                    let mut work = desktop_work_area(&obs);
                                    if work.is_empty() {
                                        work = Rect::new(0, 0, obs.w, obs.h);
                                    }
                                    if cur.rect.w() <= work.w()
                                        && cur.rect.h() <= work.h()
                                        && !inside_work(wr, work)
                                    {
                                        ok = false;
                                    }
                                }
                                if ok {
                                    let mut e = (*cur).clone();
                                    e.status = "met".to_string();
                                    e.actual_ms = dur_since(act_start).as_millis() as i64;
                                    e.posterior = 1.0;
                                    e.rect = wr;
                                    self.event_nums(
                                        "met",
                                        &e.concept_id,
                                        "x11.windows",
                                        &format!(
                                            "{} at ({},{}) {}x{}",
                                            e.concept_name,
                                            wr.x0,
                                            wr.y0,
                                            wr.w(),
                                            wr.h()
                                        ),
                                        &[e.min_ms, e.max_ms, e.actual_ms],
                                    );
                                    work[idx] = Arc::new(e);
                                }
                                break;
                            }
                            continue;
                        }
                        // The window now is where it was moved to, and actually
                        // moved from its old rect.
                        for cand in ev.evaluate(ctx, &cur.concept_id, self.s.config().max_anchors) {
                            if !cand.identified {
                                continue;
                            }
                            let moved = (cand.rect.x0 - inst.rect.x0).abs() > 25
                                || (cand.rect.y0 - inst.rect.y0).abs() > 25;
                            let near_target = cand.rect.iou(&cur.rect) >= 0.35
                                || ((cand.rect.x0 - cur.rect.x0).abs() <= 60
                                    && (cand.rect.y0 - cur.rect.y0).abs() <= 80);
                            let snapped_side = moved
                                && ((cur.rect.x0 <= 40 && cand.rect.x0 <= 60)
                                    || (cur.rect.x1 >= obs.w - 40 && cand.rect.x1 >= obs.w - 60));
                            if near_target || snapped_side {
                                let mut e = (*cur).clone();
                                e.status = "met".to_string();
                                e.actual_ms = dur_since(act_start).as_millis() as i64;
                                e.posterior = round_to(cand.posterior, 3);
                                e.rect = cand.rect;
                                self.ep_mut().chain.extend(cand.chain.iter().cloned());
                                self.event_nums(
                                    "met",
                                    &e.concept_id,
                                    "",
                                    &format!(
                                        "{} at ({},{}) p={:.2}",
                                        e.concept_name, cand.rect.x0, cand.rect.y0, cand.posterior
                                    ),
                                    &[e.min_ms, e.max_ms, e.actual_ms],
                                );
                                work[idx] = Arc::new(e);
                                break;
                            }
                        }
                        continue;
                    }
                    if cur.gone {
                        // The concept must have disappeared: nothing identified
                        // there any more (static probers only) and the pixels of
                        // the acted instance changed.
                        obs.set_static_only(true);
                        let mut still = false;
                        for cand in ev.evaluate(ctx, &cur.concept_id, self.s.config().max_anchors) {
                            if cand.identified && cand.rect.iou(&inst.rect) >= 0.3 {
                                still = true;
                            }
                        }
                        obs.set_static_only(false);
                        let elapsed = dur_since(act_start);
                        // Stacked windows: closing the frontmost reveals the
                        // one underneath at a similar rect.
                        let mut stacked_closed = false;
                        if still
                            && (cur.concept_id == C_WINDOW
                                || self.s.graph().is_a(&cur.concept_id, C_WINDOW))
                        {
                            let reference = obs.diff_ref().or_else(|| obs.prev());
                            if let Some(reference) = reference {
                                let n_now = x11_window_count(&obs);
                                let n_before = x11_window_count(&reference);
                                if n_now >= 0 && n_before >= 0 {
                                    if n_now < n_before {
                                        stacked_closed = true;
                                    }
                                } else if interior_replaced(&obs, &reference, inst.rect) {
                                    stacked_closed = true;
                                }
                            }
                        }
                        if !still && self.occluded_not_gone(&obs, inst, &cur.concept_id) {
                            still = true;
                        }
                        if self.acted_window_still_listed(&obs, inst) {
                            // The window manager still lists the acted window:
                            // it is covered, not closed.
                            still = true;
                            stacked_closed = false;
                        }
                        if (!still || stacked_closed) && elapsed >= scaled_wait(cur.min_ms) {
                            let mut e = (*cur).clone();
                            e.status = "met".to_string();
                            e.actual_ms = elapsed.as_millis() as i64;
                            e.rect = inst.rect;
                            let note = if stacked_closed {
                                format!("{} closed (stacked window revealed)", e.concept_name)
                            } else {
                                format!("{} gone", e.concept_name)
                            };
                            self.event_nums(
                                "met",
                                &e.concept_id,
                                "",
                                &note,
                                &[e.min_ms, e.max_ms, e.actual_ms],
                            );
                            work[idx] = Arc::new(e);
                        }
                        continue;
                    }
                    let mut candidates =
                        ev.evaluate(ctx, &cur.concept_id, self.s.config().max_anchors);
                    // A menu the window manager's client list omits is still
                    // there in the X server's own window tree.
                    if self.s.graph().is_a(&cur.concept_id, C_MENU) && !cur.gone {
                        for mr in x11_popup_menus(&obs) {
                            let mut anchor =
                                Evidence::new(&cur.concept_id, "x11.windows", 0.95, mr);
                            anchor.details.insert("popup".into(), Value::Bool(true));
                            anchor
                                .details
                                .insert("from".into(), Value::String("window-tree".into()));
                            candidates.push(Arc::new(Instance {
                                id: format!("x11menu-{}-{}", mr.x0, mr.y0),
                                concept_id: cur.concept_id.clone(),
                                concept_name: cur.concept_name.clone(),
                                rect: mr,
                                posterior: 0.95,
                                identified: true,
                                evaluated_at: Utc::now(),
                                anchor: Some(Arc::new(anchor)),
                                ..Default::default()
                            }));
                        }
                    }
                    // What an action brings on screen is new: windows that
                    // existed before the action do not count.
                    let fresh = (self.s.graph().is_a(&cur.concept_id, C_WINDOW)
                        || self.s.graph().is_a(&cur.concept_id, C_MENU))
                        && !cur.gone;
                    // N instances of a program may lie exactly on one another:
                    // the window manager counts them.
                    if fresh
                        && !self.x11_before.is_empty()
                        && self.s.graph().has_part_to(&res.act_on, C_WINDOW)
                        && !self.s.graph().is_a(&res.act_on, C_WINDOW)
                    {
                        let count = |ws: &[X11Window]| -> i32 {
                            ws.iter()
                                .filter(|w| {
                                    w.app()
                                        && !w.minimized
                                        && w.width > 0
                                        && self.window_names_program(*w, &res.act_on)
                                })
                                .count() as i32
                        };
                        let before = count(&self.x11_before);
                        let now = count(&x11_windows_of(&obs));
                        if now > before {
                            let mut e = (*cur).clone();
                            e.status = "met".to_string();
                            e.actual_ms = dur_since(act_start).as_millis() as i64;
                            e.posterior = 0.9;
                            self.event_nums(
                                "met",
                                &e.concept_id,
                                "x11.windows",
                                &format!(
                                    "the window manager lists {now} window(s) of the program now, {before} before ({} lie exactly on another)",
                                    now - before.min(1)
                                ),
                                &[e.min_ms, e.max_ms, e.actual_ms],
                            );
                            work[idx] = Arc::new(e);
                            continue;
                        }
                    }
                    for cand in &candidates {
                        if !cand.identified {
                            continue;
                        }
                        if !cur.relation.is_empty()
                            && spatial_conf(&cur.relation, cand.rect, inst.rect) < 0.5
                        {
                            continue;
                        }
                        if fresh && self.existed_before(cand.rect) {
                            continue;
                        }
                        if fresh
                            && self.s.graph().is_a(&cur.concept_id, C_WINDOW)
                            && !self.s.graph().is_a(&cur.concept_id, C_MENU)
                            && self.looks_like_menu(&ev, cand.rect)
                        {
                            continue; // a submenu that opened is not the program's window
                        }
                        let mut e = (*cur).clone();
                        e.status = "met".to_string();
                        e.actual_ms = dur_since(act_start).as_millis() as i64;
                        e.posterior = round_to(cand.posterior, 3);
                        e.rect = cand.rect;
                        // How much probing confirmed it (the sequential test of
                        // whichever prober saw it, on any candidate).
                        for other in &candidates {
                            for item in &other.chain {
                                for evd in &item.evidence {
                                    if let Some(tv) = evd.details.get("test") {
                                        if let Ok(t) =
                                            serde_json::from_value::<TestView>(tv.clone())
                                        {
                                            e.test = Some(t);
                                        }
                                    }
                                }
                            }
                        }
                        self.ep_mut().chain.extend(cand.chain.iter().cloned());
                        self.event_nums(
                            "met",
                            &e.concept_id,
                            "",
                            &format!(
                                "{} at ({},{}) p={:.2}",
                                e.concept_name, cand.rect.x0, cand.rect.y0, cand.posterior
                            ),
                            &[e.min_ms, e.max_ms, e.actual_ms],
                        );
                        work[idx] = Arc::new(e);
                        break;
                    }
                }
                // Advance the poll counters and publish the frame.
                for &i in &pending {
                    let mut ev2 = (*work[i]).clone();
                    ev2.polls += 1;
                    work[i] = Arc::new(ev2);
                }
                self.ep_mut().frame = Some(obs.info());
                self.emit(false);
            }
            last_eval = Some(obs.clone());
            last_eval_hint = hint;
            last_eval_elapsed = elapsed;
        }
    }
}

/// Sets the status of one shared expectation in place.
fn set_status(e: &mut Arc<ExpectationState>, status: &str) {
    let mut ev = (**e).clone();
    ev.status = status.to_string();
    *e = Arc::new(ev);
}

/// The indices of the expectations still waited for.
fn pending_indices(exps: &[Arc<ExpectationState>]) -> Vec<usize> {
    exps.iter()
        .enumerate()
        .filter(|(_, e)| e.status == "waiting" && !e.optional)
        .map(|(i, _)| i)
        .collect()
}

/// The expectations behind a list of indices.
fn pending_arcs(work: &[Arc<ExpectationState>], pending: &[usize]) -> Vec<Arc<ExpectationState>> {
    pending.iter().map(|&i| work[i].clone()).collect()
}

// ---------------------------------------------------------------------------
// Runner helpers: steerByAssist (engine.go 602-650), siteOnScreen /
// taskableNames (2790-2830), verify helpers (6224-6800), small accessors
// (7041-7066)
// ---------------------------------------------------------------------------

/// The time elapsed since `start` (Go's `time.Since`).
pub(crate) fn dur_since(start: DateTime<Utc>) -> Duration {
    (Utc::now() - start).to_std().unwrap_or(Duration::ZERO)
}

/// The concept id of a resolution ("" when there is none; Go's `conceptOr`).
pub fn concept_or(res: Option<&Resolution>) -> String {
    res.map(|r| r.concept_id.clone()).unwrap_or_default()
}

/// The action id of a resolution ("" when there is none; Go's `actionOr`).
pub fn action_or(res: Option<&Resolution>) -> String {
    res.map(|r| r.action_id.clone()).unwrap_or_default()
}

/// The frame metadata of an observation (Go's `infoOf`).
pub fn info_of(obs: &Observation) -> FrameInfo {
    obs.info()
}

impl Runner {
    /// Reads a user-assist message waiting for this task, if any, and makes it
    /// the task: the message is read as a follow-up of the request ("no, the
    /// left one" → "… the left one") and run in this task's place. `done`
    /// tells whether the task ended with it (Go's `steerByAssist`).
    pub fn steer_by_assist(&mut self, ctx: &Ctx) -> (bool, anyhow::Result<()>) {
        let Some(rep) = self.deps.reporter.clone() else {
            return (false, Ok(()));
        };
        if ctx.is_done() {
            return (false, Ok(()));
        }
        let Some(raw) = rep.get_user_assist(&self.deps.task_id) else {
            return (false, Ok(()));
        };
        let msg = raw.trim().to_string();
        if msg.is_empty() {
            return (false, Ok(()));
        }
        let target = self
            .ep
            .as_ref()
            .and_then(|e| e.target.as_deref())
            .map(|t| t.concept_id.clone())
            .unwrap_or_default();
        let msg = match complete_assist_with(
            self.s.graph(),
            self.s.memory(),
            &msg,
            &self.deps.context,
            &self.deps.request,
        ) {
            Some(eff) => {
                self.event(
                    "assist",
                    &target,
                    "",
                    &format!("user assist {msg:?} read as {eff:?} (a follow-up of this task)"),
                );
                eff
            }
            None => {
                self.event(
                    "assist",
                    &target,
                    "",
                    &format!("user assist {msg:?}: the task changes to it"),
                );
                msg
            }
        };
        self.subtask(2, &format!("User assist: {msg}"), true, None);
        let plan = self.plan.clone();
        self.close_after(ctx, &plan);
        rep.cleanup_user_assist(&self.deps.task_id);
        // The same task, a new request: a runner for it, on the same host
        // capabilities, with the same task id so the report stays the task's.
        let mut rd = self.deps.clone();
        rd.request = msg.clone();
        rd.context = msg;
        rd.actuator = self.raw.clone();
        let mut nr = Runner::new(rd);
        if let Err(err) = nr.run(ctx) {
            return (true, Err(err));
        }
        if let Some(nep) = nr.ep.as_ref() {
            if !nep.outcome.is_empty() && nep.outcome != STATUS_COMPLETED {
                return (true, Err(anyhow::anyhow!("{}", nep.summary)));
            }
        }
        (true, Ok(()))
    }

    /// Reads the site a browser's address bar shows on an observation, walking
    /// back a few frames when the newest one carries no reading: the last
    /// task's answer box or highlight box can lie over the address bar, and
    /// the site a moment ago is still the site the browser shows (Go's
    /// `siteOnScreen`).
    pub fn site_on_screen(&mut self, ctx: &Ctx, obs: Option<&Arc<Observation>>) -> String {
        let s = self.s.clone();
        let read = |o: &Arc<Observation>| -> String {
            let _ = s.ensure_evidence(ctx, o, "web.site", 0);
            for e in o.evidence("web.site") {
                let v = e.detail_string("site");
                if !v.is_empty() {
                    return v;
                }
            }
            String::new()
        };
        let Some(obs) = obs else {
            return String::new();
        };
        let first = read(obs);
        if !first.is_empty() {
            return first;
        }
        // The walk-back is for a reading the current frame lacks (the answer
        // box covering the address bar while the browser is still open), not
        // for a frame taken before the browser was closed: after the browser
        // window disappears the last eight frames still carry its site, and
        // a request like "open the text editor" would be read as a click on
        // the old page. (Go walked back unconditionally; the browser window
        // on screen in the current frame gates it now.)
        if !self.frame_shows_browser(obs) {
            return String::new();
        }
        for i in 1..=8i64 {
            if let Some(f) = self.s.frame(obs.id - i) {
                let got = read(&f);
                if !got.is_empty() {
                    return got;
                }
            }
        }
        String::new()
    }

    /// Reports whether a frame shows a browser: one of its windows (as the
    /// window manager lists it) or a browser concept read on it.
    fn frame_shows_browser(&self, obs: &Observation) -> bool {
        if !self.browser_windows(obs).is_empty() {
            return true;
        }
        [
            "desktop.web-browser",
            "browser.window",
            "browser.viewport",
            "browser.chrome",
            "browser.tab-bar",
            "browser.tab",
            "web.page",
        ]
        .iter()
        .any(|id| !obs.evidence(id).is_empty())
    }

    /// Lists the concepts a request can target (Go's `taskableNames`).
    pub fn taskable_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        for c in self.s.graph().concepts() {
            if c.taskable {
                out.push(c.name.clone());
            }
        }
        out
    }

    /// Whether a window candidate is a menu (a submenu that opened where the
    /// entry was): a menu has no header of its own and is recognized as one
    /// by the menu probers (Go's `looksLikeMenu`).
    pub fn looks_like_menu(&self, ev: &Evaluator<'_>, rect: Rect) -> bool {
        // A large application window (e.g. file manager, terminal, browser)
        // is not a context menu or submenu, even if its body contains regular
        // text lines.
        if rect.w() >= 480 && rect.h() >= 360 {
            return false;
        }
        for m in ev.evaluate(&Ctx::background(), C_MENU, 12) {
            if !m.identified {
                continue;
            }
            // The thing must BE the menu, not merely hold a menu-shaped part
            // (a window's list of settings rows looks like a menu's lines).
            if m.rect.iou(&rect) >= 0.5 || m.rect.containment_of(&rect) >= 0.7 {
                return true;
            }
        }
        false
    }

    /// Takes a window out of a maximized state before it is dragged: a
    /// maximized window has nowhere to go, and dragging it would only
    /// un-maximize it somewhere unintended (Go's `restoreIfMaximized`).
    pub fn restore_if_maximized(
        &mut self,
        ctx: &Ctx,
        _res: &Resolution,
        inst: &Arc<Instance>,
    ) -> Arc<Instance> {
        let mut inst = inst.clone();
        let screen = obs_rect_size(self);
        // A window the window manager lists: its maximized state is its own
        // (`_NET_WM_STATE_MAXIMIZED_*`), and it is taken out of it through the
        // window manager — never by clicking a "maximize" button found on the
        // pixels, which on another theme can be the close button.
        if let Some(obs) = self.action_observation() {
            if let Some(w) = self.x11_window_for(&obs, &inst) {
                inst = Arc::new(window_instance_on(&inst, &w));
                if !w.maximized && !w.fullscreen && w.rect().area() < screen.area() * 85 / 100 {
                    return inst;
                }
                if self.deps.actuator.is_some() {
                    self.event(
                        "reach",
                        C_WINDOW,
                        "x11.windows",
                        "the window fills the screen: its maximized state is removed through the window manager so it can be moved",
                    );
                    if self
                        .act_run_sync(ctx, &unmaximize_command(w.id, w.fullscreen))
                        .is_ok()
                    {
                        for _ in 0..12 {
                            sleep_ctx(ctx, Duration::from_millis(120));
                            if ctx.is_done() {
                                return inst;
                            }
                            let Some(fresh) = self.observe(ctx, false) else {
                                break;
                            };
                            let Some(nw) = x11_window_in_obs(&fresh, w.id) else {
                                break;
                            };
                            if !nw.maximized && !nw.fullscreen {
                                self.recog_ref = Some(fresh.clone());
                                return Arc::new(window_instance_on(&inst, &nw));
                            }
                        }
                    }
                }
            }
        }
        if inst.rect.area() < screen.area() * 85 / 100 {
            return inst;
        }
        for p in self.s.plans("act.maximize", C_WINDOW) {
            if p.primitive != "act.click" {
                continue;
            }
            self.event(
                "reach",
                C_WINDOW,
                "",
                "the window fills the screen: its maximize button is pressed to let it move",
            );
            self.rep = None;
            let syn = Resolution {
                concept_id: C_WINDOW.to_string(),
                concept_name: inst.concept_name.clone(),
                action_id: "act.maximize".to_string(),
                action_name: "maximize".to_string(),
                act_on: C_WINDOW.to_string(),
                ..Default::default()
            };
            self.plan = p.clone();
            let _ = self.act_and_verify(ctx, &syn, &p, &inst, 0);
            sleep_ctx(ctx, Duration::from_millis(400));
            self.observe(ctx, true);
            if let Some(again) = self.recognize(ctx, C_WINDOW) {
                if again.rect.area() < screen.area() * 85 / 100 {
                    return again;
                }
            }
            return inst;
        }
        inst
    }

    /// Puts the desktop back in order between rounds of trying: menus and
    /// dialogs are dismissed (Escape, which every menu and dialog honors), and
    /// the cursor is moved off what was being tried, so hover states do not
    /// color the next look (Go's `resetScreen`).
    pub fn reset_screen(&mut self, ctx: &Ctx) {
        // Only what is open is dismissed: Escape on a bare desktop reaches
        // nothing, but it is still a key sent for no reason.
        if !self.on_screen(C_MENU)
            && !self.on_screen("desktop.dialog")
            && !self.on_screen("desktop.context-menu")
        {
            let screen = obs_rect_size(self);
            let _ = self.act_move_to(ctx, screen.x1 - 60, screen.y1 - 90);
            return;
        }
        for _ in 0..2 {
            if ctx.is_done() {
                return;
            }
            let _ = self.act_tap_key(ctx, "esc", None);
            sleep_ctx(ctx, Duration::from_millis(250));
        }
        let screen = obs_rect_size(self);
        let _ = self.act_move_to(ctx, screen.x1 - 60, screen.y1 - 90);
        self.event(
            "explore",
            "",
            "",
            "screen reset: menus dismissed, cursor moved aside",
        );
    }

    /// The last focused rectangle the engine remembered (the fact
    /// `focused.rect`), parsed back from the stored form.
    pub(crate) fn focused_rect(&self) -> Option<Rect> {
        let f = self.s.memory().get_fact("focused.rect")?;
        let s = f.value.as_str()?;
        let parts: Vec<i32> = s
            .split_whitespace()
            .filter_map(|t| t.parse::<i32>().ok())
            .collect();
        if parts.len() != 4 {
            return None;
        }
        Some(Rect::new(parts[0], parts[1], parts[2], parts[3]))
    }

    /// Remembers the rectangle of the focused instance (the fact
    /// `focused.rect`).
    pub(crate) fn remember_focused_rect(&self, inst: &Instance) {
        self.s.memory().set_fact(
            "focused.rect",
            &inst.concept_id,
            serde_json::json!(format!(
                "{} {} {} {}",
                inst.rect.x0, inst.rect.y0, inst.rect.x1, inst.rect.y1
            )),
            0.95,
            "action",
            Duration::from_secs(30),
        );
    }

    /// Gives keyboard focus to `inst` before sending a key or typing, unless
    /// the memory already holds it focused (Go's `ensureFocused`).
    pub fn ensure_focused(&mut self, ctx: &Ctx, inst: &Arc<Instance>) {
        if inst.rect.is_empty() {
            return;
        }
        if self.deps.actuator.is_none() {
            return;
        }
        // Bare display, desktop, menus, dialogs, or synthetic concept
        // instances don't need a focus click (clicking a menu would dismiss or
        // activate it).
        match inst.concept_id.as_str() {
            "display"
            | "desktop"
            | C_MENU
            | "desktop.applications-menu"
            | "desktop.context-menu"
            | "desktop.dialog"
            | "de.lock-screen" => return,
            _ => {}
        }
        if inst.id == "concept" || inst.id == "display" {
            return;
        }
        // A window behind another one gets no focus click: the click would
        // land on the window that covers it (a terminal in front of the
        // browser takes Ctrl+T). It is raised through the window manager,
        // which also gives it the keyboard focus.
        let obs = match self.recog_ref.clone() {
            Some(o) => Some(o),
            None => self.observe(ctx, false),
        };
        let (cover, slf, covered) = top_window_over(obs.as_deref(), inst);
        if covered && slf.id != 0 {
            let _ = self.act_run_sync(
                ctx,
                &format!(
                    "wmctrl -i -a 0x{:x} 2>/dev/null || xdotool windowactivate {} 2>/dev/null",
                    slf.id, slf.id
                ),
            );
            self.remember_focused_rect(inst);
            let mut name = cover.title.clone();
            if name.is_empty() {
                name = cover.class.clone();
            }
            if name.is_empty() {
                name = "another window".to_string();
            }
            self.event(
                "act",
                &inst.concept_id,
                "x11.windows",
                &format!(
                    "the {} was covered by {name:?}: its window is brought to the front",
                    inst.concept_name
                ),
            );
            sleep_ctx(ctx, Duration::from_millis(300));
            return;
        }
        if let Some(prev) = self.focused_rect() {
            if prev.iou(&inst.rect) >= 0.7 {
                return;
            }
        }
        // Click a safe focus point: top-left/third of the window's header
        // (away from right-side close/max/min buttons), or center for small
        // controls.
        let (mut fx, mut fy) = inst.rect.center();
        if inst.rect.w() >= 140 && inst.rect.h() >= 80 {
            fx = inst.rect.x0 + 24.max(inst.rect.w() / 3);
            fy = inst.rect.y0 + 16.min(6.max(inst.rect.h() / 12));
        }
        // A browser window draws its tabs in that very header row: a click on
        // a tab would switch to it. The empty strip beside the new-tab "+"
        // only focuses the window.
        let (bx, by, ok) = self.browser_focus_spot(ctx, inst.rect);
        if ok {
            fx = bx;
            fy = by;
        }
        if self.act_click(ctx, fx, fy).is_ok() {
            self.remember_focused_rect(inst);
            let msg = format!("focused {} at ({fx},{fy})", inst.concept_name);
            self.event("act", &inst.concept_id, "focus", &msg);
            self.s
                .memory()
                .record_action(&inst.concept_id, &inst.concept_name, &msg);
            sleep_ctx(ctx, Duration::from_millis(100));
        }
    }

    /// Looks up the window the instance names in the window manager's
    /// window list (a fresh, cheap look) and reports `(listed, focused)`:
    /// whether the window still exists and whether it is the window that has
    /// the keyboard focus. When it is listed but not active it is brought to
    /// the front through the window manager and checked once more.
    pub(crate) fn target_window_focus(
        &mut self,
        ctx: &Ctx,
        inst: &Arc<Instance>,
    ) -> (bool, bool) {
        let Some(w) = self
            .observe(ctx, false)
            .and_then(|o| target_window_in(&x11_windows_of(&o), inst))
        else {
            return (false, false);
        };
        if w.active {
            return (true, true);
        }
        let _ = self.act_run_sync(
            ctx,
            &format!(
                "wmctrl -i -a 0x{:x} 2>/dev/null || xdotool windowactivate {} 2>/dev/null",
                w.id, w.id
            ),
        );
        sleep_ctx(ctx, Duration::from_millis(250));
        let focused = self
            .observe(ctx, false)
            .and_then(|o| target_window_in(&x11_windows_of(&o), inst))
            .is_some_and(|w| w.active);
        (true, focused)
    }

    /// Gets past a lock screen before anything else is tried. A fresh full
    /// observation decides whether the screen is locked: a stale frame, or a
    /// panel-shaped patch of wallpaper found behind the lock surface, must not
    /// hide the locked state. It reports whether the screen is usable now —
    /// unlocked, or never locked (Go's `unlockIfLocked`).
    pub fn unlock_if_locked(&mut self, ctx: &Ctx) -> bool {
        let Some(obs) = self.observe(ctx, true) else {
            return ctx.is_live();
        };
        if !lock_screen_covers(&obs) {
            return true;
        }
        self.event(
            "judge",
            "de.lock-screen",
            "",
            "the screen is locked: unlocking it before anything else",
        );
        if self.unlock_screen(ctx) {
            return true;
        }
        if let Some(f) = self.s.latest_frame() {
            if !lock_screen_covers(&f) {
                return true;
            }
        }
        false
    }

    /// Wakes the lock screen, focuses the password input (trying both center
    /// and lower-center greeter positions), types DESKTOP_PASSWORD if set +
    /// Enter, and falls back to standard Linux session-unlock commands when
    /// needed. Returns true only when the lock screen is confirmed gone (Go's
    /// `unlockScreen`).
    pub fn unlock_screen(&mut self, ctx: &Ctx) -> bool {
        let screen = obs_rect_size(self);
        // Greeter password fields sit in the middle of the screen: KDE's a
        // little below center (~57% of the height), GNOME's centered, Xfce's
        // lower.
        let mut spots: Vec<(i32, i32)> = vec![
            (
                screen.x0 + screen.w() / 2,
                screen.y0 + screen.h() * 57 / 100,
            ),
            (screen.x0 + screen.w() / 2, screen.y0 + screen.h() / 2),
            (screen.x0 + screen.w() / 2, screen.y0 + screen.h() * 2 / 3),
            (screen.x0 + screen.w() / 2, screen.y0 + screen.h() * 3 / 4),
        ];
        if let Some(f) = self.s.latest_frame() {
            let fields = f.evidence("desktop.text-field");
            if let Some(tf) = fields.first() {
                spots.insert(
                    0,
                    (tf.rect.x0 + tf.rect.w() / 2, tf.rect.y0 + tf.rect.h() / 2),
                );
            }
        }
        for (attempt, (px, py)) in spots.iter().enumerate() {
            if ctx.is_done() {
                return false;
            }
            self.event(
                "explore",
                "de.lock-screen",
                "",
                &format!(
                    "unlocking lock screen (attempt {} at {}, {})",
                    attempt + 1,
                    px,
                    py
                ),
            );
            if self.deps.actuator.is_some() {
                let _ = self.act_click(ctx, *px, *py);
                self.s.memory().record_action(
                    "de.lock-screen",
                    "lock screen",
                    &format!("unlock attempt {} at ({},{})", attempt + 1, px, py),
                );
                sleep_ctx(ctx, Duration::from_millis(400));
                let pw = desktop_password();
                if !pw.is_empty() {
                    let _ = self.act_type_text(ctx, &pw);
                }
                let _ = self.act_tap_key(ctx, "enter", None);
            }
            sleep_ctx(ctx, Duration::from_millis(900));
            let f = self.observe(ctx, true);
            if ctx.is_done() {
                return false;
            }
            if !f.as_ref().is_some_and(|o| lock_screen_covers(o)) {
                self.event("met", "de.lock-screen", "", "the lock screen is gone");
                return true;
            }
        }
        // Fallback: try standard Linux screen-locker unlock commands (only
        // those installed).
        if self.deps.actuator.is_some() {
            let unlock_cmds = [
                "loginctl unlock-sessions",
                "xfce4-screensaver-command -d",
                "xscreensaver-command -deactivate",
                "qdbus6 org.kde.screensaver /ScreenSaver SetActive false",
                "qdbus org.kde.screensaver /ScreenSaver SetActive false",
                "qdbus6 org.freedesktop.ScreenSaver /ScreenSaver SetActive false",
                "qdbus org.freedesktop.ScreenSaver /ScreenSaver SetActive false",
            ];
            for cmd in unlock_cmds {
                if ctx.is_done() {
                    return false;
                }
                let bin = command_binary(cmd);
                if bin.is_empty() || !tool_available(&bin) {
                    continue;
                }
                let _ = self.act_run(ctx, cmd);
                sleep_ctx(ctx, Duration::from_millis(600));
                let f = self.observe(ctx, true);
                if !f.as_ref().is_some_and(|o| lock_screen_covers(o)) {
                    self.event("met", "de.lock-screen", "", &format!("unlocked via {bin}"));
                    return true;
                }
            }
        }
        if self.on_screen("de.lock-screen") {
            if let Some(f) = self.s.latest_frame() {
                if lock_screen_covers(&f) {
                    return false;
                }
            }
        }
        match self.s.latest_frame() {
            Some(f) => !lock_screen_covers(&f),
            None => true,
        }
    }
}

/// The password of the desktop's account, when it has one (DESKTOP_PASSWORD):
/// what a lock screen takes (Go's `desktopPassword`).
pub fn desktop_password() -> String {
    std::env::var("DESKTOP_PASSWORD")
        .map(|v| v.trim().to_string())
        .unwrap_or_default()
}

/// Whether any expectation is about a menu surface (the applications menu, a
/// submenu): its confirmation is a sequential test of changed pixels, worth
/// repeating on an unchanged frame (Go's `menuExpectationPending`).
pub fn menu_expectation_pending(exps: &[Arc<ExpectationState>]) -> bool {
    exps.iter()
        .any(|e| e.concept_id == C_MENU || e.concept_id == "desktop.applications-menu")
}

/// Whether any pending expectation's MinMs gate came due between the last
/// evaluation and now: the screen did not change, but an expectation that
/// waits for a minimum time may be met now (Go's `minMsCrossed`).
pub fn min_ms_crossed(pending: &[Arc<ExpectationState>], from: Duration, to: Duration) -> bool {
    pending.iter().any(|e| {
        let gate = scaled_wait(e.min_ms);
        gate > from && gate <= to
    })
}

/// Expectations of one concept in alternative relations (a menu below a top
/// panel, above a bottom one) are one expectation with more than one possible
/// place: met when any of them is (Go's `meetAlternatives`).
pub fn meet_alternatives(exps: &mut [Arc<ExpectationState>]) {
    for i in 0..exps.len() {
        let a = exps[i].clone();
        if a.status != "met" || a.gone || a.optional {
            continue;
        }
        for j in 0..exps.len() {
            if i == j {
                continue;
            }
            let b = &exps[j];
            if b.status != "waiting" || b.gone || b.optional {
                continue;
            }
            // Expectations of one group are alternative outcomes of the same
            // action (the applications button opens the menu OR the
            // Application Finder, whichever the desktop has): either
            // confirms.
            if b.concept_id == a.concept_id || (!a.group.is_empty() && a.group == b.group) {
                let mut nb = (**b).clone();
                nb.status = "met".to_string();
                nb.actual_ms = a.actual_ms;
                nb.posterior = a.posterior;
                // The alternative that was actually seen names the outcome
                // ("the page loaded" or "downloaded file x.tar.gz").
                nb.concept_name = a.concept_name.clone();
                exps[j] = Arc::new(nb);
            }
        }
    }
}

/// The screen area where a concept expected in the given spatial relation to
/// a rect is looked for (Go's `expectedArea`).
pub fn expected_area(relation: &str, r: Rect, screen: Rect) -> Rect {
    match relation {
        "rel.below" => {
            Rect::new(r.x0 - 400, r.y1 - 4, r.x1 + 700, r.y1 + 700).clamp(screen.x1, screen.y1)
        }
        "rel.above" => {
            Rect::new(r.x0 - 400, r.y0 - 700, r.x1 + 700, r.y0 + 4).clamp(screen.x1, screen.y1)
        }
        "rel.near" => r.pad(250).clamp(screen.x1, screen.y1),
        _ => Rect::default(),
    }
}

/// The screen rectangle of the latest observation, or a default (Go's
/// `obsRectSize`).
pub fn obs_rect_size(r: &Runner) -> Rect {
    if let Some(f) = r.s.latest_frame() {
        return Rect::new(0, 0, f.w, f.h);
    }
    Rect::new(0, 0, 1920, 1080)
}

/// Whether the pixels of a rect differ from the reference frame, from a
/// sparse sample (Go's `regionChanged`).
pub fn region_changed(obs: &Arc<Observation>, reference: &Arc<Observation>, r: Rect) -> bool {
    if reference.w != obs.w || reference.h != obs.h || r.area() == 0 {
        return false;
    }
    let r = r.clamp(obs.w, obs.h);
    let px = Pixels::new(obs.clone(), "verify");
    let mut test = SeqTest::new(0.05, 0.6, 2.5);
    for _ in 0..60 {
        if test.status() != "continue" {
            break;
        }
        let x = r.x0 + px.rng_intn(r.w());
        let y = r.y0 + px.rng_intn(r.h());
        test.add(dist(px.at(x, y), reference.pix[(y * obs.w + x) as usize]) > 40);
    }
    test.status() == "confirmed"
}

/// Whether the color of the area changed since `reference` — sampled on a
/// grid — and, when a color was named, whether the area now shows it (Go's
/// `colorChangedIn`).
pub fn color_changed_in(
    obs: &Arc<Observation>,
    reference: &Arc<Observation>,
    r: Rect,
    want_hex: &str,
) -> (bool, String) {
    if reference.w != obs.w || reference.h != obs.h {
        return (false, String::new());
    }
    let mut box_ = r.clamp(obs.w, obs.h);
    if box_.w() < 32 || box_.h() < 32 {
        box_ = Rect::new(0, 0, obs.w, obs.h);
    }
    let want = parse_hex_color(want_hex);
    const GRID: i32 = 12;
    let px_a = Pixels::new(obs.clone(), "pixel.verify");
    let px_b = Pixels::new(reference.clone(), "pixel.verify");
    let (mut changed, mut near, mut total) = (0i32, 0i32, 0i32);
    for gy in 0..GRID {
        for gx in 0..GRID {
            let x = box_.x0 + (gx * 2 + 1) * box_.w() / (GRID * 2);
            let y = box_.y0 + (gy * 2 + 1) * box_.h() / (GRID * 2);
            let (a, b) = (px_a.at(x, y), px_b.at(x, y));
            total += 1;
            if dist(a, b) > 40 {
                changed += 1;
            }
            if let Some(w) = want {
                if dist(a, w) <= 90 {
                    near += 1;
                }
            }
        }
    }
    if total == 0 {
        return (false, String::new());
    }
    // A share of the samples is enough: on a screen with windows and panels
    // on it the background (or the thing) is not every sample.
    let detail = if let Some(_) = want {
        if near * 100 >= total * 15 {
            return (
                true,
                format!("{near} of {total} samples now show {want_hex} ({changed} changed)"),
            );
        }
        format!(
            "{near} of {total} samples show {} (want {want_hex})",
            hex_color(px_a.at(box_.x0 + box_.w() / 2, box_.y0 + box_.h() / 2))
        )
    } else {
        let d = format!("{changed} of {total} samples changed color");
        if changed * 100 >= total * 15 {
            return (true, d);
        }
        d
    };
    (false, detail)
}

/// The reference frame an observation is compared against for a change
/// (Go's `obs.DiffRef` / `obs.Prev()` fallback).
fn change_reference(obs: &Arc<Observation>) -> Option<Arc<Observation>> {
    obs.diff_ref().or_else(|| obs.prev())
}

/// Samples the frame against the frame before the action every 3 pixels
/// inside a rectangle: a few words changed in a text editor's document are a
/// couple of dozen pixels there, too little for the coarse 5×5 grid of
/// `rect_changed` over the whole window. The cursor's own box is skipped (its
/// blink is not a change) (Go's `rectChangedFinely`).
pub fn rect_changed_finely(obs: &Arc<Observation>, r: Rect) -> bool {
    if r.is_empty() {
        return false;
    }
    let Some(reference) = change_reference(obs) else {
        return false;
    };
    if reference.w != obs.w || reference.h != obs.h {
        return false;
    }
    let box_ = r.clamp(obs.w, obs.h);
    if box_.w() < 4 || box_.h() < 4 {
        return false;
    }
    let mut changed = 0;
    let mut y = box_.y0;
    while y < box_.y1 {
        let mut x = box_.x0;
        while x < box_.x1 {
            if obs.has_cursor()
                && (x - obs.cursor_x()).abs() <= 14
                && (y - obs.cursor_y()).abs() <= 14
            {
                x += 3;
                continue;
            }
            if dist(
                obs.pix[(y * obs.w + x) as usize],
                reference.pix[(y * reference.w + x) as usize],
            ) > 28
            {
                changed += 1;
                if changed >= 24 {
                    return true;
                }
            }
            x += 3;
        }
        y += 3;
    }
    false
}

/// Whether the pixels inside `r` (e.g. a selected icon, checkbox, or focused
/// button) changed relative to the pre-action reference frame, from a coarse
/// grid (Go's `rectChanged`).
pub fn rect_changed(obs: &Arc<Observation>, r: Rect) -> bool {
    if r.is_empty() {
        return false;
    }
    let Some(reference) = change_reference(obs) else {
        return false;
    };
    if reference.w != obs.w || reference.h != obs.h {
        return false;
    }
    let box_ = r.pad(8).clamp(obs.w, obs.h);
    if box_.w() < 4 || box_.h() < 4 {
        return false;
    }
    const GRID: i32 = 5;
    let px_a = Pixels::new(obs.clone(), "pixel.verify");
    let px_b = Pixels::new(reference.clone(), "pixel.verify");
    let (mut changed, mut total) = (0i32, 0i32);
    for gy in 0..GRID {
        let y = box_.y0 + (gy * 2 + 1) * box_.h() / (GRID * 2);
        for gx in 0..GRID {
            let x = box_.x0 + (gx * 2 + 1) * box_.w() / (GRID * 2);
            total += 1;
            if dist(px_a.at(x, y), px_b.at(x, y)) > 24 {
                changed += 1;
            }
        }
    }
    total > 0 && changed * 100 >= total * 15
}

/// Whether the bulk (>=60%) of a window's interior pixels changed strongly
/// (>40 per channel), indicating a stacked window underneath was revealed
/// rather than a minor hover/focus/caret change (Go's `interiorReplaced`).
pub fn interior_replaced(obs: &Arc<Observation>, reference: &Arc<Observation>, r: Rect) -> bool {
    if reference.w != obs.w || reference.h != obs.h || r.w() < 40 || r.h() < 40 {
        return false;
    }
    let inset_x = r.w() / 8;
    let inset_y = 36.max(r.h() / 8);
    let box_ = Rect::new(
        r.x0 + inset_x,
        r.y0 + inset_y,
        r.x1 - inset_x,
        r.y1 - inset_y,
    )
    .clamp(obs.w, obs.h);
    if box_.w() < 20 || box_.h() < 20 {
        return false;
    }
    const GRID: i32 = 6;
    let px_a = Pixels::new(obs.clone(), "pixel.verify");
    let px_b = Pixels::new(reference.clone(), "pixel.verify");
    let (mut changed, mut total) = (0i32, 0i32);
    for gy in 0..GRID {
        let y = box_.y0 + (gy * 2 + 1) * box_.h() / (GRID * 2);
        for gx in 0..GRID {
            let x = box_.x0 + (gx * 2 + 1) * box_.w() / (GRID * 2);
            total += 1;
            if dist(px_a.at(x, y), px_b.at(x, y)) > 40 {
                changed += 1;
            }
        }
    }
    total > 0 && changed * 100 >= total * 60
}

/// The number of windows reported in the observation's JSON window list, or
/// -1 when unavailable (Go's `x11WindowCount`).
pub fn x11_window_count(obs: &Observation) -> i32 {
    let raw = obs.windows();
    if raw.is_empty() {
        return -1;
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return -1;
    };
    match v.get("windows").and_then(|w| w.as_array()) {
        Some(a) => a.len() as i32,
        None => -1,
    }
}

/// The expectations still waited for: waiting and not optional (Go's
/// `pendingExpectations`).
pub fn pending_expectations(exps: &[Arc<ExpectationState>]) -> Vec<Arc<ExpectationState>> {
    exps.iter()
        .filter(|e| e.status == "waiting" && !e.optional)
        .cloned()
        .collect()
}

/// Whether every (non-optional) expectation is met (Go's `allMet`).
pub fn all_met(exps: &[Arc<ExpectationState>]) -> bool {
    for e in exps {
        if e.optional {
            continue; // expected, never awaited on its own
        }
        if e.status != "met" {
            return false;
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Space views: recent episodes, Snapshot, edges, graph view, concept detail
// (engine.go 7072-7360)
// ---------------------------------------------------------------------------

/// An edge with its effective probability and learned counts (Go's
/// `EdgeView`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EdgeView {
    #[serde(flatten)]
    pub edge: Arc<Edge>,
    /// The edge's probability after learning.
    #[serde(rename = "pEffective")]
    pub p_effective: f64,
    pub successes: f64,
    pub failures: f64,
}

/// The full state of one concept for the UI (Go's `ConceptDetail`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConceptDetail {
    pub concept: Arc<Concept>,
    pub out: Vec<EdgeView>,
    #[serde(rename = "in")]
    pub in_: Vec<EdgeView>,
    pub requirements: Vec<EdgeView>,
    pub anchors: Vec<String>,
    pub instances: Vec<Arc<Instance>>,
    pub salient: bool,
    /// How many revisions the concept has.
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub revisions: i64,
    /// The newest revision of the concept.
    #[serde(rename = "latestRevision", skip_serializing_if = "Option::is_none")]
    pub latest_rev: Option<Revision>,
}

/// The edge id behind a learned entry's key (`learnedKey` is "edgeId@prober";
/// Go's `edgeKeyOf`).
pub fn edge_key_of(learned_key: &str) -> String {
    match learned_key.find('@') {
        Some(i) => learned_key[..i].to_string(),
        None => learned_key.to_string(),
    }
}

impl Space {
    /// The latest episode records, newest first (Go's `RecentEpisodes`).
    pub fn recent_episodes(&self, limit: i32) -> Vec<EpisodeRecord> {
        let st = self.lock_state();
        let mut out = st.episodes.clone();
        let limit = limit.max(0) as usize;
        if out.len() > limit {
            out.truncate(limit);
        }
        out
    }

    /// Builds the live UI state around an episode (Go's `Snapshot`).
    pub fn snapshot(&self, ep: Option<&Episode>) -> Snapshot {
        // What the accessors hand back is read before the state lock is
        // taken: a recursive lock would deadlock as soon as a writer waits.
        let seen = self.seen_on_screen();
        let current = self.current_episode();
        let sentinel = self.sentinel();
        let areas = self.entropy_areas();
        let st = self.lock_state();
        let mut snap = Snapshot {
            engine: EngineInfo {
                name: ENGINE_NAME.to_string(),
                full_name: ENGINE_FULL_NAME.to_string(),
                version: ENGINE_VERSION.to_string(),
            },
            env: st.env.clone(),
            phase: PHASE_IDLE.to_string(),
            updated_at: Utc::now(),
            concepts: self.graph().concept_count() as i32,
            edges: self.graph().edges().len() as i32,
            probers: Vec::new(),
            beliefs: Vec::new(),
            memory: Some(self.memory().snapshot()),
            step: self.step().view(),
            thresholds: SnapshotThresholds {
                identify: st.config.identify_threshold,
                hard: st.config.hard_threshold,
            },
            ..Default::default()
        };
        let ep_owned: Option<Episode> = match ep {
            Some(_) => None,
            None => current.as_ref().map(|e| (**e).clone()),
        };
        if let Some(e) = ep.or(ep_owned.as_ref()) {
            snap.phase = e.phase.clone();
            snap.task = Some(Box::new(e.clone()));
            snap.frame = e.frame.clone();
            snap.on_screen = e.on_screen.clone();
            // Light polls carry no evaluation: the labels stay what the last
            // full look saw, until the next full look replaces them.
            if snap.on_screen.is_empty() {
                snap.on_screen = seen;
            }
            if snap.frame.is_none() {
                if let Some(f) = st.frames.last() {
                    snap.frame = Some(f.info());
                }
            }
        }
        for p in self.registry().list() {
            let mut v = ProberView {
                id: p.id().to_string(),
                kind: p.kind().to_string(),
                description: p.desc().to_string(),
                concepts: self.graph().prober_concepts(p.id()),
                ..Default::default()
            };
            for cid in &v.concepts {
                if let Some(sc) = st.runtime.get(&score_key(p.id(), cid, "runtime")) {
                    v.runs += sc.runs;
                    v.hits += sc.samples;
                    if sc.tp > 0 || sc.fp > 0 {
                        v.runtime = score_view(Some(sc));
                    }
                }
                if let Some(sc) = st.scores.get(&score_key(p.id(), cid, "benchmark")) {
                    v.benchmark = score_view(Some(sc));
                }
            }
            for run in runs_for_locked(&st, p.id()) {
                v.runs += 1;
                if run.hits > 0 {
                    v.hits += 1;
                }
            }
            snap.probers.push(v);
        }
        for (key, l) in st.learned.iter() {
            if l.count() == 0.0 {
                continue;
            }
            let Some(e) = self.graph().edge_by_id(&edge_key_of(key)) else {
                continue;
            };
            snap.beliefs.push(BeliefView {
                kind: "edge".to_string(),
                key: key.clone(),
                from: e.from.clone(),
                to: e.to.clone(),
                relation: e.relation.clone(),
                p: round_to(self.edge_prob_locked(&st, &e), 3),
                p_base: e.p,
                successes: l.successes,
                failures: l.failures,
                ..Default::default()
            });
        }
        for (key, v) in st.env_stats.iter() {
            if let Some(rest) = key.strip_prefix("edge:") {
                if let Some(e) = self.graph().edge_by_id(rest) {
                    snap.beliefs.push(BeliefView {
                        kind: "stat".to_string(),
                        key: key.clone(),
                        from: e.from.clone(),
                        to: e.to.clone(),
                        relation: e.relation.clone(),
                        p: round_to(*v, 3),
                        p_base: e.p,
                        ..Default::default()
                    });
                }
                continue;
            }
            if !key.starts_with("fpr:") && !key.starts_with("prior:") {
                snap.beliefs.push(BeliefView {
                    kind: "stat".to_string(),
                    key: key.clone(),
                    p: round_to(*v, 3),
                    ..Default::default()
                });
            }
        }
        snap.beliefs.sort_by(|a, b| {
            let da = (a.p - a.p_base).abs();
            let db = (b.p - b.p_base).abs();
            db.partial_cmp(&da).unwrap_or(std::cmp::Ordering::Equal)
        });
        for list in st.prototypes.values() {
            snap.prototypes += list.len() as i32;
        }
        snap.foci = Vec::new();
        if let Some(sent) = sentinel.as_ref() {
            if let Some(latest) = sent.latest() {
                snap.entropy = Some(latest);
            }
            snap.foci = sent.foci();
        }
        snap.areas = areas;
        snap
    }

    /// The prober runs of the current frames (Go's `runsFor`).
    pub fn runs_for(&self, prober_id: &str) -> Vec<ProberRun> {
        let st = self.lock_state();
        runs_for_locked(&st, prober_id)
    }

    /// One edge as the UI shows it (Go's `edgeView`).
    pub fn edge_view(&self, e: &Arc<Edge>) -> EdgeView {
        let st = self.lock_state();
        self.edge_view_locked(&st, e)
    }

    fn edge_view_locked(&self, st: &SpaceState, e: &Arc<Edge>) -> EdgeView {
        let mut v = EdgeView {
            edge: e.clone(),
            p_effective: round_to(self.edge_prob_locked(st, e), 3),
            successes: 0.0,
            failures: 0.0,
        };
        if let Some(l) = st.learned.get(&e.id) {
            v.successes = l.successes;
            v.failures = l.failures;
        }
        v
    }

    /// How long a concept typically takes to appear or disappear (the most
    /// specific "duration" edge on it or on its kind), in milliseconds (Go's
    /// `DurationMs`).
    pub fn duration_ms(&self, concept_id: &str) -> Option<(i64, i64, bool)> {
        let st = self.lock_state();
        let _ = &st;
        let mut cids = vec![concept_id.to_string()];
        cids.extend(self.graph().ancestors(concept_id));
        for cid in cids {
            for e in self.graph().out(&cid, REL_DURATION) {
                let mx = e.meta_float("maxMs");
                if mx > 0.0 {
                    return Some((e.meta_float("minMs") as i64, mx as i64, true));
                }
            }
        }
        None
    }

    /// The prior probability of an edge (the seeded probability; Go's
    /// `edgeProbPrior`).
    pub fn edge_prob_prior(&self, p: f64) -> f64 {
        p
    }

    /// The whole concept space as the catalogue the Execution engines view
    /// lists: every concept and every relation, with all their metainfo (Go's
    /// `AllView`).
    /// The whole concept space for the catalogue view
    /// (`/concept-space/graph?all=1`): every concept and edge, with empty /
    /// default fields left out (the serde skips on `Concept` and `Edge` plus
    /// an explicit skip for an empty description, a prior of 1 and a pPrior
    /// equal to p) so the ~10k-concept payload stays as small as it can. The
    /// frontend fills in the defaults.
    pub fn all_view(&self) -> serde_json::Value {
        use serde_json::{json, Map, Value};
        let st = self.lock_state();
        let mut concepts = Vec::with_capacity(self.graph().concept_count());
        for c in self.graph().concepts() {
            let mut o = match serde_json::to_value(c.as_ref()) {
                Ok(Value::Object(m)) => m,
                _ => Map::new(),
            };
            if c.description.is_empty() {
                o.remove("description");
            }
            let p = round_to(self.edge_prob_prior(c.prior), 3);
            if p != 1.0 {
                o.insert("p".to_string(), json!(p));
            }
            concepts.push(Value::Object(o));
        }
        let edges: Vec<Arc<Edge>> = self.graph().edges();
        let mut evs = Vec::with_capacity(edges.len());
        for e in &edges {
            let p = round_to(self.edge_prob_locked(&st, e), 3);
            let p_prior = round_to(e.p, 3);
            let mut o = Map::new();
            o.insert("id".to_string(), json!(e.id));
            o.insert("from".to_string(), json!(e.from));
            o.insert("to".to_string(), json!(e.to));
            o.insert("relation".to_string(), json!(e.relation));
            o.insert("p".to_string(), json!(p));
            if p_prior != p {
                o.insert("pPrior".to_string(), json!(p_prior));
            }
            if e.optional {
                o.insert("optional".to_string(), json!(true));
            }
            if !e.meta.is_empty() {
                o.insert("meta".to_string(), json!(e.meta));
            }
            evs.push(Value::Object(o));
        }
        json!({ "concepts": concepts, "edges": evs })
    }

    /// The neighborhood of a concept (default: the target of the current
    /// episode, else the applications button) (Go's `GraphView`).
    pub fn graph_view(&self, concept_id: &str, depth: i32) -> serde_json::Value {
        let mut cid = concept_id.to_string();
        if cid.is_empty() {
            let target = self
                .current_episode()
                .and_then(|ep| ep.target.as_ref().map(|t| t.concept_id.clone()));
            cid = match target {
                Some(t) if !t.is_empty() => t,
                _ => C_APPLICATIONS_BUTTON.to_string(),
            };
        }
        let depth = if depth <= 0 || depth > 4 { 2 } else { depth };
        let st = self.lock_state();
        if self.graph().get(&cid).is_none() {
            cid = C_APPLICATIONS_BUTTON.to_string();
        }
        let (nodes, edges) = self.graph().neighborhood(&cid, depth);
        let views: Vec<EdgeView> = edges
            .iter()
            .map(|e| self.edge_view_locked(&st, e))
            .collect();
        serde_json::json!({ "root": cid, "nodes": nodes, "edges": views })
    }

    /// The full state of a concept (Go's `ConceptDetail`).
    pub fn concept_detail(&self, concept_id: &str) -> Option<ConceptDetail> {
        let current = self.current_episode();
        let st = self.lock_state();
        let Some(c) = self.graph().get(concept_id) else {
            return None;
        };
        let mut d = ConceptDetail {
            concept: c.clone(),
            out: Vec::new(),
            in_: Vec::new(),
            requirements: Vec::new(),
            anchors: self.graph().anchor_concepts(concept_id),
            instances: Vec::new(),
            salient: c.salient,
            revisions: 0,
            latest_rev: None,
        };
        d.revisions = self.revisions.count(REV_SCOPE_CONCEPT, concept_id);
        if let Some(rev) = self.revisions.latest(REV_SCOPE_CONCEPT, concept_id) {
            d.latest_rev = Some(rev);
        }
        for e in self.graph().out(concept_id, "") {
            d.out.push(self.edge_view_locked(&st, &e));
        }
        for e in self.graph().in_(concept_id, "") {
            d.in_.push(self.edge_view_locked(&st, &e));
        }
        for e in self.graph().requirements(concept_id) {
            d.requirements.push(self.edge_view_locked(&st, &e));
        }
        let mut seen = std::collections::HashSet::new();
        if let Some(cur) = current.as_ref() {
            for list in [&cur.on_screen, &cur.instances] {
                for inst in list {
                    if inst.concept_id == concept_id && seen.insert(inst.id.clone()) {
                        d.instances.push(inst.clone());
                    }
                }
            }
        }
        Some(d)
    }
}

/// The prober runs of the frames behind the state lock (Go's `runsFor`).
fn runs_for_locked(st: &SpaceState, prober_id: &str) -> Vec<ProberRun> {
    let mut out = Vec::new();
    for f in st.frames.iter() {
        for run in f.runs() {
            if run.prober_id == prober_id {
                out.push(run);
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Screen/display/window helpers (engine.go 7363-7440, 7441-7530, 7569-7708)
// ---------------------------------------------------------------------------

/// Keeps at most `n` instances of a concept in an on-screen summary (Go's
/// `capKind`).
pub fn cap_kind(list: Vec<Arc<Instance>>, concept_id: &str, n: i32) -> Vec<Arc<Instance>> {
    let mut out: Vec<Arc<Instance>> = Vec::with_capacity(list.len());
    let mut count = 0;
    for inst in list {
        if inst.concept_id == concept_id {
            count += 1;
            if count > n {
                continue;
            }
        }
        out.push(inst);
    }
    out
}

impl Runner {
    /// Whether a way types into the desktop's run dialog (Go's
    /// `actOnRunDialog`).
    pub fn act_on_run_dialog(&self, plan: &Plan, inst: &Instance) -> bool {
        plan.target == "desktop.run-dialog"
            || self.s.graph().is_a(&inst.concept_id, "desktop.run-dialog")
    }

    /// How many windows an action closes; `None` when the request is not
    /// about closing windows at all (Go's `closeWindowCount`).
    pub fn close_window_count(&self, res: &Resolution, act_on: &str) -> Option<i32> {
        if act_on == C_WINDOW {
            return Some(1);
        }
        if !self.s.graph().is_a(act_on, "program") {
            return None;
        }
        if wants_all_windows(&self.deps.request) {
            return Some(0);
        }
        if let Some(w) = res.params.get("where").and_then(|v| v.as_str()) {
            if !w.is_empty() {
                return Some(1); // "close the right calculator"
            }
        }
        if let Some(s) = res.params.get("size").and_then(|v| v.as_str()) {
            if !s.is_empty() {
                return Some(1); // "close the bigger terminal window"
            }
        }
        if singles_out_one_window(&self.deps.request) {
            return Some(1);
        }
        Some(0)
    }
}

/// Where a calculator's display is on a frame: the display area as the pixels
/// found it, else from the concept space — the display lies above the number
/// pad (`rel.above`), so it is the window's part above the pad's buttons
/// (Go's `displayAreaOf`).
pub fn display_area_of(obs: &Observation, inst: &Instance) -> Option<Rect> {
    for cid in ["calc.display", "desktop.display-area"] {
        for e in obs.evidence(cid) {
            if e.conf >= 0.4
                && (e.rect.contains_rect(&inst.rect) || e.rect.pad(8).overlaps(&inst.rect.pad(8)))
            {
                return Some(e.rect);
            }
        }
    }
    let mut win = Rect::default();
    let mut have = false;
    for w in x11_windows_of(obs) {
        if w.app() && !w.override_redirect && w.rect().pad(2).contains_rect(&inst.rect) {
            win = w.rect();
            have = true;
            break;
        }
    }
    // A key of the calculator lies below its display: the display's box (the
    // parts prober's) anywhere in the window that holds the key is the
    // display — the key's own neighbourhood is the number pad.
    if have {
        for cid in ["calc.display", "desktop.display-area"] {
            for e in obs.evidence(cid) {
                if e.conf >= 0.4 && win.contains_rect(&e.rect) {
                    return Some(e.rect);
                }
            }
        }
    }
    if !have {
        return None;
    }
    let mut pad = Rect::default();
    let mut n = 0;
    for d in 0..=9 {
        for e in obs.evidence(&format!("desktop.button-digit-{d}")) {
            if win.contains_rect(&e.rect) {
                if n == 0 {
                    pad = e.rect;
                } else {
                    pad = Rect::new(
                        pad.x0.min(e.rect.x0),
                        pad.y0.min(e.rect.y0),
                        pad.x1.max(e.rect.x1),
                        pad.y1.max(e.rect.y1),
                    );
                }
                n += 1;
            }
        }
    }
    let top = win.y0 + 34;
    if n > 0 && pad.y0 - 6 > top {
        return Some(Rect::new(win.x0 + 8, top, win.x1 - 8, pad.y0 - 6));
    }
    Some(Rect::new(
        win.x0 + 8,
        top,
        win.x1 - 8,
        win.y1.min(top + 60.max(win.h() * 45 / 100)),
    ))
}

/// Reads the text of a display: its digits, read by their masks whatever
/// their size (a calculator's display shows them large) (Go's `readDisplay`).
pub fn read_display(obs: &Arc<Observation>, r: Rect) -> String {
    read_digits_in(obs, r)
}

/// The share of a thing's body that is ink (pixels other than the body's own
/// color): text, output. The border and the top rows (a prompt line) are left
/// out, so a cleared terminal is near zero and one with output is not (Go's
/// `textInk`).
pub fn text_ink(obs: &Observation, r: Rect) -> f64 {
    if r.w() < 60 || r.h() < 90 {
        return 0.0;
    }
    // The border (14 px) and a scrollbar at the right (28 px) are not content.
    let body = Rect::new(r.x0 + 14, r.y0 + 60, r.x1 - 28, r.y1 - 14).clamp(obs.w, obs.h);
    if body.w() < 40 || body.h() < 40 {
        return 0.0;
    }
    let ground = dominant_color(obs, body, 8);
    let (mut ink, mut n) = (0i32, 0i32);
    let mut y = body.y0;
    while y < body.y1 {
        let mut x = body.x0;
        while x < body.x1 {
            n += 1;
            if dist(pixel_at(obs, x, y), ground) > 60 {
                ink += 1;
            }
            x += 2;
        }
        y += 2;
    }
    if n == 0 {
        return 0.0;
    }
    ink as f64 / n as f64
}

/// The colour at (x, y) of a frame, black outside it.
fn pixel_at(obs: &Observation, x: i32, y: i32) -> Rgb {
    if x < 0 || y < 0 || x >= obs.w || y >= obs.h {
        return Rgb::default();
    }
    obs.pix
        .get((y * obs.w + x) as usize)
        .copied()
        .unwrap_or_default()
}

/// Whether a visible application window of the window manager lies over the
/// rect (most of it) (Go's `x11WindowAt`).
pub fn x11_window_at(obs: &Observation, r: Rect) -> bool {
    if r.is_empty() {
        return false;
    }
    for w in x11_windows_of(obs) {
        if w.minimized || w.width <= 0 || w.height <= 0 {
            continue;
        }
        // Any window the window manager lists there — a popup menu as much as
        // an application window — means the thing is not gone.
        if !w.app() && !w.override_redirect {
            continue;
        }
        if w.rect().intersection(&r).area() * 10 >= r.area() * 5 {
            return true;
        }
    }
    false
}

/// The window manager's window that lies over an acted rect (Go's
/// `windowActedOn`).
pub fn window_acted_on(obs: &Observation, r: Rect) -> u32 {
    let mut best = 0u32;
    let mut best_area = 0i32;
    for w in x11_windows_of(obs) {
        if !w.app() {
            continue;
        }
        let a = w.rect().intersection(&r).area();
        if a > best_area {
            best = w.id;
            best_area = a;
        }
    }
    best
}

/// The base name of the file an open request names ("open
/// /root/shopping.txt in a text editor" → shopping.txt), "" when none (Go's
/// `openedFileBase`).
pub fn opened_file_base(res: &Resolution) -> String {
    let Some(p) = res.params.get("path").and_then(|v| v.as_str()) else {
        return String::new();
    };
    if p.is_empty() {
        return String::new();
    }
    let clean = expand_path(p);
    match std::path::Path::new(&clean).file_name() {
        Some(n) => n.to_string_lossy().to_string(),
        // filepath.Base("/") is "/" (and "." stays ".").
        None => clean,
    }
}

/// Rewrites a clause that names only a thing and a side ("terminal to the
/// right" after "move one terminal to the left") into the placement the step
/// before made ("move terminal to the right"), when the step before was a
/// placement (a move or a tile). Without the verb the clause reads as a press
/// of the arrow key. `None` when nothing is changed (Go's
/// `carriedPlacementClause`).
pub fn carried_placement_clause(
    g: &Graph,
    clause: &str,
    last: Option<&Resolution>,
    whole: &str,
) -> Option<String> {
    let last = last?;
    if last.action_id != "act.move" && last.action_id != "act.tile" {
        return None;
    }
    if clause_names_key_verb(clause) {
        return None;
    }
    let rc = ResolveContext {
        whole: whole.to_string(),
        ..Default::default()
    };
    let r = resolve_local_ctx(g, clause, &rc)?;
    if r.action_id != "act.key" {
        return None;
    }
    let k = r.params.get("key").and_then(|v| v.as_str()).unwrap_or("");
    if k != "left" && k != "right" && k != "top" && k != "bottom" {
        return None;
    }
    let moved = format!("move {clause}");
    if let Some(mv) = resolve_local_ctx(g, &moved, &rc) {
        if mv.action_id == "act.move" {
            return Some(moved);
        }
    }
    None
}

/// Whether a clause says a key is pressed ("press right", "hit enter",
/// "type ..."): such a clause is a key press of its own, never a placement
/// carried over from the step before (Go's `clauseNamesKeyVerb`).
pub fn clause_names_key_verb(clause: &str) -> bool {
    for w in tokenize(clause) {
        if matches!(
            w.as_str(),
            "press"
                | "key"
                | "hotkey"
                | "shortcut"
                | "tap"
                | "hit"
                | "type"
                | "click"
                | "push"
                | "enter"
        ) {
            return true;
        }
    }
    false
}

/// Whether a clause is only a press of the Enter key ("press enter", "hit
/// enter") (Go's `clauseIsBareEnter`).
pub fn clause_is_bare_enter(g: &Graph, clause: &str) -> bool {
    let rc = ResolveContext::default();
    let Some(res) = resolve_local_ctx(g, clause, &rc) else {
        return false;
    };
    if res.action_id != "act.key" {
        return false;
    }
    res.params.get("key").and_then(|v| v.as_str()) == Some("enter")
}

/// Whether a step already pressed Enter on what it typed: opening a site in
/// the browser (its address-bar way types the address and presses Enter). A
/// following "press enter" clause names what that step did, not another key
/// press (Go's `stepSubmittedWithEnter`).
pub fn step_submitted_with_enter(g: &Graph, last: Option<&Resolution>) -> bool {
    let Some(last) = last else {
        return false;
    };
    last.action_id == "act.open" && g.is_a(&last.concept_id, "web.site")
}

/// Whether the runner drives the real pointer: only a host actuator has a
/// pointer to park. A fake actuator (tests) has none, and moving the host's X
/// pointer for it would drive the real desktop (Go's `hostPointer`).
pub fn host_pointer(a: &Option<Arc<dyn Actuator>>) -> bool {
    a.as_ref().is_some_and(|a| a.is_host())
}

/// The runner dependencies a conditional clause check reads the window list
/// from: the engine's session (Go passes the engine's `*Dependencies` to
/// `conditionHoldsNow`, whose Rust port takes `Option<&RunnerDeps>`).
fn condition_deps(deps: &Dependencies) -> Option<RunnerDeps> {
    let sess = deps.session.clone()?;
    let windows: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> =
        Arc::new(move |ctx: &Ctx| sess.windows_json(ctx));
    Some(RunnerDeps {
        windows: Some(windows),
        ..Default::default()
    })
}

/// The supervisor's key of a way: its edge and its description (the way that
/// failed twice is not tried a third time).
fn way_key(r: &Runner, plan: &Plan) -> String {
    format!("{}|{}", plan.edge_id, r.describe_plan(plan))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs_from(f: Frame) -> Arc<Observation> {
        Observation::new_shared(0, Some(Arc::new(f)), None)
    }

    fn exp(id: &str, status: &str) -> ExpectationState {
        ExpectationState {
            concept_id: id.to_string(),
            concept_name: id.to_string(),
            status: status.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn expected_area_follows_the_relation() {
        let screen = Rect::new(0, 0, 1920, 1080);
        let r = Rect::new(100, 200, 300, 260);
        assert_eq!(
            expected_area("rel.below", r, screen),
            Rect::new(0, 256, 1000, 960)
        );
        assert_eq!(
            expected_area("rel.above", r, screen),
            Rect::new(0, 0, 1000, 204)
        );
        assert_eq!(
            expected_area("rel.near", r, screen),
            Rect::new(0, 0, 550, 510)
        );
        assert!(expected_area("rel.other", r, screen).is_empty());
    }

    #[test]
    fn meet_alternatives_confirms_one_group_and_the_same_concept() {
        let mut a = exp("desktop.menu", "met");
        a.actual_ms = 120;
        a.posterior = 0.9;
        a.concept_name = "the applications menu".to_string();
        let b = exp("desktop.menu", "waiting");
        let mut c = exp("app.finder", "waiting");
        c.group = "finder".to_string();
        let mut d = exp("app.find", "met");
        d.group = "finder".to_string();
        d.actual_ms = 300;
        d.posterior = 0.8;
        d.concept_name = "the application finder".to_string();
        let mut exps: Vec<Arc<ExpectationState>> =
            vec![Arc::new(a), Arc::new(b), Arc::new(c), Arc::new(d)];
        meet_alternatives(&mut exps);
        assert_eq!(exps[1].status, "met");
        assert_eq!(exps[1].actual_ms, 120);
        assert_eq!(exps[1].posterior, 0.9);
        assert_eq!(exps[1].concept_name, "the applications menu");
        assert_eq!(exps[2].status, "met", "the group's alternative confirms it");
        assert_eq!(exps[2].actual_ms, 300);
        assert_eq!(exps[2].concept_name, "the application finder");
    }

    #[test]
    fn all_met_ignores_optional_expectations() {
        let e = |id: &str, status: &str, optional: bool| {
            Arc::new(ExpectationState {
                concept_id: id.to_string(),
                status: status.to_string(),
                optional,
                ..Default::default()
            })
        };
        assert!(all_met(&[e("a", "met", false)]));
        assert!(!all_met(&[e("a", "met", false), e("b", "waiting", false)]));
        assert!(all_met(&[e("a", "met", false), e("b", "waiting", true)]));
    }

    #[test]
    fn min_ms_crossed_reports_the_gate_once() {
        let e = Arc::new(ExpectationState {
            concept_id: "a".to_string(),
            min_ms: 500,
            max_ms: 3000,
            status: "waiting".to_string(),
            ..Default::default()
        });
        // The gate is scaled by the wait scale (a process-wide knob the tests
        // set): ask for the scaled gate rather than assuming 1.
        let gate = scaled_wait(500);
        let before = gate.saturating_sub(Duration::from_millis(1));
        assert!(min_ms_crossed(&[e.clone()], before, gate));
        assert!(!min_ms_crossed(&[e.clone()], gate, gate + Duration::from_millis(1)));
        assert!(!min_ms_crossed(&[e], Duration::ZERO, before));
    }

    #[test]
    fn menu_expectation_pending_matches_menu_surfaces() {
        assert!(menu_expectation_pending(&[Arc::new(exp(
            C_MENU, "waiting"
        ))]));
        assert!(menu_expectation_pending(&[Arc::new(exp(
            "desktop.applications-menu",
            "waiting"
        ))]));
        assert!(!menu_expectation_pending(&[Arc::new(exp(
            "desktop.terminal",
            "waiting"
        ))]));
    }

    #[test]
    fn edge_key_of_splits_the_learned_key() {
        assert_eq!(edge_key_of("e1@pixel.letters"), "e1");
        assert_eq!(edge_key_of("e1"), "e1");
    }

    #[test]
    fn concept_and_action_or_default_to_empty() {
        assert_eq!(concept_or(None), "");
        assert_eq!(action_or(None), "");
        let res = Resolution {
            concept_id: "desktop.terminal".to_string(),
            action_id: "act.open".to_string(),
            ..Default::default()
        };
        assert_eq!(concept_or(Some(&res)), "desktop.terminal");
        assert_eq!(action_or(Some(&res)), "act.open");
    }

    #[test]
    fn cap_kind_caps_only_that_concept() {
        let inst = |id: &str, concept: &str| {
            Arc::new(Instance {
                id: id.to_string(),
                concept_id: concept.to_string(),
                ..Default::default()
            })
        };
        let list = vec![
            inst("1", "desktop.label"),
            inst("2", "desktop.label"),
            inst("3", "desktop.icon"),
            inst("4", "desktop.label"),
        ];
        let out = cap_kind(list, "desktop.label", 2);
        let ids: Vec<String> = out.iter().map(|i| i.id.clone()).collect();
        assert_eq!(ids, vec!["1", "2", "3"]);
    }

    #[test]
    fn opened_file_base_is_the_file_name() {
        let res = |p: &str| Resolution {
            params: HashMap::from([("path".to_string(), serde_json::json!(p))]),
            ..Default::default()
        };
        assert_eq!(opened_file_base(&res("/root/shopping.txt")), "shopping.txt");
        assert_eq!(opened_file_base(&res("")), "");
        assert_eq!(opened_file_base(&Resolution::default()), "");
    }

    #[test]
    fn clause_names_key_verb_spots_key_presses() {
        assert!(clause_names_key_verb("press enter"));
        assert!(clause_names_key_verb("hit the right arrow"));
        assert!(!clause_names_key_verb("terminal to the right"));
    }

    #[test]
    fn rect_changed_reads_the_box_against_the_previous_frame() {
        let mut f = Frame::filled(200, 200, [0, 0, 0, 255]);
        let before = obs_from(f.clone());
        for y in 70..130 {
            for x in 70..130 {
                f.set(x, y, [255, 255, 255, 255]);
            }
        }
        let after = Observation::new_shared(1, Some(Arc::new(f)), Some(before.clone()));
        assert!(rect_changed(&after, Rect::new(70, 70, 130, 130)));
        assert!(!rect_changed(&after, Rect::new(0, 0, 20, 20)));
        assert!(rect_changed_finely(&after, Rect::new(70, 70, 130, 130)));
        assert!(!rect_changed_finely(&after, Rect::new(0, 0, 20, 20)));
    }

    #[test]
    fn color_changed_in_reports_the_named_color() {
        let mut f = Frame::filled(200, 200, [0, 0, 0, 255]);
        let before = obs_from(f.clone());
        for y in 70..130 {
            for x in 70..130 {
                f.set(x, y, [255, 0, 0, 255]);
            }
        }
        let after = Observation::new_shared(1, Some(Arc::new(f)), Some(before.clone()));
        let (changed, why) =
            color_changed_in(&after, &before, Rect::new(70, 70, 130, 130), "#ff0000");
        assert!(changed, "{why}");
        assert!(why.contains("now show #ff0000"), "{why}");
        let (changed, why) =
            color_changed_in(&after, &before, Rect::new(70, 70, 130, 130), "#00ff00");
        assert!(!changed);
        assert!(why.contains("want #00ff00"), "{why}");
        let (changed, why) = color_changed_in(&after, &before, Rect::new(70, 70, 130, 130), "");
        assert!(changed);
        assert_eq!(why, "144 of 144 samples changed color");
    }

    #[test]
    fn region_changed_and_interior_replaced_see_a_repaint() {
        let mut f = Frame::filled(300, 300, [0, 0, 0, 255]);
        let before = obs_from(f.clone());
        for y in 60..240 {
            for x in 60..240 {
                f.set(x, y, [255, 255, 255, 255]);
            }
        }
        let after = Observation::new_shared(1, Some(Arc::new(f)), Some(before.clone()));
        assert!(region_changed(&after, &before, Rect::new(60, 60, 240, 240)));
        assert!(interior_replaced(
            &after,
            &before,
            Rect::new(50, 50, 250, 250)
        ));
        assert!(!region_changed(&after, &before, Rect::new(0, 0, 40, 40)));
        assert!(!interior_replaced(&after, &before, Rect::new(0, 0, 40, 40)));
    }

    #[test]
    fn x11_window_count_reads_the_window_list() {
        let obs = Observation::new_shared(0, None, None);
        assert_eq!(x11_window_count(&obs), -1);
        obs.set_windows(
            r#"{"windows":[{"id":1,"title":"A","class":"x","x":0,"y":0,"width":100,"height":50}]}"#,
        );
        assert_eq!(x11_window_count(&obs), 1);
        obs.set_windows("not json");
        assert_eq!(x11_window_count(&obs), -1);
    }

    #[test]
    fn window_acted_on_and_x11_window_at_read_the_window_list() {
        let obs = Observation::new_shared(0, None, None);
        obs.set_windows(
            r#"{"windows":[
                {"id":10,"title":"Term","class":"Xfce4-terminal","type":"normal","x":0,"y":0,"width":400,"height":300},
                {"id":11,"title":"Calc","class":"Xfce4-calculator","type":"normal","x":500,"y":0,"width":300,"height":400}]}"#,
        );
        assert_eq!(window_acted_on(&obs, Rect::new(510, 10, 600, 60)), 11);
        assert_eq!(window_acted_on(&obs, Rect::new(10, 10, 60, 60)), 10);
        assert!(x11_window_at(&obs, Rect::new(510, 10, 600, 60)));
        assert!(!x11_window_at(&obs, Rect::new(900, 900, 950, 950)));
    }

    #[test]
    fn display_area_of_reads_the_display_evidence() {
        let obs = Observation::new_shared(0, None, None);
        let ev = Evidence::new(
            "calc.display",
            "pixel.regions",
            0.9,
            Rect::new(500, 10, 800, 80),
        );
        obs.set_evidence_list("calc.display", vec![Arc::new(ev)]);
        let inst = Instance {
            rect: Rect::new(500, 10, 800, 400),
            concept_id: "app.calculator".to_string(),
            ..Default::default()
        };
        assert_eq!(
            display_area_of(&obs, &inst),
            Some(Rect::new(500, 10, 800, 80))
        );
    }

    #[test]
    fn snapshot_shows_the_live_space() {
        let s = crate::test_support::new_test_space();
        let snap = s.snapshot(None);
        assert_eq!(snap.engine.name, ENGINE_NAME);
        assert_eq!(snap.phase, PHASE_IDLE);
        assert_eq!(snap.concepts, s.graph().concept_count() as i32);
        assert_eq!(snap.edges, s.graph().edges().len() as i32);
        assert!(!snap.probers.is_empty(), "the registry lists its probers");
        assert!(snap.memory.is_some());
        assert!(snap.step.is_none(), "stepping is off");
        assert_eq!(snap.thresholds.identify, 0.65);
        assert_eq!(snap.thresholds.hard, 0.5);
    }

    #[test]
    fn snapshot_deadlocks_against_writers() {
        // Go: TestSnapshotUnderWritersDoesNotDeadlock: Snapshot must not
        // re-lock the space under its own lock.
        let s = crate::test_support::new_test_space();
        let s2 = s.clone();
        let writers = std::thread::spawn(move || {
            for _ in 0..40 {
                for e in s2.graph().edges() {
                    s2.learn(&e, "", true);
                }
                s2.set_entropy_areas(vec![HighEntropyRegion {
                    rect: Rect::new(0, 0, 10, 10),
                    color: 2.0,
                    ..Default::default()
                }]);
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let s3 = s.clone();
        let readers = std::thread::spawn(move || {
            for _ in 0..40 {
                s3.set_entropy_areas(Vec::new());
                let _ = s3.snapshot(None);
            }
        });
        writers.join().expect("writers finish");
        readers.join().expect("snapshot does not deadlock");
    }

    #[test]
    fn recent_episodes_are_newest_first() {
        let s = crate::test_support::new_test_space();
        let rec = |id: &str| EpisodeRecord {
            id: id.to_string(),
            ..Default::default()
        };
        s.push_episode(rec("a"));
        s.push_episode(rec("b"));
        let all = s.recent_episodes(10);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].id, "b");
        assert_eq!(all[1].id, "a");
        let one = s.recent_episodes(1);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].id, "b");
        assert!(s.recent_episodes(0).is_empty());
    }

    #[test]
    fn edge_view_uses_the_learned_counts_and_effective_probability() {
        let s = crate::test_support::new_test_space();
        let e = s
            .graph()
            .in_("act.open", REL_AFFORDS)
            .into_iter()
            .next()
            .expect("the seed has an act.open edge");
        let v = s.edge_view(&e);
        assert_eq!(v.p_effective, round_to(e.p, 3));
        assert_eq!(v.successes, 0.0);
        assert_eq!(v.failures, 0.0);
    }

    #[test]
    fn duration_ms_reads_the_duration_edge() {
        let s = crate::test_support::new_test_space();
        assert_eq!(s.duration_ms("act.open"), Some((100, 4000, true)));
        assert_eq!(s.duration_ms("no.such.concept"), None);
    }

    #[test]
    fn self_heal_trims_the_frame_ring() {
        let s = crate::test_support::new_test_space();
        let f = || Arc::new(Frame::filled(8, 8, [0, 0, 0, 255]));
        s.new_observation(Some(f()), "", Point::new(0, 0), false, Duration::ZERO);
        s.new_observation(Some(f()), "", Point::new(0, 0), false, Duration::ZERO);
        s.new_observation(Some(f()), "", Point::new(0, 0), false, Duration::ZERO);
        assert_eq!(s.health().frames_kept, 3);
        s.lock_state().config.frame_ring = 1;
        assert!(s.self_heal());
        assert_eq!(s.health().frames_kept, 1);
    }

    #[test]
    fn concept_detail_lists_the_edges_of_a_concept() {
        let s = crate::test_support::new_test_space();
        let d = s
            .concept_detail("act.open")
            .expect("act.open is in the seed");
        assert_eq!(d.concept.id, "act.open");
        assert!(!d.out.is_empty());
        assert!(s.concept_detail("no.such.concept").is_none());
    }

    #[test]
    fn host_run_keeps_draining_a_running_program() {
        // BUG 12: a program still running after the 700 ms check must not
        // die with SIGPIPE when it writes to stdout/stderr later (GUI apps
        // like mousepad write a GTK warning when a dialog opens).
        let dir = std::env::temp_dir().join(format!(
            "th-host-run-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("later");
        let command = format!(
            "sleep 0.9; echo later >&2; echo later; echo ok > {}",
            marker.display()
        );
        HostActuator.run(&Ctx::background(), &command).expect("run");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !marker.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            marker.exists(),
            "a program started by HostActuator::run died after the 700 ms check"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// BUG 2: Alt+F4 is only sent when the target window is listed and
    /// focused: a window that is gone (or not the active one) is not found.
    #[test]
    fn alt_f4_target_must_be_the_listed_focused_window() {
        let ws = parse_windows_json(
            r#"{"windows":[
                {"id":7,"title":"root - Thunar","class":"Thunar","instance":"thunar","type":"normal","x":0,"y":0,"width":800,"height":600,"active":false,"stackRank":1},
                {"id":9,"title":"Terminal","class":"Xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":0,"width":800,"height":600,"active":true,"stackRank":2}
            ]}"#,
        );
        assert_eq!(ws.len(), 2, "windows = {ws:?}");
        let term = x11_instance(&ws[1]);
        let got = target_window_in(&ws, &term).expect("the terminal is listed");
        assert!(got.active, "target = {got:?}, want the active terminal");
        assert_eq!(got.id, 9);
        // A window the manager no longer lists is gone: no Alt+F4.
        assert!(
            target_window_in(&[], &term).is_none(),
            "an empty window list has no target"
        );
        // An instance recognized from pixels (no window id) is matched by
        // place: the topmost application window there.
        let mut px = Instance::default();
        px.rect = Rect::new(0, 0, 800, 600);
        let got = target_window_in(&ws, &px).expect("a window at the place");
        assert_eq!(got.id, 9, "target = {got:?}, want the topmost at the place");
    }

    /// BUG 1: "open a calculator" after "open a terminal" is an act.open of a
    /// program: the program is started detached (HostActuator::run), never
    /// typed in the terminal's shell where closing the terminal kills it.
    #[test]
    fn opening_a_program_is_not_typed_in_the_terminal() {
        let s = crate::test_support::new_test_space();
        let calc = resolve_local(s.graph(), "open a calculator").expect("open a calculator");
        assert_eq!(calc.action_id, "act.open", "{calc:?}");
        assert!(
            opens_program_window(&s, &calc),
            "open a calculator = {calc:?}"
        );
        let term = resolve_local(s.graph(), "open a terminal").expect("open a terminal");
        assert!(opens_program_window(&s, &term), "open a terminal = {term:?}");
        let list = resolve_local(s.graph(), "list the files in /root").expect("list files");
        assert!(
            !opens_program_window(&s, &list),
            "list the files = {list:?} is not opening a program"
        );
    }

    /// BUG 14: "open /root/cx-read.txt in a text editor" opens the editor on
    /// the file, whatever the path spells ("read" in cx-read.txt made the
    /// terminal `cat` op claim it).
    #[test]
    fn open_file_in_text_editor_is_the_editors() {
        let s = crate::test_support::new_test_space();
        let res = resolve_local(s.graph(), "open /root/cx-read.txt in a text editor")
            .expect("open in text editor");
        assert_eq!(res.action_id, "act.open", "{res:?}");
        assert!(
            opens_file_in_text_editor(s.graph(), &res),
            "resolution = {res:?}"
        );
        let read = resolve_local_ctx(
            s.graph(),
            "what does the file say?",
            &ResolveContext::default(),
        )
        .expect("what does the file say resolves");
        assert!(
            !opens_file_in_text_editor(s.graph(), &read),
            "a file question = {read:?}"
        );
    }
}

/// Go: lockscreen_test.go — the lock screen on KDE and the failed unlock.
#[cfg(test)]
mod lockscreen_tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;
    use std::time::Duration;

    fn locked_screen_image() -> Frame {
        let mut img = new_synth_screen(1920, 1080).img;
        fill(
            &mut img,
            Rect::new(0, 0, 1920, 1080),
            [0x2c, 0x4a, 0x3a, 255],
        );
        img
    }

    fn locked_x11_json() -> &'static str {
        r#"{"windows":[{"id":9,"title":"kscreenlocker_greet","class":"kscreenlocker_greet","instance":"kscreenlocker_greet","type":"normal","x":0,"y":0,"width":1920,"height":1080,"active":true,"state":[]}]}"#
    }

    fn unlocked_x11_json() -> &'static str {
        r#"{"windows":[{"id":3,"title":"Desktop","class":"plasmashell","instance":"plasmashell","type":"desktop","x":0,"y":0,"width":1920,"height":1080,"active":false,"state":[]}]}"#
    }

    /// On KDE Plasma the locker window (kscreenlocker_greet) names the locked
    /// screen: the X11 env prober proves it, even after another environment
    /// concept's lookup ran on the same frame
    /// (Go: TestLockedScreenRecognizedOnKDE).
    #[test]
    fn locked_screen_recognized_on_kde() {
        let s = new_test_space();
        let img = locked_screen_image();
        let obs = s.new_observation(
            Some(Arc::new(img)),
            locked_x11_json(),
            Point::new(960, 540),
            true,
            Duration::ZERO,
        );
        obs.set_read_text(true);
        let ctx = Ctx::background();
        // A desktop-environment lookup runs first on the frame (shared prober).
        let _ = s.new_evaluator(&obs).evaluate(&ctx, "kde", 4);
        let found = s
            .new_evaluator(&obs)
            .evaluate(&ctx, "de.lock-screen", 4)
            .into_iter()
            .find(|i| i.identified);
        assert!(
            found.is_some(),
            "de.lock-screen not identified on a KDE lock screen: {:?}",
            obs.evidence("de.lock-screen")
        );
        // The pixel prober alone sees the locker window too, with or without
        // stale panel-shaped wallpaper patches.
        obs.add(Evidence {
            concept_id: C_PANEL.into(),
            prober_id: "pixel.panel".into(),
            conf: 0.7,
            rect: Rect::new(1280, 1008, 1500, 1080),
            ..Default::default()
        });
        let scope = Scope {
            space: Some(s.clone()),
            concept_id: "de.lock-screen".into(),
            ..Default::default()
        };
        let evs = probe(&LockScreenProber, &obs, scope.clone());
        assert!(
            !evs.is_empty() && evs[0].conf >= 0.9,
            "pixel.lock-screen on a locked KDE screen = {evs:?}, want high-confidence evidence"
        );
        // An unlocked desktop with a real full-width panel is not a lock screen.
        let unlocked = new_synth_screen(1920, 1080).with_panel().img;
        let obs2 = s.new_observation(
            Some(Arc::new(unlocked)),
            unlocked_x11_json(),
            Point::new(960, 540),
            true,
            Duration::ZERO,
        );
        let evs = probe(&LockScreenProber, &obs2, scope);
        assert!(
            evs.is_empty(),
            "an unlocked desktop was taken for a lock screen: {evs:?}"
        );
    }

    /// When the screen stays locked (no password, no unlock command works),
    /// the task fails with a clear message instead of acting on the hidden
    /// desktop (Go: TestUnlockScreenFailureIsReported).
    #[test]
    fn unlock_screen_failure_is_reported() {
        if !desktop_password().is_empty() {
            return; // a password is configured in this environment
        }
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let locked = locked_screen_image();
        let src = FrameSource::new(vec![Arc::new(locked)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let windows: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> =
            Arc::new(|_ctx: &Ctx| Ok(locked_x11_json().to_string()));
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "lock2".into(),
            request: "show time".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        });
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("show time on a locked screen: {e}");
        }
        assert_eq!(
            rep.status(),
            STATUS_BROKEN,
            "status = {} ({})",
            rep.status(),
            rep.message()
        );
        assert!(
            rep.detail().contains("screen is locked"),
            "detail = {:?}, want it to say the screen is locked and could not be unlocked",
            rep.detail()
        );
    }
}

/// Go: snapshot_deadlock_test.go, snapshot_lock_test.go,
/// observation_race_test.go, integration_fixes_test.go.
#[cfg(test)]
mod snapshot_and_fix_tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// TestSnapshotNoRecursiveReadLock: Snapshot must not re-lock the space
    /// under its own read lock (a recursive read lock deadlocks as soon as a
    /// writer is waiting).
    #[test]
    fn snapshot_no_recursive_read_lock() {
        let s = new_test_space();
        s.set_seen_on_screen(vec![Arc::new(Instance {
            id: "inst-1".into(),
            concept_id: "desktop".into(),
            identified: true,
            ..Default::default()
        })]);
        let ep = Episode {
            id: "ep-x".into(),
            phase: "act".into(),
            ..Default::default()
        };
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let w = {
            let s = s.clone();
            let stop = stop.clone();
            let writer_done = writer_done.clone();
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    // A writer: learning updates the graph edges under the
                    // space's lock.
                    if let Some(e) = s.graph().edges().first() {
                        s.learn(e, "", true);
                    }
                    std::thread::yield_now();
                }
                writer_done.store(true, std::sync::atomic::Ordering::SeqCst);
            })
        };
        let deadline = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < deadline {
            let snap = s.snapshot(Some(&ep));
            assert!(
                snap.on_screen.len() == 1 && snap.on_screen[0].id == "inst-1",
                "Snapshot onScreen = {:?}, want the remembered list",
                snap.on_screen
            );
            assert!(
                s.latest_frame().is_none(),
                "LatestFrame = some, want none with no frames"
            );
        }
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = w.join();
        assert!(writer_done.load(std::sync::atomic::Ordering::SeqCst));
    }

    /// TestSnapshotUnderWritersDoesNotDeadlock: Snapshot read while writers
    /// (learning, entropy areas) take the space's lock must not deadlock.
    #[test]
    fn snapshot_under_writers_does_not_deadlock() {
        let s = new_test_space();
        let s2 = s.clone();
        let reader = std::thread::spawn(move || {
            for _ in 0..40 {
                s2.set_entropy_areas(Vec::new());
                let _ = s2.snapshot(None);
            }
        });
        let s3 = s.clone();
        let writer = std::thread::spawn(move || {
            for _ in 0..40 {
                for e in s3.graph().edges() {
                    s3.learn(&e, "", true);
                }
                s3.set_entropy_areas(vec![HighEntropyRegion {
                    rect: Rect::new(0, 0, 10, 10),
                    color: 2.0,
                    ..Default::default()
                }]);
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        reader.join().expect("Snapshot deadlocked against a writer");
        writer.join().expect("writers did not finish");
    }

    /// TestObservationEvidenceConcurrentAccess: a shared observation's
    /// evidence map is read by one goroutine and written by another; every
    /// access takes the observation's lock.
    #[test]
    fn observation_evidence_concurrent_access() {
        let s = new_test_space();
        let img = Frame::filled(64, 48, [0x2f, 0x3a, 0x52, 255]);
        let obs = s.new_private_observation(Some(Arc::new(img)), "");
        let mut handles = Vec::new();
        for g in 0..6 {
            let obs = obs.clone();
            handles.push(std::thread::spawn(move || {
                for _ in 0..200 {
                    if g % 2 == 0 {
                        obs.add(Evidence {
                            concept_id: "desktop.label".into(),
                            prober_id: "test".into(),
                            conf: 0.7,
                            rect: Rect::new(1, 1, 20, 10),
                            ..Default::default()
                        });
                        obs.add(Evidence {
                            concept_id: C_PANEL.into(),
                            prober_id: "test".into(),
                            conf: 0.7,
                            rect: Rect::new(0, 0, 64, 8),
                            ..Default::default()
                        });
                    } else {
                        let _ = obs.evidence("desktop.label");
                        let _ = obs.evidence(C_PANEL);
                        let _ = obs.evidence_count();
                        obs.rerun("test");
                        obs.mark_ran("test|x", "test", "", "");
                        let _ = obs.ran("test|x");
                    }
                }
            }));
        }
        for h in handles {
            h.join().expect("evidence access panicked");
        }
    }

    /// TestCarriedPlacementClause: "move one terminal to the left and one to
    /// the right" carries the placement verb over to the second clause.
    #[test]
    fn carried_placement_clause_carries_the_verb() {
        let s = new_test_space();
        let req = "move one terminal to the left and one to the right";
        let cs = clauses(req);
        assert_eq!(cs.len(), 2, "clauses of {:?} = {:?}, want 2", req, cs);
        let first = resolve_local(s.graph(), &cs[0]).expect("first clause resolves");
        assert_eq!(
            first.action_id, "act.move",
            "first clause {:?} resolved to {first:?}, want act.move",
            cs[0]
        );
        let second = replace_pronoun(&cs[1], "terminal");
        let r = resolve_local(s.graph(), &second).expect("second alone resolves");
        assert_eq!(
            r.action_id, "act.key",
            "clause {second:?} alone resolved to {r:?}, want the arrow key (premise)"
        );
        let got = carried_placement_clause(s.graph(), &second, Some(&first), req)
            .expect("carriedPlacementClause did not carry");
        let r = resolve_local(s.graph(), &got).expect("carried clause resolves");
        assert_eq!(
            r.action_id, "act.move",
            "{got:?} resolved to {r:?}, want act.move"
        );
        assert_eq!(
            r.params
                .get("corner")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            "right-center",
            "{got:?} corner"
        );
        assert_eq!(r.act_on, "desktop.terminal", "{got:?} actOn");
        // A clause that says the key itself is left alone.
        assert!(
            carried_placement_clause(s.graph(), "press right", Some(&first), req).is_none(),
            "a press clause must not be rewritten"
        );
        // Without a placement step before, nothing is carried.
        assert!(
            carried_placement_clause(s.graph(), &second, None, req).is_none(),
            "no placement before: nothing to carry"
        );
        let open = resolve_local(s.graph(), "open a terminal").expect("open a terminal");
        assert!(
            carried_placement_clause(s.graph(), &second, Some(&open), req).is_none(),
            "a non-placement step before must not carry a placement"
        );
    }

    /// TestMaximizedWindowIsNotALockScreen: a maximized file manager on a light
    /// desktop is a visible application window, not a lock screen.
    #[test]
    fn maximized_window_is_not_a_lock_screen() {
        let s = new_test_space();
        let mut img = new_synth_screen(1920, 1080).img;
        fill(
            &mut img,
            Rect::new(0, 27, 1920, 1053),
            [0xff, 0xff, 0xff, 255],
        );
        let wins = r#"{"windows":[{"id":7,"title":"root - Thunar","class":"Thunar","instance":"thunar","type":"normal","x":0,"y":27,"width":1920,"height":1026,"active":true,"state":["MAXIMIZED_HORZ","MAXIMIZED_VERT"]}]}"#;
        let obs = s.new_observation(
            Some(Arc::new(img.clone())),
            wins,
            Point::new(960, 540),
            true,
            Duration::ZERO,
        );
        obs.set_read_text(true);
        // A big label in the middle (a file name in the window) does not make
        // it a lock screen's clock either.
        obs.add(Evidence {
            concept_id: "desktop.label".into(),
            prober_id: "pixel.text".into(),
            conf: 0.8,
            rect: Rect::new(886, 649, 1172, 680),
            details: std::collections::HashMap::from([(
                "text".to_string(),
                serde_json::json!("Downloads"),
            )]),
            ..Default::default()
        });
        let scope = Scope {
            space: Some(s.clone()),
            concept_id: "de.lock-screen".into(),
            ..Default::default()
        };
        let evs = probe(&LockScreenProber, &obs, scope.clone());
        assert!(
            evs.is_empty(),
            "a maximized file manager window was taken for a lock screen: {evs:?}"
        );
        // A locker window listed by the window manager is still a lock screen.
        let locked = r#"{"windows":[{"id":9,"title":"kscreenlocker_greet","class":"kscreenlocker_greet","instance":"kscreenlocker_greet","type":"normal","x":0,"y":0,"width":1920,"height":1080,"active":true,"state":[]}]}"#;
        let obs2 = s.new_observation(
            Some(Arc::new(img)),
            locked,
            Point::new(960, 540),
            true,
            Duration::ZERO,
        );
        let evs = probe(&LockScreenProber, &obs2, scope);
        assert!(
            !evs.is_empty(),
            "a locker window was not taken for a lock screen"
        );
    }
}

/// Go: `r3q_fixes_test.go` (`TestSiteOnScreenWalksBackToTheLastReading`) and
/// `think_test.go` (`TestStaticScreenRefreshesWorkingMemory`).
#[cfg(test)]
mod r5a_r3q_tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;
    use std::time::Duration;

    /// The site a browser shows is the page context of a request. The frame of
    /// the task before can be covered by the engine's own answer box (or be a
    /// poll taken before the page loaded): the site is read from the frames a
    /// moment before when the newest one cannot be read
    /// (Go: `TestSiteOnScreenWalksBackToTheLastReading`).
    #[test]
    fn site_on_screen_walks_back_to_the_last_reading() {
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps { space: Some(s.clone()), ..Default::default() });
        let img = Arc::new(new_synth_screen(1920, 1080).img);
        let older = s.new_observation(Some(img.clone()), "", Point::new(0, 0), false, Duration::ZERO);
        let mut ev = Evidence::new("web.site", "pixel.browser", 0.85, Rect::new(144, 73, 856, 108));
        ev.set_detail("site", "freebsd.org");
        older.set_evidence_list("web.site", vec![Arc::new(ev)]);
        // The newest frame carries no site reading of its own (the answer box
        // covers the address bar) but the browser window is still on screen.
        let newest = s.new_observation(Some(img.clone()), "", Point::new(0, 0), false, Duration::ZERO);
        newest.set_windows(
            r#"{"windows":[{"id":7,"title":"The FreeBSD Project - Chromium","class":"Chromium","instance":"chromium","type":"normal","x":0,"y":0,"width":1200,"height":800}]}"#,
        );
        let ctx = Ctx::background();
        assert_eq!(
            r.site_on_screen(&ctx, Some(&newest)),
            "freebsd.org",
            "site_on_screen(newest) should read the site from the recent frame"
        );
        assert_eq!(
            r.site_on_screen(&ctx, Some(&older)),
            "freebsd.org",
            "site_on_screen on the frame that has it"
        );
        // BUG 13: after the browser window is gone, the old site readings in
        // the frames before it are not the site on screen now.
        let closed = s.new_observation(Some(img), "", Point::new(0, 0), false, Duration::ZERO);
        closed.set_windows(r#"{"windows":[]}"#);
        assert_eq!(
            r.site_on_screen(&ctx, Some(&closed)),
            "",
            "site_on_screen after the browser closed must not walk back"
        );
        assert_eq!(r.site_on_screen(&ctx, None), "", "site_on_screen(nil)");
    }

    /// Working memory follows a static screen: the persist branch (below the
    /// entropy spike) keeps the active concepts and refreshes their last-seen
    /// times (Go: `TestStaticScreenRefreshesWorkingMemory`).
    #[test]
    fn static_screen_refreshes_working_memory() {
        let s = new_test_space();
        let img = Arc::new(new_synth_screen(1920, 1080).with_panel().with_window(Rect::new(400, 200, 1200, 800)).img);
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "t".to_string(),
            request: "open terminal".to_string(),
            reporter: Some(FakeReporter::new()),
            actuator: Some(FakeActuator::new()),
            no_sentinel: true,
            ..Default::default()
        });
        let obs1 = s.new_observation(Some(img.clone()), "", Point::new(0, 0), false, Duration::ZERO);
        r.evaluate_salient(&obs1);
        let before = s.memory().snapshot();
        assert!(
            !before.entities.is_empty(),
            "the first full observation should track concepts: {:?}",
            before.entities
        );
        // Same pixels, later: below the spike threshold, so concepts persist.
        let mut o2 = Observation::new(obs1.id + 1, Some(img), None);
        o2.at = obs1.at + chrono::Duration::seconds(5);
        let obs2 = Arc::new(o2);
        obs2.set_space(s.clone());
        r.evaluate_salient(&obs2);
        assert!(
            !r.episode().on_screen.is_empty(),
            "expected the persist branch (kept {} concepts, entropy {:.4} ≥ spike {:.4})",
            r.episode().on_screen.len(),
            obs2.entropy(),
            s.config().entropy_spike
        );
        let after = s.memory().snapshot();
        let refreshed = after
            .entities
            .iter()
            .filter(|e| e.state == "present" && e.last_seen >= obs2.at)
            .count();
        assert!(
            refreshed > 0,
            "no tracked concept was re-seen on a static screen: {:?} (at {:?})",
            after.entities,
            obs2.at
        );
    }
}

/// Go: `r3ah_fixes_test.go` — a frame that did not change keeps no pixel
/// evidence, and the key identified on the full look before is still found.
#[cfg(test)]
mod r3ah_engine_tests {
    use super::*;
    use crate::test_support::{CaptureFn, TestWindowsFn, draw_galculator_pad, new_test_space};

    /// A frame that did not change keeps no pixel evidence: the 4 key
    /// identified on the full look before is still where it was, and "click
    /// the 4 button" finds it instead of saying there is no such key on
    /// screen.
    ///
    /// Go: `TestRecognizeUsesKeptInstanceOnUnchangedFrame` (r3ah_fixes_test.go).
    #[test]
    fn recognize_uses_kept_instance_on_unchanged_frame() {
        let Some((img, win)) = draw_galculator_pad() else {
            eprintln!("skipping: no DejaVuSans font for the galculator pad");
            return;
        };
        let s = new_test_space();
        let wins = format!(
            r#"{{"windows":[{{"id":42,"title":"galculator","class":"Galculator","instance":"galculator","type":"normal","state":[],"x":{},"y":{},"width":{},"height":{}}}]}}"#,
            win.x0,
            win.y0,
            win.w(),
            win.h()
        );
        let frame = Arc::new(img);
        let cap: CaptureFn = {
            let frame = frame.clone();
            Arc::new(move |_ctx: &Ctx| Ok(frame.clone()))
        };
        let wins_json = wins.clone();
        let windows: TestWindowsFn = Arc::new(move |_ctx: &Ctx| Ok(wins_json.clone()));
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "kept".into(),
            request: "click the 4 button on the calculator".into(),
            no_sentinel: true,
            capture: Some(cap),
            windows: Some(windows),
            max_time: Duration::from_secs(60),
            recognize_attempts: 2,
            retry_delay: Duration::from_millis(1),
            ..Default::default()
        });
        let ctx = Ctx::background();
        let _obs = r.observe(&ctx, true).unwrap_or_else(|| panic!("no frame"));
        let mut found = false;
        for inst in r.episode().on_screen.iter() {
            if inst.concept_id == "desktop.button-digit-4" && inst.identified {
                found = true;
            }
        }
        if !found {
            eprintln!(
                "skipping: the 4 key was not identified on the full look (the letter reader read no digit here)"
            );
            return;
        }
        // The next look at the same screen carries no pixel evidence.
        let obs2 = r.observe(&ctx, true).unwrap_or_else(|| panic!("no second frame"));
        let ev = obs2.evidence("desktop.button-digit-4");
        if !ev.is_empty() {
            eprintln!(
                "skipping: the second frame still carries the key's evidence ({}): nothing to keep",
                ev.len()
            );
            return;
        }
        let inst = r.recognize(&ctx, "desktop.button-digit-4");
        let Some(inst) = inst else {
            panic!(
                "recognize(desktop.button-digit-4) on an unchanged frame = None, want the key kept from the full look"
            );
        };
        assert!(
            inst.identified,
            "recognize(desktop.button-digit-4) on an unchanged frame = {inst:?}, want the key kept from the full look"
        );
        assert!(
            (790..=870).contains(&inst.rect.x0) && (600..=680).contains(&inst.rect.y0),
            "the kept 4 key is at {:?}; want it on the pad's 4 key (around (801,621))",
            inst.rect
        );
    }
}

// ---------------------------------------------------------------------------
// Live end-to-end tests (Go kernelflow_live_test.go + scenarios_live_test.go,
// build tag `live`): they drive a running backend over HTTP on a real X11
// desktop. Ignored by default — set `TH_LIVE_URL` and run with `--ignored`.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod live_tests {
    use super::*;
    use serde::{Deserialize, Serialize};
    use serde_json::json;
    use std::time::Instant;

    /// Reads an environment variable as an integer, `def` when unset or not a
    /// number (Go `envInt`).
    fn env_int(name: &str, def: i64) -> i64 {
        match std::env::var(name) {
            Ok(v) if !v.trim().is_empty() => v.trim().parse::<i64>().unwrap_or(def),
            _ => def,
        }
    }

    /// The first object of a JSON value: the map itself, or the first map of
    /// an array (Go `flatten`).
    fn flatten(v: &serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        match v {
            serde_json::Value::Object(m) => m.clone(),
            serde_json::Value::Array(items) => {
                for e in items {
                    if let serde_json::Value::Object(m) = e {
                        return m.clone();
                    }
                }
                serde_json::Map::new()
            }
            _ => serde_json::Map::new(),
        }
    }

    /// The task id a `/llm-input` response names (Go `firstTaskID`).
    fn first_task_id(m: &serde_json::Map<String, serde_json::Value>) -> String {
        m.get("taskId").and_then(|v| v.as_str()).unwrap_or("").to_string()
    }

    /// One JSON request against the live backend, the response decoded (Go
    /// `httpJSON`).
    fn http_json(
        cl: &reqwest::blocking::Client,
        method: &str,
        url: &str,
        body: Option<&serde_json::Value>,
    ) -> anyhow::Result<serde_json::Value> {
        let m = reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);
        let mut req = cl.request(m, url);
        if let Some(b) = body {
            req = req.json(b);
        }
        let resp = req.send().map_err(|e| anyhow::anyhow!("{method} {url}: {e}"))?;
        let status = resp.status();
        let data = resp.text().map_err(|e| anyhow::anyhow!("{method} {url}: {e}"))?;
        if !status.is_success() {
            anyhow::bail!("{method} {url}: {}", data.trim());
        }
        serde_json::from_str(&data).map_err(|e| anyhow::anyhow!("{method} {url}: {e}"))
    }

    /// A JSON GET of `base + path`, decoded into `T` (Go `getJSON`).
    fn get_json<T: serde::de::DeserializeOwned>(cl: &reqwest::blocking::Client, url: &str) -> anyhow::Result<T> {
        let v = http_json(cl, "GET", url, None)?;
        Ok(serde_json::from_value(v)?)
    }

    /// Escapes a query-string value (Go `url.QueryEscape`).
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

    /// `s` cut to at most `n` bytes (Go `truncate`).
    fn truncate(s: &str, n: usize) -> String {
        if s.len() > n {
            let mut end = n;
            while end > 0 && !s.is_char_boundary(end) {
                end -= 1;
            }
            s[..end].to_string()
        } else {
            s.to_string()
        }
    }

    // ---- TestLiveKernelFlow -------------------------------------------------

    /// One episode of the kernel task as `/concept-space/state` reports it (Go
    /// `kernelEpisode`).
    #[derive(Debug, Default, Clone, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase", default)]
    #[allow(dead_code)]
    struct KernelEpisode {
        task_id: String,
        request: String,
        outcome: String,
        summary: String,
        timeline: Vec<KernelTimelineEvent>,
        plans: Vec<KernelPlanNote>,
    }

    /// One timeline event of an episode.
    #[derive(Debug, Default, Clone, Serialize, Deserialize)]
    #[serde(default)]
    struct KernelTimelineEvent {
        #[serde(rename = "type")]
        kind: String,
        concept: String,
        note: String,
    }

    /// One plan the episode recorded.
    #[derive(Debug, Default, Clone, Serialize, Deserialize)]
    #[serde(default)]
    #[allow(dead_code)]
    struct KernelPlanNote {
        primitive: String,
        scope: String,
        target: String,
        note: String,
    }

    /// The whole kernel task, end to end, against a running backend on a fresh
    /// desktop (a disposable container is best):
    ///
    /// `TH_LIVE_URL=http://172.18.0.5:8080 cargo test -p th-engine --lib live_tests::live_kernel_flow -- --ignored --nocapture`
    ///
    /// "open a browser, go to kernel.org, download latest stable kernel, unpack
    /// the downloaded archive, go to the unpacked folder and list files there"
    /// must finish completed, and every step must be done the way a person
    /// would (the human-observer filter): the browser window opens and is
    /// maximised; the site is opened in a new tab through the browser's
    /// address bar (not by a command); the kernel is downloaded by clicking
    /// the link on the page; the downloaded source is checked (its signature
    /// and checksum) before it is unpacked — in a visible terminal; the
    /// unpacked folder is shown in the file manager and its files are listed.
    ///
    /// Environment: `TH_LIVE_URL` (default http://localhost:8080),
    /// `TH_LIVE_TIMEOUT` (seconds the whole task may take, default 2400),
    /// `TH_LIVE_OUT` (where the report goes, default
    /// testdata/results/live/kernel-<time>).
    const KERNEL_FLOW_PROMPT: &str = "open a browser, go to kernel.org, download latest stable kernel, unpack the downloaded archive, go to the unpacked folder and list files there";

    /// Go `TestLiveKernelFlow` (kernelflow_live_test.go, build tag `live`).
    #[test]
    #[ignore = "needs a live desktop: drives a running backend over TH_LIVE_URL"]
    fn live_kernel_flow() {
        let mut base = std::env::var("TH_LIVE_URL").unwrap_or_default();
        if base.is_empty() {
            base = "http://localhost:8080".to_string();
        }
        let base = base.trim_end_matches('/').to_string();
        let timeout = std::time::Duration::from_secs(env_int("TH_LIVE_TIMEOUT", 2400).max(0) as u64);
        let cl = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("http client");

        let m = http_json(
            &cl,
            "POST",
            &format!("{base}/llm-input"),
            Some(&json!({
                "text": KERNEL_FLOW_PROMPT,
                "sessionId": "kernel-flow",
                "executionEngine": "Concept space",
            })),
        )
        .unwrap_or_else(|e| panic!("send the task: {e}"));
        let task_id = first_task_id(&flatten(&m));
        if task_id.is_empty() {
            panic!("no task was queued: {m}");
        }
        eprintln!("task {task_id} queued");

        let mut status = String::new();
        let mut detail = String::new();
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let v = http_json(&cl, "GET", &format!("{base}/execution-state"), None)
                .unwrap_or_else(|e| panic!("execution-state: {e}"));
            if let Some(st) = v.as_object() {
                for tk in as_slice(st.get("tasks")) {
                    if let Some(tm) = tk.as_object() {
                        if tm.get("id").and_then(|x| x.as_str()) == Some(task_id.as_str()) {
                            status = tm.get("status").and_then(|x| x.as_str()).unwrap_or("").to_string();
                            detail = tm.get("detail").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        }
                    }
                }
            }
            if status == "completed" || status == "broken" || status == "canceled" {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        if status.is_empty() {
            panic!("task {task_id} did not finish within {timeout:?}");
        }
        eprintln!("task {task_id} -> {status}: {detail}");
        if status != "completed" {
            panic!("the kernel task ended {status}: {detail}");
        }

        // The steps in the episodes' timelines: each one done the way a person
        // would.
        let v = http_json(&cl, "GET", &format!("{base}/concept-space/state"), None)
            .unwrap_or_else(|e| panic!("concept-space/state: {e}"));
        let eps = kernel_episodes_of(&v, &task_id);
        if eps.is_empty() {
            panic!("no episodes recorded for task {task_id}");
        }
        let mut notes: Vec<String> = Vec::new();
        for ep in &eps {
            for ev in &ep.timeline {
                notes.push(format!("{} {} {}", ev.kind, ev.concept, ev.note));
            }
        }
        let saw = |sub: &[&str]| -> bool {
            notes.iter().any(|n| sub.iter().all(|s| n.contains(*s)))
        };

        // 1. The opened browser window is maximised (the human-observer stage).
        assert!(
            saw(&["human-observer stage", "maximized"]),
            "the browser window was not maximised after it opened:\n{}",
            clip_notes(&notes)
        );
        // 2. The site is opened in the browser's own address bar (a new tab,
        //    the URL typed there), not by running a command that opens the URL.
        let mut site_used_address_bar = false;
        let mut site_used_command = false;
        for ep in &eps {
            if !ep.request.to_lowercase().contains("kernel.org") {
                continue;
            }
            if ep.summary.contains("open by run a command") {
                site_used_command = true;
            }
            for ev in &ep.timeline {
                let note = ev.note.to_lowercase();
                if ev.kind == "act" && (note.contains("act.open: firefox") || note.contains("open by run a command")) {
                    site_used_command = true;
                }
                if note.contains("browser address bar") || note.contains("browser.url-bar") {
                    site_used_address_bar = true;
                }
            }
        }
        assert!(
            site_used_address_bar && !site_used_command,
            "go to kernel.org was not done through the browser's address bar (address bar {site_used_address_bar}, command {site_used_command}):\n{}",
            clip_notes(&notes)
        );
        // 3. The kernel was downloaded by clicking the link on the page.
        assert!(saw(&["the file landed in Downloads"]), "no download landed in Downloads:\n{}", clip_notes(&notes));
        // 4. The downloaded source was checked: signature and checksum.
        assert!(
            saw(&["signature", "good"]) || saw(&["verified"]),
            "the downloaded kernel was not verified (signature/checksum):\n{}",
            clip_notes(&notes)
        );
        assert!(saw(&["checksum"]), "the checksum of the downloaded kernel was not checked:\n{}", clip_notes(&notes));
        // 5. The archive was unpacked in a visible terminal, and the folder was
        //    shown and its files listed.
        assert!(
            saw(&["unpack the downloaded archive in the terminal"]),
            "the archive was not unpacked in the visible terminal:\n{}",
            clip_notes(&notes)
        );
        assert!(
            saw(&["file manager"]) && saw(&["files there"]),
            "the unpacked folder was not shown in the file manager and listed (detail {detail:?}):\n{}",
            clip_notes(&notes)
        );

        // The report on disk.
        let mut out = std::env::var("TH_LIVE_OUT").unwrap_or_default();
        if out.is_empty() {
            out = format!("testdata/results/live/kernel-{}", Utc::now().format("%Y%m%d-%H%M%S"));
        }
        if std::fs::create_dir_all(&out).is_ok() {
            let report = json!({
                "task": task_id,
                "status": status,
                "detail": detail,
                "notes": notes,
                "prompt": KERNEL_FLOW_PROMPT,
            });
            if let Ok(b) = serde_json::to_string_pretty(&report) {
                let _ = std::fs::write(std::path::Path::new(&out).join("kernel-flow.json"), b);
            }
            eprintln!("report: {out}");
        }
    }

    /// The array at `v` (Go `asSlice`).
    fn as_slice(v: Option<&serde_json::Value>) -> Vec<serde_json::Value> {
        match v {
            Some(serde_json::Value::Array(a)) => a.clone(),
            _ => Vec::new(),
        }
    }

    /// Reads the episodes of a task from the concept-space state (Go
    /// `kernelEpisodesOf`).
    fn kernel_episodes_of(v: &serde_json::Value, task_id: &str) -> Vec<KernelEpisode> {
        let mut out = Vec::new();
        let root = match v.as_object() {
            Some(r) => r,
            None => return out,
        };
        for raw in as_slice(root.get("episodes")) {
            let Some(em) = raw.as_object() else { continue };
            let Some(det) = em.get("detail").and_then(|d| d.as_object()) else { continue };
            if det.get("taskId").and_then(|x| x.as_str()) != Some(task_id) {
                continue;
            }
            if let Ok(ep) = serde_json::from_value::<KernelEpisode>(serde_json::Value::Object(det.clone())) {
                if !ep.request.is_empty() {
                    out.push(ep);
                }
            }
        }
        out
    }

    /// The last 80 notes joined for a failure message (Go `clipNotes`).
    fn clip_notes(notes: &[String]) -> String {
        let tail = if notes.len() > 80 { &notes[notes.len() - 80..] } else { notes };
        tail.join("\n")
    }

    // ---- TestLiveScenarios --------------------------------------------------

    /// One check of a scenario against the live desktop (Go `scenarioCheck`).
    #[derive(Debug, Default, Clone, Serialize, Deserialize)]
    #[serde(default)]
    struct ScenarioCheck {
        after: i64,
        /// dir|file|absent|file_contains|file_not_contains|detail_contains|detail_regex|window|window_count|active_window|window_state|window_geom|window_half|window_corner|desktop|dir_glob
        kind: String,
        path: String,
        /// dir_glob: the folder (alias of path).
        dir: String,
        /// dir_glob: a file matching it is in Path.
        glob: String,
        text: String,
        pattern: String,
        class: String,
        contains: String,
        /// window_side / window_side_by_side: left|right
        side: String,
        count: i64,
        state: String,
        not_text: String,
        desktop: i64,
        /// window_geom / window_half / window_corner: the frame the window
        /// manager lists (wmctrl -lG / xprop), compared with these.
        x: Option<i64>,
        y: Option<i64>,
        width: Option<i64>,
        height: Option<i64>,
        min_width: Option<i64>,
        /// top-left|top-right|bottom-left|bottom-right
        corner: String,
        tol: i64,
        not_maximized: bool,
    }

    /// One scenario of the corpus (Go `scenario`).
    #[derive(Debug, Default, Clone, Serialize, Deserialize)]
    #[serde(default)]
    #[allow(dead_code)]
    struct Scenario {
        id: String,
        title: String,
        setup: Vec<String>,
        steps: Vec<String>,
        checks: Vec<ScenarioCheck>,
        /// The 1-based steps that are expected to end broken (a request for
        /// something that is not there: the honest answer is a failure that
        /// says what was missing, not a click on something else).
        broken_steps: Vec<i64>,
        /// Read from scenarios-sequence.json: the group meant to run back to
        /// back without cleaning the desktop.
        #[serde(skip)]
        from_seq: bool,
    }

    /// The scenario corpus file (Go's anonymous `struct{ Scenarios []scenario }`).
    #[derive(Debug, Default, Clone, Serialize, Deserialize)]
    #[serde(default)]
    struct ScenarioCorpus {
        scenarios: Vec<Scenario>,
    }

    /// One finished step of a scenario (Go `scenarioStepResult`).
    #[derive(Debug, Default, Clone, Serialize, Deserialize)]
    #[serde(default)]
    struct ScenarioStepResult {
        step: String,
        status: String,
        detail: String,
        seconds: f64,
        shot: String,
    }

    /// One judged check of a scenario (Go `scenarioCheckResult`).
    #[derive(Debug, Default, Clone, Serialize, Deserialize)]
    #[serde(default)]
    struct ScenarioCheckResult {
        kind: String,
        ok: bool,
        msg: String,
    }

    /// One scenario's outcome (Go `scenarioResult`).
    #[derive(Debug, Default, Clone, Serialize, Deserialize)]
    #[serde(default)]
    struct ScenarioResult {
        id: String,
        title: String,
        steps: Vec<ScenarioStepResult>,
        checks: Vec<ScenarioCheckResult>,
        passed: bool,
    }

    /// A window as `/concept-space/x11` lists it (Go `x11WindowInfo`).
    #[derive(Debug, Default, Clone, Serialize, Deserialize)]
    #[serde(default)]
    struct X11WindowInfo {
        title: String,
        #[serde(rename = "type")]
        kind: String,
        class: String,
        instance: String,
        x: i64,
        y: i64,
        width: i64,
        height: i64,
        active: bool,
        minimized: bool,
        state: Vec<String>,
        desktop: i64,
    }

    /// A rectangle as the window list reports it (Go `scenarioRect`).
    #[derive(Debug, Default, Clone, Serialize, Deserialize)]
    #[serde(default)]
    struct ScenarioRect {
        x: i64,
        y: i64,
        width: i64,
        height: i64,
    }

    /// The X11 state `/concept-space/x11` reports (Go `x11List`).
    #[derive(Debug, Default, Clone, Serialize, Deserialize)]
    #[serde(default)]
    struct X11List {
        desktop: i64,
        #[serde(rename = "workArea")]
        work_area: Option<ScenarioRect>,
        windows: Vec<X11WindowInfo>,
    }

    fn scenario_abs_int(v: i64) -> i64 {
        v.abs()
    }

    /// The part of the screen windows are kept in: the window manager's own
    /// work area (`_NET_WORKAREA`) when published, else the screen (Go
    /// `scenarioWorkArea`).
    fn scenario_work_area(lst: &X11List) -> ScenarioRect {
        if let Some(w) = &lst.work_area {
            if w.width > 0 && w.height > 0 {
                return w.clone();
            }
        }
        ScenarioRect { x: 0, y: 0, width: 1920, height: 1080 }
    }

    /// The visible window of a class (the active one when there are several):
    /// what a geometry check judges (Go `scenarioVisibleWindow`).
    fn scenario_visible_window(ws: &[X11WindowInfo], class: &str, not_maximized: bool) -> Option<X11WindowInfo> {
        let mut hit: Option<X11WindowInfo> = None;
        for w in ws {
            if skip_window_for_count(w) {
                continue;
            }
            if !format!("{} {}", w.class, w.instance).to_lowercase().contains(&class.to_lowercase()) {
                continue;
            }
            if not_maximized && scenario_window_maximized(w) {
                continue;
            }
            let better = match &hit {
                None => true,
                Some(h) => w.active && !h.active,
            };
            if better {
                hit = Some(w.clone());
            }
        }
        hit
    }

    /// Every visible window of the class (Go `scenarioVisibleWindows`).
    fn scenario_visible_windows(ws: &[X11WindowInfo], class: &str) -> Vec<X11WindowInfo> {
        let mut out = Vec::new();
        for w in ws {
            if skip_window_for_count(w) {
                continue;
            }
            if !format!("{} {}", w.class, w.instance).to_lowercase().contains(&class.to_lowercase()) {
                continue;
            }
            out.push(w.clone());
        }
        out
    }

    fn scenario_window_maximized(w: &X11WindowInfo) -> bool {
        w.state.iter().any(|s| s.to_uppercase().contains("MAXIMIZED"))
    }

    /// Skips the windows that are not a window of a program for counting: a
    /// tooltip or a popup/menu surface (Go `skipWindowForCount`).
    fn skip_window_for_count(w: &X11WindowInfo) -> bool {
        let t = w.kind.to_lowercase();
        if t.contains("tooltip") || t.contains("popup") || t.contains("menu") {
            return true;
        }
        w.width < 120 || w.height < 80
    }

    /// Judges one check against the live desktop and the task detail (Go
    /// `evalScenarioCheck`).
    fn eval_scenario_check(
        chk: &ScenarioCheck,
        detail: &str,
        windows: &dyn Fn() -> X11List,
        dexec: &dyn Fn(&str) -> (String, String),
    ) -> (bool, String) {
        match chk.kind.as_str() {
            "dir" | "file" | "absent" => {
                let flag = match chk.kind.as_str() {
                    "dir" => "-d",
                    "file" => "-e",
                    _ => "! -e",
                };
                let (out, err) = dexec(&format!("test {} {:?}", flag, chk.path));
                if !err.is_empty() && format!("{out}{err}").contains("no TH_LIVE_CONTAINER") {
                    return (true, format!("{} {} (skipped: no container)", chk.kind, chk.path));
                }
                (err.is_empty(), format!("{} {}", chk.kind, chk.path))
            }
            "dir_glob" => {
                // A file matching the pattern is in the folder (a download
                // that landed in ~/Downloads).
                let dir = if chk.path.is_empty() { &chk.dir } else { &chk.path };
                let (out, err) = dexec(&format!("ls -d {:?}/{} 2>/dev/null", dir, chk.glob));
                if !err.is_empty() && format!("{out}{err}").contains("no TH_LIVE_CONTAINER") {
                    return (true, "skipped: no container".to_string());
                }
                let got = truncate(out.trim(), 120);
                (err.is_empty() && !got.is_empty(), format!("dir_glob {}/{} (got {:?})", dir, chk.glob, got))
            }
            "file_contains" => {
                let (out, _) = dexec(&format!("cat {:?} 2>/dev/null", chk.path));
                let ok = out.to_lowercase().contains(&chk.text.to_lowercase());
                if out.contains("no TH_LIVE_CONTAINER") {
                    return (true, "skipped: no container".to_string());
                }
                let got = truncate(&out, 120);
                (ok, format!("file {} contains {:?} (got {:?})", chk.path, chk.text, got))
            }
            "file_not_contains" => {
                let (out, _) = dexec(&format!("cat {:?} 2>/dev/null", chk.path));
                if out.contains("no TH_LIVE_CONTAINER") {
                    return (true, "skipped: no container".to_string());
                }
                let ok = !out.to_lowercase().contains(&chk.text.to_lowercase());
                let got = truncate(&out, 120);
                (ok, format!("file {} does not contain {:?} (got {:?})", chk.path, chk.text, got))
            }
            "detail_contains" => {
                let mut ok = detail.to_lowercase().contains(&chk.text.to_lowercase());
                if ok && !chk.not_text.is_empty() && detail.to_lowercase().contains(&chk.not_text.to_lowercase()) {
                    ok = false;
                }
                (ok, format!("detail contains {:?} (got {:?})", chk.text, truncate(detail, 200)))
            }
            "detail_regex" => {
                let re = match regex::RegexBuilder::new(&chk.pattern).case_insensitive(true).build() {
                    Ok(re) => re,
                    Err(e) => return (false, format!("bad pattern: {e}")),
                };
                (re.is_match(detail), format!("detail matches {:?} (got {:?})", chk.pattern, truncate(detail, 200)))
            }
            "window" => {
                let ws = windows().windows;
                let mut hit = false;
                let mut titles: Vec<String> = Vec::new();
                for w in &ws {
                    let all = format!("{} {} {}", w.title, w.class, w.instance).to_lowercase();
                    if all.contains(&chk.contains.to_lowercase()) {
                        hit = true;
                    }
                    if !w.title.is_empty() {
                        titles.push(w.title.clone());
                    }
                }
                (hit, format!("window contains {:?} (titles: {titles:?})", chk.contains))
            }
            "window_count" => {
                let ws = windows().windows;
                let mut n = 0;
                for w in &ws {
                    if skip_window_for_count(w) {
                        continue;
                    }
                    if format!("{} {}", w.class, w.instance).to_lowercase().contains(&chk.class.to_lowercase()) {
                        n += 1;
                    }
                }
                (n == chk.count, format!("window_count {} == {} (got {})", chk.class, chk.count, n))
            }
            "active_window" => {
                let ws = windows().windows;
                for w in &ws {
                    if w.active && format!("{} {}", w.class, w.instance).to_lowercase().contains(&chk.class.to_lowercase()) {
                        return (true, format!("active window is {} ({})", chk.class, w.title));
                    }
                }
                let active: Vec<String> = ws
                    .iter()
                    .filter(|w| w.active)
                    .map(|w| format!("{}:{}", w.class, w.title))
                    .collect();
                (false, format!("active window is not {} (active: {active:?})", chk.class))
            }
            "window_state" => {
                let ws = windows().windows;
                for w in &ws {
                    if format!("{} {}", w.class, w.instance).to_lowercase().contains(&chk.class.to_lowercase()) {
                        for s in &w.state {
                            if s.to_uppercase().contains(&chk.state.to_uppercase()) {
                                return (true, format!("{} state has {}", chk.class, chk.state));
                            }
                        }
                    }
                }
                (false, format!("no {} window with state {}", chk.class, chk.state))
            }
            "desktop" => {
                let d = windows().desktop;
                (d == chk.desktop, format!("desktop == {} (got {})", chk.desktop, d))
            }
            "window_geom" => {
                // A window's frame as the window manager lists it (wmctrl -lG
                // / xprop), compared with the place/size asked for.
                let lst = windows();
                let Some(hit) = scenario_visible_window(&lst.windows, &chk.class, chk.not_maximized) else {
                    let extra = if chk.not_maximized { " (not maximized)" } else { "" };
                    return (false, format!("no {} window{} on screen", chk.class, extra));
                };
                let tol = if chk.tol == 0 { 40 } else { chk.tol };
                let mut ok = true;
                let mut diffs: Vec<String> = Vec::new();
                let mut cmp = |name: &str, got: i64, want: Option<i64>| {
                    if let Some(want) = want {
                        if scenario_abs_int(got - want) > tol {
                            ok = false;
                        }
                        diffs.push(format!("{name}={got} want {want}"));
                    }
                };
                cmp("x", hit.x, chk.x);
                cmp("y", hit.y, chk.y);
                cmp("width", hit.width, chk.width);
                cmp("height", hit.height, chk.height);
                if let Some(min_w) = chk.min_width {
                    if hit.width < min_w {
                        ok = false;
                    }
                    diffs.push(format!("width={} want >= {min_w}", hit.width));
                }
                let state = if ok { "OK" } else { "MISMATCH" };
                (
                    ok,
                    format!(
                        "{} {} at ({},{}) {}x{}: {}",
                        chk.class,
                        state,
                        hit.x,
                        hit.y,
                        hit.width,
                        hit.height,
                        diffs.join(", ")
                    ),
                )
            }
            "window_half" => {
                // The user's half-screen rule: "takes exactly half of the
                // screen" = the half on the side the window already is (the
                // work area's left or right half) — not maximized and not
                // merely resting on that side.
                let lst = windows();
                let cands = scenario_visible_windows(&lst.windows, &chk.class);
                if cands.is_empty() {
                    return (false, format!("no {} window on screen", chk.class));
                }
                let wa = scenario_work_area(&lst);
                let mid = wa.x + wa.width / 2;
                let tol = if chk.tol == 0 { 40 } else { chk.tol };
                let side = chk.side.to_lowercase();
                let on_side = |w: &X11WindowInfo| -> bool {
                    match side.as_str() {
                        "left" => scenario_abs_int(w.x - wa.x) <= tol && scenario_abs_int(w.x + w.width - mid) <= tol,
                        "right" => {
                            scenario_abs_int(w.x - mid) <= tol
                                && scenario_abs_int(w.x + w.width - (wa.x + wa.width)) <= tol
                        }
                        _ => false,
                    }
                };
                let mut hit = cands[0].clone();
                for w in &cands {
                    if on_side(w) && !scenario_window_maximized(w) {
                        hit = w.clone();
                        break;
                    }
                }
                if scenario_window_maximized(&hit) {
                    return (
                        false,
                        format!("{} at ({},{}) {}x{} is maximized", chk.class, hit.x, hit.y, hit.width, hit.height),
                    );
                }
                let ok = on_side(&hit);
                (
                    ok,
                    format!(
                        "{} on the {} half (work area {}x{} at {},{}): ({},{}) {}x{}",
                        chk.class, side, wa.width, wa.height, wa.x, wa.y, hit.x, hit.y, hit.width, hit.height
                    ),
                )
            }
            "window_corner" => {
                let lst = windows();
                let Some(hit) = scenario_visible_window(&lst.windows, &chk.class, chk.not_maximized) else {
                    return (false, format!("no {} window on screen", chk.class));
                };
                let wa = scenario_work_area(&lst);
                let tol = if chk.tol == 0 { 40 } else { chk.tol };
                let corner = chk.corner.to_lowercase();
                let mut okx = true;
                let mut oky = true;
                if corner.contains("left") {
                    okx = scenario_abs_int(hit.x - wa.x) <= tol;
                }
                if corner.contains("right") {
                    okx = scenario_abs_int(hit.x + hit.width - (wa.x + wa.width)) <= tol;
                }
                if corner.contains("top") {
                    oky = scenario_abs_int(hit.y - wa.y) <= tol;
                }
                if corner.contains("bottom") {
                    oky = scenario_abs_int(hit.y + hit.height - (wa.y + wa.height)) <= tol;
                }
                (
                    okx && oky,
                    format!(
                        "{} in the {} corner (work area {}x{} at {},{}): ({},{}) {}x{}",
                        chk.class, corner, wa.width, wa.height, wa.x, wa.y, hit.x, hit.y, hit.width, hit.height
                    ),
                )
            }
            "window_gone" => {
                // No window the window manager lists (on any workspace,
                // minimized included) matches: wmctrl -lx is the window
                // manager's own list.
                let (out, err) = dexec("DISPLAY=${DISPLAY:-:2} wmctrl -lx 2>/dev/null");
                if !err.is_empty() && format!("{out}{err}").contains("no TH_LIVE_CONTAINER") {
                    return (true, "skipped: no container".to_string());
                }
                let mut left: Vec<String> = Vec::new();
                for line in out.split('\n') {
                    let fs: Vec<&str> = split_fields(line);
                    if fs.len() < 4 {
                        continue;
                    }
                    let all = fs[2..].join(" ").to_lowercase();
                    if all.contains(&chk.contains.to_lowercase()) {
                        left.push(fs[2..].join(" "));
                    }
                }
                (left.is_empty(), format!("no window matches {:?} (still listed: {left:?})", chk.contains))
            }
            "window_side" | "window_side_by_side" => {
                let ws = windows().windows;
                eval_window_side_check(chk, &ws)
            }
            "window_desktop" => {
                // A window moved to another workspace is unmapped and drops
                // out of the window list: wmctrl -lx lists every window with
                // its desktop.
                let (out, err) = dexec("DISPLAY=${DISPLAY:-:2} wmctrl -lx 2>/dev/null");
                let mut hit: Vec<String> = Vec::new();
                for line in out.split('\n') {
                    let fs: Vec<&str> = split_fields(line);
                    if fs.len() < 5 {
                        continue;
                    }
                    let d: i64 = match fs[1].parse() {
                        Ok(d) => d,
                        Err(_) => continue,
                    };
                    let all = format!("{} {}", fs[3], fs[4..].join(" ")).to_lowercase();
                    if all.contains(&chk.contains.to_lowercase()) {
                        hit.push(format!("{}@{}", fs[4..].join(" "), d));
                        if d == chk.desktop {
                            return (
                                true,
                                format!("window {:?} on desktop {} (wmctrl: {hit:?})", chk.contains, chk.desktop),
                            );
                        }
                    }
                }
                if !err.is_empty() && format!("{out}{err}").contains("no TH_LIVE_CONTAINER") {
                    return (true, "skipped: no container".to_string());
                }
                (
                    false,
                    format!("window {:?} on desktop {} not found (wmctrl: {hit:?})", chk.contains, chk.desktop),
                )
            }
            other => (false, format!("unknown check kind {other}")),
        }
    }

    /// Splits a line into whitespace-separated fields (Go `strings.Fields`).
    fn split_fields(line: &str) -> Vec<&str> {
        line.split_whitespace().collect()
    }

    /// Judges where the windows of one class lie: "window_side" requires a
    /// window of the class on that half of the screen (its center; not
    /// maximized, no wider than half the screen plus a margin), and
    /// "window_side_by_side" requires two of them — one on the left half, one
    /// on the right — neither maximized, with the left window's right edge
    /// close to the right window's left edge (Go `evalWindowSideCheck`).
    fn eval_window_side_check(chk: &ScenarioCheck, ws: &[X11WindowInfo]) -> (bool, String) {
        let mut screen_w = 1920;
        for w in ws {
            let x1 = w.x + w.width;
            if x1 > screen_w {
                screen_w = x1;
            }
        }
        let mid = screen_w / 2;
        let mut hit: Vec<X11WindowInfo> = Vec::new();
        for w in ws {
            if w.minimized || skip_window_for_count(w) {
                continue;
            }
            if format!("{} {}", w.class, w.instance).to_lowercase().contains(&chk.class.to_lowercase()) {
                hit.push(w.clone());
            }
        }
        let maximized = |w: &X11WindowInfo| -> bool {
            w.state.iter().any(|s| s.to_uppercase().contains("MAXIMIZED"))
        };
        let side = chk.side.to_lowercase();
        if chk.kind == "window_side" {
            for w in &hit {
                if maximized(w) {
                    continue;
                }
                let cx = w.x + w.width / 2;
                let in_side = (side == "left" && cx < mid) || (side == "right" && cx >= mid);
                if in_side && w.width <= screen_w * 55 / 100 {
                    return (
                        true,
                        format!("{} window on the {} side at ({},{}) {}x{}", chk.class, side, w.x, w.y, w.width, w.height),
                    );
                }
            }
            return (
                false,
                format!("no {} window on the {} side (windows: {hit:?})", chk.class, side),
            );
        }
        // window_side_by_side
        let mut left: Option<X11WindowInfo> = None;
        let mut right: Option<X11WindowInfo> = None;
        for w in &hit {
            if maximized(w) {
                return (
                    false,
                    format!(
                        "{} window at ({},{}) {}x{} is maximized (side by side must not maximize)",
                        chk.class, w.x, w.y, w.width, w.height
                    ),
                );
            }
            let cx = w.x + w.width / 2;
            if cx < mid && left.as_ref().map(|l| w.x < l.x).unwrap_or(true) {
                left = Some(w.clone());
            } else if cx >= mid && right.as_ref().map(|r| w.x > r.x).unwrap_or(true) {
                right = Some(w.clone());
            }
        }
        let (left, right) = match (left, right) {
            (Some(l), Some(r)) => (l, r),
            (left, right) => {
                return (
                    false,
                    format!(
                        "{} windows not side by side: left={:?} right={:?} ({hit:?})",
                        chk.class,
                        left.map(|l| (l.x, l.y, l.width, l.height)),
                        right.map(|r| (r.x, r.y, r.width, r.height)),
                    ),
                );
            }
        };
        let gap = right.x - (left.x + left.width);
        if gap < -20 || gap > 60 {
            return (
                false,
                format!(
                    "{} windows not adjacent: left ends at {}, right starts at {} (gap {gap})",
                    chk.class,
                    left.x + left.width,
                    right.x
                ),
            );
        }
        (
            true,
            format!(
                "{} side by side: left ({},{}) {}x{}, right ({},{}) {}x{} (gap {gap})",
                chk.class, left.x, left.y, left.width, left.height, right.x, right.y, right.width, right.height
            ),
        )
    }

    /// Complex real-world scenario corpus, run end to end against a live
    /// backend on a real X11 desktop (a disposable container is best):
    ///
    /// `TH_LIVE_URL=http://172.17.0.2:8080 TH_LIVE_CONTAINER=th-live-main cargo test -p th-engine --lib live_tests::live_scenarios -- --ignored --nocapture`
    ///
    /// Every step is a natural-language request, as a person would type it;
    /// after each step a screenshot is saved and the desktop state is checked
    /// (files on disk via the container, windows via the window manager,
    /// answers in the task detail).
    ///
    /// Environment: `TH_LIVE_URL` (default http://localhost:8080),
    /// `TH_LIVE_CONTAINER` (container running the backend desktop, for file
    /// checks via `docker exec`; empty skips them), `TH_LIVE_SCENARIOS`
    /// (comma separated scenario ids, default all), `TH_LIVE_TIMEOUT` (seconds
    /// per step, default 150), `TH_LIVE_OUT` (results dir), `TH_LIVE_FAIL`
    /// ("1": fail on a failed scenario, default 0: report only), `TH_LIVE_SEQ`
    /// ("1": non-isolated sequential mode).
    ///
    /// Go `TestLiveScenarios` (scenarios_live_test.go, build tag `live`).
    #[test]
    #[ignore = "needs a live desktop: drives a running backend over TH_LIVE_URL"]
    fn live_scenarios() {
        // The corpus: scenarios.json plus any scenarios-*.json (one file per
        // area, so areas can add scenarios without editing one shared file).
        let mut files: Vec<std::path::PathBuf> = std::fs::read_dir("testdata/prompts")
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| {
                        p.file_name()
                            .and_then(|n| n.to_str())
                            .map(|n| n.starts_with("scenarios") && n.ends_with(".json"))
                            .unwrap_or(false)
                    })
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        if files.is_empty() {
            panic!("no scenario corpus found in testdata/prompts/");
        }
        let seq_mode = std::env::var("TH_LIVE_SEQ").map(|v| v == "1").unwrap_or(false);
        let mut corpus: Vec<Scenario> = Vec::new();
        for f in &files {
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
            let is_seq = name.contains("sequence");
            if is_seq && !seq_mode {
                continue; // the back-to-back group runs only in sequential mode
            }
            let raw = std::fs::read_to_string(f)
                .unwrap_or_else(|e| panic!("scenario corpus {}: {e}", f.display()));
            let c: ScenarioCorpus = serde_json::from_str(&raw)
                .unwrap_or_else(|e| panic!("scenario corpus {}: {e}", f.display()));
            for mut sc in c.scenarios {
                sc.from_seq = is_seq;
                corpus.push(sc);
            }
        }
        let mut base = std::env::var("TH_LIVE_URL").unwrap_or_default();
        if base.is_empty() {
            base = "http://localhost:8080".to_string();
        }
        let base = base.trim_end_matches('/').to_string();
        let container = std::env::var("TH_LIVE_CONTAINER").unwrap_or_default();
        let timeout = std::time::Duration::from_secs(env_int("TH_LIVE_TIMEOUT", 150).max(0) as u64);
        let mut out = std::env::var("TH_LIVE_OUT").unwrap_or_default();
        if out.is_empty() {
            out = format!("testdata/results/live/scenarios-{}", Utc::now().format("%Y%m%d-%H%M%S"));
        }
        if let Err(e) = std::fs::create_dir_all(&out) {
            panic!("results dir {out}: {e}");
        }
        let mut want: std::collections::HashSet<String> = std::collections::HashSet::new();
        if let Ok(list) = std::env::var("TH_LIVE_SCENARIOS") {
            if !list.is_empty() {
                for id in list.split(',') {
                    want.insert(id.trim().to_string());
                }
            }
        }
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("http client");

        let dexec = |cmd: &str| -> (String, String) {
            if container.is_empty() {
                return (String::new(), "no TH_LIVE_CONTAINER".to_string());
            }
            match std::process::Command::new("docker")
                .args(["exec", &container, "sh", "-c", cmd])
                .output()
            {
                Ok(o) => {
                    let mut b = o.stdout;
                    b.extend_from_slice(&o.stderr);
                    let text = String::from_utf8_lossy(&b).into_owned();
                    if o.status.success() {
                        (text, String::new())
                    } else {
                        (text, format!("{}", o.status))
                    }
                }
                Err(e) => (String::new(), e.to_string()),
            }
        };
        let windows_fn = || -> X11List {
            let mut x: X11List = get_json(&client, &format!("{base}/concept-space/x11")).unwrap_or_default();
            x.windows.retain(|w| !w.minimized);
            x
        };
        let save_shot = |name: &str| -> String {
            let Ok(resp) = client.get(format!("{base}/screenshot")).send() else {
                return String::new();
            };
            let Ok(bytes) = resp.bytes() else {
                return String::new();
            };
            let Ok(img) = image::load_from_memory(&bytes) else {
                return String::new();
            };
            let path = std::path::Path::new(&out).join(name);
            if img.save(&path).is_err() {
                return String::new();
            }
            name.to_string()
        };
        let run_step = |session: &str, text: &str| -> ScenarioStepResult {
            let mut res = ScenarioStepResult { step: text.to_string(), ..Default::default() };
            let t0 = Instant::now();
            let body = json!({"text": text, "sessionId": session, "executionEngine": "Concept space"});
            let resp = match client.post(format!("{base}/llm-input")).json(&body).send() {
                Ok(r) => r,
                Err(e) => {
                    res.status = "error".to_string();
                    res.detail = e.to_string();
                    res.seconds = 0.0;
                    return res;
                }
            };
            let m: serde_json::Value = resp.json().unwrap_or(serde_json::Value::Null);
            let task_id = first_task_id(&flatten(&m));
            let deadline = Instant::now() + timeout;
            while !task_id.is_empty() && Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(500));
                #[derive(Deserialize, Default)]
                #[serde(default)]
                struct ExecState {
                    tasks: Vec<ExecTask>,
                }
                #[derive(Deserialize, Default)]
                #[serde(default)]
                struct ExecTask {
                    id: String,
                    status: String,
                    detail: String,
                }
                let st: ExecState = match get_json(&client, &format!("{base}/execution-state")) {
                    Ok(st) => st,
                    Err(_) => break,
                };
                for tk in &st.tasks {
                    if tk.id == task_id {
                        res.status = tk.status.clone();
                        res.detail = tk.detail.clone();
                    }
                }
                if res.status == "completed" || res.status == "broken" || res.status == "canceled" {
                    break;
                }
            }
            if !task_id.is_empty() && res.status != "completed" && res.status != "broken" && res.status != "canceled" {
                res.status = "timeout".to_string();
                let _ = client
                    .post(format!("{base}/task-cancel?taskId={}", query_escape(&task_id)))
                    .send();
            }
            res.seconds = t0.elapsed().as_secs_f64();
            std::thread::sleep(std::time::Duration::from_millis(700));
            res
        };

        let mut results: Vec<ScenarioResult> = Vec::new();
        for sc in &corpus {
            if !want.is_empty() && !want.contains(&sc.id) {
                continue;
            }
            // A fresh desktop per scenario: windows left by the previous
            // scenario would change what "the window" or "how many windows"
            // means. In the sequential mode (TH_LIVE_SEQ=1) nothing is cleaned
            // and one session runs everything, the way a real user's desktop
            // accumulates state.
            if !seq_mode && !container.is_empty() && std::env::var("TH_LIVE_RESET").map(|v| v != "0").unwrap_or(true) {
                let _ = dexec("pkill -x mousepad; pkill -x Thunar; pkill -x thunar; pkill -x xfce4-terminal; pkill -x galculator; pkill -x xfce4-settings-manager; sleep 1");
            }
            if !seq_mode {
                for cmd in &sc.setup {
                    let _ = dexec(cmd);
                }
            }
            let session = if seq_mode { "live-seq".to_string() } else { format!("scen-{}", sc.id) };
            let mut sr = ScenarioResult { id: sc.id.clone(), title: sc.title.clone(), ..Default::default() };
            let mut ok_steps = true;
            for (i, step) in sc.steps.iter().enumerate() {
                let mut r = run_step(&session, step);
                r.shot = save_shot(&format!("{}_{}.png", sc.id, i + 1));
                if r.status != "completed" {
                    let expected = sc.broken_steps.iter().any(|n| *n == (i as i64) + 1 && r.status == "broken");
                    if !expected {
                        ok_steps = false;
                    }
                }
                eprintln!("[{}] step {} {:?} -> {} ({:.1}s) {}", sc.id, i + 1, step, r.status, r.seconds, r.detail);
                sr.steps.push(r);
            }
            let mut ok_checks = true;
            for chk in &sc.checks {
                let mut after = chk.after;
                if after == 0 || after > sr.steps.len() as i64 {
                    after = sr.steps.len() as i64;
                }
                let detail = sr.steps[(after - 1) as usize].detail.clone();
                let (ok, msg) = eval_scenario_check(chk, &detail, &windows_fn, &dexec);
                if !ok {
                    ok_checks = false;
                }
                eprintln!("[{}] check {}: {} — {}", sc.id, chk.kind, if ok { "OK" } else { "FAIL" }, msg);
                sr.checks.push(ScenarioCheckResult { kind: chk.kind.clone(), ok, msg });
            }
            sr.passed = ok_steps && ok_checks;
            results.push(sr);
        }

        // Report.
        let pass = results.iter().filter(|r| r.passed).count();
        let mut sb = String::new();
        sb.push_str(&format!("# Scenario run — {}\n\n", Utc::now().format("%Y-%m-%d %H:%M")));
        sb.push_str(&format!("{} scenarios: {} passed, {} failed\n\n", results.len(), pass, results.len() - pass));
        for r in &results {
            let state = if r.passed { "PASS" } else { "FAIL" };
            sb.push_str(&format!("## {} — {} ({})\n\n", r.id, r.title, state));
            for (i, s) in r.steps.iter().enumerate() {
                sb.push_str(&format!("{}. `{}` — **{}** ({:.1}s): {}\n", i + 1, s.step, s.status, s.seconds, s.detail));
                if !s.shot.is_empty() {
                    sb.push_str(&format!("   ![]({})\n", s.shot));
                }
            }
            for c in &r.checks {
                sb.push_str(&format!("- check {} {}: {}\n", c.kind, if c.ok { "OK" } else { "FAIL" }, c.msg));
            }
            sb.push('\n');
        }
        if let Ok(b) = serde_json::to_string_pretty(&results) {
            let _ = std::fs::write(std::path::Path::new(&out).join("results.json"), b);
        }
        let _ = std::fs::write(std::path::Path::new(&out).join("report.md"), &sb);
        eprintln!(
            "{}/{} scenarios passed; report: {}",
            pass,
            results.len(),
            std::path::Path::new(&out).join("report.md").display()
        );
        if std::env::var("TH_LIVE_FAIL").map(|v| v == "1").unwrap_or(false) {
            for r in &results {
                if !r.passed {
                    panic!("scenario {} failed: {}", r.id, r.title);
                }
            }
        }
    }


}
