//! Port of `backend/internal/execution-engine/concept-space/v1/revisions.go`.
//!
//! The append-only revision ledger shared by the concept graph and the
//! working memory, plus the revision types, queries and state replay.

use crate::*;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The Go zero time (`time.Time{}`): 0001-01-01T00:00:00Z.
pub fn zero_time() -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp(-62_135_596_800, 0).unwrap_or(DateTime::<Utc>::MIN_UTC)
}

/// Reports whether a timestamp is the zero time (Go `t.IsZero()`).
pub fn is_zero_time(t: &DateTime<Utc>) -> bool {
    t.timestamp() == -62_135_596_800 && t.timestamp_subsec_nanos() == 0
}

// What kind of thing a revision belongs to. A concept's history covers the
// concept itself and its elements (attributes and outgoing relations); working
// memory keeps the history of its facts, tracked entities and semantic
// elements.
pub const REV_SCOPE_CONCEPT: &str = "concept";
pub const REV_SCOPE_FACT: &str = "fact";
pub const REV_SCOPE_ENTITY: &str = "entity";
pub const REV_SCOPE_ELEMENT: &str = "element";
pub const REV_SCOPE_ENV: &str = "env";

// Revision kinds.
pub const REV_BASELINE: &str = "baseline";
pub const REV_CREATED: &str = "created";
pub const REV_UPDATED: &str = "updated";
pub const REV_ATTRIBUTE: &str = "attribute";
pub const REV_STRUCTURAL: &str = "structural";
pub const REV_PROBABILITY: &str = "probability";
pub const REV_ANOMALY: &str = "anomaly";
pub const REV_VALUE: &str = "value";
pub const REV_STATE: &str = "state";
pub const REV_REVERTED: &str = "reverted";
pub const REV_REMOVED: &str = "removed";

/// Change is one field-level difference between two revisions. Old is nil
/// when the field did not exist before, New is nil when it was removed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Change {
    pub field: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new: Option<serde_json::Value>,
}

impl Change {
    /// A change of one field.
    pub fn new(field: &str, old: Option<serde_json::Value>, new: Option<serde_json::Value>) -> Change {
        Change { field: field.to_string(), old, new }
    }
}

/// Revision is an immutable, numbered version of one concept or concept
/// element. Versions of one entity start at 1 and increase monotonically, so
/// the latest state is always the highest version and the history can be
/// traversed by version or by time.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Revision {
    /// Globally increasing order.
    pub seq: i64,
    /// concept | fact | entity | element | env
    pub scope: String,
    /// Concept id, fact key, element key, entity id…
    pub entity: String,
    /// Per-entity version, 1, 2, 3…
    pub version: i64,
    /// When the change was learned.
    pub at: DateTime<Utc>,
    /// baseline | created | updated | attribute | structural | probability |
    /// anomaly | value | state | reverted | removed
    pub kind: String,
    /// learned | observed | action | user | llm | reverted…
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cause: String,
    /// website | screen | command | probe | graph…
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// Short explanation.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub confidence: f64,
    /// 0..1: how surprising this change was.
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub anomaly: f64,
    /// Field-level delta (compact).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<Change>,
    /// Full state (baseline / periodic checkpoint).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<HashMap<String, serde_json::Value>>,
    /// Extra metadata (version label, expected elements, …).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<HashMap<String, serde_json::Value>>,
}

impl Default for Revision {
    fn default() -> Self {
        Revision {
            seq: 0,
            scope: String::new(),
            entity: String::new(),
            version: 0,
            at: zero_time(),
            kind: String::new(),
            cause: String::new(),
            source: String::new(),
            reason: String::new(),
            confidence: 0.0,
            anomaly: 0.0,
            changes: Vec::new(),
            snapshot: None,
            data: None,
        }
    }
}

impl Revision {
    /// Renders the revision in one line, for logs, answers and the UI.
    pub fn summary(&self) -> String {
        let mut b = String::new();
        b.push_str(&self.scope);
        b.push(' ');
        b.push_str(&self.entity);
        if !self.kind.is_empty() {
            b.push_str(&format!(" [{} v{}]", self.kind, self.version));
        }
        if !self.changes.is_empty() {
            b.push_str(": ");
            for (i, c) in self.changes.iter().enumerate() {
                if i > 0 {
                    b.push_str("; ");
                }
                match (&c.old, &c.new) {
                    (old, Some(new)) if old.is_none() => b.push_str(&format!("{}={}", c.field, short_value(&Some(new.clone())))),
                    (Some(old), None) => b.push_str(&format!("{}: {} → (removed)", c.field, short_value(&Some(old.clone())))),
                    (old, new) => b.push_str(&format!("{}: {} → {}", c.field, short_value(old), short_value(new))),
                }
            }
        }
        if self.anomaly > 0.0 {
            b.push_str(&format!(" (anomaly {:.2})", self.anomaly));
        }
        if !self.cause.is_empty() {
            b.push_str(&format!(" [{}", self.cause));
            if !self.source.is_empty() && self.source != self.cause {
                b.push_str(&format!(" via {}", self.source));
            }
            b.push(']');
        }
        b
    }
}

/// Renders a revision with the time it was recorded, for answers that
/// traverse history ("what changed?").
pub fn describe_revision(r: &Revision) -> String {
    if is_zero_time(&r.at) {
        return r.summary();
    }
    format!("{} at {}", r.summary(), r.at.format("%H:%M:%S"))
}

fn short_value(v: &Option<serde_json::Value>) -> String {
    match v {
        None | Some(serde_json::Value::Null) => "nil".to_string(),
        Some(val) => {
            let s = sprint_value(val);
            let chars: Vec<char> = s.chars().collect();
            if chars.len() > 72 {
                let mut cut: String = chars[..69].iter().collect();
                cut.push('…');
                cut
            } else {
                s
            }
        }
    }
}

/// Go's `fmt.Sprint` for a JSON value (strings unquoted, maps as
/// `map[k:v]` with sorted keys, slices as `[a b]`), used in summaries.
pub fn sprint_value(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => "<nil>".to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else {
                match n.as_f64() {
                    Some(f) => format_go_float(f),
                    None => n.to_string(),
                }
            }
        }
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(a) => {
            let parts: Vec<String> = a.iter().map(sprint_value).collect();
            format!("[{}]", parts.join(" "))
        }
        serde_json::Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys.iter().map(|k| format!("{}:{}", k, sprint_value(&m[*k]))).collect();
            format!("map[{}]", parts.join(" "))
        }
    }
}

fn format_go_float(f: f64) -> String {
    if f == f.trunc() && f.abs() < 1e15 {
        format!("{}", f as i64)
    } else {
        format!("{}", f)
    }
}

/// RevisionQuery filters a revision search. Zero fields match everything.
#[derive(Clone, Debug)]
pub struct RevisionQuery {
    pub scope: String,
    pub entity: String,
    pub entity_prefix: String,
    pub kind: String,
    pub cause: String,
    pub source: String,
    pub since: DateTime<Utc>,
    pub until: DateTime<Utc>,
    pub min_anomaly: f64,
    /// Case-insensitive substring over entity/reason/changes/data.
    pub contains: String,
    /// 0 = all.
    pub limit: i32,
    /// Newest first.
    pub desc: bool,
}

impl Default for RevisionQuery {
    fn default() -> Self {
        RevisionQuery {
            scope: String::new(),
            entity: String::new(),
            entity_prefix: String::new(),
            kind: String::new(),
            cause: String::new(),
            source: String::new(),
            since: zero_time(),
            until: zero_time(),
            min_anomaly: 0.0,
            contains: String::new(),
            limit: 0,
            desc: false,
        }
    }
}

/// RevisionStats is a compact summary of the revision log.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RevisionStats {
    pub entities: usize,
    pub revisions: i64,
    pub in_memory: usize,
    pub anomalies: usize,
    pub unflushed: usize,
}

/// entityHistory is the in-memory history of one entity. Revisions are kept
/// ascending by Version. When the entity grows past the cap the oldest
/// non-baseline revisions are dropped from memory (they stay in the store);
/// the baseline snapshot is always kept so state can be reconstructed.
#[derive(Clone, Debug, Default)]
struct EntityHistory {
    scope: String,
    entity: String,
    revs: Vec<Arc<Revision>>,
    /// Highest version ever assigned (may exceed len(revs)).
    total: i64,
    last_hash: u64,
    /// History was loaded from the store (or no store is attached).
    loaded: bool,
}

impl EntityHistory {
    fn latest(&self) -> Option<&Arc<Revision>> {
        self.revs.last()
    }
}

struct LogInner {
    clock: Option<Box<dyn Fn() -> DateTime<Utc> + Send + Sync>>,
    histories: HashMap<String, EntityHistory>,
    recent: Vec<Option<Arc<Revision>>>,
    recent_next: usize,
    seq: i64,
    flushed_seq: i64,
    max_per_entity: usize,
    recent_cap: usize,
    snapshot_every: i64,
    dirty: Vec<Arc<Revision>>,
}

impl LogInner {
    fn now(&self) -> DateTime<Utc> {
        match &self.clock {
            Some(f) => f(),
            None => Utc::now(),
        }
    }

    fn append_recent(&mut self, rp: Arc<Revision>) {
        if self.recent_cap == 0 {
            return;
        }
        if self.recent.len() < self.recent_cap {
            self.recent.push(Some(rp));
            return;
        }
        let idx = self.recent_next % self.recent_cap;
        self.recent[idx] = Some(rp);
        self.recent_next = (self.recent_next + 1) % self.recent_cap;
    }

    fn each_recent(&self, mut f: impl FnMut(&Arc<Revision>)) {
        if self.recent.len() < self.recent_cap || self.recent_cap == 0 {
            for r in self.recent.iter().flatten() {
                f(r);
            }
            return;
        }
        for i in 0..self.recent_cap {
            if let Some(r) = &self.recent[(self.recent_next + i) % self.recent_cap] {
                f(r);
            }
        }
    }

    /// Bounds the in-memory history of one entity in place, always keeping a
    /// baseline snapshot at the front when there is one.
    fn trim_entity(&mut self, key: &str) {
        let max_per_entity = self.max_per_entity;
        if max_per_entity == 0 {
            return;
        }
        let h = match self.histories.get_mut(key) {
            Some(h) => h,
            None => return,
        };
        if h.revs.len() <= max_per_entity {
            return;
        }
        let first = &h.revs[0];
        let keep_first = first.snapshot.is_some() || first.kind == REV_BASELINE || first.kind == REV_CREATED;
        let mut keep = max_per_entity;
        if keep_first {
            keep -= 1;
        }
        if keep < 1 {
            keep = 1;
        }
        let start = h.revs.len() - keep;
        if keep_first && max_per_entity == 1 {
            h.revs.truncate(1);
            return;
        }
        if keep_first {
            let mut kept: Vec<Arc<Revision>> = Vec::with_capacity(keep + 1);
            kept.push(h.revs[0].clone());
            kept.extend(h.revs[start..].iter().cloned());
            h.revs = kept;
            return;
        }
        h.revs = h.revs[start..].to_vec();
    }
}

