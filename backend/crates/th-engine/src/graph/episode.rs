//! Port of `backend/internal/execution-engine/concept-space/v1/episode.go`.

use crate::*;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

// Engine identity.
pub const ENGINE_NAME: &str = "Concept space";
pub const ENGINE_FULL_NAME: &str = "Probabilistic concept space";
pub const ENGINE_VERSION: &str = "1";
pub const ENGINE_DESCRIPTION: &str = "Recognizes concepts through a probabilistic requirement chain of local probers (geometric primitives, entropy, pixels, the window manager), acts on them and learns from every outcome.";

/// EngineInfo identifies the engine in snapshots.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EngineInfo {
    pub name: String,
    pub full_name: String,
    pub version: String,
}

// Engine phases.
pub const PHASE_RESOLVE: &str = "resolve";
pub const PHASE_OBSERVE: &str = "observe";
pub const PHASE_RECOGNIZE: &str = "recognize";
pub const PHASE_ACT: &str = "act";
pub const PHASE_VERIFY: &str = "verify";
pub const PHASE_LEARN: &str = "learn";
pub const PHASE_DONE: &str = "done";
pub const PHASE_IDLE: &str = "idle";

/// Resolution is the result of mapping a request to a target concept and an
/// action: the object of the request and what should happen to it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Resolution {
    pub concept_id: String,
    pub concept_name: String,
    pub action_id: String,
    pub action_name: String,
    pub by: String,
    pub confidence: f64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tokens: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub params: HashMap<String, serde_json::Value>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub act_on: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<Box<Question>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub semantics: Option<Box<SemanticFrame>>,
}

/// Attempt is one try of acting on a recognized instance and verifying the
/// expected outcome. Failed attempts are kept with the reason they failed so
/// successful and failed branches can both be reused later.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Attempt {
    pub index: i32,
    pub instance_id: String,
    pub rect: Rect,
    pub posterior: f64,
    pub action_id: String,
    pub at: DateTime<Utc>,
    pub outcome: String,
    #[serde(skip_serializing_if = "is_false")]
    pub no_effect: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub chain: Vec<Arc<ChainItem>>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub plan_edge: String,
    pub latency_ms: i64,
    // What undo needs to know about an action: what it was for, what it
    // typed, and which windows were there before and after.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub goal: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub concept_id: String,
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub window_id: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub windows_before: Vec<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub windows_after: Vec<u32>,
}

impl Default for Attempt {
    fn default() -> Self {
        Attempt {
            index: 0,
            instance_id: String::new(),
            rect: Rect::default(),
            posterior: 0.0,
            action_id: String::new(),
            at: zero_time(),
            outcome: String::new(),
            no_effect: false,
            note: String::new(),
            chain: Vec::new(),
            plan_edge: String::new(),
            latency_ms: 0,
            goal: String::new(),
            text: String::new(),
            concept_id: String::new(),
            window_id: 0,
            windows_before: Vec::new(),
            windows_after: Vec::new(),
        }
    }
}

/// ExpectationState tracks one expected consequence of an action over time.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExpectationState {
    pub concept_id: String,
    pub concept_name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub relation: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub group: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub target: String,
    #[serde(skip_serializing_if = "is_false")]
    pub gone: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub hidden: bool,
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub window_id: u32,
    #[serde(skip_serializing_if = "is_false")]
    pub match_size: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub inside_work: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub want: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub want_color: String,
    #[serde(skip_serializing_if = "is_false")]
    pub may_hold: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub optional: bool,
    pub min_ms: i64,
    pub max_ms: i64,
    pub status: String,
    pub actual_ms: i64,
    pub posterior: f64,
    pub rect: Rect,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test: Option<TestView>,
    pub polls: i32,
    /// The thing showed what was asked for but had not stopped changing at the
    /// last look; a frame that did not change since is what settles it (never
    /// serialized).
    #[serde(skip)]
    pub settling: bool,
}

impl Default for ExpectationState {
    fn default() -> Self {
        ExpectationState {
            concept_id: String::new(),
            concept_name: String::new(),
            relation: String::new(),
            group: String::new(),
            target: String::new(),
            gone: false,
            hidden: false,
            window_id: 0,
            match_size: false,
            inside_work: false,
            want: String::new(),
            want_color: String::new(),
            may_hold: false,
            optional: false,
            min_ms: 0,
            max_ms: 0,
            status: String::new(),
            actual_ms: 0,
            posterior: 0.0,
            rect: Rect::default(),
            test: None,
            polls: 0,
            settling: false,
        }
    }
}

/// TimelineEvent is a dated step of an episode; expectation events carry the
/// time window they were expected in and the time they actually took.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TimelineEvent {
    pub seq: i32,
    pub at: DateTime<Utc>,
    pub offset_ms: i64,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub concept: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub prober: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub expect_min_ms: i64,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub expect_max_ms: i64,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub actual_ms: i64,
}

impl Default for TimelineEvent {
    fn default() -> Self {
        TimelineEvent {
            seq: 0,
            at: zero_time(),
            offset_ms: 0,
            kind: String::new(),
            concept: String::new(),
            prober: String::new(),
            note: String::new(),
            expect_min_ms: 0,
            expect_max_ms: 0,
            actual_ms: 0,
        }
    }
}

