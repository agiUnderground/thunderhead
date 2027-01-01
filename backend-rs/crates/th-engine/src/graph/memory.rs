//! Port of `backend/internal/execution-engine/concept-space/v1/memory.go`.

use crate::*;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// TrackedConcept is a concept instance tracked across frames and tasks in
/// working memory (pure symbolic/spatial state — never raw images).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TrackedConcept {
    pub id: String,
    pub concept_id: String,
    pub concept_name: String,
    pub rect: Rect,
    #[serde(skip_serializing_if = "Rect::is_empty")]
    pub prev_rect: Rect,
    pub posterior: f64,
    /// present | gone
    pub state: String,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    pub last_changed: DateTime<Utc>,
    pub seen_count: i32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub meta: HashMap<String, serde_json::Value>,
}

impl Default for TrackedConcept {
    fn default() -> Self {
        TrackedConcept {
            id: String::new(),
            concept_id: String::new(),
            concept_name: String::new(),
            rect: Rect::default(),
            prev_rect: Rect::default(),
            posterior: 0.0,
            state: String::new(),
            first_seen: zero_time(),
            last_seen: zero_time(),
            last_changed: zero_time(),
            seen_count: 0,
            label: String::new(),
            meta: HashMap::new(),
        }
    }
}

/// MemoryFact is a compact, timestamped fact the engine knows about the
/// current desktop session (installed programs, last opened app, last created
/// folder, last found files, detected DE, etc.).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MemoryFact {
    pub key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub concept_id: String,
    pub value: serde_json::Value,
    pub confidence: f64,
    /// observe | probe | action | user
    pub source: String,
    pub updated_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

impl Default for MemoryFact {
    fn default() -> Self {
        MemoryFact {
            key: String::new(),
            concept_id: String::new(),
            value: serde_json::Value::Null,
            confidence: 0.0,
            source: String::new(),
            updated_at: zero_time(),
            expires_at: zero_time(),
        }
    }
}

impl MemoryFact {
    /// Reports whether the fact has no expiry (Go `ExpiresAt.IsZero()`).
    pub fn is_durable(&self) -> bool {
        is_zero_time(&self.expires_at)
    }
}

/// WorldEvent is a structured, causally-linked entry in the cross-episode
/// world timeline (concept appeared/moved/disappeared, action taken, fact
/// learned).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WorldEvent {
    pub seq: i64,
    pub at: DateTime<Utc>,
    /// appeared | disappeared | moved | resized | action | fact | goal-met |
    /// goal-missed | task-start | task-end
    pub kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub concept_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub concept_name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub entity_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rect: Option<Rect>,
    pub summary: String,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub cause_seq: i64,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub duration_ms: i64,
}

impl Default for WorldEvent {
    fn default() -> Self {
        WorldEvent {
            seq: 0,
            at: zero_time(),
            kind: String::new(),
            concept_id: String::new(),
            concept_name: String::new(),
            entity_id: String::new(),
            rect: None,
            summary: String::new(),
            cause_seq: 0,
            duration_ms: 0,
        }
    }
}

/// MemoryView is the compact JSON snapshot of working memory and world
/// timeline exposed to the UI and API.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MemoryView {
    pub entities: Vec<TrackedConcept>,
    pub facts: Vec<MemoryFact>,
    pub timeline: Vec<WorldEvent>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub goals: Vec<Goal>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub elements: Vec<SemanticElement>,
}

/// The mutable state of a [`ConceptMemory`], guarded by one mutex.
pub(crate) struct MemoryInner {
    pub(crate) entities: HashMap<String, TrackedConcept>,
    pub(crate) facts: HashMap<String, MemoryFact>,
    pub(crate) fact_dirty: HashSet<String>,
    pub(crate) fact_removed: HashSet<String>,
    pub(crate) timeline: Vec<WorldEvent>,
    pub(crate) next_entity_id: i64,
    pub(crate) next_event_seq: i64,
    pub(crate) last_action_seq: i64,
    pub(crate) last_action_at: DateTime<Utc>,
    pub(crate) max_entities: usize,
    pub(crate) max_timeline: usize,

    // Semantic memory: what the user asked to keep (goals, preferences,
    // constraints, names, answers) and the goal tree, ranked by importance.
    pub(crate) elements: HashMap<String, SemanticElement>,
    pub(crate) element_dirty: HashSet<String>,
    pub(crate) element_removed: HashSet<String>,
    pub(crate) goals: HashMap<String, Goal>,
    pub(crate) goal_dirty: HashSet<String>,
    pub(crate) goal_removed: HashSet<String>,
    pub(crate) next_goal_id: i64,
}

