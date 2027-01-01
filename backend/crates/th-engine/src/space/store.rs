//! Port of `backend/internal/execution-engine/concept-space/v1/store.go`.
//!
//! The persistence contract of the concept space: learned weights, environment
//! statistics, durable facts, prober scores, episode history, learned pixel
//! prototypes, revision history and user-level semantic memory.

use crate::*;

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The weight of the seeded probability against observations.
pub const PRIOR_STRENGTH: f64 = 20.0;

/// Serialize a `Duration` as integer nanoseconds (Go's `time.Duration` JSON
/// form) and read it back the same way.
pub mod duration_nanos {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::time::Duration;

    /// Write the duration as i64 nanoseconds.
    pub fn serialize<S: Serializer>(d: &Duration, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_i64(d.as_nanos().min(i64::MAX as u128) as i64)
    }

    /// Read an i64 nanosecond count (negative values are clamped to zero, as
    /// `std::time::Duration` cannot be negative).
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        let n = i64::deserialize(d)?;
        Ok(Duration::from_nanos(n.max(0) as u64))
    }
}

/// Environment-specific outcome counts for one (edge, prober) pair. The
/// effective probability of an edge is a Beta-style posterior:
/// `(priorStrength*p + successes) / (priorStrength + successes + failures)`.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Learned {
    pub successes: f64,
    pub failures: f64,
    pub updated_at: DateTime<Utc>,
}

impl Default for Learned {
    fn default() -> Self {
        Learned { successes: 0.0, failures: 0.0, updated_at: zero_time() }
    }
}

impl Learned {
    /// `successes / (successes + failures)` (0 with no observations).
    pub fn ratio(&self) -> f64 {
        let n = self.successes + self.failures;
        if n <= 0.0 {
            0.0
        } else {
            self.successes / n
        }
    }

    /// The number of observations.
    pub fn count(&self) -> f64 {
        self.successes + self.failures
    }
}

/// Accumulated hit/miss statistics of a prober for a concept.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProberScore {
    pub prober_id: String,
    pub concept_id: String,
    /// "runtime" or "benchmark".
    pub source: String,
    pub tp: i32,
    pub fp: i32,
    #[serde(rename = "fn")]
    pub fn_count: i32,
    pub runs: i32,
    #[serde(with = "duration_nanos")]
    pub total_latency: Duration,
    pub samples: i32,
    pub updated_at: DateTime<Utc>,
}

impl ProberScore {
    /// `TP / (TP + FP)`.
    pub fn precision(&self) -> f64 {
        let d = self.tp + self.fp;
        if d == 0 {
            return 0.0;
        }
        self.tp as f64 / d as f64
    }

    /// `TP / (TP + FN)`.
    pub fn recall(&self) -> f64 {
        let d = self.tp + self.fn_count;
        if d == 0 {
            return 0.0;
        }
        self.tp as f64 / d as f64
    }

    /// The harmonic mean of precision and recall.
    pub fn f1(&self) -> f64 {
        let (p, r) = (self.precision(), self.recall());
        if p + r == 0.0 {
            return 0.0;
        }
        2.0 * p * r / (p + r)
    }

    /// The mean latency per run.
    pub fn avg_latency(&self) -> Duration {
        if self.runs <= 0 {
            return Duration::ZERO;
        }
        self.total_latency / self.runs as u32
    }

    /// The mean latency in milliseconds, for JSON consumers that want
    /// milliseconds.
    pub fn marshal_latency(&self) -> f64 {
        self.avg_latency().as_micros() as f64 / 1000.0
    }
}

/// The persisted summary of one engine run.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EpisodeRecord {
    pub id: String,
    pub task_id: String,
    pub target: String,
    pub action: String,
    pub status: String,
    pub attempts: i32,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    #[serde(with = "duration_nanos")]
    pub duration: Duration,
    /// Extra detail, stored as raw JSON (Go's `json.RawMessage`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

/// The error message of Go's `ErrNotFound`.
pub fn err_not_found() -> anyhow::Error {
    anyhow::anyhow!("not found")
}

/// Persists the concept graph and everything learned about an environment.
/// The engine keeps the graph in memory; the store is the durable graph
/// database behind it.
pub trait Store: Send + Sync {
    /// Close the store, releasing its resources.
    fn close(&self) -> anyhow::Result<()>;

    /// Upsert the concepts and edges of the seeded graph.
    fn save_catalog(&self, g: &Graph) -> anyhow::Result<()>;

    // ---- learned weights, scoped per environment --------------------------

    /// Load the learned weights of an environment.
    fn load_learned(&self, env: &str) -> anyhow::Result<HashMap<String, Learned>>;
    /// Store one learned weight.
    fn save_learned(&self, env: &str, key: &str, l: Learned) -> anyhow::Result<()>;

    // ---- environment statistics -------------------------------------------

    /// Load the observed frequencies of an environment.
    fn load_env_stats(&self, env: &str) -> anyhow::Result<HashMap<String, f64>>;
    /// Store one observed frequency.
    fn save_env_stat(&self, env: &str, key: &str, value: f64) -> anyhow::Result<()>;

    // ---- durable working-memory facts -------------------------------------

    /// Load the durable (non-expired) working-memory facts of an environment:
    /// what the engine learned about this environment that has no expiry
    /// (detected desktop, last opened program, created folder), so a restart
    /// does not start from nothing.
    fn load_facts(&self, env: &str) -> anyhow::Result<Vec<MemoryFact>>;
    /// Upsert one durable fact.
    fn save_fact(&self, env: &str, fact: &MemoryFact) -> anyhow::Result<()>;
    /// Forget one durable fact.
    fn delete_fact(&self, env: &str, key: &str) -> anyhow::Result<()>;

