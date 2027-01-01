//! The execution-engine bridge: registers the Concept space engine
//! (`th_engine::Engine`) into the task host's registry, the way the Go
//! concept-space package does in its `init()`
//! (`executionengine.Register(New())`, `concept-space/v1/engine.go`).
//!
//! The two crates keep their own copies of the host contract (the task host
//! does not depend on the engine and the engine does not depend on the
//! host), so this module adapts one to the other: the task host's
//! `EngineTask` → the engine's `Task`, and the host's `LlmAccess` /
//! `SessionAccess` / `Reporter` → the engine's `LlmAccess` / `Session` /
//! `Reporter`.

use std::sync::Arc;

use th_core::{Ctx, Frame};
use th_task::{Dependencies as HostDeps, Engine as HostEngine, EngineTask, Info};

/// The Concept space engine behind the task host's contract.
pub struct ConceptSpaceEngine;

impl HostEngine for ConceptSpaceEngine {
    fn info(&self) -> Info {
        let info = th_engine::Engine::info();
        Info {
            name: info.name,
            version: info.version,
            description: th_engine::Engine::description().to_string(),
            is_default: true,
        }
    }

    fn llm_optional(&self) -> bool {
        th_engine::Engine::llm_optional()
    }

    fn run(&self, ctx: &Ctx, task: &mut EngineTask, deps: &HostDeps) -> anyhow::Result<()> {
        let mut engine_task = th_engine::Task {
            id: task.id.clone(),
            message: task.message.clone(),
            previous_message: task.previous_message.clone(),
            previous_task_id: task.previous_task_id.clone(),
            subject: String::new(),
            provider: task.provider.clone(),
            model: task.model.clone(),
            thinking_level: task.thinking_level.clone(),
            session_id: task.session_id.clone(),
        };
        let engine_deps = th_engine::Dependencies {
            llm: Some(Arc::new(LlmBridge(Arc::clone(&deps.llm)))),
            session: Some(Arc::new(SessionBridge(Arc::clone(&deps.session)))),
            reporter: Some(Arc::new(ReporterBridge(Arc::clone(&deps.reporter)))),
        };
        let result = th_engine::Engine::new().run(ctx, &mut engine_task, &engine_deps);
        // The request as the engine read it (a follow-up completed with its
        // subject): the host keeps it for the next request.
        task.subject = engine_task.subject;
        result
    }
}

/// Registers the Concept space engine as the default engine. Called once at
/// startup (Go's package `init()`).
pub fn register() {
    th_task::register(Arc::new(ConceptSpaceEngine));
}

struct LlmBridge(Arc<dyn th_task::LlmAccess>);

impl th_engine::LlmAccess for LlmBridge {
    fn client(
        &self,
        provider: &str,
        model: &str,
    ) -> anyhow::Result<(Arc<dyn th_llm::Client>, String)> {
        self.0.client(provider, model).map_err(|e| anyhow::anyhow!("{e}"))
    }
}

struct SessionBridge(Arc<dyn th_task::SessionAccess>);

impl th_engine::Session for SessionBridge {
    fn capture_screenshot(&self, ctx: &Ctx) -> anyhow::Result<Arc<Frame>> {
        self.0.capture_screenshot(ctx).map(Arc::new)
    }

    fn windows_json(&self, ctx: &Ctx) -> anyhow::Result<String> {
        self.0.windows_json(ctx)
    }

    fn cursor_position(&self) -> (i32, i32) {
        self.0.cursor_position()
    }

    fn prepare_artifacts_dir(&self, task_id: &str) -> anyhow::Result<String> {
        self.0.prepare_artifacts_dir(task_id)
    }

    /// The host's session is the real X display (Go: `deps.Windows ==
    /// HostWindows`, `deps.Actuator` is `HostActuator`).
    fn is_host(&self) -> bool {
        true
    }
}

struct ReporterBridge(Arc<dyn th_task::Reporter>);

impl th_engine::Reporter for ReporterBridge {
    fn update_task_status(&self, task_id: &str, status: &str, message: &str) {
        self.0.update_task_status(task_id, status, message);
    }

    fn update_subtask(
        &self,
        task_id: &str,
        subtask_id: i32,
        description: &str,
        is_active: bool,
        actions: Option<Vec<serde_json::Map<String, serde_json::Value>>>,
    ) {
        self.0.update_subtask(task_id, subtask_id, description, is_active, actions);
    }

    fn update_action(
        &self,
        task_id: &str,
        subtask_id: i32,
        action_index: i32,
        action: serde_json::Map<String, serde_json::Value>,
    ) {
        self.0.update_action(task_id, subtask_id, action_index, action);
    }

    fn emit(&self, update_type: &str, data: serde_json::Value) {
        self.0.emit(update_type, data);
    }

    fn add_tokens(&self, tokens: i64) {
        self.0.add_tokens(tokens);
    }

    fn get_user_assist(&self, task_id: &str) -> Option<String> {
        self.0.get_user_assist(task_id)
    }

    fn cleanup_user_assist(&self, task_id: &str) {
        self.0.cleanup_user_assist(task_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The engine is registered under the name/version the UI selects
    /// ("Concept space" / "1") and is the default engine.
    #[test]
    fn registers_the_concept_space_engine() {
        // The registry is process-global: reset, register, check, restore the
        // registry state the rest of this test binary expects (empty).
        th_task::reset_registry();
        register();
        let info = th_task::default_info();
        assert_eq!(info.name, "Concept space");
        assert_eq!(info.version, "1");
        assert!(info.is_default);
        let found = th_task::lookup("Concept space", "1").expect("lookup Concept space/1");
        assert_eq!(found.info().name, "Concept space");
        assert!(found.llm_optional());
        let all = th_task::list();
        assert!(all.iter().any(|i| i.name == "Concept space" && i.version == "1"));
        th_task::reset_registry();
    }
}
