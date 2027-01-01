//! Port of `backend/internal/execution-engine/concept-space/v1/semantic_memory.go`.

use crate::*;
use chrono::{DateTime, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::Duration;

// Semantic memory kinds: what a remembered element is. Goals, preferences,
// constraints and instructions carry what the user wants kept; values and
// referents are the names, paths, queries and things of the work; question,
// answer and task are the recent exchange.
pub const ELEM_GOAL: &str = "goal";
pub const ELEM_SUBGOAL: &str = "subgoal";
pub const ELEM_PREFERENCE: &str = "preference";
pub const ELEM_CONSTRAINT: &str = "constraint";
pub const ELEM_INSTRUCTION: &str = "instruction";
pub const ELEM_FACT: &str = "fact";
pub const ELEM_VALUE: &str = "value";
pub const ELEM_REFERENT: &str = "referent";
pub const ELEM_QUESTION: &str = "question";
pub const ELEM_ANSWER: &str = "answer";
pub const ELEM_FEEDBACK: &str = "feedback";
pub const ELEM_TASK: &str = "task";
/// A name → value fact the user asked to keep ("my project folder" →
/// "/root/projects").
pub const ELEM_REMEMBERED: &str = "remembered";

// Tiers of memory: how long an element is kept.
pub const TIER_WORKING: &str = "working";
pub const TIER_SHORT: &str = "short-term";
pub const TIER_LONG: &str = "long-term";

pub const WORKING_ELEMENT_TTL: Duration = Duration::from_secs(30 * 60);
pub const SHORT_ELEMENT_TTL: Duration = Duration::from_secs(24 * 60 * 60);
pub const MAX_SEMANTIC_ELEMS: usize = 512;

/// SemanticElement is one thing a message said that is worth remembering: a
/// goal, a preference, a constraint, a name or path the user gave, a quality
/// of the last task, an answer. Importance (0..1) ranks it: the user's
/// insistence, goals, preferences, constraints and literal names rank high; a
/// plain action word ranks low. Elements of tier long-term are durable (kept
/// across restarts); short-term and working elements expire on their own or
/// when the session has moved on.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SemanticElement {
    pub key: String,
    pub kind: String,
    pub text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub concept_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
    pub importance: f64,
    pub confidence: f64,
    /// user | action | observation | engine
    pub source: String,
    /// working | short-term | long-term
    pub tier: String,
    pub count: i32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub goals: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub task_ids: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

impl Default for SemanticElement {
    fn default() -> Self {
        SemanticElement {
            key: String::new(),
            kind: String::new(),
            text: String::new(),
            concept_id: String::new(),
            value: None,
            importance: 0.0,
            confidence: 0.0,
            source: String::new(),
            tier: String::new(),
            count: 0,
            goals: Vec::new(),
            task_ids: Vec::new(),
            evidence: Vec::new(),
            first_seen: zero_time(),
            last_seen: zero_time(),
            updated_at: zero_time(),
            expires_at: zero_time(),
        }
    }
}

impl SemanticElement {
    /// True when the element has no expiry.
    pub fn is_durable(&self) -> bool {
        is_zero_time(&self.expires_at)
    }
}

/// semanticKey is the canonical key of an element: its kind, the concept it
/// is about (when known) and its content words, so saying the same thing
/// twice reinforces one element instead of storing two.
pub fn semantic_key(kind: &str, text: &str, concept_id: &str) -> String {
    let mut base = tokenize(text).join(" ");
    if base.is_empty() {
        base = text.trim().to_lowercase();
    }
    if !concept_id.is_empty() {
        return format!("{}:{}:{}", kind, concept_id, base);
    }
    format!("{}:{}", kind, base)
}

impl ConceptMemory {
    /// Stores a semantic element or reinforces the one already stored under
    /// the same key. Repeating an element bumps its importance a little (with
    /// diminishing returns); a long-term element stays long-term and durable
    /// even when mentioned again as short-lived. A new long-term element of
    /// some importance is noted on the world timeline (a remembered thing is
    /// part of the session's story).
    pub fn remember_element(&self, mut el: SemanticElement) -> Option<SemanticElement> {
        if el.text.trim().is_empty() {
            return None;
        }
        let mut inner = self.lock();
        let now = Utc::now();
        self.prune_elements(&mut inner, now);
        if el.key.is_empty() {
            el.key = semantic_key(&el.kind, &el.text, &el.concept_id);
        }
        if el.kind.is_empty() {
            el.kind = ELEM_FACT.to_string();
        }
        if el.importance <= 0.0 {
            el.importance = 0.4;
        }
        el.importance = round_to(clamp01(el.importance), 3);
        if el.confidence <= 0.0 {
            el.confidence = 0.8;
        }
        if el.source.is_empty() {
            el.source = "user".to_string();
        }
        if el.tier.is_empty() {
            el.tier = if el.importance >= 0.7 {
                TIER_LONG.to_string()
            } else if el.importance >= 0.45 {
                TIER_SHORT.to_string()
            } else {
                TIER_WORKING.to_string()
            };
        }
        if el.tier == TIER_LONG {
            el.expires_at = zero_time();
        } else if is_zero_time(&el.expires_at) {
            let ttl = if el.tier == TIER_SHORT { SHORT_ELEMENT_TTL } else { WORKING_ELEMENT_TTL };
            el.expires_at = now + chrono::Duration::from_std(ttl).unwrap_or_default();
        }
        if el.count <= 0 {
            el.count = 1;
        }
        if let Some(prev) = inner.elements.get_mut(&el.key) {
            let old_value = prev.value.clone();
            let old_text = prev.text.clone();
            prev.count += 1;
            prev.last_seen = now;
            prev.updated_at = now;
            let mut boost = 0.04 * (prev.count as f64).log2();
            if boost > 0.12 {
                boost = 0.12;
            }
            prev.importance = round_to(clamp01(prev.importance.max(el.importance) + boost), 3);
            if el.confidence > prev.confidence {
                prev.confidence = el.confidence;
            }
            if !el.concept_id.is_empty() {
                prev.concept_id = el.concept_id.clone();
            }
            if el.value.is_some() {
                prev.value = el.value.clone();
            }
            if !el.text.is_empty() {
                prev.text = el.text.clone();
            }
            let prev_snapshot = prev.clone();
            self.record_element_revision(&prev_snapshot, REV_UPDATED, &old_value, &old_text);
            if el.tier == TIER_LONG || prev.tier == TIER_LONG {
                prev.tier = TIER_LONG.to_string();
                prev.expires_at = zero_time();
            } else if el.tier == TIER_SHORT && prev.tier == TIER_WORKING {
                prev.tier = TIER_SHORT.to_string();
                prev.expires_at = later_time(&prev.expires_at, &el.expires_at);
            } else if !is_zero_time(&el.expires_at) {
                prev.expires_at = later_time(&prev.expires_at, &el.expires_at);
            }
            prev.goals = merge_unique(&prev.goals, &el.goals);
            prev.task_ids = merge_unique(&prev.task_ids, &el.task_ids);
            prev.evidence = merge_unique(&prev.evidence, &el.evidence);
            let durable = prev.tier == TIER_LONG;
            let key = prev.key.clone();
            let out = prev.clone();
            if durable {
                inner.element_dirty.insert(key.clone());
                inner.element_removed.remove(&key);
            }
            return Some(out);
        }
        el.first_seen = now;
        el.last_seen = now;
        el.updated_at = now;
        let cp = el.clone();
        let durable = cp.tier == TIER_LONG;
        inner.elements.insert(el.key.clone(), cp.clone());
        if durable {
            inner.element_dirty.insert(cp.key.clone());
            inner.element_removed.remove(&cp.key);
        }
        self.record_element_revision(&cp, REV_CREATED, &None, "");
        self.prune_elements(&mut inner, now);
        inner.elements.get(&el.key).cloned()
    }

    /// Records the value/text change of a semantic element (a preference,
    /// constraint, answer…), so the history of what the user wanted or what
    /// the engine knew can be traversed and compared.
    pub(crate) fn record_element_revision(&self, el: &SemanticElement, kind: &str, old_value: &Option<serde_json::Value>, old_text: &str) {
        let revs = self.revisions();
        let mut changes: Vec<Change> = Vec::new();
        if kind == REV_CREATED {
            if !el.text.is_empty() {
                changes.push(Change::new("text", None, Some(serde_json::json!(el.text))));
            }
            if let Some(v) = &el.value {
                changes.push(Change::new("value", None, Some(v.clone())));
            }
        } else {
            if !values_equal(old_value, &el.value) {
                changes.push(Change::new("value", old_value.clone(), el.value.clone()));
            }
            if old_text != el.text {
                changes.push(Change::new("text", Some(serde_json::json!(old_text)), Some(serde_json::json!(el.text))));
            }
        }
        if changes.is_empty() {
            return;
        }
        let mut data = HashMap::new();
        data.insert("kind".to_string(), serde_json::json!(el.kind));
        data.insert("tier".to_string(), serde_json::json!(el.tier));
        data.insert("importance".to_string(), serde_json::json!(el.importance));
        data.insert("count".to_string(), serde_json::json!(el.count));
        data.insert("conceptId".to_string(), serde_json::json!(el.concept_id));
        revs.record(Revision {
            scope: REV_SCOPE_ELEMENT.into(),
            entity: el.key.clone(),
            kind: kind.to_string(),
            cause: el.source.clone(),
            source: el.source.clone(),
            confidence: el.confidence,
            changes,
            data: Some(data),
            ..Default::default()
        });
    }

    /// Drops expired elements and, above the cap, the least important and
    /// oldest ones, keeping durable elements ahead of transient ones.
    fn prune_elements(&self, inner: &mut MemoryInner, now: DateTime<Utc>) {
        let expired: Vec<String> = inner
            .elements
            .iter()
            .filter(|(_, el)| !is_zero_time(&el.expires_at) && now > el.expires_at)
            .map(|(k, _)| k.clone())
            .collect();
        for k in expired {
            if let Some(el) = inner.elements.get(&k) {
                if el.tier == TIER_LONG {
                    inner.element_removed.insert(k.clone());
                }
            }
            inner.elements.remove(&k);
            inner.element_dirty.remove(&k);
        }
        if inner.elements.len() <= MAX_SEMANTIC_ELEMS {
            return;
        }
        let mut list: Vec<(String, f64, bool)> = inner
            .elements
            .iter()
            .map(|(k, el)| {
                let age_hours = (now - el.last_seen).num_seconds() as f64 / 3600.0;
                let rec = (-age_hours / 72.0).exp();
                (k.clone(), el.importance * (0.5 + 0.5 * rec), el.tier == TIER_LONG)
            })
            .collect();
        list.sort_by(|a, b| {
            if a.2 != b.2 {
                return a.2.cmp(&b.2); // transient elements go first
            }
            a.1.total_cmp(&b.1)
        });
        let drop_n = list.len() - MAX_SEMANTIC_ELEMS;
        for (k, _, _) in list.into_iter().take(drop_n) {
            if let Some(el) = inner.elements.get(&k) {
                if el.tier == TIER_LONG {
                    inner.element_removed.insert(k.clone());
                }
            }
            inner.elements.remove(&k);
            inner.element_dirty.remove(&k);
        }
    }

    /// Returns the remembered elements relevant to a query, most relevant
    /// first: lexical overlap, importance, tier and recency decide. With an
    /// empty query it returns the most important elements of the memory.
    pub fn recall_elements(&self, query: &str, limit: i32) -> Vec<SemanticElement> {
        let limit = if limit <= 0 { 5 } else { limit as usize };
        let q = content_tokens(query);
        let inner = self.lock();
        let now = Utc::now();
        let mut list: Vec<(SemanticElement, f64)> = Vec::new();
        for el in inner.elements.values() {
            if !is_zero_time(&el.expires_at) && now > el.expires_at {
                continue;
            }
            let mut score = el.importance * 1.5 + 0.1;
            if el.tier == TIER_LONG {
                score += 0.2;
            }
            let age = (now - el.last_seen).num_seconds() as f64 / 3600.0;
            if age > 0.0 {
                score += 0.5 * (-age / 48.0).exp();
            }
            if !q.is_empty() {
                let toks = content_tokens(&el.text);
                let mut hits = 0;
                for w in &q {
                    for t in &toks {
                        if w == t || (w.chars().count() >= 3 && (t.contains(w.as_str()) || w.contains(t.as_str()))) {
                            hits += 1;
                            break;
                        }
                    }
                }
                if hits == 0 {
                    // Without a word in common only what the user insisted on
                    // (goals, preferences, constraints, reminders) can surface.
                    let kept = el.kind == ELEM_GOAL
                        || el.kind == ELEM_PREFERENCE
                        || el.kind == ELEM_CONSTRAINT
                        || el.kind == ELEM_INSTRUCTION;
                    if !kept {
                        continue;
                    }
                    score *= 0.25;
                } else {
                    score += 2.0 * hits as f64 / q.len().max(1) as f64;
                }
            }
            list.push((el.clone(), score));
        }
        list.sort_by(|a, b| b.1.total_cmp(&a.1));
        list.truncate(limit);
        list.into_iter().map(|(el, _)| el).collect()
    }

    /// Returns the element stored under a key ("last.task", "last.answer")
    /// when it is still live.
    pub fn recent_element(&self, key: &str) -> Option<SemanticElement> {
        if key.is_empty() {
            return None;
        }
        let inner = self.lock();
        let el = inner.elements.get(key)?;
        if !is_zero_time(&el.expires_at) && Utc::now() > el.expires_at {
            return None;
        }
        Some(el.clone())
    }

    /// Returns the remembered elements of one kind, most important first.
    pub fn elements_of_kind(&self, kind: &str) -> Vec<SemanticElement> {
        let inner = self.lock();
        let now = Utc::now();
        let mut out: Vec<SemanticElement> = inner
            .elements
            .values()
            .filter(|el| el.kind == kind && (is_zero_time(&el.expires_at) || now <= el.expires_at))
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            if a.importance != b.importance {
                return b.importance.total_cmp(&a.importance);
            }
            b.last_seen.cmp(&a.last_seen)
        });
        out
    }

    /// Returns the remembered constraints that forbid an action: all of them,
    /// whether they name a concept or forbid the action everywhere ("never
    /// close the terminal" and "never close anything"), strongest first.
    pub fn constraints_for_action(&self, action_id: &str) -> Vec<SemanticElement> {
        if action_id.is_empty() {
            return Vec::new();
        }
        let inner = self.lock();
        let now = Utc::now();
        let mut out: Vec<SemanticElement> = inner
            .elements
            .values()
            .filter(|el| el.kind == ELEM_CONSTRAINT && (is_zero_time(&el.expires_at) || now <= el.expires_at))
            .filter(|el| match el.value.as_ref().and_then(|v| v.as_object()) {
                Some(v) => v.get("actionId").and_then(|a| a.as_str()).unwrap_or("") == action_id,
                None => false,
            })
            .cloned()
            .collect();
        out.sort_by(|a, b| b.importance.total_cmp(&a.importance));
        out
    }

    /// Returns the remembered constraint that forbids an action on a concept
    /// ("never close the terminal" forbids closing the terminal), or None
    /// when nothing forbids it. A constraint that names only the action
    /// forbids it everywhere; one that names a concept does not forbid other
    /// concepts.
    pub fn constraint_blocks(&self, action_id: &str, concept_id: &str) -> Option<SemanticElement> {
        if action_id.is_empty() {
            return None;
        }
        let inner = self.lock();
        let now = Utc::now();
        for el in inner.elements.values() {
            if el.kind != ELEM_CONSTRAINT {
                continue;
            }
            if !is_zero_time(&el.expires_at) && now > el.expires_at {
                continue;
            }
            let v = match el.value.as_ref().and_then(|v| v.as_object()) {
                Some(v) => v,
                None => continue,
            };
            let a = v.get("actionId").and_then(|x| x.as_str()).unwrap_or("");
            if a.is_empty() || a != action_id {
                continue;
            }
            let c = v.get("conceptId").and_then(|x| x.as_str()).unwrap_or("");
            if c.is_empty() || (!concept_id.is_empty() && c.eq_ignore_ascii_case(concept_id)) {
                return Some(el.clone());
            }
        }
        None
    }

    /// Forgets the remembered elements whose text or value matches what the
    /// user named ("forget my printer", "forget that"). It returns how many
    /// were forgotten.
    pub fn forget_elements_matching(&self, text: &str) -> usize {
        let words = content_tokens(text);
        let mut inner = self.lock();
        if words.is_empty() {
            return 0;
        }
        let keys: Vec<String> = inner.elements.keys().cloned().collect();
        let mut n = 0usize;
        for k in keys {
            let toks = content_tokens(&inner.elements[&k].text);
            let mut hit = false;
            'outer: for w in &words {
                for t in &toks {
                    if w == t || (w.chars().count() >= 3 && (t.contains(w.as_str()) || w.contains(t.as_str()))) {
                        hit = true;
                        break 'outer;
                    }
                }
            }
            if !hit {
                continue;
            }
            if inner.elements[&k].tier == TIER_LONG {
                inner.element_removed.insert(k.clone());
            }
            inner.elements.remove(&k);
            inner.element_dirty.remove(&k);
            n += 1;
        }
        if n > 0 {
            inner.append_event(WorldEvent {
                at: Utc::now(),
                kind: "forget".into(),
                summary: format!("forgotten: {}", text.trim()),
                ..Default::default()
            });
        }
        n
    }

    /// A short plain-text digest of what the user wants kept (long-term
    /// goals, preferences, constraints, reminders) and the most relevant
    /// remembered elements, for an LLM prompt. Empty when there is nothing to
    /// say.
    pub fn semantic_context(&self, limit: i32) -> String {
        let limit = if limit <= 0 { 8 } else { limit as usize };
        let inner = self.lock();
        let now = Utc::now();
        let mut lines: Vec<String> = Vec::new();
        // Long-term goals first: what the user is working toward.
        let mut goals: Vec<Goal> = inner
            .goals
            .values()
            .filter(|g| g.kind == GOAL_LONG_TERM && g.status != GOAL_MET && g.status != GOAL_ABANDONED)
            .cloned()
            .collect();
        goals.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        for (i, g) in goals.iter().enumerate() {
            if i >= 3 {
                break;
            }
            lines.push(format!("- long-term goal: {} ({})", g.title, g.status));
        }
        // Remembered things the user insisted on.
        let mut list: Vec<(SemanticElement, f64)> = Vec::new();
        for el in inner.elements.values() {
            if !is_zero_time(&el.expires_at) && now > el.expires_at {
                continue;
            }
            if el.kind == ELEM_PREFERENCE || el.kind == ELEM_CONSTRAINT || el.kind == ELEM_INSTRUCTION || el.kind == ELEM_GOAL {
                list.push((el.clone(), el.importance));
            }
        }
        list.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (i, (el, _)) in list.iter().enumerate() {
            if i >= limit {
                break;
            }
            lines.push(format!("- {}: {}", el.kind, el.text));
        }
        lines.join("\n")
    }

    /// Returns the durable elements and goals changed since the last call (to
    /// upsert and to delete) and forgets the dirty marks, so each is written
    /// once.
    pub fn drain_semantic_dirty(&self) -> (Vec<SemanticElement>, Vec<String>, Vec<Goal>, Vec<String>) {
        let mut inner = self.lock();
        let mut elements = Vec::new();
        let mut removed_elements = Vec::new();
        let mut goals = Vec::new();
        let mut removed_goals = Vec::new();
        let keys: Vec<String> = inner.element_dirty.iter().cloned().collect();
        for k in keys {
            if let Some(el) = inner.elements.get(&k) {
                if el.tier == TIER_LONG {
                    elements.push(el.clone());
                }
            }
        }
        removed_elements.extend(inner.element_removed.iter().cloned());
        let ids: Vec<String> = inner.goal_dirty.iter().cloned().collect();
        for id in ids {
            if let Some(g) = inner.goals.get(&id) {
                goals.push(g.clone());
            }
        }
        removed_goals.extend(inner.goal_removed.iter().cloned());
        inner.element_dirty.clear();
        inner.element_removed.clear();
        inner.goal_dirty.clear();
        inner.goal_removed.clear();
        (elements, removed_elements, goals, removed_goals)
    }

    /// Loads the durable semantic memory (elements and goals) back into
    /// working memory after a restart. Restored knowledge is history, not
    /// news: nothing is appended to the timeline.
    pub fn restore_semantic(&self, elements: &[SemanticElement], goals: &[Goal]) {
        let mut inner = self.lock();
        let now = Utc::now();
        inner.elements.clear();
        for el in elements {
            if el.key.is_empty() {
                continue;
            }
            if !is_zero_time(&el.expires_at) && now > el.expires_at {
                continue;
            }
            let mut cp = el.clone();
            if cp.tier.is_empty() {
                cp.tier = TIER_LONG.to_string();
            }
            inner.elements.insert(cp.key.clone(), cp);
        }
        inner.goals.clear();
        for g in goals {
            if g.id.is_empty() {
                continue;
            }
            if !is_zero_time(&g.expires_at) && now > g.expires_at && g.kind != GOAL_LONG_TERM {
                continue;
            }
            if let Some(n) = goal_id_num(&g.id) {
                if n > inner.next_goal_id {
                    inner.next_goal_id = n;
                }
            }
            inner.goals.insert(g.id.clone(), g.clone());
        }
        inner.element_dirty.clear();
        inner.element_removed.clear();
        inner.goal_dirty.clear();
        inner.goal_removed.clear();
    }
}

