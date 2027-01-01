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
            chain.reporter().update_subtask(&task.id, 1, "Undo the previous task", true, None);
            if let Err(err) = undo_previous(ctx, task, deps, &s) {
                // "nothing to take back" is an answer to the undo, not a
                // failure.
                if err.to_string().starts_with("nothing to take back") {
                    chain.reporter().update_task_status(&task.id, STATUS_COMPLETED, &err.to_string());
                    return Ok(());
                }
                chain.reporter().update_task_status(&task.id, STATUS_BROKEN, &err.to_string());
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
                if !page_element_kind_word(&task.previous_message).is_empty() && leading_action_word(&rest).is_empty() {
                    fixed_opt = complete_correction(s.graph(), &rest, &task.previous_message);
                }
                if let Some(fixed) = fixed_opt {
                    logf(format!(
                        "correction {request:?} read as {fixed:?} (the previous request done differently)"
                    ));
                    request = fixed;
                    frame = parse_semantics(s.graph(), &request);
                } else if resolve_local_ctx(s.graph(), &rest, &ResolveContext::default()).is_some() {
                    logf(format!(
                        "correction {request:?} read as {rest:?} (replaces the previous request {:?})",
                        task.previous_message
                    ));
                    request = rest;
                    frame = parse_semantics(s.graph(), &request);
                } else if let Some(fixed) = complete_correction(s.graph(), &rest, &task.previous_message) {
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
                    logf(format!("resume {request:?} read as {cmd:?} (the next goal left undone)"));
                    request = cmd;
                    resumed_goal = Some(goal);
                    frame = parse_semantics(s.graph(), &request);
                }
                None => {
                    return finish_semantic_task(&s, &task.id, &request, Some(frame.clone()), &msg);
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
                    logf(format!("feedback correction {:?} read as {corrected:?}", fb.correction));
                    request = corrected;
                    frame = parse_semantics(s.graph(), &request);
                }
            }
        }
        // A message that only states something to keep is applied to semantic
        // memory and answered: there is no desktop action in it.
        if semantic_only_kind(&frame) {
            return finish_semantic_task(&s, &task.id, &request, Some(frame.clone()), "");
        }
        // A remembered name or place is put into the request before it is read.
        if frame.kind != SEM_QUESTION {
            let (expanded, ok) = s.memory().expand_remembered(&request);
            if ok {
                logf(format!("remembered name expanded in {request:?}: {expanded:?}"));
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
            s.memory().update_goal(&tg.id, |g| g.parent_id = resumed_id.clone());
        }
        // A request that is one calculation is done on the calculator as a
        // calculation — its keys, =, the result read from the display.
        if let Some(expr) = calc_expr(&request) {
            let sub = subgoal_for(&s, &task.id, task_goal.as_ref(), &request, Some(&frame));
            let mut rn = calc_runner(&s, &task.id, &request, Some(rep.clone()), Some(sess.clone()));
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
            let mut rn = calc_runner(&s, &task.id, &request, Some(rep.clone()), Some(sess.clone()));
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
            let mut rn = calc_runner(&s, &task.id, &request, Some(rep.clone()), Some(sess.clone()));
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
            let mut last_created: Option<created_thing> = None;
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
                    let sub = subgoal_for(&s, &task.id, task_goal.as_ref(), &clause, Some(&c_frame));
                    complete_goal_if(Some(s.memory()), sub.as_ref(), &msg);
                    results.push(format!("{}. {} — {}", i + 1, clause, msg));
                    continue;
                }
                if let Some(expr) = calc_expr(&clause) {
                    let sub = subgoal_for(&s, &task.id, task_goal.as_ref(), &clause, Some(&c_frame));
                    chain.reporter().update_subtask(
                        &task.id,
                        1,
                        &format!("Task {} of {}: calculate {expr}", i + 1, clauses.len()),
                        true,
                        None,
                    );
                    let mut rn =
                        calc_runner(&s, &task.id, &format!("calculate {expr}"), cdeps.reporter.clone(), cdeps.session.clone());
                    match rn.calculate(ctx, &expr) {
                        Err(err) => {
                            fail_goal_if(Some(s.memory()), sub.as_ref(), &err.to_string());
                            fail_goal_if(Some(s.memory()), task_goal.as_ref(), &err.to_string());
                            results.push(format!("{}. {} — {}", i + 1, clause, err));
                            let joined = results.join("; ");
                            chain.reporter().update_task_status(&task.id, STATUS_BROKEN, &joined);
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
                            let sub = subgoal_for(&s, &task.id, task_goal.as_ref(), &clause, Some(&c_frame));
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
                                    chain.reporter().update_task_status(&task.id, STATUS_BROKEN, &joined);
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
                    chain.reporter().update_task_status(&task.id, STATUS_COMPLETED, &results.join("; "));
                    return Ok(());
                }
                // A conditional clause ("if the terminal is open, close it"):
                // the condition is checked right before its step.
                let mut report_clause = orig_clause.clone();
                let mut cond_note = String::new();
                if let Some((action, cond, negate)) = split_conditional_clause(&clause) {
                    let (holds, subj_name, why, ok) =
                        condition_holds_now(ctx, &s, deps, &cond, negate, &action);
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
                        let mut act = action.clone();
                        if has_bare_pronoun(&act) && !subj_name.is_empty() {
                            act = replace_pronoun(&act, &subj_name);
                        } else if !subj_name.is_empty()
                            && resolve_local_ctx(
                                s.graph(),
                                &act,
                                &ResolveContext { whole: request.clone(), ..Default::default() },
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
                if let Some(eff) = possessive_request(&clause, &resolution_subject(s.graph(), last.as_ref())) {
                    logf(format!("clause {clause:?} read as {eff:?} (possessive from the step before)"));
                    clause = eff;
                    c_frame = parse_semantics(s.graph(), &clause);
                }
                // "search for linux kernel, open the official website".
                let subj = resolution_subject(s.graph(), last.as_ref());
                if !subj.is_empty() && bare_official_site(&clause) {
                    let eff = with_official_site_of(&clause, &subj);
                    if eff != clause {
                        logf(format!("clause {clause:?} read as {eff:?} (official website of the step before)"));
                        clause = eff;
                        c_frame = parse_semantics(s.graph(), &clause);
                    }
                }
                // "open the menu and close it": a bare pronoun is the thing
                // the task before was about. A clause that names no target of
                // its own is done on the same thing.
                if has_bare_pronoun(&clause) {
                    let tgt = pronoun_target(&clause, last.as_ref(), last_created.as_ref());
                    if !tgt.is_empty() && !clause_owns_pronoun_object(s.graph(), &clause) {
                        clause = replace_pronoun(&clause, &tgt);
                        c_frame = parse_semantics(s.graph(), &clause);
                    }
                } else if let Some(l) = &last {
                    if resolve_local_ctx(
                        s.graph(),
                        &clause,
                        &ResolveContext { whole: request.clone(), ..Default::default() },
                    )
                    .is_none()
                        && !leading_action_word(&clause).is_empty()
                    {
                        if let Some(eff) = complete_with(s.graph(), &clause, &l.concept_name, &where_of(Some(l))) {
                            logf(format!("clause {clause:?} read as {eff:?} (subject from the step before)"));
                            clause = eff;
                            c_frame = parse_semantics(s.graph(), &clause);
                        }
                    }
                }
                // "move one terminal to the left and one to the right": the
                // second clause carries the placement verb over.
                if let Some(eff) = carried_placement_clause(s.graph(), &clause, last.as_ref(), &request) {
                    logf(format!("clause {clause:?} read as {eff:?} (the placement of the step before)"));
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
                    if clause_is_bare_enter(s.graph(), &clause) && step_submitted_with_enter(s.graph(), l) {
                        let msg = "already done by the step before: the address was submitted with Enter";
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
                        } else if res_names_other_program(&s, Some(r)) {
                            in_terminal = false;
                        }
                        last = Some(r.clone());
                        if let Some(made) = created_thing_from(&s, Some(r)) {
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
                    chain.reporter().update_task_status(&task.id, STATUS_BROKEN, &joined);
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
                    chain
                        .reporter()
                        .update_task_status(&task.id, &chain.last_status(), &results.join("; "));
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
            chain.reporter().update_task_status(&task.id, STATUS_COMPLETED, &results.join("; "));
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
            "another" | "second" | "third" | "fourth" | "new" | "additional" | "extra" | "more" | "again" => {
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
    [" called ", " named ", " with the name "].iter().any(|p| low.contains(p))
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
    format!("{}{} window{}", &clause[..i], name, &clause[end.min(clause.len())..])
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

/// Whether the resolution is about a terminal.
pub fn r_names_terminal(s: &Space, res: Option<&Resolution>) -> bool {
    let Some(res) = res else {
        return false;
    };
    s.graph().is_a(&res.concept_id, "desktop.terminal") || s.graph().is_a(&res.act_on, "desktop.terminal")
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

    fn update_action(&self, task_id: &str, subtask_id: i32, action_index: i32, action: Map<String, Value>) {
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
        self.0.reporter.as_ref().and_then(|r| r.get_user_assist(task_id))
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
    run_one_in_context(ctx, task, deps, s, request, index, total, in_terminal, request, hints)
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
    run_one_part(ctx, task, deps, s, request, index, total, in_terminal, context_of, hints, false)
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
    run_one_part(ctx, task, deps, s, request, index, total, false, context_of, None, true)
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
fn capture_fn(sess: &Arc<dyn Session>) -> Arc<dyn Fn(&Ctx) -> anyhow::Result<Arc<Frame>> + Send + Sync> {
    let sess = sess.clone();
    Arc::new(move |ctx: &Ctx| sess.capture_screenshot(ctx))
}

/// The window-list capability of a session, as a runner closure.
fn windows_fn(sess: &Arc<dyn Session>) -> Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> {
    let sess = sess.clone();
    Arc::new(move |ctx: &Ctx| sess.windows_json(ctx))
}

/// The cursor as the X server reports it, when the session answers (Go's
/// `sessionCursor`).
pub(crate) fn session_cursor(sess: &Arc<dyn Session>) -> Box<dyn Fn() -> Option<Point> + Send + Sync> {
    let sess = sess.clone();
    Box::new(move || {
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
        cursor: Some(Box::new(|| host_cursor())),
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

/// The input library's own motion (the fallback after a warp).
pub(crate) fn mouse_to_library(x: i32, y: i32) {
    let disp = th_config::display();
    let _ = th_x11::move_to(&disp, x, y);
    let _ = th_x11::move_smooth(&disp, x, y);
}

/// Releases a stuck left button.
pub(crate) fn robotgo_toggle_up() -> anyhow::Result<()> {
    th_x11::toggle(&th_config::display(), "left", "up").map_err(|e| anyhow::anyhow!("{e}"))
}

fn key_mods(mods: Option<&[String]>) -> Vec<&str> {
    mods.map(|m| m.iter().map(|s| s.as_str()).collect()).unwrap_or_default()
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
    fn run_sync(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
        let output = run_shell_command(ctx, command)?;
        if !output.status.success() {
            anyhow::bail!("{command}: {}: {}", output.status, String::from_utf8_lossy(&output.stdout).trim());
        }
        Ok(())
    }

    /// Executes a command line on this computer, the way a user would in a
    /// terminal: in the desktop's session, detached from the engine so that
    /// programs keep running. A command that dies within a moment is an error,
    /// with what it printed.
    fn run(&self, _ctx: &Ctx, command: &str) -> anyhow::Result<()> {
        let mut child = shell_command(command)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        // Wait up to 700 ms: a command that already failed is reported with
        // its output; one still running is up.
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if status.success() {
                        return Ok(());
                    }
                    let out = child.wait_with_output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
                    anyhow::bail!("{command}: {status}: {}", out.trim());
                }
                Ok(None) => {
                    if start.elapsed() >= Duration::from_millis(700) {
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
    ensure_session_bus();
    let mut cmd = std::process::Command::new("sh");
    cmd.arg("-c").arg(command);
    cmd.env("DISPLAY", th_config::display());
    cmd.process_group(0);
    cmd
}

/// Runs `sh -c` to completion, killing the whole process group on timeout (a
/// killed `sh` must take the tool it spawned with it).
fn run_shell_command(ctx: &Ctx, command: &str) -> anyhow::Result<std::process::Output> {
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
    Ok(std::process::Output { status, stdout, stderr: Vec::new() })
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
        let Some(name) = e.file_name().into_string().ok() else { continue };
        if !name.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            continue;
        }
        let Ok(raw) = std::fs::read(format!("/proc/{name}/environ")) else { continue };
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
            deps.cursor = Some(Box::new(|| None));
        }
        if deps.emit.is_none() {
            if let Some(rep) = deps.reporter.clone() {
                deps.emit = Some(Arc::new(move |snap: &Snapshot| {
                    rep.emit("conceptSpace", serde_json::to_value(snap).unwrap_or(Value::Null));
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
        let host_actuator = deps.host_actuator || deps.actuator.as_ref().is_some_and(|a| a.is_host());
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
// Runner::run — the episode loop (Go `Runner.Run`, engine.go 1244-2311)
// ---------------------------------------------------------------------------

impl Runner {
    /// Executes the whole episode and reports a terminal task status. The
    /// goal is reached through the plans the concept graph offers for it; each
    /// plan is tried on recognized instances until an expectation confirms it.
    pub fn run(&mut self, ctx: &Ctx) -> anyhow::Result<()> {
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
            self.s.start_sentinel(self.deps.capture.clone().expect("capture"), default_sentinel_config());
        }
        // The world timeline spans episodes: mark where this one begins.
        let ep_request = self.ep_ref().request.clone();
        self.s.memory().record_event("task-start", "", "", &format!("request: {ep_request}"), 0);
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
            let mut frame = self.ep_ref().semantics.as_deref().cloned().unwrap_or_default();
            self.bind_semantic_context(&mut frame);
            self.ep_mut().semantics = Some(Box::new(frame));
        }
        if let Some(h) = &self.deps.hints {
            if !h.is_empty() {
                self.s.set_visual_hints(Some(h.clone()));
            }
        } else if let Some(v) = self.ep_ref().semantics.as_ref().and_then(|s| s.visual.clone()) {
            self.s.set_visual_hints(Some(*v));
        }
        if let Some(sem) = self.ep_ref().semantics.as_deref().cloned() {
            self.s.memory().apply_semantics(&sem, &self.deps.task_id, &self.ep_ref().id);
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
                    question: Some(Box::new(q.clone())),
                    by: "local".to_string(),
                    ..Default::default()
                });
                self.event(
                    "resolve",
                    &q.about,
                    "local",
                    &format!("a question about the {}: a fact the concept space knows how to read", name.to_lowercase()),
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
                    question: Some(Box::new(q.clone())),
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
            return self.fail(
                ctx,
                &format!(
                    "could not map the request to a known concept; known targets: {}",
                    self.taskable_names().join(", ")
                ),
            );
        };
        // What the request names by state is bound to what earlier steps made.
        self.bind_artifact_context(&mut res);
        self.ep_mut().target = Some(Box::new(res.clone()));
        self.s.set_look_target(&res.concept_id);
        // A described look says what context it is looked for in.
        if let Some(kind) = res.params.get("scope").and_then(|v| v.as_str()) {
            if !kind.is_empty() {
                let win = res.params.get("window").and_then(|v| v.as_str()).unwrap_or("");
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
                let why = format!("not done: it would break what you asked me to keep ({:?})", blocked.text);
                self.event("judge", &res.concept_id, "", &why);
                return self.fail(ctx, &why);
            }
        }
        // Before anything is tried: can this be at all, and what would a
        // mistake cost?
        let why = self.realism(&res);
        if !why.is_empty() {
            self.event("judge", &res.concept_id, "", &why);
            return self.fail(ctx, &why);
        }
        let (level, cwhy) = self.criticality(&res);
        if critical_rank(&level) >= 3 && !confirmed(&self.deps.request) {
            self.event("judge", &res.concept_id, "", &format!("refused without confirmation: {cwhy}"));
            return self.fail(
                ctx,
                &format!(
                    "{cwhy} — {}. Nothing was done; ask again with an explicit confirmation to do it anyway",
                    res.action_name
                ),
            );
        }
        // Explicit unlock / log in request ("unlock", "unlock the lock screen").
        if res.concept_id == "de.lock-screen" || res.action_id == "act.unlock" {
            let obs = self.observe(ctx, true);
            if obs.is_none() && ctx.is_done() {
                return self.cancel(ctx);
            }
            if !self.on_screen("de.lock-screen") || !obs.as_ref().is_some_and(|o| lock_screen_covers(o)) {
                return self.finish(STATUS_COMPLETED, "screen is already unlocked");
            }
            if self.unlock_screen(ctx) {
                return self.finish(STATUS_COMPLETED, "unlocked the lock screen");
            }
            return self.fail(ctx, "lock screen is still active after unlock attempts");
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
            return self.fail(
                ctx,
                &format!(
                    "{}: the policy of the {} could not be written and read back, so its telemetry and AI features are not confirmed off",
                    self.ep_ref().request,
                    res.concept_name
                ),
            );
        }
        // Updating the packages: a person opens a terminal and runs the update
        // there, visibly.
        if (res.action_id == "act.update" || res.action_id == "act.upgrade") && !self.deps.behind_the_scenes {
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
        // Working with a downloaded file.
        let (did, err) = self.artifact_step(ctx, &res);
        if did {
            return err;
        }
        // Working with the file system ("go to downloads", "list all dirs").
        let (did, err) = self.filesystem_step(ctx, &res);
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
        let (did, err) = self.interpreter_step(ctx, &res);
        if did {
            return err;
        }
        // A program that runs inside a terminal (vim, neovim, nano, htop).
        let (did, err) = self.terminal_program_step(ctx, &res);
        if did {
            return err;
        }
        // The official website of a program.
        let (did, err) = self.official_website_step(ctx, &res);
        if did {
            return err;
        }
        // Downloading a program.
        let (did, err) = self.download_program_step(ctx, &res);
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
        if res.params.get("unknownProgram").and_then(|v| v.as_bool()).unwrap_or(false)
            && (res.action_id == "act.open" || res.action_id == "act.run")
        {
            return self.handle_unknown_program(ctx, &res);
        }
        // Search on the web, or a file/folder on this computer's disk.
        if (res.action_id == "act.find" || res.action_id == "act.search") && res.params.contains_key("query") {
            if res.params.get("web").and_then(|v| v.as_bool()).unwrap_or(false) {
                return self.web_search(ctx, &res);
            }
            return self.find_in_filesystem(ctx, &res);
        }
        // A lock screen hides the desktop: get past it before anything is tried.
        if !self.unlock_if_locked(ctx) {
            return self.fail(
                ctx,
                "the screen is locked and could not be unlocked: no desktop password is configured (DESKTOP_PASSWORD) and no session unlock command worked",
            );
        }
        // A request that works in the browser: another window may cover it; a
        // person brings the browser window to the front first.
        if browser_page_hook(Some(&res)) {
            self.bring_to_front(ctx, "desktop.web-browser", "web browser");
        }
        // Showing the time / panel clock.
        if (res.concept_id == "de.panel-clock" || res.concept_id == "time" || res.concept_id == "fn.show-time")
            && (res.action_id == "act.open" || res.action_id == "act.click" || res.action_id == "act.ask")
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
                    if res.params.get("newTab").and_then(|v| v.as_bool()).unwrap_or(false) {
                        return self.close_new_browser_tabs(ctx, &res);
                    }
                    if res.params.get("others").and_then(|v| v.as_bool()).unwrap_or(false) {
                        return self.close_other_browser_tabs(ctx, &res);
                    }
                    if let Some(n) = res.params.get("count").and_then(|v| v.as_i64()) {
                        if n > 1 {
                            let previous = res.params.get("previous").and_then(|v| v.as_bool()).unwrap_or(false);
                            return self.close_browser_tabs(ctx, &res, n as i32, previous);
                        }
                    }
                    if res.params.get("select").and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty()) {
                        return self.close_named_browser_tab(ctx, &res);
                    }
                    if res.params.get("tabPos").and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty()) {
                        return self.close_named_browser_tab(ctx, &res);
                    }
                    return self.close_browser_tab(ctx, &res);
                }
            }
            "act.new-tab" => {
                if self.s.graph().is_a(&act_on, "desktop.web-browser") || act_on == "desktop.web-browser" {
                    if let Some(obs) = self.action_observation() {
                        if !self.browser_windows(&obs).is_empty() {
                            return self.open_browser_tabs(ctx, &res);
                        }
                    }
                }
            }
            "act.reopen-tab" => {
                if self.s.graph().is_a(&act_on, "desktop.web-browser") || act_on == "desktop.web-browser" {
                    return self.reopen_browser_tab(ctx, &res);
                }
            }
            "act.new-window" => {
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
                return self.close_all(ctx, &res, false, res.action_id == "act.close-others" || except);
            }
            "act.minimize-all" | "act.show-desktop" => return self.close_all(ctx, &res, true, false),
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
                    self.open_baseline = self.visible_program_windows(&obs, &res.concept_id).len() as i32;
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
                            let shown = self.show_minimized(ctx, &res.concept_id, &res.concept_name);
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
                            return self.fail(
                                ctx,
                                &format!(
                                    "{} runs minimized ({}) but its window could not be shown again",
                                    res.concept_name,
                                    x11_titles(&min)
                                ),
                            );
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
                    if !min.is_empty() && self.visible_program_windows(&obs, &res.concept_id).is_empty() {
                        let (ok, why) = self.restore_minimized_window(ctx, &min[0], &res.concept_name);
                        if ok {
                            return self.finish(
                                STATUS_COMPLETED,
                                &format!("{}: {} was minimized; {why}", self.ep_ref().request, res.concept_name),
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
                        &format!("{}: {} was already open; {why}", self.ep_ref().request, res.concept_name),
                    );
                }
            }
            let mut what = format!("already so — {} is on screen, nothing to do", res.concept_name);
            if matches!(
                res.action_id.as_str(),
                "act.close" | "act.close-all" | "act.minimize" | "act.minimize-all" | "act.show-desktop"
            ) {
                what = format!("nothing to {} — no {} is on screen", res.action_name, res.concept_name);
            }
            return self.finish(STATUS_COMPLETED, &format!("{}: {what}", self.ep_ref().request));
        }
        // A program that refuses to run as root: its known fix is applied
        // first, in the visible terminal (closed after), or the request fails.
        if res.action_id == "act.open" && self.s.graph().is_a(&res.concept_id, "program") && self.any_command_installed(&res.concept_id) {
            let owned = self.term_owned;
            let why = self.allow_root_launch(ctx, &res, &res.concept_id);
            if !why.is_empty() {
                return self.fail(ctx, &why);
            }
            if !owned && self.term_owned {
                self.close_visible_terminal(ctx);
            }
        }
        let mut plans = self.s.plans(&res.action_id, &act_on);
        if plans.is_empty() {
            // The concept space has no way: ask outside for the missing
            // knowledge, then look again.
            self.event("judge", &res.concept_id, "", "no way is known; asking outside for one");
            self.ask_outside(ctx, &res, &act_on);
            plans = self.s.plans(&res.action_id, &act_on);
        }
        self.ep_mut().plans = plans.clone();
        if plans.is_empty() {
            if res.action_id == "act.set" {
                if let Some(v) = res.params.get("value").and_then(|v| v.as_str()) {
                    if let Some(c) = self.s.graph().get(v) {
                        return self.fail(
                            ctx,
                            &format!(
                                "the request is understood — give the {} the {} {} — but the concept space knows no way to set a property yet (it would be done through the desktop's settings; teach that sequence when skills can be learned)",
                                res.concept_name,
                                res.params.get("property").map(|p| p.to_string()).unwrap_or_default(),
                                c.name
                            ),
                        );
                    }
                }
            }
            return self.fail(ctx, &format!("the concept space knows no way to {goal}"));
        }
        for (i, p) in plans.iter().enumerate() {
            let desc = self.describe_plan(p);
            self.event("plan", &res.concept_id, "", &format!("way {}/{}: {desc}", i + 1, plans.len()));
        }

        self.set_phase(PHASE_OBSERVE);
        // A first full observation: what exists on screen decides which ways
        // can be used.
        let obs0 = self.observe(ctx, true);
        if obs0.is_none() && ctx.is_done() {
            return self.cancel(ctx);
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
        if self.dismiss_stray_crash_reporters(ctx, obs0.as_ref().unwrap_or(&Arc::new(Observation::new_shared(0, None, None)))) {
            if let Some(obs) = self.observe(ctx, false) {
                let _ = obs;
            } else if ctx.is_done() {
                return self.cancel(ctx);
            }
        }
        // Backward-chain from the target goal to the current observed state:
        // rank plans by expected utility.
        let de = self.active_de();
        let goal_plans = self.s.backward_plan(&res, &|id| self.on_screen(id), &de);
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
                return self.cancel(ctx);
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
        if (!missing.is_empty() || self.usable_plans(&plans, &res, &act_on).is_empty()) && !removing_goal(&res.action_id) {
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
                        return self.cancel(ctx);
                    }
                    self.subtask(
                        2,
                        &format!("Path step {} of {}: {} ({})", i + 1, path.len(), st.request, st.why),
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
                        return self.fail(ctx, &format!("{goal} needs {} first, and that step did not succeed: {e}", st.request));
                    }
                    let nep = nr.episode();
                    if !nep.outcome.is_empty() && nep.outcome != STATUS_COMPLETED {
                        return self.fail(
                            ctx,
                            &format!("{goal} needs {} first, and that step did not succeed: {}", st.request, nep.summary),
                        );
                    }
                    sleep_ctx(ctx, Duration::from_millis(300));
                }
                if self.observe(ctx, true).is_none() && ctx.is_done() {
                    return self.cancel(ctx);
                }
                // A terminal-hosted program the path just installed is opened
                // now: in a terminal, confirmed by its screen there.
                let (did, err) = self.terminal_program_step(ctx, &res);
                if did {
                    return err;
                }
                plans = self.usable_plans(&self.s.plans(&res.action_id, &act_on), &res, &act_on);
                if plans.is_empty() {
                    let names = self.taskable_names();
                    let shown: Vec<String> = names.iter().take(4).cloned().collect();
                    return self.fail(
                        ctx,
                        &format!(
                            "{goal}: the path ({}) was walked but the goal is still not reachable: {}",
                            reqs.join(", "),
                            shown.join(", ")
                        ),
                    );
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
                    return self.cancel(ctx);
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
                    &format!("Try again (round {}): observe screen and recognize {}", round + 1, res.concept_name),
                    true,
                    None,
                );
                let obs_r = self.observe(ctx, true);
                if obs_r.is_none() && ctx.is_done() {
                    return self.cancel(ctx);
                }
                // The screen is put back in order: a browser tab may have
                // crashed meanwhile, and is restored before the ways are tried.
                self.recover_crashed_tab(ctx, obs_r);
                if !self.unlock_if_locked(ctx) {
                    return self.fail(
                        ctx,
                        "the screen is locked and could not be unlocked: no desktop password is configured (DESKTOP_PASSWORD) and no session unlock command worked",
                    );
                }
            }
            let mut attempt = 0;
            let mut dropped = 0;
            let usable = self.usable_plans(&plans, &res, &act_on);
            for (pi, plan_orig) in usable.iter().enumerate() {
                if ctx.is_done() {
                    return self.cancel(ctx);
                }
                let mut plan = plan_orig.clone();
                // The supervisor: a way that failed twice is not tried a third
                // time — nothing new would come of it.
                let way_key = || format!("{}|{}", plan.edge_id, self.describe_plan(&plan));
                if way_fails.get(&way_key()).copied().unwrap_or(0) >= 2 {
                    let desc = self.describe_plan(&plan);
                    self.event("plan", &res.concept_id, "", &format!("way {desc} dropped: it failed twice"));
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
                    self.close_after(ctx, &Plan { target: C_MENU.to_string(), ..Default::default() });
                    *way_fails.entry(way_key()).or_insert(0) += 2;
                    continue;
                }
                let desc = self.describe_plan(&plan);
                self.event("plan", &res.concept_id, "", &format!("try way {}/{}: {desc}", pi + 1, usable.len()));
                // A menu an earlier way opened is closed before a way that does
                // not use it.
                if pi > 0
                    && self.on_screen(C_MENU)
                    && !self.s.graph().is_a(&plan.target, C_MENU)
                    && plan.target != "desktop.menu-entry"
                {
                    self.close_after(ctx, &Plan { target: C_MENU.to_string(), ..Default::default() });
                }
                let mut cmds = self.commands_for(&res, &plan);
                if plan.primitive == "act.run" && cmds.is_empty() {
                    let desc = self.describe_plan(&plan);
                    self.event("plan", &res.concept_id, "", &format!("way {desc} skipped: no command is known for it"));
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
                    let mut inst: Option<Arc<Instance>> = None;
                    let mut rep: Option<Arc<Instance>> = None;
                    attempt += 1;
                    if plan.primitive == "act.run" && (n as usize) < cmds.len() {
                        plan.params = HashMap::new();
                        let mut p = plan_orig.params.clone();
                        p.insert("cmd".into(), Value::String(cmds[n as usize].clone()));
                        plan.params = p;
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
                                    &format!("the way acts on the {name} on screen, for the {}", res.concept_name),
                                );
                                inst = Some(direct);
                            }
                        }
                        if inst.is_none() && !self.reached.get(&plan.target).copied().unwrap_or(false) {
                            self.reached.insert(plan.target.clone(), true);
                            if self.produce(ctx, &res, &plan) {
                                // What the way needs was brought on screen: look
                                // once more.
                                continue;
                            }
                        }
                        if inst.is_none() {
                            let mut why = self.unknown_representative(ctx, &res, &plan);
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
                        if inst.is_none() && !plan.target.is_empty() && plan.primitive == "act.run" {
                            // The way runs a command where the desktop runs
                            // commands: that place (its run dialog) is acted on.
                            inst = self.recognize(ctx, &plan.target);
                            if inst.is_none() && !self.reached.get(&plan.target).copied().unwrap_or(false) {
                                self.reached.insert(plan.target.clone(), true);
                                if self.produce(ctx, &res, &plan) {
                                    continue;
                                }
                            }
                            if inst.is_none() {
                                notes.push(format!("no {} could be opened to run a command", short_name(&plan.target)));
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
                                .filter(|w| w.app() && self.window_names_program(w, act_on.clone()))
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
                        self.subtask(2, &format!("No instance of {} identified", res.concept_name), false, None);
                        if !self.selector_miss.is_empty() {
                            notes.push(self.selector_miss.clone());
                        }
                        if notes.is_empty() {
                            if self.s.graph().is_a(&act_on, "program") && self.s.graph().has_part_to(&act_on, C_WINDOW) {
                                // A program is on screen through its window: with
                                // no window there is nothing of it to see.
                                notes.push(format!("no window of the {} on screen", res.concept_name));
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
                            inst = self.window_instance_for(&rr, &inst);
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
                    self.subtask(5, &format!("Learned from {} outcome", att.outcome), false, None);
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
                            self.maximize_opened_window(ctx, &res);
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
                            self.maximize_opened_window(ctx, &res);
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
                                            &format!("{}: {desc}; {}", self.ep_ref().request, self.verify_note),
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
                        return self.cancel(ctx);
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
                    *way_fails.entry(way_key()).or_insert(0) += 1;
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
                self.event("judge", &res.concept_id, "", "every way has failed twice: stop here rather than repeat them");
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
                return self.fail(ctx, &msg);
            }
        }
        if notes.is_empty() {
            notes.push("no usable way".to_string());
        }
        if timed_out() {
            notes.push(format!("gave up after {} of trying", fmt_duration_secs(self.deps.max_time)));
        }
        self.fail(ctx, &format!("{goal} did not succeed: {}", uniq_strings(notes).join("; ")))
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
        let obs = self.s.new_observation(Some(img), &windows, cur, has_cursor, latency);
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
            let mut all: Vec<Arc<Instance>> = self.seen.clone();
            all.extend(self.ep_ref().instances.iter().cloned());
            for inst in &all {
                let mut updated = (**inst).clone();
                updated.last_seen = seen_now;
                updated.confirmations += 1;
                let secs = (seen_now - updated.first_seen).num_milliseconds() as f64 / 1000.0;
                updated.posterior = round_to(updated.posterior * 0.995f64.powf(secs), 3);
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
                    kept.push(inst.clone());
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
            kept.sort_by(|a, b| b.posterior.partial_cmp(&a.posterior).unwrap_or(std::cmp::Ordering::Equal));
            seen.sort_by(|a, b| b.posterior.partial_cmp(&a.posterior).unwrap_or(std::cmp::Ordering::Equal));
            self.ep_mut().on_screen = kept.clone();
            self.seen = seen.clone();
            self.s.set_seen_on_screen(kept.clone());
            // Working memory follows what is on screen even when nothing
            // moved: last-seen times stay fresh and anything no longer
            // identified is marked gone.
            self.s.memory().sync_observation(obs.at, &seen, Some(self.s.graph()));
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
            if !self.browser_windows(obs).is_empty() {
                let _ = self.s.ensure_evidence(&Ctx::background(), obs, "web.page", 0);
                let _ = self.s.ensure_prober(&Ctx::background(), obs, "pixel.page-text", "web.page.button", "web.page");
            }
            let _ = self.s.ensure_prober(&Ctx::background(), obs, "pixel.letters", "desktop.label", "desktop.label");
        }
        let mut on_screen: Vec<Arc<Instance>> = Vec::new();
        let mut all: Vec<Arc<Instance>> = Vec::new();
        for c in self.s.graph().concepts() {
            if !c.salient || c.hidden {
                continue;
            }
            if self.env_probed(&c) && !c.probers.is_empty() {
                let _ = self.s.ensure_evidence(&Ctx::background(), obs, &c.id, 0);
            }
            let ev = self.s.new_evaluator(obs);
            for inst in ev.evaluate(&Ctx::background(), &c.id, self.s.config().max_anchors) {
                if inst.identified {
                    on_screen.push(inst.clone());
                }
                all.push(inst);
            }
        }
        on_screen.sort_by(|a, b| b.posterior.partial_cmp(&a.posterior).unwrap_or(std::cmp::Ordering::Equal));
        self.ep_mut().on_screen = on_screen.clone();
        self.ep_mut().instances = all.clone();
        self.seen = on_screen.clone();
        self.s.set_seen_on_screen(on_screen);
        self.s.memory().sync_observation(obs.at, &all, Some(self.s.graph()));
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
        let cmd = self.plan.params.get("cmd").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if !cmd.is_empty() {
            let cmd_hit = hit || att.outcome != "error";
            let act_on = self.ep_ref().target.as_ref().map(|t| t.act_on.clone()).unwrap_or_default();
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
    pub fn subtask(&mut self, id: i32, desc: &str, active: bool, action: Option<Map<String, Value>>) {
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
        self.s.memory().record_action(concept_id, concept_name, summary);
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
        self.s.latest_frame().map(|f| f.pixels_probed()).unwrap_or(0)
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
        self.s
            .memory()
            .record_event("task-end", &target, &target_name, &format!("{status}: {msg}"), dur_ms);
        // A file-system step remembers what it changed on disk and which
        // windows were opened, before the episode is written down.
        if let Some(fs_res) = self.fs_step_res.clone() {
            if status == STATUS_COMPLETED {
                let fctx = self.task_ctx();
                self.record_fs_effect(&fctx, &fs_res);
                if matches!(fs_res.action_id.as_str(), "act.open" | "act.create" | "act.rename" | "act.delete") {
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
            target: self.ep_ref().target.as_ref().map(|t| t.concept_id.clone()).unwrap_or_default(),
            action: self.ep_ref().target.as_ref().map(|t| t.action_id.clone()).unwrap_or_default(),
            status: status.to_string(),
            attempts: self.ep_ref().attempts.len() as i32,
            started_at: self.ep_ref().started_at,
            ended_at: Utc::now(),
            duration: Duration::from_millis(dur_ms.max(0) as u64),
            detail: Some(detail),
        };
        self.s.push_episode(rec);
        self.s.set_current_episode(Some(Arc::new(self.ep_ref().clone())));
        self.emit(true);
        if let Some(rep) = &self.deps.reporter {
            rep.update_task_status(&self.deps.task_id, status, &msg);
        }
        Ok(())
    }

    /// Marks the task broken with the reason (or canceled when the context is
    /// done).
    pub fn fail(&mut self, ctx: &Ctx, msg: &str) -> anyhow::Error {
        if ctx.is_done() {
            let _ = self.cancel(ctx);
            return anyhow::anyhow!("Task canceled");
        }
        if let Err(e) = self.finish(STATUS_BROKEN, msg) {
            return e;
        }
        anyhow::anyhow!("{msg}")
    }

    /// Marks the task canceled.
    pub fn cancel(&mut self, _ctx: &Ctx) -> anyhow::Error {
        let _ = self.finish(STATUS_CANCELED, "Task canceled");
        anyhow::anyhow!("Task canceled")
    }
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
        let left = d - start.elapsed();
        std::thread::sleep(left.min(Duration::from_millis(10)));
    }
    ctx.is_live()
}

/// The short name of a concept id: the last segment after a dot (Go's
/// `shortName`).
pub fn short_name(id: &str) -> String {
    if let Some(i) = id.rfind('.') {
        return id[i + 1..].to_string();
    }
    id.to_string()
}

/// De-duplicates strings keeping the first occurrence of each (Go's
/// `uniqStrings`).
pub fn uniq_strings(input: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for s in input {
        if seen.insert(s.clone()) {
            out.push(s);
        }
    }
    out
}

/// Formats a rectangle as "(x,y) WxH" (Go's `fmtRect`).
pub fn fmt_rect(r: Rect) -> String {
    format!("({},{}) {}x{}", r.x0, r.y0, r.w(), r.h())
}

/// A bool as 0.0 / 1.0 (Go's `boolF`).
pub fn bool_f(b: bool) -> f64 {
    if b {
        1.0
    } else {
        0.0
    }
}

/// The label of a wait duration in ms (Go's `waitLabel`).
pub fn wait_label(ms: i64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else {
        format!("{:.1}s", ms as f64 / 1000.0)
    }
}

/// Whether any pending expectation is settling (Go's `settling`).
pub fn settling(pending: &[Arc<ExpectationState>]) -> bool {
    pending.iter().any(|e| e.settling)
}

/// Whether an action removes a goal (Go's `removingGoal`).
pub fn removing_goal(action_id: &str) -> bool {
    matches!(
        action_id,
        "act.close" | "act.close-all" | "act.close-others" | "act.close-tab" | "act.minimize" | "act.minimize-all" | "act.delete" | "act.cancel" | "act.stop" | "act.kill"
    )
}

/// Whether the request singles out exactly one window (Go's
/// `singlesOutOneWindow`).
pub fn singles_out_one_window(request: &str) -> bool {
    let low = request.to_lowercase();
    !low.contains("all") && !low.contains("every") && !low.contains("both") && !low.contains("the windows")
}

/// The application window ids of the window manager's list (Go's
/// `appWindowIDs`).
pub fn app_window_ids(ws: &[X11Window]) -> Vec<u32> {
    ws.iter().filter(|w| w.app()).map(|w| w.id).collect()
}

/// Rounds a number to `digits` decimal places (Go's `round`).
pub(crate) fn round_to(v: f64, digits: i32) -> f64 {
    crate::probe::probe::round_to(v, digits)
}