impl MemoryInner {
    fn new() -> MemoryInner {
        MemoryInner {
            entities: HashMap::new(),
            facts: HashMap::new(),
            fact_dirty: HashSet::new(),
            fact_removed: HashSet::new(),
            timeline: Vec::new(),
            next_entity_id: 0,
            next_event_seq: 0,
            last_action_seq: 0,
            last_action_at: zero_time(),
            max_entities: 64,
            max_timeline: 4000, // the whole session's world timeline; the UI shows a window of it
            elements: HashMap::new(),
            element_dirty: HashSet::new(),
            element_removed: HashSet::new(),
            goals: HashMap::new(),
            goal_dirty: HashSet::new(),
            goal_removed: HashSet::new(),
            next_goal_id: 0,
        }
    }

    /// The recent action that is still a plausible cause of an event at `at`.
    pub(crate) fn recent_action_cause(&self, at: &DateTime<Utc>) -> i64 {
        if self.last_action_seq > 0
            && !is_zero_time(&self.last_action_at)
            && (*at - self.last_action_at).to_std().map(|d| d <= Duration::from_secs(8)).unwrap_or(false)
        {
            return self.last_action_seq;
        }
        0
    }

    pub(crate) fn append_event(&mut self, mut ev: WorldEvent) -> i64 {
        self.next_event_seq += 1;
        ev.seq = self.next_event_seq;
        let seq = ev.seq;
        self.timeline.push(ev);
        if self.timeline.len() > self.max_timeline {
            let drop = self.timeline.len() - self.max_timeline;
            self.timeline.drain(..drop);
        }
        seq
    }

    fn prune_entities(&mut self) {
        if self.entities.len() <= self.max_entities {
            return;
        }
        let mut list: Vec<(String, DateTime<Utc>, bool)> = self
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
        let drop_n = list.len() - self.max_entities;
        for (id, _, _) in list.into_iter().take(drop_n) {
            self.entities.remove(&id);
        }
    }
}

/// ConceptMemory holds the engine's live working memory of concepts, facts,
/// and the structured world timeline across observations and tasks.
pub struct ConceptMemory {
    inner: Mutex<MemoryInner>,
    revs: Mutex<Arc<RevisionLog>>,
}

impl Default for ConceptMemory {
    fn default() -> Self {
        Self::new()
    }
}

impl ConceptMemory {
    /// Creates a bounded working memory for a Space.
    pub fn new() -> ConceptMemory {
        ConceptMemory {
            inner: Mutex::new(MemoryInner::new()),
            revs: Mutex::new(Arc::new(RevisionLog::new())),
        }
    }

    /// Shares a revision ledger with the space. The ledger is set once at
    /// construction time, before the memory is used concurrently.
    pub fn set_revision_log(&self, l: Arc<RevisionLog>) {
        let mut revs = self.revs.lock().unwrap_or_else(|e| e.into_inner());
        *revs = l;
    }

