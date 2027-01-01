//! Port of `backend/internal/execution-engine/concept-space/v1/concept_revisions.go`.
//!
//! Concept mutations with revisions: attributes, core fields, edges and
//! structure are all versioned, so the evolution of a concept can be
//! traversed, compared and rolled back.

use crate::*;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

/// RevisionMeta says why a concept or working-memory element changed and how
/// sure the engine is. Cause is what kind of event changed it ("learned",
/// "observed", "action", "user", "llm", "reverted"); Source is where it came
/// from ("website", "screen", "command", "probe"); Reason is a short
/// explanation; Data is free-form metadata kept on the revision (a version
/// label, the expected elements, the observed page, …).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RevisionMeta {
    pub cause: String,
    pub source: String,
    pub reason: String,
    pub confidence: f64,
    pub anomaly: f64,
    pub data: Option<HashMap<String, serde_json::Value>>,
}

impl RevisionMeta {
    pub fn normalized(&self) -> RevisionMeta {
        let mut m = self.clone();
        if m.cause.is_empty() {
            m.cause = "learned".into();
        }
        if m.source.is_empty() {
            m.source = m.cause.clone();
        }
        if m.confidence == 0.0 {
            m.confidence = 0.8;
        }
        m.confidence = clamp01(m.confidence);
        m.anomaly = clamp01(m.anomaly);
        m
    }

    pub fn to_revision(&self, scope: &str, entity: &str, kind: &str, changes: Vec<Change>) -> Revision {
        let m = self.normalized();
        Revision {
            scope: scope.to_string(),
            entity: entity.to_string(),
            kind: kind.to_string(),
            cause: m.cause,
            source: m.source,
            reason: m.reason,
            confidence: m.confidence,
            anomaly: m.anomaly,
            changes,
            data: clone_any_map(m.data.as_ref()),
            ..Default::default()
        }
    }
}

impl Space {
    /// Returns the revision ledger of the space (concepts and working memory
    /// share it).
    pub fn revisions(&self) -> &Arc<RevisionLog> {
        &self.revisions
    }

    /// Returns the full history of one entity, oldest first. When the entity
    /// is not in memory yet, or older revisions were trimmed from the
    /// in-memory window, the complete history is loaded from the store and
    /// merged with any newer unflushed revisions.
    pub fn revisions_for(&self, scope: &str, entity: &str) -> Vec<Revision> {
        if self.revisions.count(scope, entity) > 0 && !self.revisions.trimmed(scope, entity) {
            return self.revisions.list(scope, entity);
        }
        let mem = self.revisions.list(scope, entity);
        if let Some(store) = self.store() {
            if let Ok(stored) = store.load_revisions(scope, entity, 0) {
                if !stored.is_empty() {
                    if mem.is_empty() {
                        self.revisions.restore(&stored);
                        return stored;
                    }
                    let mut by_ver: HashMap<i64, Revision> = HashMap::with_capacity(stored.len() + mem.len());
                    for r in stored {
                        by_ver.insert(r.version, r);
                    }
                    for r in mem {
                        by_ver.insert(r.version, r);
                    }
                    let mut out: Vec<Revision> = by_ver.into_values().collect();
                    out.sort_by_key(|r| r.version);
                    return out;
                }
            }
        }
        mem
    }

    /// Returns every recorded revision of a concept (its attributes and its
    /// outgoing structure), oldest first.
    pub fn concept_history(&self, concept_id: &str) -> Vec<Revision> {
        self.revisions_for(REV_SCOPE_CONCEPT, concept_id)
    }

    /// Returns every recorded revision of a working-memory fact.
    pub fn fact_history(&self, key: &str) -> Vec<Revision> {
        self.revisions_for(REV_SCOPE_FACT, key)
    }

    /// Returns the latest revision of an entity at or before `t`.
    pub fn revision_at(&self, scope: &str, entity: &str, t: DateTime<Utc>) -> Option<Revision> {
        if self.revisions.count(scope, entity) == 0 && self.store().is_some() {
            let _ = self.revisions_for(scope, entity);
        }
        // When older revisions were trimmed from memory, the newest in-memory
        // revision at or before t may not be the true one: ask the store.
        if self.revisions.trimmed(scope, entity) {
            let stored = self.stored_revisions(scope, entity);
            if !stored.is_empty() {
                for r in stored.iter().rev() {
                    if r.at <= t {
                        return Some(r.clone());
                    }
                }
                return None;
            }
        }
        if let Some(rev) = self.revisions.at(scope, entity, t) {
            return Some(rev);
        }
        let stored = self.stored_revisions(scope, entity);
        for r in stored.iter().rev() {
            if r.at <= t {
                return Some(r.clone());
            }
        }
        None
    }

    /// Returns a specific version of an entity.
    pub fn revision_version(&self, scope: &str, entity: &str, version: i64) -> Option<Revision> {
        if self.revisions.count(scope, entity) == 0 && self.store().is_some() {
            let _ = self.revisions_for(scope, entity);
        }
        if let Some(rev) = self.revisions.at_version(scope, entity, version) {
            return Some(rev);
        }
        for r in self.stored_revisions(scope, entity) {
            if r.version == version {
                return Some(r);
            }
        }
        None
    }

    /// Loads one entity's full persisted history (oldest first).
    fn stored_revisions(&self, scope: &str, entity: &str) -> Vec<Revision> {
        match self.store() {
            Some(store) => store.load_revisions(scope, entity, 0).unwrap_or_default(),
            None => Vec::new(),
        }
    }