/// mergeUnique appends the values of b not already in a (keeping order).
pub fn merge_unique(a: &[String], b: &[String]) -> Vec<String> {
    if b.is_empty() {
        return a.to_vec();
    }
    let mut seen: HashSet<&str> = HashSet::with_capacity(a.len() + b.len());
    let mut out: Vec<String> = Vec::with_capacity(a.len() + b.len());
    for v in a {
        if !v.is_empty() && seen.insert(v.as_str()) {
            out.push(v.clone());
        }
    }
    for v in b {
        if !v.is_empty() && seen.insert(v.as_str()) {
            out.push(v.clone());
        }
    }
    out
}

/// memoryStopWords carry no content in a remembered phrase: pronouns,
/// determiners and the verbs of wanting/saying ("my", "want", "please"). They
/// are kept out of lexical relevance so "organize my files" matches a task
/// about files.
pub(crate) const MEMORY_STOP_WORDS: &[&str] = &[
    "my", "our", "your", "their", "his", "her", "its", "i", "we", "you", "he", "she", "they", "me", "us", "them", "it",
    "this", "that", "these", "those", "there", "here", "have", "has", "had", "be", "is", "are", "was", "were", "will",
    "would", "should", "could", "can", "may", "might", "must", "do", "does", "did", "done", "not", "no", "very",
    "really", "want", "need", "like", "please", "just", "only", "also", "too",
];

