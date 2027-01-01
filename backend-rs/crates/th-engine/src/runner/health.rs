//! Port of `backend/internal/execution-engine/concept-space/v1/health.go`.
//!
//! Engine-internal resource usage and self-healing: a prober panic never
//! aborts a task, and the space keeps its frames and working memory bounded.

use crate::*;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Summarizes engine-internal resource usage and self-healing activity (for
/// engine self-monitoring, not user clutter) (Go's `HealthReport`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HealthReport {
    #[serde(rename = "heapAllocMB")]
    pub heap_alloc_mb: u64,
    pub goroutines: i32,
    pub frames_kept: i32,
    pub memory_entities: i32,
    pub memory_facts: i32,
    pub prober_panics: i64,
    pub heal_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_heal_at: Option<DateTime<Utc>>,
}

static PROBER_PANIC_COUNT: AtomicI64 = AtomicI64::new(0);
static HEAL_COUNT: AtomicI64 = AtomicI64::new(0);

/// Runs a prober with panic recovery so an unexpected pixel/slice panic in any
/// local prober never crashes the backend server or aborts a task (Go's
/// `safeProbe`).
pub fn safe_probe(p: &dyn Prober, ctx: &Ctx, obs: &Arc<Observation>, px: &Pixels, scope: &Scope) -> anyhow::Result<Vec<Evidence>> {
    let run = std::panic::AssertUnwindSafe(|| p.probe(ctx, obs, px, scope));
    match std::panic::catch_unwind(run) {
        Ok(r) => r,
        Err(payload) => {
            PROBER_PANIC_COUNT.fetch_add(1, Ordering::SeqCst);
            let detail = panic_message(payload.as_ref());
            logf(format!("self-heal: prober {} panicked and was recovered: {detail}", p.id()));
            Err(anyhow::anyhow!("prober {} recovered from panic: {detail}", p.id()))
        }
    }
}

/// The text of a caught panic payload.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        return (*s).to_string();
    }
    if let Some(s) = payload.downcast_ref::<String>() {
        return s.clone();
    }
    "unknown panic".to_string()
}

/// A numeric field of this process's `/proc/self/status` (in kB).
fn proc_status_kb(field: &str) -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(field) {
            let rest = rest.trim_start_matches(':').trim();
            let n = rest.split_whitespace().next()?;
            return n.parse::<u64>().ok();
        }
    }
    None
}

impl Space {
    /// A lightweight snapshot of the engine's resource usage (Go's `Health`).
    /// The Rust port reads the process's resident memory and thread count
    /// where Go reads the heap and the goroutine count.
    pub fn health(&self) -> HealthReport {
        let frames = self.lock_state().frames.len() as i32;
        let (ents, facts) = {
            let inner = self.memory().lock();
            (inner.entities.len() as i32, inner.facts.len() as i32)
        };
        HealthReport {
            heap_alloc_mb: proc_status_kb("VmRSS").map(|kb| kb / 1024).unwrap_or(0),
            goroutines: proc_status_kb("Threads").unwrap_or(0) as i32,
            frames_kept: frames,
            memory_entities: ents,
            memory_facts: facts,
            prober_panics: PROBER_PANIC_COUNT.load(Ordering::SeqCst),
            heal_count: HEAL_COUNT.load(Ordering::SeqCst),
            last_heal_at: None,
        }
    }

