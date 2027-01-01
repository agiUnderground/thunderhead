//! Human-readable formatting of compact actions (port of
//! `backend/internal/action/format.go`).

use serde_json::{Map, Value, json};

use crate::registry::{CODE_KEY_TAP, Registry, default_registry};
use crate::types::Action;

/// Translates a compact [`Action`] into a verbose, human-readable string for
/// logs (for example `[#1] mouseMove (x=555, y=777)`).
pub fn format_verbose(a: &Action) -> String {
    format_verbose_with_registry(&default_registry(), a)
}

/// Translates a compact [`Action`] using the given registry.
pub fn format_verbose_with_registry(r: &Registry, a: &Action) -> String {
    let mut name = a.code.clone();
    let mut args = String::new();
    if let Some(def) = r.lookup(&a.code) {
        name = def.name;
        if let Some(f) = &def.format_args {
            args = f(a);
        }
    }

    if !args.is_empty() {
        format!("[#{}] {} ({})", a.seq, name, args)
    } else {
        format!("[#{}] {}", a.seq, name)
    }
}

/// Formats a slice of compact actions as a multi-line human-readable summary.
pub fn format_verbose_list(actions: &[Action]) -> String {
    if actions.is_empty() {
        return "[]".to_string();
    }
    actions.iter().map(format_verbose).collect::<Vec<_>>().join("\n")
}

/// Converts a compact [`Action`] into a verbose, human-readable map
/// compatible with structured logs and frontend WebSocket payloads.
pub fn to_verbose_map(a: &Action) -> Map<String, Value> {
    to_verbose_map_with_registry(&default_registry(), a)
}

/// Converts a compact [`Action`] into a verbose map using the given registry.
pub fn to_verbose_map_with_registry(r: &Registry, a: &Action) -> Map<String, Value> {
    let code = r.resolve_code(&a.code);
    let name = r.resolve_name(&a.code);

    let mut m = Map::new();
    m.insert("action".to_string(), json!(name));
    m.insert("actionSequenceId".to_string(), json!(a.seq));

    if a.x != 0 || a.y != 0 {
        let mut coords = Map::new();
        coords.insert("x".to_string(), json!(a.x));
        coords.insert("y".to_string(), json!(a.y));
        m.insert("coordinates".to_string(), Value::Object(coords));
    }
    if a.dur != 0.0 {
        m.insert("duration".to_string(), json!(a.dur));
    }
    if !a.text.is_empty() {
        m.insert("inputString".to_string(), json!(a.text));
    }
    if !a.key.is_empty() {
        if code == CODE_KEY_TAP {
            m.insert("keyTapString".to_string(), json!(a.key));
        } else {
            m.insert("keyString".to_string(), json!(a.key));
        }
    }
    if !a.range.is_empty() {
        m.insert("actionsRange".to_string(), json!(a.range));
    }
    if a.repeat != 0 {
        m.insert("repeatTimes".to_string(), json!(a.repeat));
    }

    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbose_list_is_newline_joined_and_empty_is_brackets() {
        assert_eq!(format_verbose_list(&[]), "[]");
        let actions = vec![
            Action { seq: 1, code: "mm".into(), x: 1, y: 2, ..Default::default() },
            Action { seq: 2, code: "cl".into(), ..Default::default() },
        ];
        assert_eq!(format_verbose_list(&actions), "[#1] mouseMove (x=1, y=2)\n[#2] mouseClickLeft");
    }

    #[test]
    fn unknown_code_keeps_the_raw_code_and_no_args() {
        let a = Action { seq: 9, code: "zz".into(), ..Default::default() };
        assert_eq!(format_verbose(&a), "[#9] zz");
        let m = to_verbose_map(&a);
        assert_eq!(m.get("action"), Some(&json!("zz")));
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn verbose_map_uses_key_string_for_non_tap_keys() {
        let kd = Action { seq: 1, code: "kd".into(), key: "lctrl".into(), ..Default::default() };
        let m = to_verbose_map(&kd);
        assert_eq!(m.get("keyString"), Some(&json!("lctrl")));
        assert!(m.get("keyTapString").is_none());
        let kt = Action { seq: 1, code: "kt".into(), key: "enter".into(), ..Default::default() };
        assert_eq!(to_verbose_map(&kt).get("keyTapString"), Some(&json!("enter")));
        let ku = Action { seq: 1, code: "ku".into(), key: "lctrl".into(), ..Default::default() };
        assert_eq!(to_verbose_map(&ku).get("keyString"), Some(&json!("lctrl")));
    }
}