/// The tokenizer's stop words (mirrors `stopWords` in resolve.go).
const RESOLVE_STOP_WORDS: &[&str] = &[
    "the", "a", "an", "please", "can", "you", "could", "would", "on", "of", "to", "in", "and", "it", "its", "that",
    "is", "for", "with", "at", "by", "this", "me", "i", "want", "need", "now", "then", "out",
];

fn word_split() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[a-z0-9]+(?:\+[a-z0-9]+)*").expect("valid word regex"))
}

fn is_content_stop_word(w: &str) -> bool {
    // "up" is not a stop word in the resolver (it names the direction).
    RESOLVE_STOP_WORDS.contains(&w) || MEMORY_STOP_WORDS.contains(&w)
}

/// contentTokens are the lower-case words of a text without stop words, the
/// unit lexical relevance is measured in.
pub fn content_tokens(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for m in word_split().find_iter(&lower) {
        let w = m.as_str();
        if is_content_stop_word(w) || w.chars().count() < 2 || seen.contains(w) {
            continue;
        }
        seen.insert(w.to_string());
        out.push(w.to_string());
    }
    out
}

/// The later of two times, treating the zero time as "unset".
pub fn later_time(a: &DateTime<Utc>, b: &DateTime<Utc>) -> DateTime<Utc> {
    if is_zero_time(a) {
        return *b;
    }
    if is_zero_time(b) || a > b {
        return *a;
    }
    *b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remember(m: &ConceptMemory, kind: &str, text: &str, importance: f64) -> Option<SemanticElement> {
        m.remember_element(SemanticElement { kind: kind.into(), text: text.into(), importance, ..Default::default() })
    }

    #[test]
    fn remember_element_dedup_and_reinforce() {
        let m = ConceptMemory::new();
        let el = remember(&m, ELEM_PREFERENCE, "I prefer Firefox", 0.7).expect("first remember");
        assert!(!el.key.is_empty());
        assert_eq!(el.count, 1);
        assert_eq!(el.tier, TIER_LONG);
        assert!(is_zero_time(&el.expires_at));

        let again = m
            .remember_element(SemanticElement {
                kind: ELEM_PREFERENCE.into(),
                text: "I prefer Firefox".into(),
                importance: 0.7,
                task_ids: vec!["t2".into()],
                ..Default::default()
            })
            .expect("reinforced remember");
        assert_eq!(again.key, el.key);
        assert_eq!(again.count, 2);
        assert!(again.importance >= el.importance, "repetition must not lower importance: {} -> {}", el.importance, again.importance);
        assert_eq!(m.elements_of_kind(ELEM_PREFERENCE).len(), 1, "the same preference stored twice");
        let got = &m.elements_of_kind(ELEM_PREFERENCE)[0];
        assert_eq!(got.task_ids, vec!["t2".to_string()], "task ids merged");
    }

    #[test]
    fn remember_element_tiers_and_expiry() {
        let m = ConceptMemory::new();
        let low = remember(&m, ELEM_FACT, "a passing thought", 0.2).unwrap();
        assert_eq!(low.tier, TIER_WORKING);
        assert!(!is_zero_time(&low.expires_at));
        let high = remember(&m, ELEM_PREFERENCE, "I always want dark mode", 0.8).unwrap();
        assert_eq!(high.tier, TIER_LONG);
        assert!(is_zero_time(&high.expires_at));
        let short = m
            .remember_element(SemanticElement { kind: ELEM_FACT.into(), text: "the current tab".into(), importance: 0.6, tier: TIER_SHORT.into(), ..Default::default() })
            .unwrap();
        assert_eq!(short.tier, TIER_SHORT);
        assert!(!is_zero_time(&short.expires_at));

        // A long-term element mentioned again as short-lived stays long-term.
        m.remember_element(SemanticElement {
            kind: ELEM_PREFERENCE.into(),
            text: "I always want dark mode".into(),
            importance: 0.5,
            tier: TIER_SHORT.into(),
            ..Default::default()
        });
        let got = m.recent_element(&high.key).expect("durable element");
        assert_eq!(got.tier, TIER_LONG);
        assert!(is_zero_time(&got.expires_at));

        // Expired elements disappear from recall and snapshots.
        let expired = m
            .remember_element(SemanticElement { kind: ELEM_FACT.into(), text: "a stale note".into(), importance: 0.5, tier: TIER_SHORT.into(), ..Default::default() })
            .unwrap();
        {
            let mut inner = m.lock();
            inner.elements.get_mut(&expired.key).unwrap().expires_at = Utc::now() - chrono::Duration::minutes(1);
        }
        for el in m.recall_elements("stale note", 10) {
            assert_ne!(el.key, expired.key, "expired element recalled: {:?}", el);
        }
        for el in m.snapshot().elements {
            assert_ne!(el.key, expired.key, "expired element in snapshot: {:?}", el);
        }
    }

    #[test]
    fn recall_elements_ranking() {
        let m = ConceptMemory::new();
        remember(&m, ELEM_VALUE, "the backup folder is Documents/Backups", 0.6);
        remember(&m, ELEM_PREFERENCE, "I prefer Firefox", 0.85);
        remember(&m, ELEM_CONSTRAINT, "never close the terminal", 0.9);
        remember(&m, ELEM_GOAL, "organize my files", 0.85);
        let got = m.recall_elements("backup folder", 2);
        assert!(!got.is_empty() && got[0].text.contains("backup"), "recall backup = {:?}", got);
        let got = m.recall_elements("firefox", 2);
        assert!(!got.is_empty() && got[0].text.contains("Firefox"), "recall firefox = {:?}", got);
        let all = m.recall_elements("", 10);
        assert!(all.len() >= 4 && all[0].text == "never close the terminal", "empty recall must rank by importance: {:?}", all);
    }

    #[test]
    fn forget_elements_matching() {
        let m = ConceptMemory::new();
        remember(&m, ELEM_INSTRUCTION, "my printer is in the hallway", 0.9);
        remember(&m, ELEM_INSTRUCTION, "the wifi password is hunter2", 0.9);
        assert_eq!(m.forget_elements_matching("printer"), 1);
        let got = m.elements_of_kind(ELEM_INSTRUCTION);
        assert_eq!(got.len(), 1);
        assert!(got[0].text.contains("wifi"), "remaining = {:?}", got);
    }

    #[test]
    fn semantic_memory_cap_and_eviction() {
        let m = ConceptMemory::new();
        // Fill past the cap: important durable elements must survive transient noise.
        m.remember_element(SemanticElement {
            kind: ELEM_CONSTRAINT.into(),
            text: "never delete the photos folder".into(),
            importance: 1.0,
            tier: TIER_LONG.into(),
            ..Default::default()
        });
        for i in 0..(MAX_SEMANTIC_ELEMS + 120) {
            remember(&m, ELEM_FACT, &format!("transient observation number {}", i), 0.1);
        }
        let all = m.recall_elements("", (MAX_SEMANTIC_ELEMS + 200) as i32);
        assert!(all.len() <= MAX_SEMANTIC_ELEMS, "memory grew past its cap: {}", all.len());
        let kept = all.iter().any(|el| el.kind == ELEM_CONSTRAINT && el.text.contains("never delete"));
        assert!(kept, "the durable element was evicted before transient noise");
    }

    #[test]
    fn semantic_context_digest() {
        let m = ConceptMemory::new();
        remember(&m, ELEM_GOAL, "organize my files", 0.85);
        remember(&m, ELEM_PREFERENCE, "I prefer Firefox", 0.85);
        remember(&m, ELEM_CONSTRAINT, "never close the terminal", 0.9);
        let ctx = m.semantic_context(6);
        for want in ["organize my files", "prefer Firefox", "never close the terminal"] {
            assert!(ctx.contains(want), "semantic context missing {:?}:\n{}", want, ctx);
        }
    }

    #[test]
    fn semantic_element_versioning() {
        let m = ConceptMemory::new();
        m.remember_element(SemanticElement {
            key: "pref:wallpaper".into(),
            kind: ELEM_PREFERENCE.into(),
            text: "my wallpaper is blue".into(),
            value: Some(serde_json::json!("blue")),
            importance: 0.8,
            source: "user".into(),
            ..Default::default()
        });
        let h = m.revisions().list(REV_SCOPE_ELEMENT, "pref:wallpaper");
        assert_eq!(h.len(), 1, "element history after create = {:?}", h);
        assert_eq!(h[0].kind, REV_CREATED);

        m.remember_element(SemanticElement {
            key: "pref:wallpaper".into(),
            kind: ELEM_PREFERENCE.into(),
            text: "my wallpaper is green".into(),
            value: Some(serde_json::json!("green")),
            importance: 0.8,
            source: "user".into(),
            ..Default::default()
        });
        let h = m.revisions().list(REV_SCOPE_ELEMENT, "pref:wallpaper");
        assert_eq!(h.len(), 2, "element history after change = {:?}", h);
        let got_value = h[1].changes.iter().any(|c| {
            c.field == "value"
                && c.old == Some(serde_json::json!("blue"))
                && c.new == Some(serde_json::json!("green"))
        });
        assert!(got_value, "element change = {:?}", h[1].changes);

        // Repeating the same value and text does not add a revision.
        m.remember_element(SemanticElement {
            key: "pref:wallpaper".into(),
            kind: ELEM_PREFERENCE.into(),
            text: "my wallpaper is green".into(),
            value: Some(serde_json::json!("green")),
            importance: 0.8,
            source: "user".into(),
            ..Default::default()
        });
        assert_eq!(m.revisions().list(REV_SCOPE_ELEMENT, "pref:wallpaper").len(), 2, "same element value created a revision");
    }

    #[test]
    fn apply_semantics_stores_everything() {
        let g = crate::seed_graph();
        let m = ConceptMemory::new();
        m.apply_semantics(&parse_semantics(&g, "I prefer Firefox over Chrome"), "t1", "");
        let prefs = m.elements_of_kind(ELEM_PREFERENCE);
        assert_eq!(prefs.len(), 1, "preference = {:?}", prefs);
        assert_eq!(prefs[0].tier, TIER_LONG);

        m.apply_semantics(&parse_semantics(&g, "never install edge"), "t2", "");
        let cons = m.elements_of_kind(ELEM_CONSTRAINT);
        assert_eq!(cons.len(), 1, "constraint = {:?}", cons);
        assert_eq!(cons[0].tier, TIER_LONG);
        assert_eq!(cons[0].concept_id, "app.chromium");

        m.apply_semantics(&parse_semantics(&g, "remember that the spare key is under the blue pot"), "t3", "");
        let ins = m.elements_of_kind(ELEM_INSTRUCTION);
        assert_eq!(ins.len(), 1, "remembered = {:?}", ins);
        assert_eq!(ins[0].tier, TIER_LONG);
        assert!(ins[0].text.contains("spare key"), "remembered = {:?}", ins);

        // A name in a command is kept with its importance, not as noise.
        m.apply_semantics(&parse_semantics(&g, "create a folder named Project_Zeta in /tmp"), "t4", "");
        let vals = m.elements_of_kind(ELEM_VALUE);
        let found = vals.iter().any(|v| v.text == "Project_Zeta" && v.tier == TIER_LONG && v.importance >= 0.7);
        assert!(found, "name element not stored durably: {:?}", vals);
    }

    #[test]
    fn semantic_memory_survives_restart() {
        use crate::test_support::TempDir;
        let g = crate::seed_graph();
        let dir = TempDir::new("sem-memory-restart");
        let path = dir.join("space.db");
        let s = open(&path, "").expect("open");
        let m = s.memory();
        m.apply_semantics(&parse_semantics(&g, "my goal is to organize my files"), "t1", "");
        m.apply_semantics(&parse_semantics(&g, "I prefer Firefox over Chrome"), "t1", "");
        m.apply_semantics(&parse_semantics(&g, "remember that the backup password is in the blue notebook"), "t1", "");
        m.apply_semantics(&parse_semantics(&g, "never close the terminal"), "t1", "");
        s.close().expect("close");
        let s2 = open(&path, "").expect("reopen");
        let m2 = s2.memory();
        let goals = m2.long_term_goals();
        assert!(
            goals.len() == 1 && goals[0].title.contains("organize my files"),
            "goals after restart = {:?}",
            goals
        );
        let prefs = m2.elements_of_kind(ELEM_PREFERENCE);
        assert!(
            prefs.len() == 1 && prefs[0].text.contains("Firefox"),
            "preferences after restart = {:?}",
            prefs
        );
        let ins = m2.elements_of_kind(ELEM_INSTRUCTION);
        assert!(
            ins.len() == 1 && ins[0].text.contains("backup password"),
            "remembered elements after restart = {:?}",
            ins
        );
        let cons = m2.elements_of_kind(ELEM_CONSTRAINT);
        assert!(
            cons.len() == 1 && cons[0].text.contains("terminal"),
            "constraints after restart = {:?}",
            cons
        );
        // Restored memory is history, not news: nothing was replayed on the timeline.
        let tl = m2.snapshot().timeline;
        assert!(tl.is_empty(), "restore replayed the timeline: {:?}", tl);
        // The goal tree is usable right away.
        let g2 = m2.resumable_goal(Some(s2.graph().as_ref()));
        assert!(g2.is_none(), "unexpected resumable goal {:?}", g2);
        let _ = s2.close();
    }
}