    /// Returns the revision ledger of the working memory.
    pub fn revisions(&self) -> Arc<RevisionLog> {
        self.revs.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, MemoryInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Updates tracked concept entities from a full observation's identified
    /// instances, emitting structured appeared/moved/resized/disappeared
    /// events on the world timeline.
    pub fn sync_observation(&self, at: DateTime<Utc>, instances: &[Arc<Instance>], g: &Graph) {
        let _ = g;
        let at = if is_zero_time(&at) { Utc::now() } else { at };
        let mut inner = self.lock();
        let cause = inner.recent_action_cause(&at);
        let mut matched: HashSet<String> = HashSet::new();

        for inst in instances {
            if !inst.identified {
                continue;
            }
            let mut best_id: Option<String> = None;
            let mut best_score = 0.0f64;
            for (id, ent) in inner.entities.iter() {
                if matched.contains(id) || ent.concept_id != inst.concept_id {
                    continue;
                }
                // Prefer matching already-present entities with spatial overlap or proximity.
                let iou = ent.rect.iou(&inst.rect);
                let mut score = iou;
                if ent.state == "present" {
                    score += 0.2;
                }
                if iou < 0.25 && ent.state == "present" {
                    // Allow matching a moved window/element of the same concept if similar size.
                    let dw = (ent.rect.w() - inst.rect.w()).abs();
                    let dh = (ent.rect.h() - inst.rect.h()).abs();
                    if ent.rect.w() > 0 && ent.rect.h() > 0 && dw <= ent.rect.w() / 5 && dh <= ent.rect.h() / 5 {
                        score = 0.25;
                    } else {
                        continue;
                    }
                } else if iou < 0.25 {
                    continue;
                }
                if score > best_score {
                    best_score = score;
                    best_id = Some(id.clone());
                }
            }

            if let Some(id) = best_id {
                matched.insert(id.clone());
                let (was_gone, dx, dy, dw, dh, prev_rect, concept_id, concept_name) = {
                    let ent = &inner.entities[&id];
                    (
                        ent.state != "present",
                        (ent.rect.x0 - inst.rect.x0).abs(),
                        (ent.rect.y0 - inst.rect.y0).abs(),
                        (ent.rect.w() - inst.rect.w()).abs(),
                        (ent.rect.h() - inst.rect.h()).abs(),
                        ent.rect,
                        ent.concept_id.clone(),
                        ent.concept_name.clone(),
                    )
                };
                let moved = dx > 18 || dy > 18;
                let resized = dw > 24 || dh > 24;

                let ent_clone = {
                    let ent = inner.entities.get_mut(&id).expect("matched entity exists");
                    ent.prev_rect = ent.rect;
                    ent.rect = inst.rect;
                    ent.posterior = round_to(inst.posterior, 3);
                    ent.state = "present".to_string();
                    ent.last_seen = at;
                    ent.seen_count += 1;
                    ent.clone()
                };

                if was_gone {
                    if let Some(ent) = inner.entities.get_mut(&id) {
                        ent.last_changed = at;
                    }
                    let rc = inst.rect;
                    inner.append_event(WorldEvent {
                        at,
                        kind: "appeared".into(),
                        concept_id: concept_id.clone(),
                        concept_name: concept_name.clone(),
                        entity_id: id.clone(),
                        rect: Some(rc),
                        cause_seq: cause,
                        summary: format!("{} reappeared at ({},{})", concept_name, rc.x0, rc.y0),
                        ..Default::default()
                    });
                    self.record_entity_revision(
                        &ent_clone,
                        at,
                        REV_STATE,
                        vec![
                            Change::new("state", Some(serde_json::json!("gone")), Some(serde_json::json!("present"))),
                            Change::new("rect", Some(serde_json::json!(prev_rect)), Some(serde_json::json!(inst.rect))),
                        ],
                        None,
                    );
                } else if resized {
                    if let Some(ent) = inner.entities.get_mut(&id) {
                        ent.last_changed = at;
                    }
                    let rc = inst.rect;
                    inner.append_event(WorldEvent {
                        at,
                        kind: "resized".into(),
                        concept_id: concept_id.clone(),
                        concept_name: concept_name.clone(),
                        entity_id: id.clone(),
                        rect: Some(rc),
                        cause_seq: cause,
                        summary: format!("{} resized to {}x{}", concept_name, rc.w(), rc.h()),
                        ..Default::default()
                    });
                    self.record_entity_revision(
                        &ent_clone,
                        at,
                        REV_STATE,
                        vec![Change::new("rect", Some(serde_json::json!(prev_rect)), Some(serde_json::json!(inst.rect)))],
                        Some(Duration::from_millis(750)),
                    );
                } else if moved {
                    if let Some(ent) = inner.entities.get_mut(&id) {
                        ent.last_changed = at;
                    }
                    let rc = inst.rect;
                    inner.append_event(WorldEvent {
                        at,
                        kind: "moved".into(),
                        concept_id: concept_id.clone(),
                        concept_name: concept_name.clone(),
                        entity_id: id.clone(),
                        rect: Some(rc),
                        cause_seq: cause,
                        summary: format!("{} moved to ({},{})", concept_name, rc.x0, rc.y0),
                        ..Default::default()
                    });
                    self.record_entity_revision(
                        &ent_clone,
                        at,
                        REV_STATE,
                        vec![Change::new("rect", Some(serde_json::json!(prev_rect)), Some(serde_json::json!(inst.rect)))],
                        Some(Duration::from_millis(750)),
                    );
                }
                continue;
            }

            // New concept entity appeared.
            inner.next_entity_id += 1;
            let id = format!("mem-{}", inner.next_entity_id);
            let ent = TrackedConcept {
                id: id.clone(),
                concept_id: inst.concept_id.clone(),
                concept_name: inst.concept_name.clone(),
                rect: inst.rect,
                prev_rect: Rect::default(),
                posterior: round_to(inst.posterior, 3),
                state: "present".into(),
                first_seen: at,
                last_seen: at,
                last_changed: at,
                seen_count: 1,
                label: String::new(),
                meta: HashMap::new(),
            };
            inner.entities.insert(id.clone(), ent.clone());
            matched.insert(id.clone());
            let rc = inst.rect;
            inner.append_event(WorldEvent {
                at,
                kind: "appeared".into(),
                concept_id: ent.concept_id.clone(),
                concept_name: ent.concept_name.clone(),
                entity_id: ent.id.clone(),
                rect: Some(rc),
                cause_seq: cause,
                summary: format!("{} appeared at ({},{} {}x{})", ent.concept_name, rc.x0, rc.y0, rc.w(), rc.h()),
                ..Default::default()
            });
            self.record_entity_revision(
                &ent,
                at,
                REV_CREATED,
                vec![
                    Change::new("conceptId", None, Some(serde_json::json!(ent.concept_id))),
                    Change::new("rect", None, Some(serde_json::json!(inst.rect))),
                    Change::new("state", None, Some(serde_json::json!("present"))),
                ],
                None,
            );
        }

        // Mark previously present entities not seen in this full observation as gone.
        let gone_ids: Vec<String> = inner
            .entities
            .iter()
            .filter(|(id, ent)| ent.state == "present" && !matched.contains(*id))
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone_ids {
            let ent_clone = {
                let ent = inner.entities.get_mut(&id).expect("entity exists");
                ent.state = "gone".into();
                ent.last_changed = at;
                ent.clone()
            };
            let rc = ent_clone.rect;
            inner.append_event(WorldEvent {
                at,
                kind: "disappeared".into(),
                concept_id: ent_clone.concept_id.clone(),
                concept_name: ent_clone.concept_name.clone(),
                entity_id: ent_clone.id.clone(),
                rect: Some(rc),
                cause_seq: cause,
                summary: format!("{} gone (was at {},{})", ent_clone.concept_name, rc.x0, rc.y0),
                ..Default::default()
            });
            self.record_entity_revision(
                &ent_clone,
                at,
                REV_STATE,
                vec![Change::new("state", Some(serde_json::json!("present")), Some(serde_json::json!("gone")))],
                None,
            );
        }
        inner.prune_entities();
    }

    /// Logs an action on the world timeline and marks it as the active causal
    /// anchor for subsequent screen transitions.
    pub fn record_action(&self, concept_id: &str, concept_name: &str, summary: &str) -> i64 {
        let mut inner = self.lock();
        let now = Utc::now();
        let seq = inner.append_event(WorldEvent {
            at: now,
            kind: "action".into(),
            concept_id: concept_id.to_string(),
            concept_name: concept_name.to_string(),
            summary: summary.to_string(),
            ..Default::default()
        });
        inner.last_action_seq = seq;
        inner.last_action_at = now;
        seq
    }

    /// Logs a structured event (task-start, task-end, goal-met, goal-missed).
    pub fn record_event(&self, kind: &str, concept_id: &str, concept_name: &str, summary: &str, dur_ms: i64) -> i64 {
        let mut inner = self.lock();
        let now = Utc::now();
        let mut cause = 0i64;
        if kind == "goal-met" || kind == "goal-missed" {
            cause = inner.recent_action_cause(&now);
        }
        inner.append_event(WorldEvent {
            at: now,
            kind: kind.to_string(),
            concept_id: concept_id.to_string(),
            concept_name: concept_name.to_string(),
            summary: summary.to_string(),
            cause_seq: cause,
            duration_ms: dur_ms,
            ..Default::default()
        })
    }

    /// Stores or updates a lightweight symbolic fact in working memory. A
    /// changed value creates a new revision of the fact (old → new, when, why).
    pub fn set_fact(&self, key: &str, concept_id: &str, value: serde_json::Value, conf: f64, source: &str, ttl: Duration) {
        self.set_fact_meta(key, concept_id, value, conf, source, ttl, RevisionMeta::default());
    }

    /// [`ConceptMemory::set_fact`] with revision metadata: the cause, source,
    /// reason and any extra data recorded with the new version of the fact.
    pub fn set_fact_meta(
        &self,
        key: &str,
        concept_id: &str,
        value: serde_json::Value,
        conf: f64,
        source: &str,
        ttl: Duration,
        meta: RevisionMeta,
    ) {
        if key.is_empty() {
            return;
        }
        let mut inner = self.lock();
        let now = Utc::now();
        let exp = if !ttl.is_zero() { now + chrono::Duration::from_std(ttl).unwrap_or_default() } else { zero_time() };

        let prev = inner.facts.get(key).cloned();
        let existed = prev.is_some();
        if let Some(p) = &prev {
            if p.is_durable() && !is_zero_time(&exp) {
                // A durable fact is replaced by a short-lived one: forget the stored copy.
                inner.fact_removed.insert(key.to_string());
            }
        }
        let fact = MemoryFact {
            key: key.to_string(),
            concept_id: concept_id.to_string(),
            value: value.clone(),
            confidence: round_to(conf, 3),
            source: source.to_string(),
            updated_at: now,
            expires_at: exp,
        };
        inner.facts.insert(key.to_string(), fact.clone());
        if is_zero_time(&exp) {
            inner.fact_dirty.insert(key.to_string());
            inner.fact_removed.remove(key);
        }
        let changed = match &prev {
            None => true,
            Some(p) => !values_equal(&Some(p.value.clone()), &Some(value.clone())),
        };
        if changed {
            inner.append_event(WorldEvent {
                at: now,
                kind: "fact".into(),
                concept_id: concept_id.to_string(),
                summary: format!("{} = {}", key, sprint_value(&value)),
                ..Default::default()
            });
        }
        let action_seq = inner.recent_action_cause(&fact.updated_at);
        self.record_fact_revision(&prev, existed, &fact, ttl, meta, action_seq);
        if inner.facts.len() > 128 {
            // Drop oldest fact.
            let old_key = inner
                .facts
                .iter()
                .min_by(|a, b| a.1.updated_at.cmp(&b.1.updated_at))
                .map(|(k, _)| k.clone());
            if let Some(k) = old_key {
                inner.delete_fact(&k);
            }
        }
    }

    /// Appends a revision when a fact appears or its value/concept changes.
    pub(crate) fn record_fact_revision(
        &self,
        prev: &Option<MemoryFact>,
        existed: bool,
        fact: &MemoryFact,
        ttl: Duration,
        meta: RevisionMeta,
        action_seq: i64,
    ) {
        let revs = self.revisions();
        let concept_changed = match prev {
            Some(p) => existed && p.concept_id != fact.concept_id,
            None => false,
        };
        if let Some(p) = prev {
            if existed && values_equal(&Some(p.value.clone()), &Some(fact.value.clone())) && !concept_changed {
                return;
            }
        }
        let mut data = clone_any_map(meta.data.as_ref()).unwrap_or_default();
        data.insert("conceptId".to_string(), serde_json::json!(fact.concept_id));
        data.insert("source".to_string(), serde_json::json!(fact.source));
        data.insert("confidence".to_string(), serde_json::json!(fact.confidence));
        if !ttl.is_zero() {
            data.insert("ttlMs".to_string(), serde_json::json!(ttl.as_millis() as i64));
        }
        if action_seq > 0 {
            data.insert("actionSeq".to_string(), serde_json::json!(action_seq));
        }
        let mut m2 = meta.clone();
        if m2.cause.is_empty() {
            m2.cause = fact.source.clone();
        }
        if m2.source.is_empty() {
            m2.source = fact.source.clone();
        }
        if m2.confidence == 0.0 {
            m2.confidence = fact.confidence;
        }
        if !existed {
            m2.data = Some(data);
            revs.record(m2.to_revision(REV_SCOPE_FACT, &fact.key, REV_CREATED, vec![Change::new("value", None, Some(fact.value.clone()))]));
            return;
        }
        let prev = prev.as_ref().expect("existed implies a previous fact");
        data.insert("previousSource".to_string(), serde_json::json!(prev.source));
        data.insert("previousConfidence".to_string(), serde_json::json!(prev.confidence));
        m2.data = Some(data);
        let mut changes = Vec::new();
        if !values_equal(&Some(prev.value.clone()), &Some(fact.value.clone())) {
            changes.push(Change::new("value", Some(prev.value.clone()), Some(fact.value.clone())));
        }
        if concept_changed {
            changes.push(Change::new("conceptId", Some(serde_json::json!(prev.concept_id)), Some(serde_json::json!(fact.concept_id))));
        }
        revs.record(m2.to_revision(REV_SCOPE_FACT, &fact.key, REV_VALUE, changes));
    }

    /// Versions a tracked entity when it appears, moves, resizes or
    /// disappears. Rapid moves are coalesced into one revision.
    fn record_entity_revision(&self, ent: &TrackedConcept, at: DateTime<Utc>, kind: &str, changes: Vec<Change>, coalesce: Option<Duration>) {
        if changes.is_empty() {
            return;
        }
        let revs = self.revisions();
        let mut data = HashMap::new();
        data.insert("conceptId".to_string(), serde_json::json!(ent.concept_id));
        data.insert("name".to_string(), serde_json::json!(ent.concept_name));
        let rev = Revision {
            scope: REV_SCOPE_ENTITY.into(),
            entity: ent.id.clone(),
            kind: kind.to_string(),
            at,
            cause: "observation".into(),
            source: "screen".into(),
            confidence: 0.9,
            changes,
            data: Some(data),
            ..Default::default()
        };
        match coalesce {
            Some(w) if !w.is_zero() => {
                revs.record_coalesced(rev, w);
            }
            _ => {
                revs.record(rev);
            }
        }
    }

    /// Returns a non-expired fact from working memory.
    pub fn get_fact(&self, key: &str) -> Option<MemoryFact> {
        if key.is_empty() {
            return None;
        }
        let inner = self.lock();
        let f = inner.facts.get(key)?;
        if !f.is_durable() && Utc::now() > f.expires_at {
            return None;
        }
        Some(f.clone())
    }

    /// Returns currently present tracked entities matching conceptID (or IsA).
    pub fn present(&self, concept_id: &str, g: &Graph) -> Vec<TrackedConcept> {
        let inner = self.lock();
        let mut out: Vec<TrackedConcept> = Vec::new();
        for ent in inner.entities.values() {
            if ent.state != "present" {
                continue;
            }
            if ent.concept_id == concept_id || g.is_a(&ent.concept_id, concept_id) {
                out.push(ent.clone());
            }
        }
        out.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
        out
    }

    /// Returns the most recently seen tracked entity for conceptID.
    pub fn remembered(&self, concept_id: &str, g: &Graph) -> Option<TrackedConcept> {
        let inner = self.lock();
        let mut best: Option<TrackedConcept> = None;
        for ent in inner.entities.values() {
            if ent.concept_id != concept_id && !g.is_a(&ent.concept_id, concept_id) {
                continue;
            }
            let better = match &best {
                None => true,
                Some(b) => {
                    (ent.state == "present" && b.state != "present")
                        || (ent.state == b.state && ent.last_seen > b.last_seen)
                }
            };
            if better {
                best = Some(ent.clone());
            }
        }
        best
    }

    /// Returns a compact copy of working memory for API/UI inspection.
    pub fn snapshot(&self) -> MemoryView {
        let inner = self.lock();
        let now = Utc::now();
        let mut ents: Vec<TrackedConcept> = inner.entities.values().cloned().collect();
        ents.sort_by(|a, b| {
            let ap = a.state == "present";
            let bp = b.state == "present";
            if ap != bp {
                return if ap { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater };
            }
            b.last_seen.cmp(&a.last_seen)
        });
        if ents.len() > 32 {
            ents.truncate(32);
        }
        let mut facts: Vec<MemoryFact> = inner
            .facts
            .values()
            .filter(|f| f.is_durable() || now <= f.expires_at)
            .cloned()
            .collect();
        facts.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        if facts.len() > 32 {
            facts.truncate(32);
        }
        let tl = inner.timeline.clone();
        let tl_copy = if tl.len() > 600 { tl[tl.len() - 600..].to_vec() } else { tl };

        let mut goals: Vec<Goal> = inner
            .goals
            .values()
            .filter(|g| is_zero_time(&g.expires_at) || now <= g.expires_at || g.kind == GOAL_LONG_TERM)
            .cloned()
            .collect();
        goals.sort_by(|a, b| {
            let ri = goal_rank(&a.status);
            let rj = goal_rank(&b.status);
            if ri != rj {
                return ri.cmp(&rj);
            }
            if a.importance != b.importance {
                return b.importance.total_cmp(&a.importance);
            }
            b.updated_at.cmp(&a.updated_at)
        });
        if goals.len() > 32 {
            goals.truncate(32);
        }
        let mut elems: Vec<SemanticElement> = inner
            .elements
            .values()
            .filter(|el| is_zero_time(&el.expires_at) || now <= el.expires_at)
            .cloned()
            .collect();
        elems.sort_by(|a, b| {
            if a.importance != b.importance {
                return b.importance.total_cmp(&a.importance);
            }
            b.last_seen.cmp(&a.last_seen)
        });
        if elems.len() > 32 {
            elems.truncate(32);
        }
        MemoryView { entities: ents, facts, timeline: tl_copy, goals, elements: elems }
    }
}

impl MemoryInner {
    /// Drops a fact and, when it was durable, schedules its stored copy for
    /// removal too.
    pub(crate) fn delete_fact(&mut self, key: &str) {
        if let Some(f) = self.facts.get(key) {
            if f.is_durable() {
                self.fact_removed.insert(key.to_string());
            }
        }
        self.facts.remove(key);
        self.fact_dirty.remove(key);
    }
}

/// Drain result of the durable facts changed since the last call.
#[derive(Clone, Debug, Default)]
pub struct DirtyFacts {
    pub upserts: Vec<MemoryFact>,
    pub removed: Vec<String>,
}

impl ConceptMemory {
    /// Returns the durable facts changed since the last call (to upsert, and
    /// to delete) and forgets them, so each is written once.
    pub fn drain_dirty(&self) -> DirtyFacts {
        let mut inner = self.lock();
        let mut out = DirtyFacts::default();
        let keys: Vec<String> = inner.fact_dirty.iter().cloned().collect();
        for key in keys {
            if let Some(f) = inner.facts.get(&key) {
                if f.is_durable() {
                    out.upserts.push(f.clone());
                }
            }
        }
        out.removed = inner.fact_removed.iter().cloned().collect();
        inner.fact_dirty.clear();
        inner.fact_removed.clear();
        out
    }

