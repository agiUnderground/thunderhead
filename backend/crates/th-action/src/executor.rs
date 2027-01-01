//! The action executor and the built-in action definitions (port of
//! `backend/internal/action/executor.go`).

use std::sync::{Arc, RwLock};
use std::time::Duration;

use crate::actuator::{Actuator, X11Actuator};
use crate::format::format_verbose_with_registry;
use crate::registry::*;
use crate::types::*;

/// Repeat nesting depth limit (Go's `maxRepeatDepth`).
pub const MAX_REPEAT_DEPTH: i32 = 3;

/// Errors returned while executing actions.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ActionError {
    /// A repeat action nested deeper than [`MAX_REPEAT_DEPTH`].
    #[error("repeat nesting depth exceeded ({0})")]
    RepeatDepthExceeded(i32),
}

type LoggerFn = Box<dyn Fn(&str) + Send + Sync>;

/// Runs actions looked up from a [`Registry`] and logs them in verbose form
/// by default. Host input goes through the [`Actuator`] (Go calls the global
/// `robotgo` functions).
pub struct Executor {
    registry: Arc<Registry>,
    actuator: Arc<dyn Actuator>,
    logf: RwLock<LoggerFn>,
}

/// Creates an `Executor` backed by the given registry (the default registry
/// when `None`).
pub fn new_executor(registry: Option<Arc<Registry>>, actuator: Arc<dyn Actuator>) -> Executor {
    Executor::new(registry, actuator)
}

/// Returns an `Executor` using the default registry and the X11 actuator for
/// the configured display (`th_config::display()`).
pub fn default_executor() -> Executor {
    Executor::with_default_actuator(None)
}

impl Executor {
    /// Creates an `Executor` backed by `registry` (the default registry when
    /// `None`) and `actuator`.
    pub fn new(registry: Option<Arc<Registry>>, actuator: Arc<dyn Actuator>) -> Executor {
        let registry = registry.unwrap_or_else(default_registry);
        Executor {
            registry,
            actuator,
            logf: RwLock::new(Box::new(|msg: &str| eprintln!("{msg}"))),
        }
    }

    /// Creates an `Executor` whose actuator is [`X11Actuator::from_config`].
    pub fn with_default_actuator(registry: Option<Arc<Registry>>) -> Executor {
        Executor::new(registry, Arc::new(X11Actuator::from_config()))
    }

    /// The registry this executor looks actions up in.
    pub fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }

    /// The host input backend.
    pub fn actuator(&self) -> &dyn Actuator {
        self.actuator.as_ref()
    }

    /// Replaces the log sink (Go's `e.logf`; the default prints to stderr).
    pub fn set_logger(&self, logger: impl Fn(&str) + Send + Sync + 'static) {
        *self.logf.write().unwrap_or_else(|e| e.into_inner()) = Box::new(logger);
    }

    fn log(&self, msg: &str) {
        let guard = self.logf.read().unwrap_or_else(|e| e.into_inner());
        guard(msg);
    }

    /// Runs a single action, logging its verbose human-readable form by
    /// default. An unknown code is logged and treated as a nop.
    pub fn execute(
        self: &Arc<Self>,
        ctx: &mut ExecutionContext,
        action: &Action,
    ) -> Result<ExecutionResult, ActionError> {
        if ctx.executor.is_none() {
            ctx.executor = Some(Arc::clone(self));
        }
        let verbose = format_verbose_with_registry(&self.registry, action);
        match self.registry.lookup(&action.code) {
            None => {
                self.log(&format!("Unknown action {verbose}, treating as nop"));
                exec_nop(ctx, action)
            }
            Some(def) => {
                self.log(&format!("Executing {verbose}"));
                match &def.execute {
                    Some(f) => f(ctx, action),
                    // A definition registered without a handler (formatting /
                    // prompt metadata only) is a no-op instead of a panic.
                    None => Ok(ExecutionResult::default()),
                }
            }
        }
    }
}

fn go_quote(s: &str) -> String {
    format!("{s:?}")
}

fn join_ints(v: &[i32]) -> String {
    v.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(" ")
}