/// EpisodeEffect is a change a step made to the file system: undo reads it to
/// reverse the step (a created folder or file is removed, a renamed entry is
/// renamed back; a deleted file's content is not kept, so it cannot be
/// restored).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EpisodeEffect {
    pub op: String,
    pub path: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub to: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kind: String,
}

/// Episode is one engine run: the request, how it was conceptualized, what
/// was recognized, which actions were tried and what came of them.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Episode {
    pub id: String,
    pub task_id: String,
    pub request: String,
    pub phase: String,
    pub outcome: String,
    pub summary: String,
    pub started_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<Box<Resolution>>,
    /// File-system changes the episode made (undo reads them).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<EpisodeEffect>,
    pub attempts: Vec<Attempt>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub plans: Vec<Plan>,
    pub expectations: Vec<Arc<ExpectationState>>,
    pub on_screen: Vec<Arc<Instance>>,
    pub instances: Vec<Arc<Instance>>,
    pub chain: Vec<Arc<ChainItem>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame: Option<FrameInfo>,
    pub timeline: Vec<TimelineEvent>,
    pub llm_requests: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub semantics: Option<Box<SemanticFrame>>,
}

impl Default for Episode {
    fn default() -> Self {
        Episode {
            id: String::new(),
            task_id: String::new(),
            request: String::new(),
            phase: String::new(),
            outcome: String::new(),
            summary: String::new(),
            started_at: zero_time(),
            updated_at: zero_time(),
            target: None,
            effects: Vec::new(),
            attempts: Vec::new(),
            plans: Vec::new(),
            expectations: Vec::new(),
            on_screen: Vec::new(),
            instances: Vec::new(),
            chain: Vec::new(),
            frame: None,
            timeline: Vec::new(),
            llm_requests: 0,
            semantics: None,
        }
    }
}

/// ScoreView is a compact prober score.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScoreView {
    pub tp: i32,
    pub fp: i32,
    #[serde(rename = "fn")]
    pub fn_count: i32,
    pub precision: f64,
    pub recall: f64,
    pub f1: f64,
    pub samples: i32,
}

/// score_view renders a prober score for the UI (nil when there are no
/// outcomes yet).
pub fn score_view(s: Option<&ProberScore>) -> Option<ScoreView> {
    let s = s?;
    if s.tp + s.fp + s.fn_count == 0 {
        return None;
    }
    Some(ScoreView {
        tp: s.tp,
        fp: s.fp,
        fn_count: s.fn_count,
        precision: round_to(s.precision(), 3),
        recall: round_to(s.recall(), 3),
        f1: round_to(s.f1(), 3),
        samples: s.samples,
    })
}

/// ProberView describes a prober for the UI.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProberView {
    pub id: String,
    pub kind: String,
    pub description: String,
    pub concepts: Vec<String>,
    pub runs: i32,
    pub avg_latency_ms: f64,
    pub hits: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<ScoreView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub benchmark: Option<ScoreView>,
}

/// BeliefView is a fluid probability: a learned edge or an observed frequency.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BeliefView {
    pub kind: String,
    pub key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub from: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub to: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub from_name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub to_name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub relation: String,
    pub p: f64,
    #[serde(rename = "pBase")]
    pub p_base: f64,
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub successes: f64,
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub failures: f64,
}

/// Thresholds of the engine, as shown in the snapshot.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SnapshotThresholds {
    pub identify: f64,
    pub hard: f64,
}

/// Snapshot is the complete live state of the engine for the UI.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Snapshot {
    pub engine: EngineInfo,
    pub env: String,
    pub phase: String,
    pub updated_at: DateTime<Utc>,
    pub concepts: i32,
    pub edges: i32,
    pub task: Option<Box<Episode>>,
    pub frame: Option<FrameInfo>,
    pub on_screen: Vec<Arc<Instance>>,
    pub probers: Vec<ProberView>,
    pub beliefs: Vec<BeliefView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entropy: Option<EntropyReport>,
    #[serde(rename = "entropyAreas", skip_serializing_if = "Vec::is_empty")]
    pub areas: Vec<HighEntropyRegion>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub foci: Vec<Focus>,
    pub prototypes: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemoryView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<StepView>,
    pub thresholds: SnapshotThresholds,
}

impl Default for Snapshot {
    fn default() -> Self {
        Snapshot {
            engine: EngineInfo::default(),
            env: String::new(),
            phase: String::new(),
            updated_at: zero_time(),
            concepts: 0,
            edges: 0,
            task: None,
            frame: None,
            on_screen: Vec::new(),
            probers: Vec::new(),
            beliefs: Vec::new(),
            entropy: None,
            areas: Vec::new(),
            foci: Vec::new(),
            prototypes: 0,
            memory: None,
            step: None,
            thresholds: SnapshotThresholds::default(),
        }
    }
}

pub(crate) fn is_false(b: &bool) -> bool {
    !*b
}

pub(crate) fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

pub(crate) fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

pub(crate) fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

pub(crate) fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

/// Duration in milliseconds as the JSON `*Ms` fields carry it.
pub(crate) fn duration_ms(d: Duration) -> i64 {
    d.as_millis() as i64
}