/// RevisionLog is the append-only version ledger shared by the concept graph
/// and the working memory. Recording is O(1) (one lock, one append, a small
/// fingerprint); the latest revision of an entity is O(1); lookups by version
/// are O(log n); lookups by time and full state replay are O(n) over the
/// (bounded) in-memory window.
///
/// Identical consecutive revisions are dropped, and [`RevisionLog::record_coalesced`]
/// merges rapid updates of the same kind (a window being dragged, a noisy
/// statistic) into one revision instead of flooding the history.
pub struct RevisionLog {
    mu: Mutex<LogInner>,
}

impl Default for RevisionLog {
    fn default() -> Self {
        Self::new()
    }
}

impl RevisionLog {
    /// Creates an empty revision log with bounded memory.
    pub fn new() -> RevisionLog {
        RevisionLog {
            mu: Mutex::new(LogInner {
                clock: None,
                histories: HashMap::new(),
                recent: Vec::new(),
                recent_next: 0,
                seq: 0,
                flushed_seq: 0,
                max_per_entity: 96,
                recent_cap: 4096,
                snapshot_every: 24,
                dirty: Vec::new(),
            }),
        }
    }

    /// Overrides the time source (tests).
    pub fn set_clock<F: Fn() -> DateTime<Utc> + Send + Sync + 'static>(&self, f: F) {
        let mut inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        inner.clock = Some(Box::new(f));
    }

    /// Bounds the per-entity history and the recent-revision ring.
    pub fn set_limits(&self, max_per_entity: usize, recent_cap: usize) {
        let mut inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        if max_per_entity > 0 {
            inner.max_per_entity = max_per_entity;
        }
        if recent_cap > 0 {
            inner.recent_cap = recent_cap;
        }
    }

    /// Appends a new version of an entity. Returns None when the revision
    /// carries no change or is identical to the entity's latest revision.
    pub fn record(&self, rev: Revision) -> Option<Revision> {
        self.record_window(rev, None)
    }

    /// [`RevisionLog::record`], except that an update of the same entity and
    /// kind younger than `window` is merged into the latest (not yet
    /// persisted) revision.
    pub fn record_coalesced(&self, rev: Revision, window: Duration) -> Option<Revision> {
        self.record_window(rev, Some(window))
    }

    fn record_window(&self, mut rev: Revision, coalesce: Option<Duration>) -> Option<Revision> {
        if rev.scope.is_empty() || rev.entity.is_empty() {
            return None;
        }
        let has_data = rev.data.as_ref().map(|m| !m.is_empty()).unwrap_or(false);
        let has_snapshot = rev.snapshot.as_ref().map(|m| !m.is_empty()).unwrap_or(false);
        if rev.changes.is_empty() && !has_snapshot && !has_data && rev.anomaly == 0.0 && rev.reason.is_empty() {
            return None;
        }
        if rev.kind.is_empty() {
            rev.kind = REV_UPDATED.to_string();
        }
        rev.confidence = clamp01(rev.confidence);
        if rev.anomaly < 0.0 {
            rev.anomaly = 0.0;
        } else if rev.anomaly > 1.0 {
            rev.anomaly = 1.0;
        }
        let fp = revision_fingerprint(&rev);
        let key = history_key(&rev.scope, &rev.entity);

        let mut inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        if is_zero_time(&rev.at) {
            rev.at = inner.now();
        }
        let flushed_seq = inner.flushed_seq;
        let mut coalesced: Option<Revision> = None;
        {
            if !inner.histories.contains_key(&key) {
                inner.histories.insert(
                    key.clone(),
                    EntityHistory {
                        scope: rev.scope.clone(),
                        entity: rev.entity.clone(),
                        ..Default::default()
                    },
                );
            }
            let h = inner.histories.get_mut(&key).expect("history was inserted above");
            if h.total > 0 {
                if let Some(last) = h.latest().cloned() {
                    if let Some(window) = coalesce {
                        if !window.is_zero()
                            && last.kind == rev.kind
                            && last.seq > flushed_seq
                            && rev.at >= last.at
                            && (rev.at - last.at).to_std().unwrap_or_default() <= window
                        {
                            let mut merged = (*last).clone();
                            merge_revision(&mut merged, &rev);
                            coalesced = Some(merged);
                        }
                    }
                    if coalesced.is_none() && h.last_hash == fp {
                        return None;
                    }
                }
            }
        }
        if let Some(merged) = coalesced {
            // Replace the mutated revision everywhere it is shared.
            let new_hash = revision_fingerprint(&merged);
            let seq = merged.seq;
            let arc = Arc::new(merged.clone());
            if let Some(h) = inner.histories.get_mut(&key) {
                if let Some(last_slot) = h.revs.last_mut() {
                    *last_slot = arc.clone();
                }
                h.last_hash = new_hash;
            }
            for slot in inner.recent.iter_mut() {
                if let Some(r) = slot {
                    if r.seq == seq {
                        *slot = Some(arc.clone());
                    }
                }
            }
            for d in inner.dirty.iter_mut() {
                if d.seq == seq {
                    *d = arc.clone();
                }
            }
            return Some(merged);
        }

        inner.seq += 1;
        rev.seq = inner.seq;
        let rp = {
            let h = inner.histories.get_mut(&key).expect("history was inserted above");
            h.total += 1;
            rev.version = h.total;
            let rp = Arc::new(rev.clone());
            h.revs.push(rp.clone());
            h.last_hash = fp;
            rp
        };
        inner.trim_entity(&key);
        inner.append_recent(rp.clone());
        inner.dirty.push(rp);
        Some(rev)
    }

    /// Records the full state of an entity as its baseline when it has no
    /// revision yet, so later changes can be replayed and compared.
    pub fn ensure_snapshot(&self, scope: &str, entity: &str, snapshot: &HashMap<String, serde_json::Value>, kind: &str) -> Option<Revision> {
        if snapshot.is_empty() || scope.is_empty() || entity.is_empty() {
            return None;
        }
        let has = {
            let inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
            inner.histories.get(&history_key(scope, entity)).map(|h| h.total > 0).unwrap_or(false)
        };
        if has {
            return None;
        }
        let kind = if kind.is_empty() { REV_BASELINE } else { kind };
        self.record(Revision {
            scope: scope.to_string(),
            entity: entity.to_string(),
            kind: kind.to_string(),
            cause: "baseline".to_string(),
            source: "state".to_string(),
            confidence: 1.0,
            snapshot: clone_any_map(Some(snapshot)),
            ..Default::default()
        })
    }

    /// Loads persisted revisions into the log without marking them dirty.
    pub fn restore(&self, revs: &[Revision]) {
        if revs.is_empty() {
            return;
        }
        let mut inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        for rev in revs {
            if rev.scope.is_empty() || rev.entity.is_empty() || rev.version <= 0 {
                continue;
            }
            let key = history_key(&rev.scope, &rev.entity);
            let rp = Arc::new(rev.clone());
            let mut duplicate = false;
            {
                let h = inner.histories.entry(key.clone()).or_insert_with(|| EntityHistory {
                    scope: rev.scope.clone(),
                    entity: rev.entity.clone(),
                    loaded: true,
                    ..Default::default()
                });
                match h.revs.last() {
                    Some(last) if rev.version <= last.version => {
                        let idx = h.revs.partition_point(|r| r.version < rev.version);
                        if idx < h.revs.len() && h.revs[idx].version == rev.version {
                            duplicate = true;
                        } else {
                            h.revs.insert(idx, rp.clone());
                        }
                    }
                    _ => h.revs.push(rp.clone()),
                }
                if !duplicate {
                    if rev.version > h.total {
                        h.total = rev.version;
                    }
                    h.loaded = true;
                    if let Some(last) = h.latest() {
                        h.last_hash = revision_fingerprint(last);
                    }
                }
            }
            if duplicate {
                continue;
            }
            if rev.seq > inner.seq {
                inner.seq = rev.seq;
            }
            if rev.seq > inner.flushed_seq {
                inner.flushed_seq = rev.seq;
            }
            inner.trim_entity(&key);
            inner.append_recent(rp);
        }
    }

    /// Returns the revisions recorded since the last drain (persisted by the
    /// store on the next flush) and marks them persisted for coalescing.
    pub fn drain_dirty(&self) -> Vec<Revision> {
        let mut inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        if inner.dirty.is_empty() {
            return Vec::new();
        }
        let dirty = std::mem::take(&mut inner.dirty);
        let mut out = Vec::with_capacity(dirty.len());
        for rp in dirty {
            out.push((*rp).clone());
            if rp.seq > inner.flushed_seq {
                inner.flushed_seq = rp.seq;
            }
        }
        out
    }

    /// Returns how many revisions are waiting to be persisted.
    pub fn pending(&self) -> usize {
        let inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        inner.dirty.len()
    }

    /// Lists the entity ids of one scope present in the in-memory log, sorted.
    pub fn entities(&self, scope: &str) -> Vec<String> {
        let inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<String> = inner
            .histories
            .values()
            .filter(|h| h.scope == scope && !h.revs.is_empty())
            .map(|h| h.entity.clone())
            .collect();
        out.sort();
        out
    }

    /// Returns, for every entity of a scope, its newest revision that carries
    /// a full snapshot (used to restore runtime-created concepts).
    pub fn latest_snapshots(&self, scope: &str) -> Vec<Revision> {
        let inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::new();
        for h in inner.histories.values() {
            if h.scope != scope {
                continue;
            }
            for rp in h.revs.iter().rev() {
                if rp.snapshot.is_some() {
                    out.push((**rp).clone());
                    break;
                }
            }
        }
        out
    }

    /// Returns the number of versions an entity has (including ones dropped
    /// from the in-memory window).
    pub fn count(&self, scope: &str, entity: &str) -> i64 {
        let inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        inner.histories.get(&history_key(scope, entity)).map(|h| h.total).unwrap_or(0)
    }

    /// Reports whether older revisions of an entity were dropped from the
    /// in-memory window (they remain in the store and are loaded on demand).
    pub fn trimmed(&self, scope: &str, entity: &str) -> bool {
        let inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .histories
            .get(&history_key(scope, entity))
            .map(|h| (h.revs.len() as i64) < h.total)
            .unwrap_or(false)
    }

    /// Returns the newest revision of an entity in O(1).
    pub fn latest(&self, scope: &str, entity: &str) -> Option<Revision> {
        let inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        let h = inner.histories.get(&history_key(scope, entity))?;
        h.latest().map(|r| (**r).clone())
    }

    /// Returns all in-memory revisions of an entity, oldest first.
    pub fn list(&self, scope: &str, entity: &str) -> Vec<Revision> {
        let inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        match inner.histories.get(&history_key(scope, entity)) {
            Some(h) => h.revs.iter().map(|r| (**r).clone()).collect(),
            None => Vec::new(),
        }
    }

    /// Returns all in-memory revisions of an entity, newest first.
    pub fn list_desc(&self, scope: &str, entity: &str) -> Vec<Revision> {
        let mut out = self.list(scope, entity);
        out.reverse();
        out
    }

    /// Returns a specific version of an entity.
    pub fn at_version(&self, scope: &str, entity: &str, version: i64) -> Option<Revision> {
        let inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        let h = inner.histories.get(&history_key(scope, entity))?;
        if h.revs.is_empty() {
            return None;
        }
        let idx = h.revs.partition_point(|r| r.version < version);
        if idx >= h.revs.len() || h.revs[idx].version != version {
            return None;
        }
        Some((*h.revs[idx]).clone())
    }

    /// Returns the latest revision at or before `t`.
    pub fn at(&self, scope: &str, entity: &str, t: DateTime<Utc>) -> Option<Revision> {
        let inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        let h = inner.histories.get(&history_key(scope, entity))?;
        revision_at(h, &t).map(|r| (**r).clone())
    }

    /// Returns the revisions of an entity in the time range [from, to].
    pub fn between(&self, scope: &str, entity: &str, from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<Revision> {
        let inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        let h = match inner.histories.get(&history_key(scope, entity)) {
            Some(h) => h,
            None => return Vec::new(),
        };
        let mut out = Vec::new();
        for rp in &h.revs {
            let after_from = is_zero_time(&from) || rp.at >= from;
            let before_to = is_zero_time(&to) || rp.at <= to;
            if after_from && before_to {
                out.push((**rp).clone());
            }
        }
        out
    }

    /// Returns revisions (of any entity) at or after `since`, oldest first,
    /// capped to the most recent `limit` (0 = all in the recent window).
    pub fn recent(&self, since: DateTime<Utc>, limit: i32) -> Vec<Revision> {
        let inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::with_capacity(32);
        inner.each_recent(|rp| {
            if is_zero_time(&since) || rp.at >= since {
                out.push((**rp).clone());
            }
        });
        if limit > 0 && out.len() > limit as usize {
            let n = out.len();
            out = out.split_off(n - limit as usize);
        }
        out
    }

    /// Filters revisions. With a specific scope and entity only that entity's
    /// in-memory history is scanned; otherwise the recent-revision ring (all
    /// entities) is scanned for the requested time window.
    pub fn search(&self, q: &RevisionQuery) -> Vec<Revision> {
        let contains = q.contains.trim().to_lowercase();
        let matches = |rp: &Revision| revision_matches(rp, q, &contains);
        let inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<Revision> = Vec::new();
        if !q.scope.is_empty() && !q.entity.is_empty() {
            let h = match inner.histories.get(&history_key(&q.scope, &q.entity)) {
                Some(h) => h,
                None => return Vec::new(),
            };
            if q.desc {
                for rp in h.revs.iter().rev() {
                    if matches(rp) {
                        out.push((**rp).clone());
                        if q.limit > 0 && out.len() >= q.limit as usize {
                            break;
                        }
                    }
                }
                return out;
            }
            for rp in &h.revs {
                if matches(rp) {
                    out.push((**rp).clone());
                }
            }
            if q.limit > 0 && out.len() > q.limit as usize {
                let n = out.len();
                out = out.split_off(n - q.limit as usize);
            }
            return out;
        }
        if !q.scope.is_empty() || !q.entity.is_empty() || !q.entity_prefix.is_empty() {
            for h in inner.histories.values() {
                for rp in &h.revs {
                    if matches(rp) {
                        out.push((**rp).clone());
                    }
                }
            }
        } else {
            inner.each_recent(|rp| {
                if matches(rp) {
                    out.push((**rp).clone());
                }
            });
        }
        if out.len() > 1 {
            out.sort_by_key(|r| r.seq);
        }
        if q.desc {
            out.reverse();
        }
        if q.limit > 0 && out.len() > q.limit as usize {
            if q.desc {
                out.truncate(q.limit as usize);
            } else {
                let n = out.len();
                out = out.split_off(n - q.limit as usize);
            }
        }
        out
    }

    /// Reconstructs the entity's state at the given version by replaying the
    /// baseline snapshot and every change up to it. Returns None when the
    /// version is not retained in memory or the window has gaps (the store
    /// holds the complete history).
    pub fn state_at_version(&self, scope: &str, entity: &str, version: i64) -> Option<HashMap<String, serde_json::Value>> {
        let inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        let h = inner.histories.get(&history_key(scope, entity))?;
        if h.revs.is_empty() {
            return None;
        }
        let idx = h.revs.partition_point(|r| r.version < version);
        if idx >= h.revs.len() || h.revs[idx].version != version || !contiguous_history(&h.revs, idx) {
            return None;
        }
        Some(replay_revisions(&h.revs[..=idx]))
    }

    /// Reconstructs the entity's state at time `t`. Returns None when the
    /// revision at `t` is older than the retained window or the window has
    /// gaps.
    pub fn state_at(&self, scope: &str, entity: &str, t: DateTime<Utc>) -> Option<HashMap<String, serde_json::Value>> {
        let inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        let h = inner.histories.get(&history_key(scope, entity))?;
        if h.revs.is_empty() {
            return None;
        }
        let rp = revision_at(h, &t)?;
        // The index of the first revision newer than `rp` (all versions up to
        // `rp`'s come first).
        let idx = h.revs.partition_point(|r| r.version <= rp.version);
        if idx == 0 {
            return None;
        }
        let idx = idx - 1;
        if !contiguous_history(&h.revs, idx) {
            return None;
        }
        Some(replay_revisions(&h.revs[..=idx]))
    }

    /// Returns the field changes between two versions of an entity.
    pub fn diff_versions(&self, scope: &str, entity: &str, v1: i64, v2: i64) -> Vec<Change> {
        let a = match self.state_at_version(scope, entity, v1) {
            Some(a) => a,
            None => return Vec::new(),
        };
        let b = match self.state_at_version(scope, entity, v2) {
            Some(b) => b,
            None => return Vec::new(),
        };
        diff_states(&a, &b)
    }

    /// Summarizes the log.
    pub fn stats(&self) -> RevisionStats {
        let inner = self.mu.lock().unwrap_or_else(|e| e.into_inner());
        let mut st = RevisionStats {
            entities: inner.histories.len(),
            revisions: 0,
            in_memory: inner.recent.iter().filter(|r| r.is_some()).count(),
            anomalies: 0,
            unflushed: inner.dirty.len(),
        };
        for h in inner.histories.values() {
            st.revisions += h.total;
            for rp in &h.revs {
                if rp.anomaly > 0.0 {
                    st.anomalies += 1;
                }
            }
        }
        st
    }
}