/// Registers all built-in actions in `r`.
pub fn register_builtin_actions(r: &Registry) {
    r.register(
        Definition::new(CODE_MOUSE_MOVE, "mouseMove")
            .with_description("move cursor to absolute (x,y)")
            .with_example(r#"{"i":1,"a":"mm","x":555,"y":777}"#)
            .with_execute(Arc::new(exec_mouse_move))
            .with_format_args(Arc::new(|a| format!("x={}, y={}", a.x, a.y))),
    );
    r.register(
        Definition::new(CODE_MOUSE_MOVE_RELATIVE, "mouseMoveRelative")
            .with_description("move cursor by relative offset (x,y)")
            .with_example(r#"{"i":2,"a":"mr","x":-10,"y":0}"#)
            .with_execute(Arc::new(exec_mouse_move_relative))
            .with_format_args(Arc::new(|a| format!("dx={}, dy={}", a.x, a.y))),
    );
    r.register(
        Definition::new(CODE_MOUSE_CLICK_LEFT, "mouseClickLeft")
            .with_description("left mouse click")
            .with_example(r#"{"i":3,"a":"cl"}"#)
            .with_execute(Arc::new(exec_mouse_click_left)),
    );
    r.register(
        Definition::new(CODE_MOUSE_CLICK_LEFT_DOUBLE, "mouseClickLeftDouble")
            .with_description("double left mouse click")
            .with_example(r#"{"i":4,"a":"cd"}"#)
            .with_execute(Arc::new(exec_mouse_click_left_double)),
    );
    r.register(
        Definition::new(CODE_MOUSE_CLICK_RIGHT, "mouseClickRight")
            .with_description("right mouse click")
            .with_example(r#"{"i":5,"a":"cr"}"#)
            .with_execute(Arc::new(exec_mouse_click_right)),
    );
    r.register(
        Definition::new(CODE_DRAG_SMOOTH, "dragSmooth")
            .with_description("drag cursor smoothly to (x,y)")
            .with_example(r#"{"i":6,"a":"dr","x":555,"y":777}"#)
            .with_execute(Arc::new(exec_drag_smooth))
            .with_format_args(Arc::new(|a| format!("x={}, y={}", a.x, a.y))),
    );
    r.register(
        Definition::new(CODE_SCROLL_SMOOTH, "scrollSmooth")
            .with_description("scroll vertically by y (negative=down)")
            .with_example(r#"{"i":7,"a":"sc","y":-77}"#)
            .with_execute(Arc::new(exec_scroll_smooth))
            .with_format_args(Arc::new(|a| format!("y={}", a.y))),
    );
    r.register(
        Definition::new(CODE_PRINT_STRING, "printString")
            .with_description("type text string t")
            .with_example(r#"{"i":8,"a":"tp","t":"hello"}"#)
            .with_execute(Arc::new(exec_print_string))
            .with_format_args(Arc::new(|a| format!("text={}", go_quote(&a.text)))),
    );
    r.register(
        Definition::new(CODE_KEY_TAP, "keyTap")
            .with_description("tap key k")
            .with_example(r#"{"i":9,"a":"kt","k":"enter"}"#)
            .with_execute(Arc::new(exec_key_tap))
            .with_format_args(Arc::new(|a| format!("key={}", go_quote(&a.key)))),
    );
    r.register(
        Definition::new(CODE_KEY_DOWN, "keyDown")
            .with_description("hold key k down")
            .with_example(r#"{"i":10,"a":"kd","k":"lctrl"}"#)
            .with_execute(Arc::new(exec_key_down))
            .with_format_args(Arc::new(|a| format!("key={}", go_quote(&a.key)))),
    );
    r.register(
        Definition::new(CODE_KEY_UP, "keyUp")
            .with_description("release key k")
            .with_example(r#"{"i":11,"a":"ku","k":"lctrl"}"#)
            .with_execute(Arc::new(exec_key_up))
            .with_format_args(Arc::new(|a| format!("key={}", go_quote(&a.key)))),
    );
    r.register(
        Definition::new(CODE_NOP, "wait")
            .with_description("wait d seconds (does not complete the subtask; use st when done)")
            .with_example(r#"{"i":12,"a":"w","d":3}"#)
            .with_execute(Arc::new(exec_nop))
            .with_format_args(Arc::new(|a| {
                if a.dur > 0.0 {
                    format!("duration={}s", a.dur)
                } else {
                    String::new()
                }
            })),
    );
    r.register(
        Definition::new(CODE_REPEAT, "repeat")
            .with_description("repeat prior 1-based action range r=[start,end] n times")
            .with_example(r#"{"i":13,"a":"rp","r":[4,8],"n":3}"#)
            .with_execute(Arc::new(exec_repeat))
            .with_format_args(Arc::new(|a| {
                format!("range=[{}], times={}", join_ints(&a.range), a.repeat)
            })),
    );
    r.register(
        Definition::new(CODE_STOP_ITERATION, "stopIteration")
            .with_description("stop iteration when goal is achieved")
            .with_example(r#"{"i":14,"a":"st"}"#)
            .with_execute(Arc::new(exec_stop_iteration)),
    );

    // Common alternate names models use for the compact codes.
    r.register_alias("stop", CODE_STOP_ITERATION);
    r.register_alias("stop_iteration", CODE_STOP_ITERATION);
    r.register_alias("nop", CODE_NOP);
}

fn with_actuator(ctx: &ExecutionContext, f: impl FnOnce(&dyn Actuator)) {
    if let Some(exec) = &ctx.executor {
        f(exec.actuator());
    }
}

/// `mm`: move the cursor to absolute `(x, y)`.
pub fn exec_mouse_move(ctx: &mut ExecutionContext, a: &Action) -> Result<ExecutionResult, ActionError> {
    if a.x != 0 || a.y != 0 {
        with_actuator(ctx, |act| act.move_smooth(a.x, a.y));
    }
    Ok(ExecutionResult::default())
}

/// `mr`: move the cursor by the relative offset `(x, y)`.
pub fn exec_mouse_move_relative(
    ctx: &mut ExecutionContext,
    a: &Action,
) -> Result<ExecutionResult, ActionError> {
    if a.x != 0 || a.y != 0 {
        with_actuator(ctx, |act| act.move_smooth_relative(a.x, a.y));
    }
    Ok(ExecutionResult::default())
}

/// `cl`: left mouse click.
pub fn exec_mouse_click_left(
    ctx: &mut ExecutionContext,
    _a: &Action,
) -> Result<ExecutionResult, ActionError> {
    with_actuator(ctx, |act| act.click_left());
    Ok(ExecutionResult::default())
}

/// `cd`: double left mouse click.
pub fn exec_mouse_click_left_double(
    ctx: &mut ExecutionContext,
    _a: &Action,
) -> Result<ExecutionResult, ActionError> {
    with_actuator(ctx, |act| act.click_left_double());
    Ok(ExecutionResult::default())
}

/// `cr`: right mouse click.
pub fn exec_mouse_click_right(
    ctx: &mut ExecutionContext,
    _a: &Action,
) -> Result<ExecutionResult, ActionError> {
    with_actuator(ctx, |act| act.click_right());
    Ok(ExecutionResult::default())
}

/// `dr`: drag the cursor smoothly to `(x, y)`.
pub fn exec_drag_smooth(ctx: &mut ExecutionContext, a: &Action) -> Result<ExecutionResult, ActionError> {
    if a.x != 0 || a.y != 0 {
        with_actuator(ctx, |act| act.drag_smooth(a.x, a.y));
    }
    Ok(ExecutionResult::default())
}

/// `sc`: scroll vertically by `y` (negative = down).
pub fn exec_scroll_smooth(
    ctx: &mut ExecutionContext,
    a: &Action,
) -> Result<ExecutionResult, ActionError> {
    with_actuator(ctx, |act| act.scroll_smooth(a.y));
    Ok(ExecutionResult::default())
}

/// `tp`: type the text `t` (with robotgo's 100 ms per-character delay).
pub fn exec_print_string(
    ctx: &mut ExecutionContext,
    a: &Action,
) -> Result<ExecutionResult, ActionError> {
    if !a.text.is_empty() {
        with_actuator(ctx, |act| act.type_str_delay(&a.text, 100));
    }
    Ok(ExecutionResult::default())
}

/// `kt`: tap the key `k`.
pub fn exec_key_tap(ctx: &mut ExecutionContext, a: &Action) -> Result<ExecutionResult, ActionError> {
    if !a.key.is_empty() {
        with_actuator(ctx, |act| act.key_tap(&a.key));
    }
    Ok(ExecutionResult::default())
}

/// `kd`: hold the key `k` down.
pub fn exec_key_down(ctx: &mut ExecutionContext, a: &Action) -> Result<ExecutionResult, ActionError> {
    if !a.key.is_empty() {
        with_actuator(ctx, |act| act.key_down(&a.key));
    }
    Ok(ExecutionResult::default())
}

/// `ku`: release the key `k`.
pub fn exec_key_up(ctx: &mut ExecutionContext, a: &Action) -> Result<ExecutionResult, ActionError> {
    if !a.key.is_empty() {
        with_actuator(ctx, |act| act.key_up(&a.key));
    }
    Ok(ExecutionResult::default())
}

/// `w`: wait `d` seconds (does not complete the subtask).
pub fn exec_nop(_ctx: &mut ExecutionContext, a: &Action) -> Result<ExecutionResult, ActionError> {
    if a.dur > 0.0 {
        // Go: time.Sleep(time.Duration(a.Dur * float64(time.Second))). A
        // non-representable duration (NaN/inf/overflow) is ignored rather
        // than panicking.
        if let Ok(d) = Duration::try_from_secs_f64(a.dur) {
            std::thread::sleep(d);
        }
    }
    Ok(ExecutionResult::default())
}

/// `st`: stop the current iteration.
pub fn exec_stop_iteration(
    _ctx: &mut ExecutionContext,
    _a: &Action,
) -> Result<ExecutionResult, ActionError> {
    Ok(ExecutionResult { stop_iteration: true })
}

/// `rp`: repeat the 1-based action range `r=[start, end]` `n` times.
pub fn exec_repeat(ctx: &mut ExecutionContext, a: &Action) -> Result<ExecutionResult, ActionError> {
    let Some(executor) = ctx.executor.clone() else {
        return Ok(ExecutionResult::default());
    };
    if ctx.actions.is_empty() {
        return Ok(ExecutionResult::default());
    }
    if ctx.depth >= MAX_REPEAT_DEPTH {
        return Err(ActionError::RepeatDepthExceeded(MAX_REPEAT_DEPTH));
    }
    if a.range.len() < 2 || a.repeat <= 0 {
        return Ok(ExecutionResult::default());
    }

    let mut start = a.range[0].saturating_sub(1);
    if start < 0 {
        start = 0;
    }
    let mut end = a.range[1];
    // Prevent repeating self or future actions
    if ctx.index > 0 && end > ctx.index as i32 {
        end = ctx.index as i32;
    }
    let len = ctx.actions.len() as i32;
    if end > len {
        end = len;
    }
    if start >= end {
        return Ok(ExecutionResult::default());
    }
    let (start, end) = (start as usize, end as usize);

    let mut nested_ctx = ExecutionContext {
        actions: ctx.actions.clone(),
        index: 0,
        executor: Some(Arc::clone(&executor)),
        depth: ctx.depth + 1,
    };

    for _ in 0..a.repeat {
        for j in start..end {
            nested_ctx.index = j;
            let action = nested_ctx.actions[j].clone();
            let res = executor.execute(&mut nested_ctx, &action)?;
            if res.stop_iteration {
                return Ok(res);
            }
        }
    }

    Ok(ExecutionResult::default())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;

    use super::*;
    use crate::format::{format_verbose, to_verbose_map};

    #[derive(Default)]
    struct RecordingActuator {
        calls: Mutex<Vec<String>>,
    }

    impl RecordingActuator {
        fn push(&self, s: String) {
            self.calls.lock().unwrap().push(s);
        }
    }

    impl Actuator for RecordingActuator {
        fn move_smooth(&self, x: i32, y: i32) {
            self.push(format!("move_smooth:{x},{y}"));
        }
        fn move_smooth_relative(&self, dx: i32, dy: i32) {
            self.push(format!("move_smooth_relative:{dx},{dy}"));
        }
        fn click_left(&self) {
            self.push("click_left".into());
        }
        fn click_left_double(&self) {
            self.push("click_left_double".into());
        }
        fn click_right(&self) {
            self.push("click_right".into());
        }
        fn drag_smooth(&self, x: i32, y: i32) {
            self.push(format!("drag_smooth:{x},{y}"));
        }
        fn scroll_smooth(&self, amount: i32) {
            self.push(format!("scroll_smooth:{amount}"));
        }
        fn type_str_delay(&self, text: &str, delay_ms: u64) {
            self.push(format!("type:{text}:{delay_ms}"));
        }
        fn key_tap(&self, key: &str) {
            self.push(format!("key_tap:{key}"));
        }
        fn key_down(&self, key: &str) {
            self.push(format!("key_down:{key}"));
        }
        fn key_up(&self, key: &str) {
            self.push(format!("key_up:{key}"));
        }
    }

    fn exec_with(rec: Arc<RecordingActuator>) -> Arc<Executor> {
        let exec = Arc::new(Executor::new(None, rec));
        exec.set_logger(|_| {});
        exec
    }

    #[test]
    fn builtin_registry_has_all_actions_with_go_names() {
        let r = default_registry();
        let all = r.all();
        assert_eq!(all.len(), 14);
        let codes: Vec<&str> = all.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes,
            vec!["mm", "mr", "cl", "cd", "cr", "dr", "sc", "tp", "kt", "kd", "ku", "w", "rp", "st"]
        );
        let names: Vec<&str> = all.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "mouseMove",
                "mouseMoveRelative",
                "mouseClickLeft",
                "mouseClickLeftDouble",
                "mouseClickRight",
                "dragSmooth",
                "scrollSmooth",
                "printString",
                "keyTap",
                "keyDown",
                "keyUp",
                "wait",
                "repeat",
                "stopIteration"
            ]
        );
        // Verbose formatting of the built-in argument formatters.
        let a = |code: &str| Action { code: code.into(), ..Default::default() };
        assert_eq!(format_verbose(&Action { seq: 1, code: "mm".into(), x: 5, y: 6, ..Default::default() }), "[#1] mouseMove (x=5, y=6)");
        assert_eq!(format_verbose(&Action { seq: 2, code: "mr".into(), x: -10, y: 0, ..Default::default() }), "[#2] mouseMoveRelative (dx=-10, dy=0)");
        assert_eq!(format_verbose(&Action { seq: 3, code: "cl".into(), ..Default::default() }), "[#3] mouseClickLeft");
        assert_eq!(format_verbose(&Action { seq: 6, code: "sc".into(), y: -77, ..Default::default() }), "[#6] scrollSmooth (y=-77)");
        assert_eq!(format_verbose(&Action { seq: 8, code: "tp".into(), text: "hello".into(), ..Default::default() }), r#"[#8] printString (text="hello")"#);
        assert_eq!(format_verbose(&Action { seq: 9, code: "kt".into(), key: "enter".into(), ..Default::default() }), r#"[#9] keyTap (key="enter")"#);
        assert_eq!(format_verbose(&Action { seq: 12, code: "w".into(), dur: 3.0, ..Default::default() }), "[#12] wait (duration=3s)");
        assert_eq!(format_verbose(&Action { seq: 12, code: "w".into(), dur: 0.5, ..Default::default() }), "[#12] wait (duration=0.5s)");
        assert_eq!(format_verbose(&Action { seq: 12, code: "w".into(), ..Default::default() }), "[#12] wait");
        assert_eq!(format_verbose(&Action { seq: 13, code: "rp".into(), range: vec![4, 8], repeat: 3, ..Default::default() }), "[#13] repeat (range=[4 8], times=3)");
        assert_eq!(format_verbose(&Action { seq: 14, code: "st".into(), ..Default::default() }), "[#14] stopIteration");
        let _ = a;
    }

    #[test]
    fn builtin_handlers_drive_the_actuator() {
        let rec = Arc::new(RecordingActuator::default());
        let exec = exec_with(Arc::clone(&rec));
        let mut ctx = ExecutionContext { executor: Some(Arc::clone(&exec)), ..Default::default() };

        let actions = vec![
            Action { seq: 1, code: "mm".into(), x: 10, y: 20, ..Default::default() },
            Action { seq: 2, code: "mr".into(), x: -5, y: 0, ..Default::default() },
            Action { seq: 3, code: "cl".into(), ..Default::default() },
            Action { seq: 4, code: "cd".into(), ..Default::default() },
            Action { seq: 5, code: "cr".into(), ..Default::default() },
            Action { seq: 6, code: "dr".into(), x: 30, y: 40, ..Default::default() },
            Action { seq: 7, code: "sc".into(), y: -3, ..Default::default() },
            Action { seq: 8, code: "tp".into(), text: "hi".into(), ..Default::default() },
            Action { seq: 9, code: "kt".into(), key: "enter".into(), ..Default::default() },
            Action { seq: 10, code: "kd".into(), key: "lctrl".into(), ..Default::default() },
            Action { seq: 11, code: "ku".into(), key: "lctrl".into(), ..Default::default() },
            // Zero-valued coordinates and empty text/key do not touch the host.
            Action { seq: 12, code: "mm".into(), ..Default::default() },
            Action { seq: 13, code: "mr".into(), ..Default::default() },
            Action { seq: 14, code: "dr".into(), ..Default::default() },
            Action { seq: 15, code: "tp".into(), ..Default::default() },
            Action { seq: 16, code: "kt".into(), ..Default::default() },
            Action { seq: 17, code: "kd".into(), ..Default::default() },
            Action { seq: 18, code: "ku".into(), ..Default::default() },
            Action { seq: 19, code: "w".into(), dur: 0.001, ..Default::default() },
        ];
        for a in &actions {
            exec.execute(&mut ctx, a).expect("execute");
        }
        assert_eq!(
            *rec.calls.lock().unwrap(),
            vec![
                "move_smooth:10,20",
                "move_smooth_relative:-5,0",
                "click_left",
                "click_left_double",
                "click_right",
                "drag_smooth:30,40",
                "scroll_smooth:-3",
                "type:hi:100",
                "key_tap:enter",
                "key_down:lctrl",
                "key_up:lctrl",
            ]
        );
    }

    #[test]
    fn unknown_action_is_logged_and_treated_as_nop() {
        let rec = Arc::new(RecordingActuator::default());
        let exec = exec_with(Arc::clone(&rec));
        let logs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&logs);
        exec.set_logger(move |m| sink.lock().unwrap().push(m.to_string()));

        let mut ctx = ExecutionContext { executor: Some(Arc::clone(&exec)), ..Default::default() };
        let a = Action { seq: 1, code: "zz".into(), dur: 0.001, ..Default::default() };
        let res = exec.execute(&mut ctx, &a).unwrap();
        assert!(!res.stop_iteration);
        assert_eq!(
            logs.lock().unwrap().as_slice(),
            &["Unknown action [#1] zz, treating as nop".to_string()]
        );
    }

    #[test]
    fn repeat_stops_on_stop_iteration_and_guards_depth() {
        let rec = Arc::new(RecordingActuator::default());
        let exec = exec_with(Arc::clone(&rec));
        let mut ctx = ExecutionContext { executor: Some(Arc::clone(&exec)), ..Default::default() };

        // rp [1,3] repeated 5 times, stopped by the `st` at index 2.
        let actions = vec![
            Action { seq: 1, code: "cl".into(), ..Default::default() },
            Action { seq: 2, code: "mm".into(), x: 1, y: 1, ..Default::default() },
            Action { seq: 3, code: "st".into(), ..Default::default() },
            Action { seq: 4, code: "rp".into(), range: vec![1, 3], repeat: 5, ..Default::default() },
        ];
        ctx.actions = actions.clone();
        ctx.index = 3;
        let res = exec.execute(&mut ctx, &actions[3]).unwrap();
        assert!(res.stop_iteration);
        assert_eq!(
            *rec.calls.lock().unwrap(),
            vec!["click_left", "move_smooth:1,1"]
        );

        // Nested repeats deeper than MAX_REPEAT_DEPTH fail with a typed error.
        let mut deep = ExecutionContext {
            actions: vec![Action { seq: 1, code: "rp".into(), range: vec![1, 1], repeat: 1, ..Default::default() }],
            index: 0,
            executor: Some(Arc::clone(&exec)),
            depth: MAX_REPEAT_DEPTH,
        };
        let a = deep.actions[0].clone();
        let err = exec.execute(&mut deep, &a).unwrap_err();
        assert_eq!(err, ActionError::RepeatDepthExceeded(MAX_REPEAT_DEPTH));
        assert_eq!(err.to_string(), "repeat nesting depth exceeded (3)");

        // Missing range / non-positive repeat / empty actions are no-ops.
        let mut noop_ctx = ExecutionContext { executor: Some(Arc::clone(&exec)), ..Default::default() };
        let no_range = Action { seq: 1, code: "rp".into(), repeat: 3, ..Default::default() };
        noop_ctx.actions = vec![no_range.clone()];
        assert!(!exec.execute(&mut noop_ctx, &no_range).unwrap().stop_iteration);
        let zero_repeat = Action { seq: 1, code: "rp".into(), range: vec![1, 1], repeat: 0, ..Default::default() };
        assert!(!exec.execute(&mut noop_ctx, &zero_repeat).unwrap().stop_iteration);
        // A range beyond the action list is clamped.
        let clamped = Action { seq: 1, code: "rp".into(), range: vec![-5, 99], repeat: 1, ..Default::default() };
        assert!(!exec.execute(&mut noop_ctx, &clamped).unwrap().stop_iteration);
    }

    #[test]
    fn verbose_map_matches_go_json() {
        let a = Action { seq: 4, code: "kt".into(), key: "enter".into(), ..Default::default() };
        let m = to_verbose_map(&a);
        assert_eq!(serde_json::to_string(&m).unwrap(), r#"{"action":"keyTap","actionSequenceId":4,"keyTapString":"enter"}"#);
        let _ = json!(null);
    }
}