    /// Reconstructs the state of an entity at time `t`. For a concept it is
    /// the flat map of its core fields, attributes (as "attributes.<key>") and
    /// outgoing edges (as "edges.<edge id>"). The zero time returns the
    /// current state.
    pub fn revision_state_at(&self, scope: &str, entity: &str, t: DateTime<Utc>) -> Option<HashMap<String, serde_json::Value>> {
        if scope == REV_SCOPE_CONCEPT {
            return self.concept_state_at(entity, t);
        }
        if is_zero_time(&t) {
            if self.revisions.trimmed(scope, entity) {
                let stored = self.stored_revisions(scope, entity);
                if let Some(last) = stored.last() {
                    if let Some(st) = state_at_from_revisions(&stored, last.version, zero_time()) {
                        return Some(st);
                    }
                }
            }
            let rev = match self.revisions.latest(scope, entity) {
                Some(r) => r,
                None => return None,
            };
            if let Some(st) = self.revisions.state_at_version(scope, entity, rev.version) {
                return Some(st);
            }
            let stored = self.stored_revisions(scope, entity);
            if !stored.is_empty() {
                if let Some(st) = state_at_from_revisions(&stored, rev.version, zero_time()) {
                    return Some(st);
                }
            }
            return None;
        }
        if let Some(st) = self.revisions.state_at(scope, entity, t) {
            return Some(st);
        }
        let stored = self.stored_revisions(scope, entity);
        if !stored.is_empty() {
            if let Some(st) = state_at_from_revisions(&stored, 0, t) {
                return Some(st);
            }
        }
        None
    }

    /// Records the concept's current full state as its baseline revision when
    /// it has no history yet. Skip the snapshot work when a baseline already
    /// exists: the concept graph has hubs with many edges and the common path
    /// (changing one attribute) must stay cheap.
    pub(crate) fn ensure_concept_baseline_locked(&self, st: &SpaceState, c: &Concept) {
        if self.revisions.count(REV_SCOPE_CONCEPT, &c.id) > 0 {
            return;
        }
        let snap = self.concept_snapshot_locked(st, c);
        self.revisions.ensure_snapshot(REV_SCOPE_CONCEPT, &c.id, &snap, REV_BASELINE);
    }

    /// Reconstructs a concept's state at time `t`: its core fields, attributes
    /// (keys "attributes.<name>") and outgoing edges (keys "edges.<edge id>").
    /// The zero time returns the current state.
    pub fn concept_state_at(&self, concept_id: &str, t: DateTime<Utc>) -> Option<HashMap<String, serde_json::Value>> {
        if !is_zero_time(&t) {
            if self.revisions.count(REV_SCOPE_CONCEPT, concept_id) == 0 && self.store().is_some() {
                let _ = self.revisions_for(REV_SCOPE_CONCEPT, concept_id);
            }
            if self.revisions.trimmed(REV_SCOPE_CONCEPT, concept_id) {
                let stored = self.stored_revisions(REV_SCOPE_CONCEPT, concept_id);
                if !stored.is_empty() {
                    if let Some(st) = state_at_from_revisions(&stored, 0, t) {
                        return Some(st);
                    }
                }
            }
            if let Some(st) = self.revisions.state_at(REV_SCOPE_CONCEPT, concept_id, t) {
                return Some(st);
            }
            let stored = self.stored_revisions(REV_SCOPE_CONCEPT, concept_id);
            if !stored.is_empty() {
                if let Some(st) = state_at_from_revisions(&stored, 0, t) {
                    return Some(st);
                }
            }
        }
        let g = self.graph();
        let c = g.get(concept_id)?;
        let st = self.lock_state();
        Some(self.concept_snapshot_locked(&st, &c))
    }

    /// Reconstructs a concept's state at one of its versions.
    pub fn concept_state_at_version(&self, concept_id: &str, version: i64) -> Option<HashMap<String, serde_json::Value>> {
        if self.revisions.count(REV_SCOPE_CONCEPT, concept_id) == 0 && self.store().is_some() {
            let _ = self.revisions_for(REV_SCOPE_CONCEPT, concept_id);
        }
        if let Some(st) = self.revisions.state_at_version(REV_SCOPE_CONCEPT, concept_id, version) {
            return Some(st);
        }
        let stored = self.stored_revisions(REV_SCOPE_CONCEPT, concept_id);
        if !stored.is_empty() {
            if let Some(st) = state_at_from_revisions(&stored, version, zero_time()) {
                return Some(st);
            }
        }
        None
    }

    /// Returns the value of a concept attribute at time `t`, using the
    /// revision history (falling back to the current value when the attribute
    /// never changed).
    pub fn concept_attribute_at(&self, concept_id: &str, key: &str, t: DateTime<Utc>) -> Option<serde_json::Value> {
        let st = self.concept_state_at(concept_id, t)?;
        st.get(&format!("attributes.{}", key)).cloned()
    }

    /// Returns the field-level difference between two versions of an entity.
    pub fn diff_revisions(&self, scope: &str, entity: &str, v1: i64, v2: i64) -> Vec<Change> {
        if self.revisions.count(scope, entity) == 0 && self.store().is_some() {
            let _ = self.revisions_for(scope, entity);
        }
        let d = self.revisions.diff_versions(scope, entity, v1, v2);
        if !d.is_empty() {
            return d;
        }
        let stored = self.stored_revisions(scope, entity);
        if !stored.is_empty() {
            let a = state_at_from_revisions(&stored, v1, zero_time());
            let b = state_at_from_revisions(&stored, v2, zero_time());
            if let (Some(a), Some(b)) = (a, b) {
                return diff_states(&a, &b);
            }
        }
        Vec::new()
    }