fn history_key(scope: &str, entity: &str) -> String {
    format!("{}\u{0}{}", scope, entity)
}

/// Scans newest-to-oldest: histories are short (bounded), and this stays
/// correct even if the clock stepped backwards.
fn revision_at<'a>(h: &'a EntityHistory, t: &DateTime<Utc>) -> Option<&'a Arc<Revision>> {
    for rp in h.revs.iter().rev() {
        if rp.at <= *t {
            return Some(rp);
        }
    }
    None
}

fn revision_matches(rp: &Revision, q: &RevisionQuery, contains: &str) -> bool {
    if !q.scope.is_empty() && rp.scope != q.scope {
        return false;
    }
    if !q.entity.is_empty() && rp.entity != q.entity {
        return false;
    }
    if !q.entity_prefix.is_empty() && !rp.entity.starts_with(&q.entity_prefix) {
        return false;
    }
    if !q.kind.is_empty() && rp.kind != q.kind {
        return false;
    }
    if !q.cause.is_empty() && rp.cause != q.cause {
        return false;
    }
    if !q.source.is_empty() && rp.source != q.source {
        return false;
    }
    if !is_zero_time(&q.since) && rp.at < q.since {
        return false;
    }
    if !is_zero_time(&q.until) && rp.at > q.until {
        return false;
    }
    if q.min_anomaly > 0.0 && rp.anomaly < q.min_anomaly {
        return false;
    }
    if !contains.is_empty() && !revision_contains(rp, contains) {
        return false;
    }
    true
}

/// Case-insensitive substring over entity, reason, cause, source, changes and
/// data.
pub fn revision_contains(rp: &Revision, lower: &str) -> bool {
    if rp.entity.to_lowercase().contains(lower)
        || rp.reason.to_lowercase().contains(lower)
        || rp.cause.to_lowercase().contains(lower)
        || rp.source.to_lowercase().contains(lower)
    {
        return true;
    }
    for c in &rp.changes {
        if c.field.to_lowercase().contains(lower) {
            return true;
        }
        if let Some(v) = &c.old {
            if sprint_value(v).to_lowercase().contains(lower) {
                return true;
            }
        }
        if let Some(v) = &c.new {
            if sprint_value(v).to_lowercase().contains(lower) {
                return true;
            }
        }
    }
    if let Some(data) = &rp.data {
        for (k, v) in data {
            if k.to_lowercase().contains(lower) || sprint_value(v).to_lowercase().contains(lower) {
                return true;
            }
        }
    }
    false
}

/// Reports whether the retained window starts at version 1 and has no gaps up
/// to `idx`, so replaying it reconstructs the true state. When older
/// revisions were trimmed the caller must fall back to the store.
fn contiguous_history(revs: &[Arc<Revision>], idx: usize) -> bool {
    idx < revs.len() && revs[0].version == 1 && revs[idx].version == idx as i64 + 1
}

fn replay_revisions(revs: &[Arc<Revision>]) -> HashMap<String, serde_json::Value> {
    let mut state: HashMap<String, serde_json::Value> = HashMap::new();
    for rp in revs {
        if let Some(snap) = &rp.snapshot {
            state = snap.clone();
        }
        for c in &rp.changes {
            match &c.new {
                None | Some(serde_json::Value::Null) => {
                    state.remove(&c.field);
                }
                Some(v) => {
                    state.insert(c.field.clone(), v.clone());
                }
            }
        }
    }
    state
}

