//! Action model, registry, formatting and executor for the Thunderhead
//! backend.
//!
//! Port of `backend/internal/action` (`types.go`, `registry.go`,
//! `format.go`, `executor.go`): compact LLM action codes (`mm`, `cl`, `tp`,
//! `w`, `rp`, `st`, ...), a registry of action definitions keyed by compact
//! code or verbose name, human-readable formatting for logs and UI payloads,
//! and an executor with repeat handling. The JSON keys, action codes, verbose
//! names and log strings are identical to Go.

pub mod actuator;
pub mod executor;
pub mod format;
pub mod registry;
pub mod types;

pub(crate) mod x11_keys;

pub use actuator::*;
pub use executor::*;
pub use format::*;
pub use registry::*;
pub use types::*;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use crate::*;

    /// Port of `TestCompactJSONUnmarshalAndVerboseFormatting`.
    #[test]
    fn compact_json_unmarshal_and_verbose_formatting() {
        let raw = r#"[
            {"i":1,"a":"mm","x":555,"y":777},
            {"i":2,"a":"cl"},
            {"i":3,"a":"tp","t":"hello"},
            {"i":4,"a":"kt","k":"enter"},
            {"i":5,"a":"w","d":2},
            {"i":6,"a":"rp","r":[1,4],"n":3},
            {"i":7,"a":"st"}
        ]"#;

        let actions: Vec<Action> = serde_json::from_str(raw).expect("unmarshal failed");
        assert_eq!(actions.len(), 7, "expected 7 actions");

        let got = format_verbose(&actions[0]);
        let want = "[#1] mouseMove (x=555, y=777)";
        assert_eq!(got, want, "FormatVerbose(actions[0])");

        assert!(actions[6].is_stop(), "expected actions[6].IsStop() to be true");
        assert!(!actions[0].is_stop());

        let vm = to_verbose_map(&actions[3]);
        assert_eq!(vm.get("action"), Some(&json!("keyTap")));
        assert_eq!(vm.get("keyTapString"), Some(&json!("enter")));
        assert_eq!(vm.get("actionSequenceId"), Some(&json!(4)));
        // The key appears as keyTapString only for kt.
        assert_eq!(to_verbose_map(&actions[0]).get("coordinates"), Some(&json!({"x": 555, "y": 777})));
        assert_eq!(to_verbose_map(&actions[2]).get("inputString"), Some(&json!("hello")));
        assert_eq!(to_verbose_map(&actions[4]).get("duration"), Some(&json!(2.0)));
        assert_eq!(to_verbose_map(&actions[5]).get("actionsRange"), Some(&json!([1, 4])));
        assert_eq!(to_verbose_map(&actions[5]).get("repeatTimes"), Some(&json!(3)));
    }

    /// Port of `TestRegistryAliasesAndCaseInsensitiveLookup`.
    #[test]
    fn registry_aliases_and_case_insensitive_lookup() {
        let r = default_registry();
        for input in ["st", "ST", "stopIteration", "stopiteration", "stop", "stop_iteration"] {
            let def = r.lookup(input).unwrap_or_else(|| panic!("expected {input:?} to resolve"));
            assert_eq!(def.code, CODE_STOP_ITERATION, "expected {input:?} to resolve to {CODE_STOP_ITERATION:?}");
        }
        for input in ["w", "W", "wait", "nop"] {
            let def = r.lookup(input).unwrap_or_else(|| panic!("expected {input:?} to resolve"));
            assert_eq!(def.code, CODE_NOP, "expected {input:?} to resolve to {CODE_NOP:?}");
        }
        assert!(r.lookup("mouseMove").is_some(), "expected verbose name lookup to stay case-insensitive");
        assert!(r.lookup("does-not-exist").is_none());
    }

    /// Port of `TestRegistrySupportsCompactAndVerboseNames`.
    #[test]
    fn registry_supports_compact_and_verbose_names() {
        let r = default_registry();
        assert_eq!(r.resolve_name("mm"), "mouseMove");
        assert_eq!(r.resolve_code("mouseMove"), "mm");
        assert!(r.prompt_spec().contains(r#""a":"mm""#), "expected PromptSpec to include compact example");
        // Unknown names resolve to themselves.
        assert_eq!(r.resolve_name("zz"), "zz");
        assert_eq!(r.resolve_code("zz"), "zz");
    }

    /// Port of `TestCompactJSONUnmarshalAcceptsFractionalNumbers`.
    #[test]
    fn compact_json_unmarshal_accepts_fractional_numbers() {
        let raw = r#"[
            {"i":1,"a":"mm","x":1300,"y":450},
            {"i":2,"a":"cr"},
            {"i":3,"a":"w","d":1.5},
            {"i":4,"a":"mm","x":1300.0,"y":450.0}
        ]"#;
        let actions: Vec<Action> = serde_json::from_str(raw).expect("unmarshal failed");
        assert_eq!(actions.len(), 4, "expected 4 actions");
        assert_eq!(actions[2].dur, 1.5, "expected fractional wait duration 1.5");
        assert_eq!((actions[3].x, actions[3].y), (1300, 450), "expected integral coordinates from .0 values");
    }

    /// Port of `TestExecutorWithMockActionsAndVerboseLogs`.
    #[test]
    fn executor_with_mock_actions_and_verbose_logs() {
        let executed: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let logs: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));

        let r = std::sync::Arc::new(new_registry());

        let executed_mm = Arc::clone(&executed);
        r.register(
            Definition::new(CODE_MOUSE_MOVE, "mouseMove")
                .with_format_args(Arc::new(|a| format!("x={}, y={}", a.x, a.y)))
                .with_execute(Arc::new(move |_, a| {
                    executed_mm.lock().unwrap().push(format!("mm:{},{}", a.x, a.y));
                    Ok(ExecutionResult::default())
                })),
        );
        let executed_cl = Arc::clone(&executed);
        r.register(
            Definition::new(CODE_MOUSE_CLICK_LEFT, "mouseClickLeft").with_execute(Arc::new(move |_, _| {
                executed_cl.lock().unwrap().push("cl".to_string());
                Ok(ExecutionResult::default())
            })),
        );
        r.register(
            Definition::new(CODE_REPEAT, "repeat")
                .with_format_args(Arc::new(|a| format!("range=[{}], times={}", join_ints(&a.range), a.repeat)))
                .with_execute(Arc::new(exec_repeat)),
        );
        r.register(Definition::new(CODE_STOP_ITERATION, "stopIteration").with_execute(Arc::new(exec_stop_iteration)));

        let exec = Arc::new(Executor::new(Some(r), Arc::new(NoopActuator)));
        let logs_sink = Arc::clone(&logs);
        exec.set_logger(move |msg| logs_sink.lock().unwrap().push(msg.to_string()));

        let raw = r#"[
            {"i":1,"a":"mm","x":100,"y":200},
            {"i":2,"a":"cl"},
            {"i":3,"a":"rp","r":[1,2],"n":2},
            {"i":4,"a":"st"}
        ]"#;
        let actions: Vec<Action> = serde_json::from_str(raw).expect("unmarshal failed");

        let mut ctx = ExecutionContext {
            actions: actions.clone(),
            executor: Some(Arc::clone(&exec)),
            ..Default::default()
        };
        let mut stopped = false;
        for i in 0..actions.len() {
            ctx.index = i;
            let res = exec.execute(&mut ctx, &actions[i]).expect("execute action failed");
            if res.stop_iteration {
                stopped = true;
                break;
            }
        }
        assert!(stopped, "expected StopIteration to be true");

        // 1st run (mm, cl) + 2 repeats of (mm, cl) = 6 mock executions
        let want_exec = ["mm:100,200", "cl", "mm:100,200", "cl", "mm:100,200", "cl"];
        let got_exec = executed.lock().unwrap().clone();
        assert_eq!(got_exec, want_exec);

        // Verify logs use verbose human-readable names, not compact codes
        let joined_logs = logs.lock().unwrap().join("\n");
        for want_substr in [
            "Executing [#1] mouseMove (x=100, y=200)",
            "Executing [#2] mouseClickLeft",
            "Executing [#3] repeat (range=[1 2], times=2)",
            "Executing [#4] stopIteration",
        ] {
            assert!(
                joined_logs.contains(want_substr),
                "expected logs to contain {want_substr:?}, got:\n{joined_logs}"
            );
        }
    }

    fn join_ints(v: &[i32]) -> String {
        v.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(" ")
    }
}
