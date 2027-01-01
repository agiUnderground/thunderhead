//! The action registry (port of `backend/internal/action/registry.go`).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, OnceLock, RwLock};

use crate::types::Definition;

/// Compact action codes used in LLM JSON output.
pub const CODE_MOUSE_MOVE: &str = "mm";
pub const CODE_MOUSE_MOVE_RELATIVE: &str = "mr";
pub const CODE_MOUSE_CLICK_LEFT: &str = "cl";
pub const CODE_MOUSE_CLICK_LEFT_DOUBLE: &str = "cd";
pub const CODE_MOUSE_CLICK_RIGHT: &str = "cr";
pub const CODE_DRAG_SMOOTH: &str = "dr";
pub const CODE_SCROLL_SMOOTH: &str = "sc";
pub const CODE_PRINT_STRING: &str = "tp";
pub const CODE_KEY_TAP: &str = "kt";
pub const CODE_KEY_DOWN: &str = "kd";
pub const CODE_KEY_UP: &str = "ku";
pub const CODE_NOP: &str = "w";
pub const CODE_REPEAT: &str = "rp";
pub const CODE_STOP_ITERATION: &str = "st";

#[derive(Default)]
struct RegistryInner {
    by_code: HashMap<String, Definition>,
    by_name: HashMap<String, Definition>,
    order: Vec<String>,
}

/// Holds action definitions and supports lookup by either compact code or
/// verbose human-readable name. Shared safely between threads.
#[derive(Default)]
pub struct Registry {
    inner: RwLock<RegistryInner>,
}

/// Creates an empty action registry.
pub fn new_registry() -> Registry {
    Registry::new()
}

impl Registry {
    /// Creates an empty action registry.
    pub fn new() -> Registry {
        Registry { inner: RwLock::new(RegistryInner::default()) }
    }

    /// Adds or replaces an action definition in the registry.
    pub fn register(&self, def: Definition) {
        let code = def.code.trim().to_lowercase();
        let name = def.name.trim().to_lowercase();
        let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
        if !inner.by_code.contains_key(&code) {
            inner.order.push(code.clone());
        }
        inner.by_code.insert(code, def.clone());
        if !name.is_empty() {
            inner.by_name.insert(name, def);
        }
    }

    /// Maps an alternate name (for example a verbose name a model may use
    /// instead of the compact code) to an already-registered action.
    pub fn register_alias(&self, alias: &str, code: &str) {
        let Some(def) = self.lookup(code) else {
            return;
        };
        let key = alias.trim().to_lowercase();
        if key.is_empty() {
            return;
        }
        let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
        inner.by_name.insert(key, def);
    }

    /// Finds a definition by compact code first, then by verbose name.
    pub fn lookup(&self, code_or_name: &str) -> Option<Definition> {
        let key = code_or_name.trim().to_lowercase();
        let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
        if let Some(def) = inner.by_code.get(&key) {
            return Some(def.clone());
        }
        inner.by_name.get(&key).cloned()
    }

    /// Returns the verbose human-readable name for a compact code or name.
    pub fn resolve_name(&self, code_or_name: &str) -> String {
        match self.lookup(code_or_name) {
            Some(def) if !def.name.is_empty() => def.name,
            _ => code_or_name.to_string(),
        }
    }

    /// Returns the canonical compact code for a compact code or verbose name.
    pub fn resolve_code(&self, code_or_name: &str) -> String {
        match self.lookup(code_or_name) {
            Some(def) if !def.code.is_empty() => def.code,
            _ => code_or_name.to_string(),
        }
    }

    /// Returns all registered definitions in registration order.
    pub fn all(&self) -> Vec<Definition> {
        let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
        inner
            .order
            .iter()
            .filter_map(|code| inner.by_code.get(code).cloned())
            .collect()
    }

    /// Builds a compact, token-efficient action schema reference for the LLM
    /// prompt.
    pub fn prompt_spec(&self) -> String {
        let defs = self.all();
        let mut b = String::new();
        b.push_str("Output a compact JSON array of actions (no comments, valid JSON). Keys: i=sequence id (1..N), a=action code, x/y=coords or scroll delta, d=wait seconds, t=text, k=key, r=[start,end] 1-based range, n=repeat count.\n");
        b.push_str("Actions:\n");
        for def in &defs {
            let _ = writeln!(
                b,
                "- {} ({}): {} | ex: {}",
                def.code, def.name, def.description, def.example_json
            );
        }
        b.push_str(r#"Keys for kt/kd/ku: "backspace","delete","enter","tab","esc","escape","up","down","right","left","home","end","pageup","pagedown","lctrl","rctrl","lalt","ralt","lshift","rshift"."#);
        b
    }
}

/// The shared registry populated with all built-in actions.
pub fn default_registry() -> Arc<Registry> {
    static DEFAULT: OnceLock<Arc<Registry>> = OnceLock::new();
    Arc::clone(DEFAULT.get_or_init(|| {
        let reg = Arc::new(Registry::new());
        crate::executor::register_builtin_actions(&reg);
        reg
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_lowercases_keys_and_keeps_order() {
        let r = new_registry();
        r.register(Definition::new(" MM ", " MouseMove "));
        r.register(Definition::new(CODE_NOP, "wait"));
        let all = r.all();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].code, " MM ");
        assert_eq!(all[1].code, CODE_NOP);
        assert_eq!(r.lookup("mm").unwrap().name, " MouseMove ");
        assert_eq!(r.lookup("mousemove").unwrap().code, " MM ");
        // Replacing keeps the registration order.
        r.register(Definition::new(CODE_NOP, "wait2"));
        assert_eq!(r.all().len(), 2);
        assert_eq!(r.lookup("wait2").unwrap().code, CODE_NOP);
    }

    #[test]
    fn aliases_resolve_to_the_registered_definition() {
        let r = new_registry();
        r.register(Definition::new(CODE_REPEAT, "repeat"));
        r.register_alias(" RP_ALIAS ", CODE_REPEAT);
        assert_eq!(r.lookup("rp_alias").unwrap().code, CODE_REPEAT);
        // Unknown targets and empty aliases are ignored.
        r.register_alias("nope", "missing");
        r.register_alias("  ", CODE_REPEAT);
        assert!(r.lookup("nope").is_none());
    }

    #[test]
    fn prompt_spec_matches_go_exactly() {
        let r = new_registry();
        r.register(
            Definition::new("mm", "mouseMove")
                .with_description("move cursor to absolute (x,y)")
                .with_example(r#"{"i":1,"a":"mm","x":555,"y":777}"#),
        );
        let spec = r.prompt_spec();
        let want = "Output a compact JSON array of actions (no comments, valid JSON). Keys: i=sequence id (1..N), a=action code, x/y=coords or scroll delta, d=wait seconds, t=text, k=key, r=[start,end] 1-based range, n=repeat count.\nActions:\n- mm (mouseMove): move cursor to absolute (x,y) | ex: {\"i\":1,\"a\":\"mm\",\"x\":555,\"y\":777}\nKeys for kt/kd/ku: \"backspace\",\"delete\",\"enter\",\"tab\",\"esc\",\"escape\",\"up\",\"down\",\"right\",\"left\",\"home\",\"end\",\"pageup\",\"pagedown\",\"lctrl\",\"rctrl\",\"lalt\",\"ralt\",\"lshift\",\"rshift\".";
        assert_eq!(spec, want);
    }
}