/// Returns the field changes from state `a` to state `b`.
pub fn diff_states(a: &HashMap<String, serde_json::Value>, b: &HashMap<String, serde_json::Value>) -> Vec<Change> {
    let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
    keys.sort();
    keys.dedup();
    let mut out = Vec::new();
    for k in keys {
        let va = a.get(k).cloned();
        let vb = b.get(k).cloned();
        let oka = va.is_some();
        let okb = vb.is_some();
        if oka == okb && values_equal(&va, &vb) {
            continue;
        }
        out.push(Change { field: k.clone(), old: va, new: vb });
    }
    out
}

/// Clones a JSON object map (None stays None).
pub fn clone_any_map(m: Option<&HashMap<String, serde_json::Value>>) -> Option<HashMap<String, serde_json::Value>> {
    m.map(|m| m.clone())
}

fn merge_revision(dst: &mut Revision, src: &Revision) {
    for sc in &src.changes {
        let mut replaced = false;
        for dc in dst.changes.iter_mut() {
            if dc.field == sc.field {
                dc.new = sc.new.clone();
                replaced = true;
                break;
            }
        }
        if !replaced {
            dst.changes.push(sc.clone());
        }
    }
    if let Some(src_data) = &src.data {
        let data = dst.data.get_or_insert_with(HashMap::new);
        for (k, v) in src_data {
            data.insert(k.clone(), v.clone());
        }
    }
    if src.at > dst.at {
        dst.at = src.at;
    }
    if src.confidence > dst.confidence {
        dst.confidence = src.confidence;
    }
    if src.anomaly > dst.anomaly {
        dst.anomaly = src.anomaly;
    }
    if !src.reason.is_empty() {
        dst.reason = src.reason.clone();
    }
    if dst.cause.is_empty() {
        dst.cause = src.cause.clone();
    }
    if dst.source.is_empty() {
        dst.source = src.source.clone();
    }
}

/// revHasher is a zero-allocation FNV-1a hasher for revision content.
/// A small stack buffer for formatting numbers without a heap allocation
/// (the fingerprint hashes the decimal text of numbers).
struct StackFmt {
    buf: [u8; 40],
    len: usize,
}

impl StackFmt {
    fn new() -> StackFmt {
        StackFmt { buf: [0; 40], len: 0 }
    }

    fn as_str(&self) -> &str {
        // Only ASCII digits/signs are written.
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl std::fmt::Write for StackFmt {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let b = s.as_bytes();
        if self.len + b.len() > self.buf.len() {
            return Err(std::fmt::Error);
        }
        self.buf[self.len..self.len + b.len()].copy_from_slice(b);
        self.len += b.len();
        Ok(())
    }
}

struct RevHasher {
    h: u64,
}

impl RevHasher {
    fn new() -> RevHasher {
        RevHasher { h: 14695981039346656037 }
    }

    fn b(&mut self, c: u8) {
        self.h ^= c as u64;
        self.h = self.h.wrapping_mul(1099511628211);
    }

    fn str(&mut self, s: &str) {
        for &b in s.as_bytes() {
            self.b(b);
        }
    }

    fn i64(&mut self, v: i64) {
        let mut f = StackFmt::new();
        let _ = std::fmt::Write::write_fmt(&mut f, format_args!("{v}"));
        self.str(f.as_str());
    }

    fn f64(&mut self, v: f64) {
        let mut f = StackFmt::new();
        let _ = std::fmt::Write::write_fmt(&mut f, format_args!("{v:?}"));
        self.str(f.as_str());
    }

    fn val(&mut self, v: &serde_json::Value) {
        match v {
            serde_json::Value::Null => self.b(b'n'),
            serde_json::Value::String(s) => self.str(s),
            serde_json::Value::Bool(true) => self.b(b'T'),
            serde_json::Value::Bool(false) => self.b(b'F'),
            serde_json::Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    self.i64(i);
                } else if let Some(u) = n.as_u64() {
                    let mut f = StackFmt::new();
                    let _ = std::fmt::Write::write_fmt(&mut f, format_args!("{u}"));
                    self.str(f.as_str());
                } else if let Some(f) = n.as_f64() {
                    self.f64(f);
                }
            }
            other => self.str(&other.to_string()),
        }
    }

    fn any_map(&mut self, m: &HashMap<String, serde_json::Value>) {
        let mut keys: Vec<&String> = m.keys().collect();
        keys.sort_unstable();
        for k in keys {
            self.str(k);
            self.b(4);
            self.val(&m[k]);
            self.b(5);
        }
    }
}

/// A cheap content hash used to drop exact consecutive duplicates (the same
/// change recorded twice for the same state). It hashes only the changes when
/// there are any: the snapshot is derivable from the baseline and the
/// changes, and hashing a whole concept snapshot would dominate the cost of
/// recording a one-attribute update.
fn revision_fingerprint(rev: &Revision) -> u64 {
    let mut r = RevHasher::new();
    r.str(&rev.kind);
    r.b(0);
    r.str(&rev.reason);
    r.b(0);
    for c in &rev.changes {
        r.str(&c.field);
        r.b(1);
        if let Some(old) = &c.old {
            r.val(old);
        }
        r.b(2);
        if let Some(new) = &c.new {
            r.val(new);
        }
        r.b(3);
    }
    if rev.changes.is_empty() {
        if let Some(snap) = &rev.snapshot {
            if !snap.is_empty() {
                r.any_map(snap);
            }
        }
        if let Some(data) = &rev.data {
            if !data.is_empty() {
                r.any_map(data);
            }
        }
    }
    r.b(b'|');
    r.f64(rev.anomaly);
    r.b(b'|');
    r.f64(rev.confidence);
    r.h
}

/// Converts a JSON value to a float when it is numeric (Go `toFloat`).
pub fn to_float(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

/// Converts a JSON value to a list of strings when it is a string array (Go
/// `toStrings`).
pub fn to_strings(v: &serde_json::Value) -> Option<Vec<String>> {
    match v {
        serde_json::Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for it in items {
                match it {
                    serde_json::Value::String(s) => out.push(s.clone()),
                    _ => return None,
                }
            }
            Some(out)
        }
        _ => None,
    }
}

/// Compares two optional JSON values the way the Go `valuesEqual` does:
/// nil equals nil, numbers compare numerically, everything else structurally.
pub fn values_equal(a: &Option<serde_json::Value>, b: &Option<serde_json::Value>) -> bool {
    let an = matches!(a, None | Some(serde_json::Value::Null));
    let bn = matches!(b, None | Some(serde_json::Value::Null));
    if an || bn {
        return an && bn;
    }
    let av = a.as_ref().expect("checked above");
    let bv = b.as_ref().expect("checked above");
    if let (Some(fa), Some(fb)) = (to_float(av), to_float(bv)) {
        return fa == fb;
    }
    av == bv
}