    /// Loads durable facts back into working memory after a restart or an
    /// environment change. The durable set is what the store holds, so it
    /// replaces the durable facts in memory wholesale; short-lived facts are
    /// left to expire on their own. Restored knowledge is history, not news:
    /// nothing is appended to the timeline.
    pub fn restore(&self, facts: &[MemoryFact]) {
        let mut inner = self.lock();
        let durable: Vec<String> = inner.facts.iter().filter(|(_, f)| f.is_durable()).map(|(k, _)| k.clone()).collect();
        for k in durable {
            inner.facts.remove(&k);
        }
        let now = Utc::now();
        for f in facts {
            if f.key.is_empty() || (!is_zero_time(&f.expires_at) && now > f.expires_at) {
                continue;
            }
            inner.facts.insert(f.key.clone(), f.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ident(concept_id: &str, rect: Rect) -> Arc<Instance> {
        Arc::new(Instance {
            concept_id: concept_id.to_string(),
            concept_name: "window".to_string(),
            rect,
            posterior: 0.95,
            identified: true,
            ..Default::default()
        })
    }

    #[test]
    fn tracked_entity_versioning() {
        let mem = ConceptMemory::new();
        let t0 = {
            use chrono::TimeZone;
            Utc.with_ymd_and_hms(2026, 7, 1, 14, 0, 0).unwrap()
        };
        let g = Graph::new();
        mem.sync_observation(t0, &[ident(C_WINDOW, Rect::new(100, 100, 400, 300))], &g);
        let entities = mem.snapshot().entities;
        assert_eq!(entities.len(), 1, "entities = {:?}", entities);
        // The timeline summary is the Go one: "%s appeared at (%d,%d %dx%d)".
        assert_eq!(mem.snapshot().timeline[0].summary, "window appeared at (100,100 300x200)");
        let id = entities[0].id.clone();
        let h = mem.revisions().list(REV_SCOPE_ENTITY, &id);
        assert_eq!(h.len(), 1, "entity history after appear = {:?}", h);
        assert_eq!(h[0].kind, REV_CREATED);

        // A move: new revision with the rect change.
        mem.sync_observation(
            t0 + chrono::Duration::milliseconds(100),
            &[ident(C_WINDOW, Rect::new(150, 120, 450, 320))],
            &g,
        );
        let h = mem.revisions().list(REV_SCOPE_ENTITY, &id);
        assert_eq!(h.len(), 2, "entity history after move = {:?}", h);
        assert_eq!(h[1].kind, REV_STATE);
        let ch = &h[1].changes[0];
        assert_eq!(ch.field, "rect");
        assert_eq!(ch.old, Some(serde_json::json!(Rect::new(100, 100, 400, 300))));
        assert_eq!(ch.new, Some(serde_json::json!(Rect::new(150, 120, 450, 320))));

        // Another move 100ms later coalesces into the same revision.
        mem.sync_observation(
            t0 + chrono::Duration::milliseconds(200),
            &[ident(C_WINDOW, Rect::new(180, 150, 480, 350))],
            &g,
        );
        let h = mem.revisions().list(REV_SCOPE_ENTITY, &id);
        assert_eq!(h.len(), 2, "rapid move should coalesce: {:?}", h);
        let st = mem.revisions().state_at(REV_SCOPE_ENTITY, &id, t0 + chrono::Duration::milliseconds(250)).expect("state after coalesced move");
        assert_eq!(st.get("rect"), Some(&serde_json::json!(Rect::new(180, 150, 480, 350))));

        // A move after the coalesce window is a new version.
        mem.sync_observation(
            t0 + chrono::Duration::seconds(2),
            &[ident(C_WINDOW, Rect::new(250, 180, 550, 380))],
            &g,
        );
        let h = mem.revisions().list(REV_SCOPE_ENTITY, &id);
        assert_eq!(h.len(), 3, "entity history after slow move = {:?}", h);

        // Disappearing changes the state to gone.
        mem.sync_observation(t0 + chrono::Duration::seconds(3), &[], &g);
        let h = mem.revisions().list(REV_SCOPE_ENTITY, &id);
        assert_eq!(h.len(), 4, "entity history after disappear = {:?}", h);
        let ch = &h[h.len() - 1].changes[0];
        assert_eq!((ch.field.as_str(), ch.old.clone(), ch.new.clone()), ("state", Some(serde_json::json!("present")), Some(serde_json::json!("gone"))));
    }

    #[test]
    fn working_memory_fact_versioning() {
        let mem = ConceptMemory::new();
        mem.set_fact_meta(
            "ui.theme",
            "theme",
            serde_json::json!("light"),
            0.9,
            "observation",
            Duration::ZERO,
            RevisionMeta {
                cause: "observed".into(),
                source: "screen".into(),
                reason: "settings window shows light theme".into(),
                ..Default::default()
            },
        );
        let h = mem.revisions().list(REV_SCOPE_FACT, "ui.theme");
        assert_eq!(h.len(), 1, "fact history after create = {:?}", h);
        assert_eq!(h[0].kind, REV_CREATED);
        assert_eq!(h[0].changes[0].new, Some(serde_json::json!("light")));
        assert_eq!(h[0].cause, "observed");

        mem.set_fact_meta(
            "ui.theme",
            "theme",
            serde_json::json!("dark"),
            0.9,
            "observation",
            Duration::ZERO,
            RevisionMeta { cause: "observed".into(), source: "screen".into(), reason: "settings window shows dark theme".into(), ..Default::default() },
        );
        let h = mem.revisions().list(REV_SCOPE_FACT, "ui.theme");
        assert_eq!(h.len(), 2, "fact history after change = {:?}", h);
        assert_eq!(h[1].kind, REV_VALUE);
        assert_eq!(h[1].changes[0].old, Some(serde_json::json!("light")));
        assert_eq!(h[1].changes[0].new, Some(serde_json::json!("dark")));

        // Same value again: no revision, no timeline event.
        let ev_before = mem.snapshot().timeline.len();
        mem.set_fact("ui.theme", "theme", serde_json::json!("dark"), 0.9, "observation", Duration::ZERO);
        assert_eq!(mem.revisions().list(REV_SCOPE_FACT, "ui.theme").len(), 2, "same fact value must not create a revision");
        assert_eq!(mem.snapshot().timeline.len(), ev_before, "same fact value added timeline events");
    }

    #[test]
    fn facts_restore_replaces_durable_set() {
        let mem = ConceptMemory::new();
        mem.set_fact("a", "", serde_json::json!(1), 0.9, "observe", Duration::ZERO);
        mem.set_fact("b", "", serde_json::json!("short"), 0.9, "observe", Duration::from_secs(60));
        let restored = vec![MemoryFact {
            key: "c".into(),
            value: serde_json::json!("restored"),
            confidence: 0.9,
            source: "observe".into(),
            updated_at: Utc::now(),
            expires_at: zero_time(),
            ..Default::default()
        }];
        mem.restore(&restored);
        assert!(mem.get_fact("a").is_none(), "durable facts are replaced wholesale");
        assert!(mem.get_fact("b").is_some(), "short-lived facts are kept");
        assert_eq!(mem.get_fact("c").map(|f| f.value), Some(serde_json::json!("restored")));
    }
}
