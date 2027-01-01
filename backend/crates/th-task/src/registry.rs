//! The global execution-engine registry (port of
//! `backend/internal/execution-engine/registry.go`).

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, RwLock};

use crate::engine::{Engine, Info, normalize_name, normalize_version};

struct Registry {
    engines: BTreeMap<String, Arc<dyn Engine>>,
    default_engine: Option<Arc<dyn Engine>>,
}

static REGISTRY: LazyLock<RwLock<Registry>> = LazyLock::new(|| {
    RwLock::new(Registry { engines: BTreeMap::new(), default_engine: None })
});

fn read() -> std::sync::RwLockReadGuard<'static, Registry> {
    REGISTRY.read().unwrap_or_else(|e| e.into_inner())
}

fn write() -> std::sync::RwLockWriteGuard<'static, Registry> {
    REGISTRY.write().unwrap_or_else(|e| e.into_inner())
}

/// Add an engine to the global registry. The first engine marked as default
/// (or the first registered engine) becomes the default selection.
pub fn register(engine: Arc<dyn Engine>) {
    let info = engine.info();
    let key = info.key();
    if key == "/" {
        return;
    }
    let mut reg = write();
    let is_default = info.is_default;
    reg.engines.insert(key, Arc::clone(&engine));
    if is_default || reg.default_engine.is_none() {
        reg.default_engine = Some(engine);
    }
}

/// Return the engine for a name/version pair. An empty name selects the
/// default engine. An empty version selects the latest registered version of
/// the named engine.
pub fn lookup(name: &str, version: &str) -> Option<Arc<dyn Engine>> {
    let reg = read();
    let name = normalize_name(name);
    let version = normalize_version(version);
    if name.is_empty() {
        return reg.default_engine.clone();
    }
    if let Some(engine) = reg.engines.get(&format!("{name}/{version}")) {
        return Some(Arc::clone(engine));
    }

    let mut best: Option<Arc<dyn Engine>> = None;
    let mut best_info = Info::default();
    for engine in reg.engines.values() {
        let info = engine.info();
        if !normalize_name(&info.name).eq_ignore_ascii_case(&name) {
            continue;
        }
        if !version.is_empty() && normalize_version(&info.version) != version {
            continue;
        }
        if best.is_none() || compare_versions(&info.version, &best_info.version) > 0 {
            best = Some(Arc::clone(engine));
            best_info = info;
        }
    }
    best
}

/// All registered engines sorted by name and newest version first.
pub fn list() -> Vec<Info> {
    let reg = read();
    let mut infos: Vec<Info> = reg.engines.values().map(|e| e.info()).collect();
    drop(reg);
    infos.sort_by(|a, b| {
        if a.name != b.name {
            return a.name.cmp(&b.name);
        }
        // Newest version first.
        compare_versions(&b.version, &a.version).cmp(&0)
    });
    infos
}

/// The identity of the default engine (empty when none is registered).
pub fn default_info() -> Info {
    read().default_engine.as_ref().map(|e| e.info()).unwrap_or_default()
}

/// Remove every registered engine (the Go tests' `resetRegistryForTest`).
pub fn reset_registry() {
    let mut reg = write();
    reg.engines.clear();
    reg.default_engine = None;
}

/// Compare numeric dot-separated versions, falling back to string comparison
/// for non-numeric parts. Returns -1, 0 or 1 like Go's `strings.Compare`.
pub fn compare_versions(a: &str, b: &str) -> i32 {
    let norm_a = normalize_version(a);
    let norm_b = normalize_version(b);
    let a_parts: Vec<&str> = norm_a.split('.').collect();
    let b_parts: Vec<&str> = norm_b.split('.').collect();
    let n = a_parts.len().max(b_parts.len());
    for i in 0..n {
        let av: i64 = a_parts.get(i).and_then(|p| p.parse::<i64>().ok()).unwrap_or(0);
        let bv: i64 = b_parts.get(i).and_then(|p| p.parse::<i64>().ok()).unwrap_or(0);
        if av != bv {
            return if av < bv { -1 } else { 1 };
        }
    }
    match a.cmp(b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test engine that records nothing and returns Ok.
    struct TestEngine {
        info: Info,
    }

    impl Engine for TestEngine {
        fn info(&self) -> Info {
            self.info.clone()
        }

        fn run(
            &self,
            _ctx: &th_core::Ctx,
            _task: &mut crate::engine::EngineTask,
            _deps: &crate::engine::Dependencies,
        ) -> anyhow::Result<()> {
            Ok(())
        }
    }

    fn engine(name: &str, version: &str, is_default: bool) -> Arc<dyn Engine> {
        Arc::new(TestEngine {
            info: Info { name: name.to_string(), version: version.to_string(), description: String::new(), is_default },
        })
    }

    /// Serialises the tests that touch the global registry (Go runs package
    /// tests sequentially; Rust runs them on parallel threads).
    static REGISTRY_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Port of `TestRegistryDefaultAndLookup`.
    #[test]
    fn registry_default_and_lookup() {
        let _guard = REGISTRY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_registry();
        register(engine("Alpha", "1", false));
        register(engine("Alpha", "2", false));
        register(engine("Beta", "1", true));

        assert_eq!(default_info().name, "Beta");

        let e = lookup("", "").expect("empty lookup returns default");
        assert_eq!(e.info().name, "Beta");

        let e = lookup("Alpha", "").expect("latest Alpha");
        assert_eq!(e.info().version, "2");

        let e = lookup("alpha", "v1").expect("case-insensitive name and v-prefixed version");
        assert_eq!(e.info().version, "1");

        assert!(lookup("Alpha", "9").is_none(), "unknown exact version must fail");

        let list = list();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].name, "Alpha");
        assert_eq!(list[0].version, "2");
        assert_eq!(list[1].version, "1");
        assert_eq!(list[2].name, "Beta");

        reset_registry();
    }

    /// Port of `TestRegistryLookupWithoutDefault`.
    #[test]
    fn registry_lookup_without_default() {
        let _guard = REGISTRY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_registry();
        assert!(lookup("", "").is_none(), "empty registry lookup must fail");
        assert_eq!(default_info().name, "");
    }

    #[test]
    fn compare_versions_is_numeric_then_lexical() {
        assert_eq!(compare_versions("1", "2"), -1);
        assert_eq!(compare_versions("v2", "1"), 1);
        assert_eq!(compare_versions("1.10", "1.9"), 1);
        assert_eq!(compare_versions("1.0", "1.0.0"), -1); // falls back to string compare
        assert_eq!(compare_versions("1.0", "1.0"), 0);
    }
}