/// Compares two non-optional JSON values (wrapper around [`values_equal`]).
pub fn json_eq(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    values_equal(&Some(a.clone()), &Some(b.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Mutex as StdMutex;

    /// A monotonic test clock for revision timestamps (Go `fakeClock`).
    struct FakeClock {
        t: StdMutex<DateTime<Utc>>,
    }

    impl FakeClock {
        fn new(t: DateTime<Utc>) -> Arc<FakeClock> {
            Arc::new(FakeClock { t: StdMutex::new(t) })
        }

        fn now(&self) -> DateTime<Utc> {
            *self.t.lock().unwrap()
        }

        fn advance(&self, d: chrono::Duration) -> DateTime<Utc> {
            let mut t = self.t.lock().unwrap();
            *t = *t + d;
            *t
        }
    }

    fn utc(y: i32, m: u32, d: u32, h: u32, min: u32, s: u32) -> DateTime<Utc> {
        use chrono::TimeZone;
        Utc.with_ymd_and_hms(y, m, d, h, min, s).unwrap()
    }

    fn json(v: serde_json::Value) -> Option<serde_json::Value> {
        Some(v)
    }

    #[test]
    fn revision_log_core() {
        let log = RevisionLog::new();
        let clk = FakeClock::new(utc(2026, 1, 2, 10, 0, 0));
        let c = clk.clone();
        log.set_clock(move || c.now());

        let r1 = log.record(Revision {
            scope: REV_SCOPE_FACT.into(),
            entity: "k".into(),
            kind: REV_CREATED.into(),
            changes: vec![Change::new("value", None, json(serde_json::json!("a")))],
            ..Default::default()
        });
        let r1 = r1.expect("first revision");
        assert_eq!(r1.version, 1, "first revision = {:?}", r1);
        assert_eq!(r1.seq, 1);
        // Same change recorded twice is dropped.
        let dup = log.record(Revision {
            scope: REV_SCOPE_FACT.into(),
            entity: "k".into(),
            kind: REV_CREATED.into(),
            changes: vec![Change::new("value", None, json(serde_json::json!("a")))],
            ..Default::default()
        });
        assert!(dup.is_none(), "duplicate revision must be dropped, got {:?}", dup);
        // Empty revision is dropped.
        let none = log.record(Revision {
            scope: REV_SCOPE_FACT.into(),
            entity: "k".into(),
            kind: REV_CREATED.into(),
            ..Default::default()
        });
        assert!(none.is_none(), "empty revision must be dropped, got {:?}", none);

        clk.advance(chrono::Duration::minutes(1));
        let r2 = log
            .record(Revision {
                scope: REV_SCOPE_FACT.into(),
                entity: "k".into(),
                kind: REV_VALUE.into(),
                cause: "observed".into(),
                source: "screen".into(),
                changes: vec![Change::new("value", json(serde_json::json!("a")), json(serde_json::json!("b")))],
                ..Default::default()
            })
            .expect("second revision");
        assert_eq!((r2.version, r2.seq), (2, 2), "second revision = {:?}", r2);
        let t_after_b = clk.now();
        clk.advance(chrono::Duration::minutes(1));
        let r3 = log
            .record(Revision {
                scope: REV_SCOPE_FACT.into(),
                entity: "k".into(),
                kind: REV_VALUE.into(),
                cause: "observed".into(),
                source: "screen".into(),
                reason: "learned from a unique source xyz".into(),
                changes: vec![Change::new("value", json(serde_json::json!("b")), json(serde_json::json!("c")))],
                ..Default::default()
            })
            .expect("third revision");
        assert_eq!(r3.version, 3);

        let latest = log.latest(REV_SCOPE_FACT, "k").expect("latest");
        assert_eq!((latest.version, latest.seq), (3, 3));
        assert_eq!(log.count(REV_SCOPE_FACT, "k"), 3);
        assert_eq!(log.at_version(REV_SCOPE_FACT, "k", 2).map(|v| v.version), Some(2));
        assert!(log.at_version(REV_SCOPE_FACT, "k", 99).is_none(), "AtVersion(99) should not exist");
        assert_eq!(
            log.at(REV_SCOPE_FACT, "k", t_after_b).map(|v| v.version),
            Some(2),
            "revision at tAfterB must be v2"
        );
        assert_eq!(
            log.state_at_version(REV_SCOPE_FACT, "k", 2).and_then(|st| st.get("value").cloned()),
            json(serde_json::json!("b"))
        );
        assert_eq!(
            log.state_at(REV_SCOPE_FACT, "k", t_after_b).and_then(|st| st.get("value").cloned()),
            json(serde_json::json!("b"))
        );
        let diff = log.diff_versions(REV_SCOPE_FACT, "k", 1, 3);
        assert_eq!(diff.len(), 1, "diff = {:?}", diff);
        assert_eq!(diff[0].field, "value");
        assert_eq!(diff[0].old, json(serde_json::json!("a")));
        assert_eq!(diff[0].new, json(serde_json::json!("c")));

        // Search: desc/limit, cause, contains, min-anomaly.
        let got = log.search(&RevisionQuery {
            scope: REV_SCOPE_FACT.into(),
            entity: "k".into(),
            desc: true,
            limit: 2,
            ..Default::default()
        });
        assert_eq!(got.len(), 2, "search desc = {:?}", got);
        assert_eq!((got[0].version, got[1].version), (3, 2));
        let got = log.search(&RevisionQuery { contains: "xyz".into(), desc: false, ..Default::default() });
        assert_eq!(got.len(), 1, "search contains xyz = {:?}", got);
        assert_eq!(got[0].version, 3);

        // Baseline snapshot + change replay: state keeps untouched fields.
        let mut snap = HashMap::new();
        snap.insert("name".to_string(), serde_json::json!("Widget"));
        snap.insert("attributes.size".to_string(), serde_json::json!(1));
        let b = log.ensure_snapshot(REV_SCOPE_CONCEPT, "widget", &snap, "").expect("baseline");
        assert_eq!(b.kind, REV_BASELINE);
        let mut snap2 = HashMap::new();
        snap2.insert("name".to_string(), serde_json::json!("Widget"));
        assert!(
            log.ensure_snapshot(REV_SCOPE_CONCEPT, "widget", &snap2, "").is_none(),
            "EnsureSnapshot must be idempotent"
        );
        log.record(Revision {
            scope: REV_SCOPE_CONCEPT.into(),
            entity: "widget".into(),
            kind: REV_ATTRIBUTE.into(),
            changes: vec![Change::new("attributes.size", json(serde_json::json!(1)), json(serde_json::json!(2)))],
            ..Default::default()
        });
        let st = log.state_at_version(REV_SCOPE_CONCEPT, "widget", 2).expect("replayed concept state");
        assert_eq!(st.get("name"), Some(&serde_json::json!("Widget")));
        assert!(values_equal(&st.get("attributes.size").cloned(), &json(serde_json::json!(2))));

        // Coalescing merges rapid same-kind updates into one revision.
        let c1 = log
            .record_coalesced(
                Revision {
                    scope: REV_SCOPE_ENTITY.into(),
                    entity: "e1".into(),
                    kind: REV_STATE.into(),
                    changes: vec![Change::new("rect", None, json(serde_json::json!(1)))],
                    ..Default::default()
                },
                Duration::from_secs(1),
            )
            .expect("c1");
        clk.advance(chrono::Duration::milliseconds(100));
        let c2 = log
            .record_coalesced(
                Revision {
                    scope: REV_SCOPE_ENTITY.into(),
                    entity: "e1".into(),
                    kind: REV_STATE.into(),
                    changes: vec![Change::new("rect", None, json(serde_json::json!(2)))],
                    ..Default::default()
                },
                Duration::from_secs(1),
            )
            .expect("c2");
        assert_eq!(c1.version, c2.version, "coalesced = {:?} / {:?}", c1, c2);
        assert_eq!(log.count(REV_SCOPE_ENTITY, "e1"), 1);
        let st = log.state_at_version(REV_SCOPE_ENTITY, "e1", 1).unwrap();
        assert_eq!(st.get("rect"), Some(&serde_json::json!(2)), "coalesced state = {:?}", st);
        clk.advance(chrono::Duration::seconds(2));
        let c3 = log
            .record_coalesced(
                Revision {
                    scope: REV_SCOPE_ENTITY.into(),
                    entity: "e1".into(),
                    kind: REV_STATE.into(),
                    changes: vec![Change::new("rect", None, json(serde_json::json!(3)))],
                    ..Default::default()
                },
                Duration::from_secs(1),
            )
            .expect("c3");
        assert_eq!(c3.version, 2, "outside window should be a new version: {:?}", c3);
        // After a flush the latest revision is immutable: no coalescing into it.
        let drained = log.drain_dirty();
        assert!(!drained.is_empty(), "dirty revisions were not drained");
        clk.advance(chrono::Duration::milliseconds(10));
        let c4 = log
            .record_coalesced(
                Revision {
                    scope: REV_SCOPE_ENTITY.into(),
                    entity: "e1".into(),
                    kind: REV_STATE.into(),
                    changes: vec![Change::new("rect", None, json(serde_json::json!(4)))],
                    ..Default::default()
                },
                Duration::from_secs(1),
            )
            .expect("c4");
        assert_eq!(c4.version, 3, "persisted revision must not be coalesced into: {:?}", c4);
        let st = log.stats();
        assert!(st.entities > 0 && st.revisions > 0, "stats = {:?}", st);
    }

    #[test]
    fn revision_log_bounded_memory() {
        let log = RevisionLog::new();
        log.set_limits(8, 16);
        let mut snap = HashMap::new();
        snap.insert("value".to_string(), serde_json::json!(0));
        log.ensure_snapshot(REV_SCOPE_FACT, "x", &snap, "");
        for i in 1..=200i64 {
            log.record(Revision {
                scope: REV_SCOPE_FACT.into(),
                entity: "x".into(),
                kind: REV_VALUE.into(),
                changes: vec![Change::new("value", json(serde_json::json!(i - 1)), json(serde_json::json!(i)))],
                ..Default::default()
            });
        }
        assert_eq!(log.count(REV_SCOPE_FACT, "x"), 201, "total versions");
        let list = log.list(REV_SCOPE_FACT, "x");
        assert!(list.len() <= 8, "in-memory history = {}", list.len());
        assert_eq!((list[0].kind.as_str(), list[0].version), (REV_BASELINE, 1));
        assert_eq!(list.last().map(|r| r.version), Some(201), "latest = {:?}", list.last());
        let st = log.state_at_version(REV_SCOPE_FACT, "x", 1).expect("baseline state");
        assert!(values_equal(&st.get("value").cloned(), &json(serde_json::json!(0))));
        assert!(
            log.state_at_version(REV_SCOPE_FACT, "x", 201).is_none(),
            "state beyond a trimmed window must be reported as unavailable"
        );
        assert!(log.trimmed(REV_SCOPE_FACT, "x"), "history should report trimmed");
    }

    #[test]
    fn revision_summary_and_fingerprint_stability() {
        let rev = Revision {
            scope: REV_SCOPE_FACT.into(),
            entity: "ui.theme".into(),
            version: 2,
            kind: REV_VALUE.into(),
            cause: "observed".into(),
            source: "screen".into(),
            changes: vec![Change::new("value", json(serde_json::json!("light")), json(serde_json::json!("dark")))],
            anomaly: 0.5,
            ..Default::default()
        };
        let s = rev.summary();
        assert_eq!(s, "fact ui.theme [value v2]: value: light → dark (anomaly 0.50) [observed via screen]");
        let _ = AtomicI64::new(0).load(Ordering::Relaxed);
        // Same content → same fingerprint; different content → different one.
        let mut b = rev.clone();
        assert_eq!(revision_fingerprint(&rev), revision_fingerprint(&b));
        b.changes[0].new = json(serde_json::json!("light"));
        assert_ne!(revision_fingerprint(&rev), revision_fingerprint(&b));
    }
    // ---- revisions_test.go (Space-level cases) ------------------------------

    fn meta(cause: &str, source: &str, reason: &str, confidence: f64) -> RevisionMeta {
        RevisionMeta {
            cause: cause.into(),
            source: source.into(),
            reason: reason.into(),
            confidence,
            ..Default::default()
        }
    }

    #[test]
    fn concept_versioning_firefox() {
        use crate::test_support::new_test_space;
        let s = new_test_space();
        let clk = FakeClock::new(utc(2026, 3, 1, 9, 0, 0));
        let c = clk.clone();
        s.revisions().set_clock(move || c.now());
        assert!(s.graph().get("app.firefox").is_some(), "app.firefox missing from seed graph");

        let rev1 = s
            .set_concept_attribute(
                "app.firefox",
                "latestVersion",
                Some(serde_json::json!("1.4")),
                &meta("learned", "website", "firefox.com says the current release is 1.4", 0.9),
            )
            .expect("set 1.4");
        assert!(rev1.is_some(), "set 1.4: {:?}", rev1);
        let attrs = s.graph().get("app.firefox").map(|c| c.attributes.clone()).unwrap_or_default();
        assert_eq!(attrs.get("latestVersion"), Some(&serde_json::json!("1.4")), "graph attribute not updated: {:?}", attrs);
        let t14 = clk.now();
        let before15 = clk.now();
        clk.advance(chrono::Duration::hours(1));

        // Repeating the same value records nothing.
        let same = s
            .set_concept_attribute(
                "app.firefox",
                "latestVersion",
                Some(serde_json::json!("1.4")),
                &meta("learned", "website", "", 0.0),
            )
            .expect("same value");
        assert!(same.is_none(), "same value must not create a revision: {:?}", same);

        let rev2 = s
            .set_concept_attribute(
                "app.firefox",
                "latestVersion",
                Some(serde_json::json!("1.5")),
                &meta("learned", "website", "firefox.com now lists 1.5", 0.95),
            )
            .expect("set 1.5");
        assert!(rev2.is_some(), "set 1.5: {:?}", rev2);

        let hist = s.concept_history("app.firefox");
        assert_eq!(hist.len(), 3, "history length = {}, want baseline + 1.4 + 1.5: {:?}", hist.len(), hist);
        assert!(hist[0].kind == REV_BASELINE && hist[0].version == 1, "first revision should be the baseline snapshot: {:?}", hist[0]);
        let h1 = &hist[1];
        assert!(
            h1.kind == REV_ATTRIBUTE
                && h1.changes[0].field == "attributes.latestVersion"
                && h1.changes[0].new == Some(serde_json::json!("1.4"))
                && h1.cause == "learned"
                && h1.source == "website",
            "1.4 revision = {:?}",
            h1
        );
        let h2 = &hist[2];
        assert!(
            h2.version == 3 && h2.changes[0].old == Some(serde_json::json!("1.4")) && h2.changes[0].new == Some(serde_json::json!("1.5")),
            "1.5 revision = {:?}",
            h2
        );
        assert_eq!(h2.at, clk.now(), "revision time = {}, want {}", h2.at, clk.now());

        // State at past times: 1.4 before the update, 1.5 after.
        assert_eq!(
            s.concept_attribute_at("app.firefox", "latestVersion", before15),
            Some(serde_json::json!("1.4")),
            "attribute before 1.5"
        );
        assert_eq!(
            s.concept_attribute_at("app.firefox", "latestVersion", clk.now()),
            Some(serde_json::json!("1.5")),
            "attribute after 1.5"
        );
        assert_eq!(
            s.concept_attribute_at("app.firefox", "latestVersion", t14),
            Some(serde_json::json!("1.4")),
            "attribute at 1.4 time"
        );
        // Latest revision at a past time.
        let at = s.revision_at(REV_SCOPE_CONCEPT, "app.firefox", before15).expect("revision at before15");
        assert_eq!(at.version, 2, "revision at before15 = {:?}", at);
        // Diff between the two versions.
        let diff = s.diff_revisions(REV_SCOPE_CONCEPT, "app.firefox", 2, 3);
        assert!(
            diff.len() == 1
                && diff[0].field == "attributes.latestVersion"
                && diff[0].old == Some(serde_json::json!("1.4"))
                && diff[0].new == Some(serde_json::json!("1.5")),
            "diff 2→3 = {:?}",
            diff
        );
        // Search by cause/source picks the updates, not the baseline.
        let learned = s.search_revisions(&RevisionQuery {
            scope: REV_SCOPE_CONCEPT.into(),
            entity: "app.firefox".into(),
            cause: "learned".into(),
            ..Default::default()
        });
        assert_eq!(learned.len(), 2, "learned revisions = {:?}", learned);
        // Snapshot-based state at version 2 includes the seed structure.
        let st = s.concept_state_at_version("app.firefox", 2).expect("state at v2");
        assert_eq!(st.get("attributes.latestVersion"), Some(&serde_json::json!("1.4")), "state at v2 = {:?}", st);
        assert!(
            st.get("name").and_then(|v| v.as_str()).map(|n| !n.is_empty()).unwrap_or(false),
            "state at v2 = {:?}",
            st
        );
    }

    #[test]
    fn concept_structure_anomaly_calculator() {
        use crate::test_support::new_test_space;
        let s = new_test_space();
        let digit5 = s
            .graph()
            .out("desktop.number-pad", REL_HAS_PART)
            .into_iter()
            .find(|e| e.to == "desktop.button-digit-5")
            .expect("expected desktop.number-pad —has-part→ desktop.button-digit-5");
        assert!(digit5.p >= 0.85, "expected desktop.number-pad —has-part→ desktop.button-digit-5 with high p, got {}", digit5.p);
        let expected_rel = [REL_HAS_PART, REL_REQUIRES, REL_IS_A];
        let mut observed: Vec<String> = Vec::new();
        let mut all_expected: Vec<String> = Vec::new();
        for e in s.graph().out("desktop.number-pad", "") {
            if !expected_rel.contains(&e.relation.as_str()) || e.p < 0.5 {
                continue;
            }
            all_expected.push(e.to.clone());
            if e.to != "desktop.button-digit-5" {
                observed.push(e.to.clone());
            }
        }
        let mut m = meta("observed", "screen", "calculator version 1.5 on screen has no 5 button", 0.9);
        m.data = Some([("version".to_string(), serde_json::json!("1.5"))].into_iter().collect());
        let rev = s
            .learn_concept_structure("desktop.number-pad", &observed, &m)
            .expect("learn_concept_structure")
            .expect("a revision");
        assert_eq!(rev.kind, REV_ANOMALY, "kind = {:?}, want anomaly", rev.kind);
        assert!(rev.anomaly >= 0.85, "anomaly = {:.3}, want >= 0.85 (the expected probability of the 5 button)", rev.anomaly);
        let after = s.graph().edge_by_id(&digit5.id).expect("digit5 edge");
        assert!(after.p < 0.5, "missing part probability not lowered: {}", after.p);
        let data = rev.data.as_ref().expect("revision data");
        let missing: Vec<&str> = data
            .get("missing")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        assert_eq!(missing, vec!["desktop.button-digit-5"], "missing = {:?}", data.get("missing"));
        assert_eq!(data.get("version"), Some(&serde_json::json!("1.5")), "version metadata lost: {:?}", data);
        let exp = data
            .get("expectedProbabilities")
            .and_then(|v| v.as_object())
            .and_then(|o| o.get("desktop.button-digit-5"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        assert!(exp >= 0.85, "expected probability metadata = {:?}", data.get("expectedProbabilities"));
        // One change: the edge's probability was revised.
        assert_eq!(rev.changes.len(), 1, "changes = {:?}", rev.changes);
        assert_eq!(rev.changes[0].field, format!("edges.{}", digit5.id));
        // The concept's state before the anomaly still shows the old expectation.
        let base = s.concept_state_at_version("desktop.number-pad", 1).expect("baseline state");
        let em = base.get(&format!("edges.{}", digit5.id)).and_then(|v| v.as_object()).cloned().unwrap_or_default();
        assert!(
            values_equal(&em.get("p").cloned(), &Some(serde_json::json!(0.9))),
            "baseline edge state = {:?}",
            base.get(&format!("edges.{}", digit5.id))
        );
        // The anomaly is discoverable through the anomaly query.
        let an = s.anomalies(zero_time(), 0.5, 10);
        assert!(an.iter().any(|r| r.seq == rev.seq), "anomaly revision not returned by Anomalies: {:?}", an);
        // The same observation again: the part is no longer expected at >=0.5,
        // so nothing new is recorded.
        let again = s
            .learn_concept_structure("desktop.number-pad", &observed, &meta("observed", "screen", "", 0.0))
            .expect("repeat anomaly");
        assert!(again.is_none(), "repeat anomaly should not duplicate: {:?}", again);
        // Seeing all the parts (after restoring the expectation) records no change.
        s.set_edge_probability(&digit5.id, 0.9, &meta("learned", "screen", "", 0.0))
            .expect("restore probability");
        let ok_rev = s
            .learn_concept_structure("desktop.number-pad", &all_expected, &meta("observed", "screen", "", 0.0))
            .expect("matching structure");
        assert!(ok_rev.is_none(), "matching structure must record nothing: {:?}", ok_rev);
    }

    #[test]
    fn concept_edge_versioning_and_revert() {
        use crate::test_support::{must_edge, new_test_space};
        let s = new_test_space();
        let clk = FakeClock::new(utc(2026, 4, 1, 8, 0, 0));
        let c = clk.clone();
        s.revisions().set_clock(move || c.now());

        let e = must_edge(&s, "act.open", REL_MEANS, C_ABSTRACT_ACT_CLICK);
        let old_p = e.p;
        let rev = s
            .set_edge_probability(&e.id, 0.95, &meta("learned", "action", "worked 20 times", 0.0))
            .expect("set_edge_probability")
            .expect("a revision");
        let _ = rev;
        let e_now = s.graph().edge_by_id(&e.id).expect("edge");
        assert_eq!(e_now.p, 0.95, "edge p = {}, want 0.95", e_now.p);
        let hist = s.concept_history(&e.from);
        assert!(hist.len() == 2 && hist[0].kind == REV_BASELINE && hist[1].kind == REV_PROBABILITY, "history = {:?}", hist);
        let ch = hist[1].changes[0].clone();
        assert_eq!(ch.field, format!("edges.{}", e.id), "change field = {:?}", ch.field);
        let old_state = ch.old.as_ref().and_then(|v| v.as_object()).cloned().unwrap_or_default();
        let new_state = ch.new.as_ref().and_then(|v| v.as_object()).cloned().unwrap_or_default();
        assert!(
            values_equal(&old_state.get("p").cloned(), &Some(serde_json::json!(old_p)))
                && values_equal(&new_state.get("p").cloned(), &Some(serde_json::json!(0.95))),
            "edge change = {:?} → {:?}",
            old_state.get("p"),
            new_state.get("p")
        );

        // Add a new structural edge and remove it again.
        let edge_meta: HashMap<String, serde_json::Value> =
            [("note".to_string(), serde_json::json!("test relation"))].into_iter().collect();
        let (added, add_rev) = s
            .add_edge(
                "desktop.number-pad",
                "desktop.button-digit-5",
                REL_REQUIRES,
                0.7,
                edge_meta.clone(),
                &meta("learned", "test", "", 0.0),
            )
            .expect("add_edge");
        let add_rev = add_rev.expect("add revision");
        // The edge existed already as has-part (different relation), so this is new.
        assert_eq!(add_rev.kind, REV_STRUCTURAL, "add revision = {:?}", add_rev);
        s.add_edge(
            "desktop.number-pad",
            "desktop.button-digit-5",
            REL_REQUIRES,
            0.7,
            edge_meta,
            &meta("learned", "", "", 0.0),
        )
        .expect("duplicate add is a no-op");
        let (n, rm_rev) = s
            .remove_edge(
                "desktop.number-pad",
                "desktop.button-digit-5",
                REL_REQUIRES,
                &meta("learned", "test", "gone in new version", 0.0),
            )
            .expect("remove_edge");
        let rm_rev = rm_rev.expect("remove revision");
        assert!(n == 1 && rm_rev.kind == REV_STRUCTURAL, "remove_edge: n={} rev={:?}", n, rm_rev);
        assert!(s.graph().edge_by_id(&added.id).is_none(), "edge still in graph after removal");

        // Revert the probability change back to the baseline version (v1).
        clk.advance(chrono::Duration::minutes(1));
        let rv = s
            .revert_concept(&e.from, 1, &meta("user", "user", "that p was wrong", 0.0))
            .expect("revert_concept")
            .expect("revert revision");
        assert_eq!(rv.kind, REV_REVERTED, "revert revision = {:?}", rv);
        let e2 = s.graph().edge_by_id(&e.id).expect("edge after revert");
        assert!(values_equal(&Some(serde_json::json!(e2.p)), &Some(serde_json::json!(old_p))), "edge p after revert = {}, want {}", e2.p, old_p);
        // Reverting itself is a revision; the previous versions remain.
        let hist = s.concept_history(&e.from);
        let last = hist.last().expect("history");
        assert!(
            last.kind == REV_REVERTED
                && last.data.as_ref().and_then(|d| d.get("revertedToVersion")).and_then(|v| v.as_i64()) == Some(1),
            "revert revision = {:?}",
            last
        );
    }

    #[test]
    fn working_memory_fact_versioning_in_space() {
        use crate::test_support::new_test_space;
        let s = new_test_space();
        let clk = FakeClock::new(utc(2026, 5, 1, 12, 0, 0));
        let c = clk.clone();
        s.revisions().set_clock(move || c.now());

        s.memory().set_fact_meta(
            "ui.theme",
            "theme",
            serde_json::json!("light"),
            0.9,
            "observation",
            Duration::ZERO,
            meta("observed", "screen", "settings window shows light theme", 0.0),
        );
        let h = s.fact_history("ui.theme");
        assert!(
            h.len() == 1 && h[0].kind == REV_CREATED && h[0].changes[0].new == Some(serde_json::json!("light")) && h[0].cause == "observed",
            "fact history after create = {:?}",
            h
        );
        let t_light = clk.now();
        clk.advance(chrono::Duration::hours(1));
        s.memory().set_fact_meta(
            "ui.theme",
            "theme",
            serde_json::json!("dark"),
            0.9,
            "observation",
            Duration::ZERO,
            meta("observed", "screen", "settings window shows dark theme", 0.0),
        );
        let h = s.fact_history("ui.theme");
        assert!(
            h.len() == 2
                && h[1].kind == REV_VALUE
                && h[1].changes[0].old == Some(serde_json::json!("light"))
                && h[1].changes[0].new == Some(serde_json::json!("dark")),
            "fact history after change = {:?}",
            h
        );
        assert_eq!(h[1].at, clk.now(), "fact revision timestamp = {}, want {}", h[1].at, clk.now());
        // Same value again: no revision, no timeline event.
        let ev_before = s.memory().snapshot().timeline.len();
        s.memory().set_fact("ui.theme", "theme", serde_json::json!("dark"), 0.9, "observation", Duration::ZERO);
        assert_eq!(s.fact_history("ui.theme").len(), 2, "same fact value must not create a revision");
        assert_eq!(s.memory().snapshot().timeline.len(), ev_before, "same fact value added timeline events");
        // Value at past times.
        assert_eq!(s.fact_value_at("ui.theme", t_light), Some(serde_json::json!("light")), "value at tLight");
        assert_eq!(s.fact_value_at("ui.theme", clk.now()), Some(serde_json::json!("dark")), "value at now");
        assert_eq!(s.fact_value_at("ui.theme", zero_time()), Some(serde_json::json!("dark")), "latest value");
    }

    #[test]
    fn observe_env_background_revision() {
        use crate::test_support::new_test_space;
        let s = new_test_space();
        let mk = |c: [u8; 4]| -> Arc<Frame> {
            let mut img = Frame::new(400, 300);
            for p in img.data.chunks_exact_mut(4) {
                p.copy_from_slice(&c);
            }
            Arc::new(img)
        };
        let first = [20u8, 40, 60, 255];
        let second = [220u8, 30, 30, 255];
        let obs1 = s.new_observation(Some(mk(first)), "", Point::default(), false, Duration::ZERO);
        s.observe_env(&obs1);
        let h = s.fact_history("background.color");
        assert_eq!(h.len(), 1, "background history after first look = {:?}", h);
        let want1 = rgb_hex(quantize_rgb(Rgb::new(first[0], first[1], first[2])));
        assert!(
            h[0].changes[0].new == Some(serde_json::json!(want1)) && h[0].cause == "observed" && h[0].source == "screen",
            "first background revision = {:?}, want {}",
            h[0],
            want1
        );
        let f = s.memory().get_fact("background.color").expect("background fact");
        assert!(
            f.value == serde_json::json!(want1) && f.concept_id == "background",
            "background fact = {:?}",
            f
        );
        // Background changes color.
        let obs2 = s.new_observation(Some(mk(second)), "", Point::default(), false, Duration::ZERO);
        s.observe_env(&obs2);
        let h = s.fact_history("background.color");
        assert_eq!(h.len(), 2, "background history after recolor = {:?}", h);
        let want2 = rgb_hex(quantize_rgb(Rgb::new(second[0], second[1], second[2])));
        let ch = h[1].changes[0].clone();
        assert!(
            ch.old == Some(serde_json::json!(want1)) && ch.new == Some(serde_json::json!(want2)) && h[1].kind == REV_VALUE,
            "background change = {:?} (want {} → {})",
            h[1],
            want1,
            want2
        );
        // Same background again: no new revision.
        for _ in 0..3 {
            let obs3 = s.new_observation(Some(mk(second)), "", Point::default(), false, Duration::ZERO);
            s.observe_env(&obs3);
        }
        assert_eq!(s.fact_history("background.color").len(), 2, "stable background created extra revisions");
    }

    #[test]
    fn learn_records_probability_revision() {
        use crate::test_support::{must_edge, new_test_space};
        let s = new_test_space();
        let e = must_edge(&s, "act.open", REL_MEANS, C_ABSTRACT_ACT_CLICK);
        let old_p = s.edge_prob(&e);
        s.learn(&e, "", true);
        let h = s.concept_history(&e.from);
        assert!(h.len() == 2 && h[0].kind == REV_BASELINE && h[1].kind == REV_PROBABILITY, "learn revision history = {:?}", h);
        let ch = h[1].changes[0].clone();
        assert_eq!(ch.field, format!("edges.{}", e.id), "learn change field = {:?}", ch.field);
        let old_state = ch.old.as_ref().and_then(|v| v.as_object()).cloned().unwrap_or_default();
        let new_state = ch.new.as_ref().and_then(|v| v.as_object()).cloned().unwrap_or_default();
        let old_v = old_state.get("p").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let new_v = new_state.get("p").and_then(|v| v.as_f64()).unwrap_or(0.0);
        assert!(new_v > old_v, "success should raise probability: {} → {}", old_v, new_v);
        assert!(values_equal(&old_state.get("p").cloned(), &Some(serde_json::json!(old_p))), "old probability {:?}, want {}", old_state.get("p"), old_p);
        let data = h[1].data.as_ref().expect("learn revision metadata");
        assert_eq!(data.get("success"), Some(&serde_json::json!(true)), "learn revision metadata = {:?}", data);
        assert_eq!(data.get("successes").and_then(|v| v.as_f64()), Some(1.0), "learn revision metadata = {:?}", data);
    }

    #[test]
    fn add_concept_llm_style_and_restore() {
        use crate::test_support::TempDir;
        let dir = TempDir::new("rev-add-concept");
        let path = dir.join("space.db");
        let s = open(&path, "1920x1080").expect("open");
        let clk = FakeClock::new(utc(2026, 8, 1, 10, 0, 0));
        let c = clk.clone();
        s.revisions().set_clock(move || c.now());
        let concept = Concept {
            id: "app.demo".into(),
            name: "Demo".into(),
            description: "a demo program".into(),
            kind: KIND_SOFTWARE.into(),
            aliases: vec!["demo".into()],
            taskable: true,
            ..Default::default()
        };
        let (c, rev) = s.add_concept(
            concept,
            &RevisionMeta { cause: "llm".into(), source: "llm".into(), confidence: 0.6, reason: "suggested".into(), ..Default::default() },
        );
        assert!(c.is_some() && rev.is_some(), "add_concept = {:?}, {:?}", c, rev);
        assert_eq!(rev.map(|r| r.kind).unwrap_or_default(), REV_CREATED);
        let (_, add_rev) = s
            .add_edge("app.demo", "program", REL_IS_A, 0.6, HashMap::new(), &meta("llm", "llm", "", 0.0))
            .expect("add_edge on new concept");
        assert!(add_rev.is_some(), "add_edge on new concept: {:?}", add_rev);
        // Change an attribute of a seeded concept too.
        s.set_concept_attribute("app.firefox", "latestVersion", Some(serde_json::json!("1.5")), &meta("learned", "website", "", 0.0))
            .expect("set attribute");
        s.memory().set_fact_meta("ui.theme", "theme", serde_json::json!("dark"), 0.9, "observation", Duration::ZERO, meta("observed", "screen", "", 0.0));
        s.flush().expect("flush");
        s.close().expect("close");

        // Reopen: runtime concepts, their edges and learned attributes are back.
        let s2 = open(&path, "1920x1080").expect("reopen");
        let c2 = s2.graph().get("app.demo").expect("runtime concept not restored");
        assert!(c2.name == "Demo" && c2.taskable, "runtime concept not restored: {:?}", c2);
        assert!(s2.graph().is_a("app.demo", "program"), "runtime edge not restored");
        let f = s2.graph().get("app.firefox").expect("firefox");
        assert_eq!(f.attributes.get("latestVersion"), Some(&serde_json::json!("1.5")), "learned attribute not restored on reopen: {:?}", f.attributes);
        assert_eq!(s2.fact_value_at("ui.theme", zero_time()), Some(serde_json::json!("dark")), "fact revision not restored");
        let hist = s2.concept_history("app.firefox");
        assert_eq!(hist.len(), 2, "concept history not restored: {:?}", hist);
        // The edge learned at runtime is visible in the restored concept's history.
        let hist = s2.concept_history("app.demo");
        assert!(hist.len() >= 2, "runtime concept history = {:?}", hist);
        let _ = s2.close();
    }

    #[test]
    fn complex_evolution_timeline() {
        use crate::test_support::new_test_space;
        let s = new_test_space();
        let clk = FakeClock::new(utc(2026, 9, 1, 8, 0, 0));
        let c = clk.clone();
        s.revisions().set_clock(move || c.now());

        // Firefox release knowledge changes over time: 1.4 → 1.5 → 1.6 (wrong) → revert → 1.7.
        let steps = [
            ("1.4", "website", "firefox.com lists 1.4"),
            ("1.5", "website", "firefox.com lists 1.5"),
            ("1.6", "rumor", "a blog claims 1.6"),
        ];
        for (value, source, reason) in steps {
            if value != "1.4" {
                clk.advance(chrono::Duration::hours(24));
            }
            s.set_concept_attribute("app.firefox", "latestVersion", Some(serde_json::json!(value)), &meta("learned", source, reason, 0.9))
                .expect("set latestVersion");
        }
        // The blog was wrong: go back to the version that said 1.5 (v3).
        clk.advance(chrono::Duration::hours(1));
        s.revert_concept("app.firefox", 3, &meta("user", "user", "the blog was wrong", 0.0))
            .expect("revert");
        let cur = s.graph().get("app.firefox").and_then(|c| c.attributes.get("latestVersion").cloned());
        assert_eq!(cur, Some(serde_json::json!("1.5")), "after revert attribute = {:?}, want 1.5", cur);
        clk.advance(chrono::Duration::hours(48));
        s.set_concept_attribute("app.firefox", "latestVersion", Some(serde_json::json!("1.7")), &meta("learned", "website", "release notes", 0.0))
            .expect("set 1.7");
        let hist = s.concept_history("app.firefox");
        // baseline, 1.4, 1.5, 1.6, revert, 1.7
        assert_eq!(hist.len(), 6, "firefox history = {} revisions: {:?}", hist.len(), hist);
        assert!(
            hist[5].changes[0].old == Some(serde_json::json!("1.5")) && hist[5].changes[0].new == Some(serde_json::json!("1.7")),
            "post-revert change = {:?}",
            hist[5].changes
        );
        // Reconstruct the value at each point in time.
        let start = utc(2026, 9, 1, 8, 0, 0);
        let check_at = |at: DateTime<Utc>, want: &str| {
            assert_eq!(
                s.concept_attribute_at("app.firefox", "latestVersion", at),
                Some(serde_json::json!(want)),
                "value at {}",
                at
            );
        };
        check_at(start + chrono::Duration::hours(1), "1.4");
        check_at(start + chrono::Duration::hours(24 + 1), "1.5");
        check_at(start + chrono::Duration::minutes(48 * 60 + 30), "1.6");
        check_at(start + chrono::Duration::hours(48 + 2), "1.5"); // reverted an hour after 1.6
        check_at(start + chrono::Duration::hours(96 + 2 + 1), "1.7");

        // Calculator anomaly in the middle of the timeline.
        clk.advance(chrono::Duration::hours(1));
        let digit5 = s
            .graph()
            .out("desktop.number-pad", REL_HAS_PART)
            .into_iter()
            .find(|e| e.to == "desktop.button-digit-5")
            .expect("digit 5 button edge");
        let observed: Vec<String> = [
            "desktop.button-digit-7", "desktop.button-digit-8", "desktop.button-digit-9",
            "desktop.button-digit-4", "desktop.button-digit-6",
            "desktop.button-digit-1", "desktop.button-digit-2", "desktop.button-digit-3",
            "desktop.button-digit-0",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        s.learn_concept_structure(
            "desktop.number-pad",
            &observed,
            &RevisionMeta { cause: "observed".into(), source: "screen".into(), data: Some([("version".to_string(), serde_json::json!("2.0"))].into_iter().collect()), ..Default::default() },
        )
        .expect("learn_concept_structure");
        // Background changes twice in working memory.
        s.memory().set_fact_meta("background.color", "background", serde_json::json!("#000000"), 0.9, "observation", Duration::ZERO, meta("observed", "screen", "", 0.0));
        clk.advance(chrono::Duration::hours(1));
        s.memory().set_fact_meta("background.color", "background", serde_json::json!("#ffffff"), 0.9, "observation", Duration::ZERO, meta("observed", "screen", "", 0.0));

        // Traversal: anomalies, changes since, search.
        let an = s.anomalies(start, 0.5, 5);
        assert!(an.len() == 1 && an[0].entity == "desktop.number-pad", "anomalies = {:?}", an);
        let recent = s.changes_since(start + chrono::Duration::hours(70), 20);
        assert!(!recent.is_empty(), "no changes since the revert window");
        // A summary can be extracted from any revision.
        let sum = describe_revision(&an[0]);
        assert!(sum.contains("desktop.number-pad") && sum.contains("anomaly"), "summary = {:?}", sum);
        // Search across all scopes by entity.
        let bg = s.search_revisions(&RevisionQuery { entity: "background.color".into(), desc: true, ..Default::default() });
        assert!(
            bg.len() == 2 && bg[0].changes[0].new == Some(serde_json::json!("#ffffff")),
            "background search = {:?}",
            bg
        );
        // Search by kind.
        let anomalies = s.search_revisions(&RevisionQuery { kind: REV_ANOMALY.into(), ..Default::default() });
        assert_eq!(anomalies.len(), 1, "anomaly search = {:?}", anomalies);
        // The calculator's baseline still had the old probability.
        let base = s.concept_state_at_version("desktop.number-pad", 1).expect("baseline state");
        let em = base.get(&format!("edges.{}", digit5.id)).and_then(|v| v.as_object()).cloned().unwrap_or_default();
        assert!(
            values_equal(&em.get("p").cloned(), &Some(serde_json::json!(0.9))),
            "calculator baseline edge = {:?}",
            base.get(&format!("edges.{}", digit5.id))
        );
    }

    #[test]
    fn revision_log_concurrent() {
        use crate::test_support::new_test_space;
        let s = new_test_space();
        // Several threads record concept/working-memory revisions while others
        // traverse them; the log must stay consistent.
        let mut handles = Vec::new();
        for w in 0..4 {
            let s = s.clone();
            handles.push(std::thread::spawn(move || {
                for i in 0..100 {
                    s.memory().set_fact(&format!("fact.{}", w), "", serde_json::json!(i), 0.9, "test", Duration::ZERO);
                    let _ = s.set_concept_attribute(
                        "app.firefox",
                        &format!("attr{}", w % 2),
                        Some(serde_json::json!(i)),
                        &meta("test", "test", "", 0.0),
                    );
                }
            }));
        }
        for _ in 0..4 {
            let s = s.clone();
            handles.push(std::thread::spawn(move || {
                for _ in 0..100 {
                    let _ = s.concept_history("app.firefox");
                    let _ = s.recent_revisions(zero_time(), 20);
                    let _ = s.search_revisions(&RevisionQuery { contains: "fact".into(), limit: 10, ..Default::default() });
                    let _ = s.revisions().latest(REV_SCOPE_FACT, "fact.0");
                }
            }));
        }
        for h in handles {
            h.join().expect("worker thread");
        }
        // Every fact has its latest value and every revision has a unique seq.
        let mut seen = std::collections::HashSet::new();
        for rev in s.revisions().list(REV_SCOPE_FACT, "fact.0") {
            assert!(seen.insert(rev.seq), "duplicate seq {}", rev.seq);
        }
        let f = s.memory().get_fact("fact.0").expect("final fact.0");
        let fv = f.value.clone();
        assert!(values_equal(&Some(fv), &Some(serde_json::json!(99))), "final fact.0 = {:?}", f.value);
    }

    #[test]
    fn fact_revision_metadata() {
        use crate::test_support::new_test_space;
        let s = new_test_space();
        s.memory().remember_element(SemanticElement { key: "last.task".into(), kind: ELEM_TASK.into(), text: "open firefox".into(), ..Default::default() });
        let seq = s.memory().record_action("app.firefox", "Firefox", "clicked the Firefox launcher");
        assert_ne!(seq, 0, "action event not recorded");
        s.memory().set_fact_meta(
            "last.opened",
            "program",
            serde_json::json!("firefox"),
            0.95,
            "action",
            Duration::ZERO,
            meta("action", "action", "opened after clicking the launcher", 0.0),
        );
        let h = s.fact_history("last.opened");
        assert_eq!(h.len(), 1, "fact history = {:?}", h);
        let data = h[0].data.as_ref().expect("fact revision metadata");
        assert_eq!(
            data.get("actionSeq").and_then(|v| v.as_i64()),
            Some(seq),
            "fact revision should carry the causal action seq {}: {:?}",
            seq,
            h
        );
        assert_eq!(data.get("conceptId").and_then(|v| v.as_str()), Some("program"), "fact revision metadata = {:?}", data);
    }

    #[test]
    fn what_changed_question_and_answer() {
        use crate::test_support::{FakeReporter, new_test_space};
        let s = new_test_space();
        s.memory().set_fact_meta("background.color", "background", serde_json::json!("#102030"), 0.9, "observation", Duration::ZERO, meta("observed", "screen", "desktop background observed", 0.0));
        s.memory().set_fact_meta("background.color", "background", serde_json::json!("#405060"), 0.9, "observation", Duration::ZERO, meta("observed", "screen", "desktop background changed", 0.0));
        let q = parse_question("what changed about the background?", "", "").expect("question parse");
        assert!(q.kind == "changes" && !q.query.is_empty(), "question parse = {:?}", q);
        let rep = FakeReporter::new();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "t".into(),
            request: "what changed?".into(),
            reporter: Some(rep),
            no_sentinel: true,
            ..Default::default()
        });
        let ans = r.changes_answer(&Question { kind: "changes".into(), ..Default::default() });
        assert!(ans.contains("background.color") && ans.contains("#405060"), "changes answer = {:?}", ans);
        let ans_about = r.changes_answer(&q);
        assert!(ans_about.contains("background.color"), "changes answer about background = {:?}", ans_about);
    }

    #[test]
    fn old_revisions_load_from_store() {
        use crate::test_support::TempDir;
        let dir = TempDir::new("rev-old-store");
        let path = dir.join("space.db");
        let s = open(&path, "1920x1080").expect("open");
        let clk = FakeClock::new(utc(2026, 10, 1, 8, 0, 0));
        let c = clk.clone();
        s.revisions().set_clock(move || c.now());
        s.revisions().set_limits(4, 8);
        for i in 0..10 {
            if i > 0 {
                clk.advance(chrono::Duration::minutes(1));
            }
            s.set_concept_attribute("app.firefox", "counter", Some(serde_json::json!(i)), &meta("learned", "test", "", 0.0))
                .expect("set counter");
        }
        s.flush().expect("flush");
        assert!(
            s.revisions().trimmed(REV_SCOPE_CONCEPT, "app.firefox"),
            "history should have been trimmed: {} in memory of {}",
            s.concept_history("app.firefox").len(),
            s.revisions().count(REV_SCOPE_CONCEPT, "app.firefox")
        );
        // v1 baseline, v2 counter=0 … v5 counter=3 … v11 counter=9.
        let rev = s.revision_version(REV_SCOPE_CONCEPT, "app.firefox", 5).expect("trimmed version 5");
        assert!(
            rev.version == 5 && values_equal(&rev.changes[0].new, &Some(serde_json::json!(3))),
            "trimmed version 5 = {:?}",
            rev
        );
        let st = s.concept_state_at_version("app.firefox", 5).expect("state at trimmed version 5");
        assert!(
            values_equal(&st.get("attributes.counter").cloned(), &Some(serde_json::json!(3))),
            "state at trimmed version 5 = {:?}",
            st
        );
        let at = utc(2026, 10, 1, 8, 3, 0);
        let rev_at = s.revision_at(REV_SCOPE_CONCEPT, "app.firefox", at).expect("revision at 8:03");
        assert_eq!(rev_at.version, 5, "revision at {} = {:?}; want v5", at, rev_at);
        assert!(
            values_equal(&s.concept_attribute_at("app.firefox", "counter", at), &Some(serde_json::json!(3))),
            "attribute at {} = {:?}; want 3",
            at,
            s.concept_attribute_at("app.firefox", "counter", at)
        );
        let diff = s.diff_revisions(REV_SCOPE_CONCEPT, "app.firefox", 5, 9);
        assert!(
            diff.len() == 1
                && values_equal(&diff[0].old, &Some(serde_json::json!(3)))
                && values_equal(&diff[0].new, &Some(serde_json::json!(7))),
            "diff 5→9 = {:?}",
            diff
        );
        let _ = s.close();
    }

}