    /// Returns the value of a working-memory fact at time `t`.
    pub fn fact_value_at(&self, key: &str, t: DateTime<Utc>) -> Option<serde_json::Value> {
        if self.revisions.count(REV_SCOPE_FACT, key) == 0 && self.store().is_some() {
            let _ = self.revisions_for(REV_SCOPE_FACT, key);
        }
        let mut st: Option<HashMap<String, serde_json::Value>> = None;
        if self.revisions.trimmed(REV_SCOPE_FACT, key) {
            let stored = self.stored_revisions(REV_SCOPE_FACT, key);
            if let Some(last) = stored.last() {
                st = if is_zero_time(&t) {
                    state_at_from_revisions(&stored, last.version, zero_time())
                } else {
                    state_at_from_revisions(&stored, 0, t)
                };
            }
        }
        if st.is_none() {
            if is_zero_time(&t) {
                let rev = self.revisions.latest(REV_SCOPE_FACT, key)?;
                st = self.revisions.state_at_version(REV_SCOPE_FACT, key, rev.version);
            } else {
                st = self.revisions.state_at(REV_SCOPE_FACT, key, t);
            }
        }
        if st.is_none() {
            let stored = self.stored_revisions(REV_SCOPE_FACT, key);
            if !stored.is_empty() {
                if let Some(st) = state_at_from_revisions(&stored, 0, t) {
                    return st.get("value").cloned();
                }
            }
            return None;
        }
        st.and_then(|st| st.get("value").cloned())
    }

    /// Returns the newest revisions across all entities at or after `since`
    /// (zero = all), oldest first, up to `limit`. Persisted history is merged
    /// in when the in-memory window does not reach far enough.
    pub fn recent_revisions(&self, since: DateTime<Utc>, limit: i32) -> Vec<Revision> {
        let limit = if limit <= 0 { 50 } else { limit as usize };
        let mut revs = self.revisions.recent(since, 0);
        if revs.len() < limit {
            if let Some(store) = self.store() {
                if let Ok(stored) = store.load_recent_revisions(since, limit as i32) {
                    if !stored.is_empty() {
                        let mut seen: std::collections::HashSet<String> =
                            revs.iter().map(revision_key).collect();
                        for r in stored {
                            if seen.insert(revision_key(&r)) {
                                revs.push(r);
                            }
                        }
                    }
                }
            }
        }
        revs.sort_by_key(|r| r.seq);
        if revs.len() > limit {
            let n = revs.len();
            revs = revs.split_off(n - limit);
        }
        revs
    }

    /// Filters revisions. A query naming both a scope and an entity searches
    /// that entity's full history (loading it from the store if needed); a
    /// broader query searches the recent window plus persisted recent history.
    pub fn search_revisions(&self, q: &RevisionQuery) -> Vec<Revision> {
        if !q.scope.is_empty() && !q.entity.is_empty() {
            if self.revisions.count(&q.scope, &q.entity) == 0 && self.store().is_some() {
                let _ = self.revisions_for(&q.scope, &q.entity);
            }
            if self.revisions.trimmed(&q.scope, &q.entity) {
                // Older revisions are in the store: filter the complete history.
                return filter_revisions(&self.revisions_for(&q.scope, &q.entity), q);
            }
            return self.revisions.search(q);
        }
        if q.scope.is_empty() && !q.entity.is_empty() && self.store().is_some() {
            // An entity query without a scope: make sure each scope's history
            // for this entity has been loaded from the store.
            for sc in [REV_SCOPE_CONCEPT, REV_SCOPE_FACT, REV_SCOPE_ENTITY, REV_SCOPE_ELEMENT, REV_SCOPE_ENV] {
                if self.revisions.count(sc, &q.entity) == 0 {
                    let _ = self.revisions_for(sc, &q.entity);
                }
            }
        }
        let mut revs = self.revisions.search(q);
        if (q.limit <= 0 || revs.len() < q.limit as usize) && self.store().is_some() {
            // Merge persisted revisions (older than the in-memory window) that
            // match the query.
            if let Some(store) = self.store() {
                if let Ok(stored) = store.load_recent_revisions(q.since, 512) {
                    if !stored.is_empty() {
                        let mut seen: std::collections::HashSet<String> = revs.iter().map(revision_key).collect();
                        for r in stored {
                            if seen.contains(&revision_key(&r)) {
                                continue;
                            }
                            if revision_matches_query(&r, q) {
                                seen.insert(revision_key(&r));
                                revs.push(r);
                            }
                        }
                        revs.sort_by_key(|r| r.seq);
                        if q.desc {
                            revs.reverse();
                        }
                        if q.limit > 0 && revs.len() > q.limit as usize {
                            if q.desc {
                                revs.truncate(q.limit as usize);
                            } else {
                                let n = revs.len();
                                revs = revs.split_off(n - q.limit as usize);
                            }
                        }
                    }
                }
            }
        }
        revs
    }

    /// Returns the revisions whose anomaly (surprise) score is at least
    /// `min_score`, newest first.
    pub fn anomalies(&self, since: DateTime<Utc>, min_score: f64, limit: i32) -> Vec<Revision> {
        let limit = if limit <= 0 { 20 } else { limit };
        self.search_revisions(&RevisionQuery {
            since,
            min_anomaly: min_score,
            desc: true,
            limit,
            ..Default::default()
        })
    }

    /// Summarizes what changed in the space since `t`, newest first: the
    /// revisions themselves plus a one-line description each.
    pub fn changes_since(&self, t: DateTime<Utc>, limit: i32) -> Vec<Revision> {
        self.recent_revisions(t, limit)
    }
}

fn revision_key(r: &Revision) -> String {
    format!("{}\u{0}{}\u{0}{}", r.scope, r.entity, r.version)
}