#[cfg(test)]
mod constraint_undo_tests {
    use super::*;
    use crate::test_support::{FakeReporter, new_test_space};
    use std::sync::Arc;

    /// Go `TestConstraintWithoutConceptBlocksAnyWindow` (constraint_undo_test.go):
    /// a standing constraint naming no concept blocks every window for its
    /// action, and nothing else.
    #[test]
    fn constraint_without_concept_blocks_any_window() {
        let s = new_test_space();
        s.memory().remember_element(SemanticElement {
            kind: ELEM_CONSTRAINT.to_string(),
            text: "never close any window".to_string(),
            importance: 0.9,
            source: "user".to_string(),
            tier: TIER_LONG.to_string(),
            value: Some(serde_json::json!({"actionId": "act.close"})),
            ..Default::default()
        });
        assert_eq!(
            s.memory().constraints_for_action("act.close").len(),
            1,
            "constraintsForAction(act.close) = {:?}",
            s.memory().constraints_for_action("act.close")
        );
        assert!(
            s.memory().constraints_for_action("act.minimize").is_empty(),
            "a close constraint must not forbid minimizing: {:?}",
            s.memory().constraints_for_action("act.minimize")
        );
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "t".to_string(),
            reporter: Some(FakeReporter::new()),
            no_sentinel: true,
            ..Default::default()
        });
        let w = X11Window {
            id: 9,
            title: "calculator".to_string(),
            class: "Galculator".to_string(),
            instance: "galculator".to_string(),
            type_: "normal".to_string(),
            width: 300,
            height: 200,
            ..Default::default()
        };
        let (c, _) = r.constraint_blocking_x11_window("act.close", &w);
        assert!(c.is_some(), "a constraint naming no concept should block every window");
        let (c, _) = r.constraint_blocking_x11_window("act.minimize", &w);
        assert!(c.is_none(), "act.minimize is not forbidden by a close constraint");
    }
}