    /// Trims stale frame references, expired working-memory facts, and excess
    /// gone entities so long-running sessions stay bounded in memory and never
    /// leak (Go's `SelfHeal`).
    pub fn self_heal(&self) -> bool {
        let mut healed = false;
        {
            let mut st = self.lock_state();
            let ring = st.config.frame_ring.max(1) as usize;
            // Break any lingering prev pointer on the oldest frame in the ring
            // so old frame buffers can be reclaimed immediately.
            if st.frames.len() > ring {
                let drop = st.frames.len() - ring;
                st.frames.drain(0..drop);
                healed = true;
            }
            if let Some(first) = st.frames.first() {
                if first.prev().is_some() {
                    first.clear_prev();
                    healed = true;
                }
            }
        }
        {
            let mem = self.memory();
            let mut inner = mem.lock();
            let now = Utc::now();
            let expired: Vec<String> = inner
                .facts
                .iter()
                .filter(|(_, f)| !f.is_durable() && now > f.expires_at)
                .map(|(k, _)| k.clone())
                .collect();
            for k in expired {
                inner.delete_fact(&k);
                healed = true;
            }
            // Drop gone entities older than 10 minutes to keep working memory
            // crisp.
            let stale: Vec<String> = inner
                .entities
                .iter()
                .filter(|(_, e)| e.state == "gone" && (now - e.last_seen) > chrono::Duration::minutes(10))
                .map(|(id, _)| id.clone())
                .collect();
            for id in stale {
                inner.entities.remove(&id);
                healed = true;
            }
            // The entity cap (Go's `pruneEntitiesLocked`): the oldest gone
            // entities go first, then the oldest ones.
            if inner.entities.len() > inner.max_entities {
                let mut list: Vec<(String, DateTime<Utc>, bool)> = inner
                    .entities
                    .iter()
                    .map(|(id, e)| (id.clone(), e.last_seen, e.state == "present"))
                    .collect();
                list.sort_by(|a, b| {
                    if a.2 != b.2 {
                        return a.2.cmp(&b.2); // drop gone entities first
                    }
                    a.1.cmp(&b.1)
                });
                let drop_n = list.len() - inner.max_entities;
                for (id, _, _) in list.into_iter().take(drop_n) {
                    inner.entities.remove(&id);
                }
                healed = true;
            }
        }
        // High-water mark: drop all but the latest frame to reclaim memory
        // fast.
        if proc_status_kb("VmRSS").map(|kb| kb * 1024).unwrap_or(0) > 512 * 1024 * 1024 {
            let mut st = self.lock_state();
            if st.frames.len() > 1 {
                let last = st.frames.pop();
                st.frames.clear();
                if let Some(f) = last {
                    f.clear_prev();
                    st.frames.push(f);
                }
                healed = true;
            }
        }
        if healed {
            HEAL_COUNT.fetch_add(1, Ordering::SeqCst);
        }
        healed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::Duration;

    struct PanicProber;

    impl Prober for PanicProber {
        fn id(&self) -> &str {
            "test.panic"
        }
        fn kind(&self) -> &str {
            "test"
        }
        fn desc(&self) -> &str {
            "panics on purpose"
        }
        fn needs(&self) -> Vec<String> {
            Vec::new()
        }
        fn probe(&self, _ctx: &Ctx, _obs: &Observation, _px: &Pixels, _scope: &Scope) -> anyhow::Result<Vec<Evidence>> {
            panic!("boom");
        }
    }

    #[test]
    fn safe_probe_recovers_a_panicking_prober() {
        let obs = Observation::new_shared(0, Some(Arc::new(Frame::filled(10, 10, [0, 0, 0, 255]))), None);
        let px = Pixels::new(obs.clone(), "test.panic");
        let before = PROBER_PANIC_COUNT.load(Ordering::SeqCst);
        let err = safe_probe(&PanicProber, &Ctx::background(), &obs, &px, &Scope::default())
            .expect_err("the panic is an error, not a crash");
        assert!(err.to_string().contains("recovered from panic: boom"), "{err}");
        assert_eq!(PROBER_PANIC_COUNT.load(Ordering::SeqCst), before + 1);
    }

    #[test]
    fn health_reports_the_frames_kept() {
        let s = crate::test_support::new_test_space();
        let report = s.health();
        assert_eq!(report.frames_kept, 0);
        s.new_observation(Some(Arc::new(Frame::filled(8, 8, [0, 0, 0, 255]))), "", Point::new(0, 0), false, Duration::ZERO);
        assert_eq!(s.health().frames_kept, 1);
    }
}