    // ---- prober scores -----------------------------------------------------

    /// All prober scores from runtime outcomes and benchmarks.
    fn load_scores(&self) -> anyhow::Result<Vec<ProberScore>>;
    /// Upsert a prober score.
    fn save_score(&self, s: &ProberScore) -> anyhow::Result<()>;

    // ---- episode history ---------------------------------------------------

    /// Record an episode.
    fn append_episode(&self, ep: &EpisodeRecord) -> anyhow::Result<()>;
    /// The most recent episodes, newest first (limit <= 0 = 50).
    fn list_episodes(&self, limit: i32) -> anyhow::Result<Vec<EpisodeRecord>>;

    // ---- learned pixel prototypes ------------------------------------------

    /// Store a learned pixel prototype.
    fn save_prototype(&self, env: &str, pt: &Prototype) -> anyhow::Result<()>;
    /// Load the pixel prototypes of an environment.
    fn load_prototypes(&self, env: &str) -> anyhow::Result<Vec<Prototype>>;

    // ---- revision history --------------------------------------------------

    /// Store a batch of revisions: append-only, numbered per (scope, entity).
    /// Called in batches on flush.
    fn append_revisions(&self, revs: &[Revision]) -> anyhow::Result<()>;
    /// One entity's history oldest first (limit 0 = all).
    fn load_revisions(&self, scope: &str, entity: &str, limit: i32) -> anyhow::Result<Vec<Revision>>;
    /// Every entity's history within one scope, oldest first.
    fn load_revisions_by_scope(&self, scope: &str, limit: i32) -> anyhow::Result<Vec<Revision>>;
    /// The newest revisions across entities at or after `since` (zero = any),
    /// oldest first.
    fn load_recent_revisions(&self, since: DateTime<Utc>, limit: i32) -> anyhow::Result<Vec<Revision>>;

    // ---- user-level semantic memory ---------------------------------------

    /// The goals the user works toward.
    fn load_goals(&self) -> anyhow::Result<Vec<Goal>>;
    /// Upsert one goal.
    fn save_goal(&self, g: &Goal) -> anyhow::Result<()>;
    /// Forget one goal.
    fn delete_goal(&self, id: &str) -> anyhow::Result<()>;
    /// The elements the user asked to keep (preferences, constraints, names,
    /// remembered facts).
    fn load_semantic_elements(&self) -> anyhow::Result<Vec<SemanticElement>>;
    /// Upsert one semantic element.
    fn save_semantic_element(&self, el: &SemanticElement) -> anyhow::Result<()>;
    /// Forget one semantic element.
    fn delete_semantic_element(&self, key: &str) -> anyhow::Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learned_ratio_and_count() {
        let l = Learned::default();
        assert_eq!(l.ratio(), 0.0);
        assert_eq!(l.count(), 0.0);
        let l = Learned { successes: 3.0, failures: 1.0, ..Default::default() };
        assert_eq!(l.count(), 4.0);
        assert_eq!(l.ratio(), 0.75);
    }

    #[test]
    fn prober_score_metrics() {
        let mut s = ProberScore { tp: 3, fp: 1, fn_count: 1, runs: 2, ..Default::default() };
        assert_eq!(s.precision(), 0.75);
        assert_eq!(s.recall(), 0.75);
        assert_eq!(s.f1(), 0.75);
        s.tp = 2;
        s.fp = 2;
        s.fn_count = 0;
        assert_eq!(s.precision(), 0.5);
        assert_eq!(s.recall(), 1.0);
        assert!((s.f1() - 2.0 / 3.0).abs() < 1e-9);
        let empty = ProberScore::default();
        assert_eq!(empty.precision(), 0.0);
        assert_eq!(empty.recall(), 0.0);
        assert_eq!(empty.f1(), 0.0);
        assert_eq!(empty.avg_latency(), Duration::ZERO);

        let s = ProberScore { runs: 4, total_latency: Duration::from_millis(100), ..Default::default() };
        assert_eq!(s.avg_latency(), Duration::from_millis(25));
        assert_eq!(s.marshal_latency(), 25.0);
    }

    #[test]
    fn prober_score_json_matches_go() {
        let s = ProberScore {
            prober_id: "p".into(),
            concept_id: "c".into(),
            source: "runtime".into(),
            tp: 1,
            fp: 2,
            fn_count: 3,
            runs: 1,
            total_latency: Duration::from_nanos(1_500_000),
            samples: 4,
            updated_at: zero_time(),
        };
        let v = serde_json::to_value(&s).expect("serialize");
        assert_eq!(v["proberId"], "p");
        assert_eq!(v["conceptId"], "c");
        assert_eq!(v["fn"], 3);
        assert_eq!(v["totalLatency"], 1_500_000);
        let back: ProberScore = serde_json::from_value(v).expect("deserialize");
        assert_eq!(back.fn_count, 3);
        assert_eq!(back.total_latency, Duration::from_nanos(1_500_000));
    }

    #[test]
    fn episode_record_json_matches_go() {
        let ep = EpisodeRecord {
            id: "ep-1".into(),
            task_id: "t1".into(),
            target: "desktop.window".into(),
            action: "act.open".into(),
            status: "done".into(),
            attempts: 1,
            duration: Duration::from_nanos(2_000_000),
            ..Default::default()
        };
        let v = serde_json::to_value(&ep).expect("serialize");
        assert_eq!(v["taskId"], "t1");
        assert_eq!(v["duration"], 2_000_000);
        assert!(v.get("detail").is_none(), "omitempty");
        let back: EpisodeRecord = serde_json::from_value(v).expect("deserialize");
        assert_eq!(back.task_id, "t1");
    }
}