/// Applies a query to a list of revisions (oldest first).
fn filter_revisions(revs: &[Revision], q: &RevisionQuery) -> Vec<Revision> {
    let mut out: Vec<Revision> = revs.iter().filter(|r| revision_matches_query(r, q)).cloned().collect();
    out.sort_by_key(|r| r.seq);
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

/// Reports whether a revision satisfies a query.
pub fn revision_matches_query(r: &Revision, q: &RevisionQuery) -> bool {
    if !q.scope.is_empty() && r.scope != q.scope {
        return false;
    }
    if !q.entity.is_empty() && r.entity != q.entity {
        return false;
    }
    if !q.entity_prefix.is_empty() && !r.entity.starts_with(&q.entity_prefix) {
        return false;
    }
    if !q.kind.is_empty() && r.kind != q.kind {
        return false;
    }
    if !q.cause.is_empty() && r.cause != q.cause {
        return false;
    }
    if !q.source.is_empty() && r.source != q.source {
        return false;
    }
    if !is_zero_time(&q.since) && r.at < q.since {
        return false;
    }
    if !is_zero_time(&q.until) && r.at > q.until {
        return false;
    }
    if q.min_anomaly > 0.0 && r.anomaly < q.min_anomaly {
        return false;
    }
    let c = q.contains.trim().to_lowercase();
    if !c.is_empty() && !revision_contains(r, &c) {
        return false;
    }
    true
}

/// Replays revisions in version order up to the version (version > 0) or to
/// time `t` (version == 0), returning the reconstructed state.
fn state_at_from_revisions(revs: &[Revision], version: i64, t: DateTime<Utc>) -> Option<HashMap<String, serde_json::Value>> {
    let mut state: HashMap<String, serde_json::Value> = HashMap::new();
    let mut found = false;
    for r in revs {
        if version > 0 {
            if r.version > version {
                break;
            }
        } else if !is_zero_time(&t) && r.at > t {
            continue;
        }
        found = true;
        if let Some(snap) = &r.snapshot {
            state = snap.clone();
        }
        for c in &r.changes {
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
    if found { Some(state) } else { None }
}

// ---- Concept mutations with revisions --------------------------------------

impl Space {
    /// Inserts a new concept (or replaces an existing one) and records the
    /// creation / change as a revision. It is the versioned counterpart of
    /// [`Graph::add_concept`] for runtime knowledge (the LLM path uses it).
    pub fn add_concept(&self, c: Concept, meta: &RevisionMeta) -> (Option<Arc<Concept>>, Option<Revision>) {
        if c.id.is_empty() {
            return (None, None);
        }
        let st = self.lock_state();
        let g = self.graph();
        let old = g.get(&c.id);
        let existed = old.is_some();
        let before = old.as_ref().map(|old| self.concept_snapshot_locked(&st, old));
        let id = c.id.clone();
        let added = g.add_concept(c);
        let after = self.concept_snapshot_locked(&st, &added);
        if !existed {
            let r = meta.normalized();
            let rev = self.revisions.record(Revision {
                scope: REV_SCOPE_CONCEPT.into(),
                entity: added.id.clone(),
                kind: REV_CREATED.into(),
                cause: r.cause,
                source: r.source,
                reason: r.reason,
                confidence: r.confidence,
                snapshot: Some(after),
                data: clone_any_map(r.data.as_ref()),
                ..Default::default()
            });
            return (Some(added), rev);
        }
        let before = before.unwrap_or_default();
        let changes = diff_states(&before, &after);
        if changes.is_empty() {
            return (Some(added), None);
        }
        if self.revisions.count(REV_SCOPE_CONCEPT, &id) == 0 {
            self.revisions.ensure_snapshot(REV_SCOPE_CONCEPT, &id, &before, REV_BASELINE);
        }
        let rev = self.revisions.record(meta.to_revision(REV_SCOPE_CONCEPT, &id, REV_UPDATED, changes));
        (Some(added), rev)
    }

    /// Sets (or, with value None, removes) an attribute of a concept and
    /// records a revision with the old and new value. The concept is updated
    /// immediately, so the engine reasons with the new knowledge at once.
    pub fn set_concept_attribute(
        &self,
        concept_id: &str,
        key: &str,
        value: Option<serde_json::Value>,
        meta: &RevisionMeta,
    ) -> anyhow::Result<Option<Revision>> {
        if key.is_empty() {
            anyhow::bail!("empty attribute key");
        }
        let st = self.lock_state();
        let g = self.graph();
        let c = g.get(concept_id).ok_or_else(|| anyhow::anyhow!("concept {:?} not found", concept_id))?;
        let old = c.attributes.get(key).cloned();
        let existed = old.is_some();
        let value = match &value {
            None => None,
            Some(v) if v.is_null() => None,
            Some(v) => Some(v.clone()),
        };
        if let (Some(old_v), Some(_)) = (&old, &value) {
            if values_equal(&Some(old_v.clone()), &value) {
                return Ok(None);
            }
        }
        if !existed && value.is_none() {
            return Ok(None);
        }
        self.ensure_concept_baseline_locked(&st, &c);
        let changes = vec![Change::new(&format!("attributes.{}", key), old.clone(), value.clone())];
        g.update_concept(concept_id, |c| match &value {
            None => {
                c.attributes.remove(key);
            }
            Some(v) => {
                c.attributes.insert(key.to_string(), v.clone());
            }
        });
        Ok(self.revisions.record(meta.to_revision(REV_SCOPE_CONCEPT, concept_id, REV_ATTRIBUTE, changes)))
    }

    /// Changes one core field of a concept ("name", "description", "kind",
    /// "prior", "falsePositive", "aliases", "probers", "salient", "taskable",
    /// "passive", "hidden") and records the change.
    pub fn set_concept_field(
        &self,
        concept_id: &str,
        field: &str,
        value: serde_json::Value,
        meta: &RevisionMeta,
    ) -> anyhow::Result<Option<Revision>> {
        let st = self.lock_state();
        let g = self.graph();
        let c = g.get(concept_id).ok_or_else(|| anyhow::anyhow!("concept {:?} not found", concept_id))?;
        let old: serde_json::Value;
        // Validate the value's type first, then mutate the concept.
        match field {
            "name" | "description" | "kind" => {
                let v = value.as_str().ok_or_else(|| anyhow::anyhow!("{} must be a string", field))?;
                old = match field {
                    "name" => serde_json::json!(c.name),
                    "description" => serde_json::json!(c.description),
                    _ => serde_json::json!(c.kind),
                };
                if values_equal(&Some(old.clone()), &Some(value.clone())) {
                    return Ok(None);
                }
                self.ensure_concept_baseline_locked(&st, &c);
                g.update_concept(concept_id, |c| match field {
                    "name" => c.name = v.to_string(),
                    "description" => c.description = v.to_string(),
                    _ => c.kind = v.to_string(),
                });
            }
            "prior" | "falsePositive" => {
                let v = to_float(&value).ok_or_else(|| anyhow::anyhow!("{} must be a number", field))?;
                old = if field == "prior" { serde_json::json!(c.prior) } else { serde_json::json!(c.false_positive) };
                if values_equal(&Some(old.clone()), &Some(value.clone())) {
                    return Ok(None);
                }
                self.ensure_concept_baseline_locked(&st, &c);
                g.update_concept(concept_id, |c| {
                    if field == "prior" {
                        c.prior = v;
                    } else {
                        c.false_positive = v;
                    }
                });
            }
            "aliases" | "probers" => {
                let v = to_strings(&value).ok_or_else(|| anyhow::anyhow!("{} must be a list of strings", field))?;
                old = if field == "aliases" { serde_json::json!(c.aliases) } else { serde_json::json!(c.probers) };
                if values_equal(&Some(old.clone()), &Some(value.clone())) {
                    return Ok(None);
                }
                self.ensure_concept_baseline_locked(&st, &c);
                g.update_concept(concept_id, |c| {
                    if field == "aliases" {
                        c.aliases = v.clone();
                    } else {
                        c.probers = v.clone();
                    }
                });
            }
            "salient" | "taskable" | "passive" | "hidden" => {
                let v = value.as_bool().ok_or_else(|| anyhow::anyhow!("{} must be a bool", field))?;
                old = match field {
                    "salient" => serde_json::json!(c.salient),
                    "taskable" => serde_json::json!(c.taskable),
                    "passive" => serde_json::json!(c.passive),
                    _ => serde_json::json!(c.hidden),
                };
                if values_equal(&Some(old.clone()), &Some(value.clone())) {
                    return Ok(None);
                }
                self.ensure_concept_baseline_locked(&st, &c);
                g.update_concept(concept_id, |c| match field {
                    "salient" => c.salient = v,
                    "taskable" => c.taskable = v,
                    "passive" => c.passive = v,
                    _ => c.hidden = v,
                });
            }
            _ => anyhow::bail!("unknown concept field {:?}", field),
        }
        let changes = vec![Change::new(field, Some(old), Some(value))];
        Ok(self.revisions.record(meta.to_revision(REV_SCOPE_CONCEPT, concept_id, REV_ATTRIBUTE, changes)))
    }

    /// Changes the probability of an edge and records a new revision of the
    /// source concept, with the reason/source metadata. The edge state stored
    /// in the change is the effective probability (including learned
    /// outcomes).
    pub fn set_edge_probability(&self, edge_id: &str, p: f64, meta: &RevisionMeta) -> anyhow::Result<Option<Revision>> {
        let st = self.lock_state();
        let g = self.graph();
        let e = g.edge_by_id(edge_id).ok_or_else(|| anyhow::anyhow!("edge {:?} not found", edge_id))?;
        let old_p = self.edge_prob_locked(&st, &e);
        let new_p = clamp01(p);
        if (old_p - new_p).abs() < 1e-6 {
            return Ok(None);
        }
        if let Some(from) = g.get(&e.from) {
            self.ensure_concept_baseline_locked(&st, &from);
        }
        let old_state = edge_state_value(&e, old_p);
        g.update_edge(&e.id, |e| e.p = new_p);
        let mut e2 = (*e).clone();
        e2.p = new_p;
        let new_eff = self.edge_prob_locked(&st, &e2);
        let new_state = edge_state_value(&e2, new_eff);
        let changes = vec![Change::new(&format!("edges.{}", e.id), Some(serde_json::json!(old_state)), Some(serde_json::json!(new_state)))];
        Ok(self.revisions.record(meta.to_revision(REV_SCOPE_CONCEPT, &e.from, REV_PROBABILITY, changes)))
    }

    /// Adds a relation to the graph, recording it as a structural revision of
    /// the source concept. An edge that already exists is returned unchanged
    /// (with a None revision).
    pub fn add_edge(
        &self,
        from: &str,
        to: &str,
        relation: &str,
        p: f64,
        edge_meta: HashMap<String, serde_json::Value>,
        meta: &RevisionMeta,
    ) -> anyhow::Result<(Arc<Edge>, Option<Revision>)> {
        let st = self.lock_state();
        let g = self.graph();
        let from_c = g.get(from).ok_or_else(|| anyhow::anyhow!("concept {:?} not found", from))?;
        let id = edge_id_for(from, to, relation, &edge_meta);
        if let Some(existing) = g.edge_by_id(&id) {
            return Ok((existing, None));
        }
        self.ensure_concept_baseline_locked(&st, &from_c);
        let e = g.add_edge(from, to, relation, p, edge_meta);
        let eff = self.edge_prob_locked(&st, &e);
        let changes = vec![Change::new(&format!("edges.{}", e.id), None, Some(serde_json::json!(edge_state_value(&e, eff))))];
        let rev = self.revisions.record(meta.to_revision(REV_SCOPE_CONCEPT, from, REV_STRUCTURAL, changes));
        Ok((e, rev))
    }

    /// Removes the edges from→to of a relation (all scope variants) and
    /// records their removal as a structural revision of the source concept.
    pub fn remove_edge(&self, from: &str, to: &str, relation: &str, meta: &RevisionMeta) -> anyhow::Result<(usize, Option<Revision>)> {
        let st = self.lock_state();
        let g = self.graph();
        let from_c = g.get(from).ok_or_else(|| anyhow::anyhow!("concept {:?} not found", from))?;
        let removed: Vec<Arc<Edge>> = g.out(from, "").into_iter().filter(|e| e.to == to && e.relation == relation).collect();
        if removed.is_empty() {
            return Ok((0, None));
        }
        self.ensure_concept_baseline_locked(&st, &from_c);
        let mut changes: Vec<Change> = Vec::with_capacity(removed.len());
        for e in &removed {
            let eff = self.edge_prob_locked(&st, e);
            changes.push(Change::new(&format!("edges.{}", e.id), Some(serde_json::json!(edge_state_value(e, eff))), None));
        }
        g.remove_edge(from, to, relation);
        let rev = self.revisions.record(meta.to_revision(REV_SCOPE_CONCEPT, from, REV_STRUCTURAL, changes));
        Ok((removed.len(), rev))
    }

    /// Records a version of a concept that contradicts what was expected: the
    /// observed structure lacks parts with expected probability. A structure
    /// that matches expectations records nothing.
    pub fn learn_concept_structure(&self, concept_id: &str, observed: &[String], meta: &RevisionMeta) -> anyhow::Result<Option<Revision>> {
        if observed.is_empty() {
            return Ok(None);
        }
        let st = self.lock_state();
        let g = self.graph();
        let c = g.get(concept_id).ok_or_else(|| anyhow::anyhow!("concept {:?} not found", concept_id))?;
        let seen: std::collections::HashSet<&str> = observed.iter().map(|s| s.as_str()).collect();
        let expected_rel = |rel: &str| rel == REL_HAS_PART || rel == REL_REQUIRES || rel == REL_IS_A;
        struct Expected {
            edge: Arc<Edge>,
            p: f64,
        }
        let mut missing: Vec<Expected> = Vec::new();
        for e in g.out(concept_id, "") {
            if !expected_rel(&e.relation) || !g.applies(&e) {
                continue;
            }
            let p = self.edge_prob_locked(&st, &e);
            if p < 0.5 || seen.contains(e.to.as_str()) {
                continue;
            }
            missing.push(Expected { edge: e, p });
        }
        if missing.is_empty() {
            return Ok(None);
        }
        // The baseline must hold the state before this structural change.
        self.ensure_concept_baseline_locked(&st, &c);
        let mut changes: Vec<Change> = Vec::with_capacity(missing.len());
        let mut missing_ids: Vec<String> = Vec::with_capacity(missing.len());
        let mut expected_p: HashMap<String, serde_json::Value> = HashMap::with_capacity(missing.len());
        let mut anomaly = 0.0f64;
        for m in &missing {
            let old_state = edge_state_value(&m.edge, m.p);
            // A new version that lacks an expected part: its probability drops
            // sharply (the part is still possible in other versions, so not
            // zero).
            let new_p = round_to(clamp(m.p * 0.35, 0.05, 0.95), 3);
            g.update_edge(&m.edge.id, |e| e.p = new_p);
            let mut e2 = (*m.edge).clone();
            e2.p = new_p;
            let new_state = edge_state_value(&e2, new_p);
            changes.push(Change::new(&format!("edges.{}", m.edge.id), Some(serde_json::json!(old_state)), Some(serde_json::json!(new_state))));
            missing_ids.push(m.edge.to.clone());
            expected_p.insert(m.edge.to.clone(), serde_json::json!(m.p));
            anomaly = 1.0 - (1.0 - anomaly) * (1.0 - m.p);
        }
        let meta = meta.normalized();
        if meta.anomaly > anomaly {
            anomaly = meta.anomaly;
        }
        let mut data = clone_any_map(meta.data.as_ref()).unwrap_or_default();
        data.insert("observed".to_string(), serde_json::json!(observed));
        data.insert("missing".to_string(), serde_json::json!(missing_ids));
        data.insert("expectedProbabilities".to_string(), serde_json::Value::Object(expected_p.into_iter().collect()));
        if !data.contains_key("version") && !meta.reason.is_empty() {
            data.insert("note".to_string(), serde_json::json!(meta.reason));
        }
        let rev = Revision {
            scope: REV_SCOPE_CONCEPT.into(),
            entity: concept_id.to_string(),
            kind: REV_ANOMALY.into(),
            cause: meta.cause,
            source: meta.source,
            reason: meta.reason,
            confidence: meta.confidence,
            anomaly: clamp01(anomaly),
            changes,
            data: Some(data),
            ..Default::default()
        };
        Ok(self.revisions.record(rev))
    }

    /// Restores a concept's attributes and outgoing edges to the state it had
    /// at the given version. The revert is itself recorded as a new revision
    /// (kind "reverted"), so no history is lost: the engine can always go
    /// forward again or inspect what it rolled back.
    pub fn revert_concept(&self, concept_id: &str, version: i64, meta: &RevisionMeta) -> anyhow::Result<Option<Revision>> {
        let st = self.lock_state();
        let g = self.graph();
        if self.revisions.count(REV_SCOPE_CONCEPT, concept_id) == 0 {
            if let Some(store) = self.store() {
                if let Ok(revs) = store.load_revisions(REV_SCOPE_CONCEPT, concept_id, 0) {
                    if !revs.is_empty() {
                        self.revisions.restore(&revs);
                    }
                }
            }
        }
        let target = self
            .revisions
            .state_at_version(REV_SCOPE_CONCEPT, concept_id, version)
            .ok_or_else(|| anyhow::anyhow!("concept {:?} has no version {}", concept_id, version))?;
        let c = g.get(concept_id).ok_or_else(|| anyhow::anyhow!("concept {:?} not found", concept_id))?;
        let before = self.concept_snapshot_locked(&st, &c);
        self.ensure_concept_baseline_locked(&st, &c);
        let mut updated = (*c).clone();
        apply_concept_state(g, &mut updated, &target);
        g.add_concept(updated.clone());
        // Re-read the stored concept (the graph applies defaults on add).
        let stored = g.get(concept_id).unwrap_or_else(|| Arc::new(updated));
        let after = self.concept_snapshot_locked(&st, &stored);
        let changes = diff_states(&before, &after);
        if changes.is_empty() {
            return Ok(None);
        }
        let m = meta.normalized();
        let mut data = clone_any_map(m.data.as_ref()).unwrap_or_default();
        data.insert("revertedToVersion".to_string(), serde_json::json!(version));
        let rev = Revision {
            scope: REV_SCOPE_CONCEPT.into(),
            entity: concept_id.to_string(),
            kind: REV_REVERTED.into(),
            cause: m.cause,
            source: m.source,
            reason: m.reason,
            confidence: m.confidence,
            anomaly: m.anomaly,
            changes,
            data: Some(data),
            ..Default::default()
        };
        Ok(self.revisions.record(rev))
    }

    /// Replays the persisted revisions of concepts onto the freshly seeded
    /// graph, so knowledge learned in an earlier run (attributes, probability
    /// changes, added/removed relations, concepts added by the LLM) is back
    /// after a restart while newly seeded relations from the code are kept.
    pub fn apply_concept_revisions_on_load(&self) {
        let _st = self.lock_state();
        let g = self.graph();
        for id in self.revisions.entities(REV_SCOPE_CONCEPT) {
            let revs = self.revisions.list(REV_SCOPE_CONCEPT, &id);
            if revs.is_empty() {
                continue;
            }
            match g.get(&id) {
                None => {
                    // A concept learned in an earlier run (not seeded by code):
                    // rebuild it from its replayed state.
                    let last = revs.last().expect("non-empty");
                    let state = match self.revisions.state_at_version(REV_SCOPE_CONCEPT, &id, last.version) {
                        Some(st) if !st.is_empty() => st,
                        _ => continue,
                    };
                    let added = g.add_concept(Concept { id: id.clone(), ..Default::default() });
                    let mut c = (*added).clone();
                    apply_concept_state(g, &mut c, &state);
                    g.add_concept(c);
                }
                Some(existing) => {
                    let mut c = (*existing).clone();
                    for r in &revs {
                        if r.kind == REV_BASELINE || (r.kind == REV_CREATED && r.version == 1) {
                            continue; // the freshly seeded concept already is the baseline
                        }
                        for ch in &r.changes {
                            apply_concept_change(g, &mut c, ch);
                        }
                    }
                    g.add_concept(c);
                }
            }
        }
    }
}

/// Applies a replayed concept state map (core fields, "attributes.*" and
/// "edges.*") back onto a concept and the graph.
fn apply_concept_state(g: &Graph, c: &mut Concept, state: &HashMap<String, serde_json::Value>) {
    if let Some(v) = state.get("name").and_then(|v| v.as_str()) {
        c.name = v.to_string();
    }
    if let Some(v) = state.get("description").and_then(|v| v.as_str()) {
        c.description = v.to_string();
    }
    if let Some(v) = state.get("kind").and_then(|v| v.as_str()) {
        c.kind = v.to_string();
    }
    if let Some(v) = state.get("prior").and_then(to_float) {
        c.prior = v;
    }
    if let Some(v) = state.get("falsePositive").and_then(to_float) {
        c.false_positive = v;
    }
    if let Some(v) = state.get("aliases").and_then(to_strings) {
        c.aliases = v;
    }
    if let Some(v) = state.get("probers").and_then(to_strings) {
        c.probers = v;
    }
    if let Some(v) = state.get("salient").and_then(|v| v.as_bool()) {
        c.salient = v;
    }
    if let Some(v) = state.get("taskable").and_then(|v| v.as_bool()) {
        c.taskable = v;
    }
    if let Some(v) = state.get("passive").and_then(|v| v.as_bool()) {
        c.passive = v;
    }
    if let Some(v) = state.get("hidden").and_then(|v| v.as_bool()) {
        c.hidden = v;
    }
    // Attributes: the target state lists them as "attributes.<key>".
    let mut attrs: HashMap<String, serde_json::Value> = HashMap::new();
    for (k, v) in state {
        if let Some(key) = k.strip_prefix("attributes.") {
            attrs.insert(key.to_string(), v.clone());
        }
    }
    c.attributes = attrs;
    // Outgoing edges: update existing ones, re-add ones that were removed and
    // drop ones added after the target version.
    let mut current: HashMap<String, Arc<Edge>> = HashMap::new();
    for e in g.out(&c.id, "") {
        current.insert(e.id.clone(), e);
    }
    for (key, raw) in state {
        let id = match key.strip_prefix("edges.") {
            Some(id) => id,
            None => continue,
        };
        let em = match raw.as_object() {
            Some(m) => m,
            None => continue,
        };
        let to = em.get("to").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let relation = em.get("relation").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let p = em.get("p").and_then(to_float).unwrap_or(0.0);
        let optional = em.get("optional").and_then(|v| v.as_bool()).unwrap_or(false);
        let meta: HashMap<String, serde_json::Value> = em
            .get("meta")
            .and_then(|v| v.as_object())
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();
        if current.contains_key(id) {
            g.update_edge(id, |e| {
                e.p = p;
                e.optional = optional;
                e.meta = meta.clone();
            });
            current.remove(id);
            continue;
        }
        let e = g.add_edge(&c.id, &to, &relation, p, meta);
        g.update_edge(&e.id, |e| e.optional = optional);
        current.remove(id);
    }
    for (_, e) in current {
        g.remove_edge_by_id(&e.id);
    }
}

/// Applies one recorded field change to a live concept (attributes, core
/// fields and outgoing edges).
fn apply_concept_change(g: &Graph, c: &mut Concept, ch: &Change) {
    match ch.field.as_str() {
        "name" => {
            if let Some(v) = ch.new.as_ref().and_then(|v| v.as_str()) {
                c.name = v.to_string();
            }
        }
        "description" => {
            if let Some(v) = ch.new.as_ref().and_then(|v| v.as_str()) {
                c.description = v.to_string();
            }
        }
        "kind" => {
            if let Some(v) = ch.new.as_ref().and_then(|v| v.as_str()) {
                c.kind = v.to_string();
            }
        }
        "prior" => {
            if let Some(v) = ch.new.as_ref().and_then(to_float) {
                c.prior = v;
            }
        }
        "falsePositive" => {
            if let Some(v) = ch.new.as_ref().and_then(to_float) {
                c.false_positive = v;
            }
        }
        "aliases" => {
            if let Some(v) = ch.new.as_ref().and_then(to_strings) {
                c.aliases = v;
            }
        }
        "probers" => {
            if let Some(v) = ch.new.as_ref().and_then(to_strings) {
                c.probers = v;
            }
        }
        "salient" => {
            if let Some(v) = ch.new.as_ref().and_then(|v| v.as_bool()) {
                c.salient = v;
            }
        }
        "taskable" => {
            if let Some(v) = ch.new.as_ref().and_then(|v| v.as_bool()) {
                c.taskable = v;
            }
        }
        "passive" => {
            if let Some(v) = ch.new.as_ref().and_then(|v| v.as_bool()) {
                c.passive = v;
            }
        }
        "hidden" => {
            if let Some(v) = ch.new.as_ref().and_then(|v| v.as_bool()) {
                c.hidden = v;
            }
        }
        field => {
            if let Some(key) = field.strip_prefix("attributes.") {
                match &ch.new {
                    None | Some(serde_json::Value::Null) => {
                        c.attributes.remove(key);
                    }
                    Some(v) => {
                        c.attributes.insert(key.to_string(), v.clone());
                    }
                }
                return;
            }
            if let Some(id) = field.strip_prefix("edges.") {
                let is_remove = matches!(ch.new, None | Some(serde_json::Value::Null));
                if is_remove {
                    g.remove_edge_by_id(id);
                    return;
                }
                let em = match ch.new.as_ref().and_then(|v| v.as_object()) {
                    Some(m) => m,
                    None => return,
                };
                let to = em.get("to").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let rel = em.get("relation").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let p = em.get("p").and_then(to_float).unwrap_or(0.0);
                let optional = em.get("optional").and_then(|v| v.as_bool()).unwrap_or(false);
                let meta: HashMap<String, serde_json::Value> = em
                    .get("meta")
                    .and_then(|v| v.as_object())
                    .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                    .unwrap_or_default();
                if g.edge_by_id(id).is_some() {
                    g.update_edge(id, |e| {
                        e.p = p;
                        e.optional = optional;
                        e.meta = meta.clone();
                    });
                    return;
                }
                let e = g.add_edge(&c.id, &to, &rel, p, meta);
                g.update_edge(&e.id, |e| e.optional = optional);
            }
        }
    }
}

// ---- snapshots and helpers --------------------------------------------------

/// The compact representation of an edge in a concept's state and in
/// structural revisions.
pub fn edge_state_value(e: &Edge, p: f64) -> HashMap<String, serde_json::Value> {
    let mut m: HashMap<String, serde_json::Value> = HashMap::new();
    m.insert("from".to_string(), serde_json::json!(e.from));
    m.insert("to".to_string(), serde_json::json!(e.to));
    m.insert("relation".to_string(), serde_json::json!(e.relation));
    m.insert("p".to_string(), serde_json::json!(round_to(p, 6)));
    m.insert("optional".to_string(), serde_json::json!(e.optional));
    if !e.meta.is_empty() {
        m.insert("meta".to_string(), serde_json::Value::Object(e.meta.iter().map(|(k, v)| (k.clone(), v.clone())).collect()));
    }
    m
}

impl Space {
    /// Returns the flat state of a concept: core fields, attributes as
    /// "attributes.<key>" and outgoing edges as "edges.<edge id>".
    pub fn concept_snapshot(&self, c: &Concept) -> HashMap<String, serde_json::Value> {
        let st = self.lock_state();
        self.concept_snapshot_locked(&st, c)
    }

    pub(crate) fn concept_snapshot_locked(&self, st: &SpaceState, c: &Concept) -> HashMap<String, serde_json::Value> {
        let mut m: HashMap<String, serde_json::Value> = HashMap::new();
        m.insert("name".to_string(), serde_json::json!(c.name));
        m.insert("description".to_string(), serde_json::json!(c.description));
        m.insert("kind".to_string(), serde_json::json!(c.kind));
        m.insert("prior".to_string(), serde_json::json!(c.prior));
        m.insert("falsePositive".to_string(), serde_json::json!(c.false_positive));
        m.insert("salient".to_string(), serde_json::json!(c.salient));
        m.insert("taskable".to_string(), serde_json::json!(c.taskable));
        m.insert("passive".to_string(), serde_json::json!(c.passive));
        m.insert("hidden".to_string(), serde_json::json!(c.hidden));
        if !c.aliases.is_empty() {
            m.insert("aliases".to_string(), serde_json::json!(c.aliases));
        }
        if !c.probers.is_empty() {
            m.insert("probers".to_string(), serde_json::json!(c.probers));
        }
        for (k, v) in &c.attributes {
            m.insert(format!("attributes.{}", k), v.clone());
        }
        let g = self.graph();
        for e in g.out(&c.id, "") {
            let p = self.edge_prob_locked(st, &e);
            m.insert(format!("edges.{}", e.id), serde_json::Value::Object(edge_state_value(&e, p).into_iter().collect()));
        }
        m
    }
}
