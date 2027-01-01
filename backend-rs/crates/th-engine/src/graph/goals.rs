//! Port of `backend/internal/execution-engine/concept-space/v1/goals.go`.

use crate::*;
use chrono::{DateTime, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

// Goal kinds: what horizon a goal lives on. A long-term goal is what the user
// is working toward over time ("organize my files", "back up every Friday"); a
// task goal is one request; its clauses are subgoals; a short-term goal is
// something to do soon or later ("remind me to ...", "later I need to ...").
pub const GOAL_LONG_TERM: &str = "long-term";
pub const GOAL_TASK: &str = "task";
pub const GOAL_SHORT_TERM: &str = "short-term";
pub const GOAL_SUBGOAL: &str = "subgoal";
pub const GOAL_STEP: &str = "step";

// Goal statuses.
pub const GOAL_ACTIVE: &str = "active";
pub const GOAL_IN_PROGRESS: &str = "in-progress";
pub const GOAL_WAITING: &str = "waiting";
pub const GOAL_BLOCKED: &str = "blocked";
pub const GOAL_MET: &str = "met";
pub const GOAL_FAILED: &str = "failed";
pub const GOAL_ABANDONED: &str = "abandoned";

pub const GOAL_SHORT_TTL_HOURS: i64 = 7 * 24;
pub const MAX_GOALS: usize = 256;

/// Goal is a thing the user wants to be true: a long-term goal that outlives
/// tasks, a short-term goal waiting for its time, the goal of one task, or a
/// subgoal (one clause of a task). Goals form a tree: a task under a long-term
/// goal is its subgoal, and the parent's progress is the share of its subgoals
/// that are met. Goals are kept across tasks and restarts (durable in SQLite),
/// so "continue" and "what are my goals?" have something true to answer.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Goal {
    pub id: String,
    pub kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub parent_id: String,
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// The request that does it ("continue" runs it).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub command: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub concept_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub action_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub act_on: String,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub params: HashMap<String, serde_json::Value>,
    pub status: String,
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub priority: f64,
    pub importance: f64,
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub confidence: f64,
    pub progress: f64,
    #[serde(skip_serializing_if = "is_false")]
    pub recurring: bool,
    /// now | later | recurring
    #[serde(skip_serializing_if = "String::is_empty")]
    pub horizon: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub criteria: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub task_ids: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub episode_ids: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub completed_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    /// user | engine
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
}

impl Default for Goal {
    fn default() -> Self {
        Goal {
            id: String::new(),
            kind: String::new(),
            parent_id: String::new(),
            title: String::new(),
            description: String::new(),
            command: String::new(),
            concept_id: String::new(),
            action_id: String::new(),
            act_on: String::new(),
            params: HashMap::new(),
            status: String::new(),
            priority: 0.0,
            importance: 0.0,
            confidence: 0.0,
            progress: 0.0,
            recurring: false,
            horizon: String::new(),
            criteria: Vec::new(),
            evidence: Vec::new(),
            task_ids: Vec::new(),
            episode_ids: Vec::new(),
            created_at: zero_time(),
            updated_at: zero_time(),
            completed_at: zero_time(),
            expires_at: zero_time(),
            source: String::new(),
        }
    }
}

impl Goal {
    /// True when the goal has no expiry.
    pub fn is_durable(&self) -> bool {
        is_zero_time(&self.expires_at)
    }
}

/// goalIDNum extracts the number of a generated goal id ("goal-7" → 7).
pub fn goal_id_num(id: &str) -> Option<i64> {
    let rest = id.strip_prefix("goal-")?;
    rest.parse::<i64>().ok()
}

fn goal_short_ttl() -> chrono::Duration {
    chrono::Duration::hours(GOAL_SHORT_TTL_HOURS)
}

impl ConceptMemory {
    /// Adds a goal to memory. A long-term goal is kept forever; a task,
    /// subgoal or short-term goal expires after a week unless it is done
    /// first. A user's goal is noted on the world timeline; engine goals are
    /// not (they belong to the episode's own timeline).
    pub fn create_goal(&self, mut g: Goal) -> Option<Goal> {
        let mut inner = self.lock();
        let now = Utc::now();
        self.prune_goals(&mut inner, now);
        inner.next_goal_id += 1;
        if g.id.is_empty() {
            g.id = format!("goal-{}", inner.next_goal_id);
        } else if let Some(n) = goal_id_num(&g.id) {
            if n >= inner.next_goal_id {
                inner.next_goal_id = n;
            }
        }
        if g.kind.is_empty() {
            g.kind = GOAL_SHORT_TERM.to_string();
        }
        if g.title.is_empty() {
            g.title = g.command.clone();
        }
        if g.title.is_empty() {
            g.title = g.description.clone();
        }
        if g.title.is_empty() {
            return None;
        }
        if g.status.is_empty() {
            g.status = GOAL_ACTIVE.to_string();
        }
        if g.priority <= 0.0 {
            g.priority = 0.5;
        }
        if g.importance <= 0.0 {
            g.importance = 0.5;
        }
        if g.confidence <= 0.0 {
            g.confidence = 0.8;
        }
        if g.source.is_empty() {
            g.source = "engine".to_string();
        }
        g.created_at = now;
        g.updated_at = now;
        if g.kind != GOAL_LONG_TERM && is_zero_time(&g.expires_at) {
            g.expires_at = now + goal_short_ttl();
        }
        let id = g.id.clone();
        inner.goals.insert(id.clone(), g.clone());
        inner.goal_dirty.insert(id.clone());
        inner.goal_removed.remove(&id);
        if !g.parent_id.is_empty() {
            let parent = g.parent_id.clone();
            self.refresh_progress(&mut inner, &parent);
        }
        if g.kind == GOAL_LONG_TERM && g.source == "user" {
            inner.append_event(WorldEvent {
                at: now,
                kind: "goal".into(),
                concept_id: g.concept_id.clone(),
                concept_name: g.title.clone(),
                summary: format!("goal ({}): {}", g.kind, g.title),
                ..Default::default()
            });
        }
        inner.goals.get(&id).cloned()
    }

    /// Changes a goal through `f` and records it as changed. A change of
    /// status to met/failed completes it (progress and completion time); the
    /// parent's progress follows.
    pub fn update_goal(&self, id: &str, f: impl FnOnce(&mut Goal)) -> Option<Goal> {
        if id.is_empty() {
            return None;
        }
        let mut inner = self.lock();
        let (before, parent_id, kind, status, concept_id, title) = {
            let g = inner.goals.get_mut(id)?;
            let before = g.status.clone();
            f(g);
            g.updated_at = Utc::now();
            if g.status != before {
                match g.status.as_str() {
                    GOAL_MET => {
                        g.progress = 1.0;
                        g.completed_at = Utc::now();
                    }
                    GOAL_FAILED | GOAL_ABANDONED => {
                        g.completed_at = Utc::now();
                    }
                    _ => {
                        g.completed_at = zero_time();
                    }
                }
            }
            (before, g.parent_id.clone(), g.kind.clone(), g.status.clone(), g.concept_id.clone(), g.title.clone())
        };
        inner.goal_dirty.insert(id.to_string());
        inner.goal_removed.remove(id);
        if !parent_id.is_empty() {
            self.refresh_progress(&mut inner, &parent_id);
        }
        if status != before && kind == GOAL_LONG_TERM && (status == GOAL_MET || status == GOAL_FAILED) {
            let event_kind = if status == GOAL_FAILED { "goal-missed" } else { "goal-met" };
            let updated_at = inner.goals.get(id).map(|g| g.updated_at).unwrap_or_else(Utc::now);
            inner.append_event(WorldEvent {
                at: updated_at,
                kind: event_kind.into(),
                concept_id,
                concept_name: title.clone(),
                summary: format!("{}: {}", status, title),
                ..Default::default()
            });
        }
        inner.goals.get(id).cloned()
    }

    /// Moves a goal to a status, noting why.
    pub fn set_goal_status(&self, id: &str, status: &str, note: &str) -> Option<Goal> {
        let note = note.to_string();
        self.update_goal(id, |g| {
            g.status = status.to_string();
            if !note.is_empty() {
                g.evidence = merge_unique(&g.evidence, std::slice::from_ref(&note));
            }
        })
    }

    /// Marks a goal met, with the evidence that confirmed it.
    pub fn complete_goal(&self, id: &str, evidence: &str) -> Option<Goal> {
        self.set_goal_status(id, GOAL_MET, evidence)
    }

    /// Marks a goal failed, with what went wrong.
    pub fn fail_goal(&self, id: &str, evidence: &str) -> Option<Goal> {
        self.set_goal_status(id, GOAL_FAILED, evidence)
    }

    /// Returns a goal by id.
    pub fn get_goal(&self, id: &str) -> Option<Goal> {
        if id.is_empty() {
            return None;
        }
        self.lock().goals.get(id).cloned()
    }

    /// Returns all goals, live ones first: active and in-progress by priority
    /// and importance, then waiting, then finished by recency.
    pub fn goals_list(&self) -> Vec<Goal> {
        let inner = self.lock();
        let now = Utc::now();
        let mut out: Vec<Goal> = inner
            .goals
            .values()
            .filter(|g| is_zero_time(&g.expires_at) || now <= g.expires_at || g.kind == GOAL_LONG_TERM)
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            let ri = goal_rank(&a.status);
            let rj = goal_rank(&b.status);
            if ri != rj {
                return ri.cmp(&rj);
            }
            if a.priority != b.priority {
                return b.priority.total_cmp(&a.priority);
            }
            if a.importance != b.importance {
                return b.importance.total_cmp(&a.importance);
            }
            b.updated_at.cmp(&a.updated_at)
        });
        out
    }

    /// Returns the subgoals of a goal in creation order.
    pub fn child_goals(&self, parent_id: &str) -> Vec<Goal> {
        if parent_id.is_empty() {
            return Vec::new();
        }
        let inner = self.lock();
        let mut out: Vec<Goal> = inner.goals.values().filter(|g| g.parent_id == parent_id).cloned().collect();
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        out
    }

    /// Returns the goals still in play (active, in-progress, waiting,
    /// blocked).
    pub fn active_goals(&self) -> Vec<Goal> {
        self.goals_of(|g| is_open_status(&g.status))
    }

    /// Returns the long-term goals (active first).
    pub fn long_term_goals(&self) -> Vec<Goal> {
        self.goals_of(|g| g.kind == GOAL_LONG_TERM)
    }

    /// Returns the short-term, task and subgoal goals still in play.
    pub fn short_term_goals(&self) -> Vec<Goal> {
        self.goals_of(|g| {
            g.kind != GOAL_LONG_TERM && is_open_status(&g.status)
        })
    }

    fn goals_of(&self, matches: impl Fn(&Goal) -> bool) -> Vec<Goal> {
        let inner = self.lock();
        let now = Utc::now();
        let mut out: Vec<Goal> = inner
            .goals
            .values()
            .filter(|g| matches(g))
            .filter(|g| is_zero_time(&g.expires_at) || now <= g.expires_at || g.kind == GOAL_LONG_TERM)
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            if a.priority != b.priority {
                return b.priority.total_cmp(&a.priority);
            }
            b.updated_at.cmp(&a.updated_at)
        });
        out
    }

    /// Returns the next goal that can be continued: a short-term, task or
    /// subgoal (then a long-term goal) still in play whose command the local
    /// resolver understands. It is what "continue" runs.
    pub fn resumable_goal(&self, g: Option<&Graph>) -> Option<Goal> {
        let mut list: Vec<Goal> = {
            let inner = self.lock();
            let now = Utc::now();
            inner
                .goals
                .values()
                .filter(|goal| !goal.command.is_empty())
                .filter(|goal| is_open_status(&goal.status))
                .filter(|goal| is_zero_time(&goal.expires_at) || now <= goal.expires_at || goal.kind == GOAL_LONG_TERM)
                .cloned()
                .collect()
        };
        list.sort_by(|a, b| {
            let ri = resume_kind_rank(&a.kind);
            let rj = resume_kind_rank(&b.kind);
            if ri != rj {
                return ri.cmp(&rj);
            }
            if a.priority != b.priority {
                return b.priority.total_cmp(&a.priority);
            }
            b.updated_at.cmp(&a.updated_at)
        });
        for goal in list {
            if is_resume_request(&goal.command) {
                continue;
            }
            let g = match g {
                None => return Some(goal),
                Some(g) => g,
            };
            if calc_expr(&goal.command).is_some() {
                return Some(goal);
            }
            if resolve_local_ctx(g, &goal.command, &ResolveContext::default()).is_some() {
                return Some(goal);
            }
        }
        None
    }

    /// Recomputes a parent's progress from the children that are not
    /// abandoned; a parent whose children are all met is met itself (unless
    /// it failed or was abandoned), and a recurring long-term goal stays
    /// active.
    fn refresh_progress(&self, inner: &mut MemoryInner, id: &str) {
        let mut seen: HashSet<String> = HashSet::new();
        let mut cur = id.to_string();
        while !cur.is_empty() && !seen.contains(&cur) {
            seen.insert(cur.clone());
            let (parent_id, kind, recurring, concept_id, title) = match inner.goals.get(&cur) {
                Some(g) => (g.parent_id.clone(), g.kind.clone(), g.recurring, g.concept_id.clone(), g.title.clone()),
                None => return,
            };
            let mut total = 0i32;
            let mut met = 0i32;
            for k in inner.goals.values() {
                if k.parent_id != cur || k.status == GOAL_ABANDONED {
                    continue;
                }
                total += 1;
                if k.status == GOAL_MET {
                    met += 1;
                }
            }
            if total > 0 {
                let p = round_to(met as f64 / total as f64, 3);
                let mut became_met = false;
                if let Some(g) = inner.goals.get_mut(&cur) {
                    if g.progress != p {
                        g.progress = p;
                        g.updated_at = Utc::now();
                        inner.goal_dirty.insert(cur.clone());
                        inner.goal_removed.remove(&cur);
                    }
                }
                let status = inner.goals.get(&cur).map(|g| g.status.clone()).unwrap_or_default();
                if met == total && status != GOAL_FAILED && status != GOAL_ABANDONED && status != GOAL_MET {
                    if kind != GOAL_LONG_TERM || !recurring {
                        if let Some(g) = inner.goals.get_mut(&cur) {
                            g.status = GOAL_MET.to_string();
                            g.completed_at = Utc::now();
                        }
                        inner.goal_dirty.insert(cur.clone());
                        inner.goal_removed.remove(&cur);
                        became_met = true;
                    }
                }
                if became_met && kind == GOAL_LONG_TERM {
                    let updated_at = inner.goals.get(&cur).map(|g| g.updated_at).unwrap_or_else(Utc::now);
                    inner.append_event(WorldEvent {
                        at: updated_at,
                        kind: "goal-met".into(),
                        concept_id,
                        concept_name: title.clone(),
                        summary: format!("met: {}", title),
                        ..Default::default()
                    });
                }
            }
            cur = parent_id;
        }
    }

    /// Creates a goal from a stated goal, or updates the one already there
    /// with the same words: horizons, priority and recurrence merge, and the
    /// task is linked to it. Returns the goal (None when the mention is
    /// empty).
    pub fn ensure_goal_mention(&self, gm: &GoalMention, task_id: &str) -> Option<Goal> {
        let title = gm.text.trim().to_string();
        if title.is_empty() {
            return None;
        }
        let norm = tokenize(&title).join(" ").to_lowercase();
        let existing_id = {
            let inner = self.lock();
            inner
                .goals
                .values()
                .filter(|g| g.kind == GOAL_LONG_TERM || g.kind == GOAL_SHORT_TERM)
                .find(|g| tokenize(&g.title).join(" ").eq_ignore_ascii_case(&norm))
                .map(|g| g.id.clone())
        };
        if let Some(id) = existing_id {
            let gm = gm.clone();
            let task_id = task_id.to_string();
            return self.update_goal(&id, move |g| {
                if gm.kind == GOAL_LONG_TERM {
                    g.kind = GOAL_LONG_TERM.to_string();
                    g.expires_at = zero_time();
                }
                g.recurring = g.recurring || gm.recurring;
                if !gm.horizon.is_empty() {
                    g.horizon = gm.horizon.clone();
                }
                if gm.priority > g.priority {
                    g.priority = gm.priority;
                }
                if !task_id.is_empty() {
                    g.task_ids = merge_unique(&g.task_ids, std::slice::from_ref(&task_id));
                }
                if g.status == GOAL_MET && g.recurring {
                    g.status = GOAL_ACTIVE.to_string();
                    g.completed_at = zero_time();
                }
            });
        }
        let status = if gm.horizon == "later" { GOAL_WAITING } else { GOAL_ACTIVE };
        let cmd = if !gm.stated { title.clone() } else { String::new() };
        self.create_goal(Goal {
            kind: gm.kind.clone(),
            title,
            command: cmd,
            horizon: gm.horizon.clone(),
            recurring: gm.recurring,
            priority: gm.priority,
            importance: 0.75,
            confidence: 0.75,
            status: status.to_string(),
            source: "user".into(),
            task_ids: vec![task_id.to_string()],
            ..Default::default()
        })
    }

    /// Turns the semantic reading of a message into memory: stated goals
    /// become goals, preferences, constraints and requests to remember become
    /// durable semantic elements, feedback is kept, and the important elements
    /// of the message are remembered with their importance. It returns the
    /// goals it created or updated.
    pub fn apply_semantics(&self, f: &SemanticFrame, task_id: &str, episode_id: &str) -> Vec<Goal> {
        let _ = episode_id;
        let mut created: Vec<Goal> = Vec::new();
        for gm in &f.goals {
            if let Some(g) = self.ensure_goal_mention(gm, task_id) {
                created.push(g);
            }
        }
        for pm in &f.preferences {
            let imp = 0.75 + 0.15 * pm.strength;
            let mut value = HashMap::new();
            value.insert("kind".to_string(), serde_json::json!(pm.kind));
            value.insert("value".to_string(), serde_json::json!(pm.value));
            value.insert("alternative".to_string(), serde_json::json!(pm.alternative));
            self.remember_element(SemanticElement {
                kind: ELEM_PREFERENCE.into(),
                text: pm.text.clone(),
                value: Some(serde_json::Value::Object(value.into_iter().collect())),
                importance: imp,
                confidence: 0.85,
                source: "user".into(),
                tier: TIER_LONG.into(),
                task_ids: vec![task_id.to_string()],
                ..Default::default()
            });
        }
        for cm in &f.constraints {
            let (tier, imp) = if cm.strict { (TIER_LONG, 0.92) } else { (TIER_SHORT, 0.78) };
            let mut value = HashMap::new();
            value.insert("actionId".to_string(), serde_json::json!(cm.action_id));
            value.insert("action".to_string(), serde_json::json!(cm.action));
            value.insert("conceptId".to_string(), serde_json::json!(cm.concept_id));
            value.insert("object".to_string(), serde_json::json!(cm.object));
            value.insert("strict".to_string(), serde_json::json!(cm.strict));
            self.remember_element(SemanticElement {
                kind: ELEM_CONSTRAINT.into(),
                text: cm.text.clone(),
                concept_id: cm.concept_id.clone(),
                value: Some(serde_json::Value::Object(value.into_iter().collect())),
                importance: imp,
                confidence: 0.85,
                source: "user".into(),
                tier: tier.to_string(),
                task_ids: vec![task_id.to_string()],
                ..Default::default()
            });
        }
        if let Some(rem) = &f.remember {
            if rem.forgetting {
                self.forget_elements_matching(&rem.value);
            } else if !rem.value.is_empty() {
                let tier = if rem.permanent { TIER_LONG } else { TIER_SHORT };
                self.remember_element(SemanticElement {
                    kind: ELEM_INSTRUCTION.into(),
                    text: rem.value.clone(),
                    importance: 0.92,
                    confidence: 0.9,
                    source: "user".into(),
                    tier: tier.to_string(),
                    task_ids: vec![task_id.to_string()],
                    ..Default::default()
                });
                // "remember that my project folder is /root/projects" also
                // names a place: it is kept as a name → value fact, so a later
                // request can use it ("in my project folder" → "in
                // /root/projects") and a question about it can be answered
                // ("what is my favorite color?" → blue). Remembering the name
                // again with another value updates it and keeps the old value
                // in its revisions.
                if let Some((phrase, value)) = parse_remembered_kv(&rem.value) {
                    let key = format!("remembered:{}", content_tokens(&phrase).join(" "));
                    if key != "remembered:" {
                        self.remember_element(SemanticElement {
                            kind: ELEM_REMEMBERED.into(),
                            key,
                            text: phrase,
                            value: Some(serde_json::json!(value)),
                            importance: 0.92,
                            confidence: 0.9,
                            source: "user".into(),
                            tier: tier.to_string(),
                            task_ids: vec![task_id.to_string()],
                            ..Default::default()
                        });
                    }
                }
            }
        }
        if let Some(fb) = &f.feedback {
            self.remember_element(SemanticElement {
                kind: ELEM_FEEDBACK.into(),
                text: fb.text.clone(),
                value: Some(serde_json::json!({"verdict": fb.verdict, "correction": fb.correction})),
                importance: 0.6,
                confidence: 0.85,
                source: "user".into(),
                tier: TIER_SHORT.into(),
                task_ids: vec![task_id.to_string()],
                ..Default::default()
            });
        }
        for el in &f.elements {
            if matches!(
                el.role.as_str(),
                r if r == ROLE_GOAL || r == ROLE_PREFERENCE || r == ROLE_CONSTRAINT || r == ROLE_REMEMBER || r == ROLE_FEEDBACK
            ) {
                continue;
            }
            let tier = if el.durable && el.importance >= 0.6 { TIER_LONG } else { TIER_SHORT };
            self.remember_element(SemanticElement {
                kind: element_kind(&el.role).to_string(),
                text: el.text.clone(),
                concept_id: el.concept_id.clone(),
                importance: el.importance,
                confidence: 0.8,
                source: "user".into(),
                tier: tier.to_string(),
                task_ids: vec![task_id.to_string()],
                ..Default::default()
            });
        }
        created
    }

    /// Links a task to the long-term and short-term goals it works toward, by
    /// the concept and action it names or by the words it shares with the
    /// goal. The goal's task list grows and an active goal becomes in-progress
    /// (a recurring goal that was met opens again). It returns the goals
    /// matched.
    pub fn link_task_to_goals(&self, task_id: &str, episode_id: &str, f: &SemanticFrame) -> Vec<Goal> {
        let mut toks = content_tokens(&f.text);
        if let Some(intent) = &f.intent {
            toks = merge_unique(&toks, &content_tokens(&intent.concept_name));
        }
        for s in [&f.roles.name, &f.roles.path, &f.roles.query, &f.roles.text, &f.roles.value] {
            toks = merge_unique(&toks, &content_tokens(s));
        }
        let text_norm = tokenize(&f.text).join(" ").to_lowercase();
        let mut inner = self.lock();
        let mut out: Vec<Goal> = Vec::new();
        let ids: Vec<String> = inner.goals.keys().cloned().collect();
        for id in ids {
            let (matched, is_recurring_met) = {
                let g = &inner.goals[&id];
                if g.kind != GOAL_LONG_TERM && g.kind != GOAL_SHORT_TERM {
                    continue;
                }
                if g.status == GOAL_ABANDONED || g.status == GOAL_FAILED {
                    continue;
                }
                if !goal_matches(g, f, &toks, &text_norm) {
                    continue;
                }
                (true, g.status == GOAL_MET && g.recurring)
            };
            if !matched {
                continue;
            }
            let g = inner.goals.get_mut(&id).expect("goal exists");
            g.task_ids = merge_unique(&g.task_ids, &[task_id.to_string()]);
            if !episode_id.is_empty() {
                g.episode_ids = merge_unique(&g.episode_ids, &[episode_id.to_string()]);
            }
            if is_recurring_met {
                g.status = GOAL_ACTIVE.to_string();
                g.completed_at = zero_time();
            }
            if g.status == GOAL_ACTIVE || g.status == GOAL_WAITING {
                g.status = GOAL_IN_PROGRESS.to_string();
            }
            g.updated_at = Utc::now();
            let out_goal = g.clone();
            inner.goal_dirty.insert(id.clone());
            inner.goal_removed.remove(&id);
            out.push(out_goal);
        }
        out
    }

    /// Drops expired transient goals and, above the cap, the oldest finished
    /// ones first, then the least important.
    fn prune_goals(&self, inner: &mut MemoryInner, now: DateTime<Utc>) {
        let expired: Vec<String> = inner
            .goals
            .iter()
            .filter(|(_, g)| g.kind != GOAL_LONG_TERM && !is_zero_time(&g.expires_at) && now > g.expires_at)
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired {
            inner.goal_removed.insert(id.clone());
            inner.goals.remove(&id);
            inner.goal_dirty.remove(&id);
        }
        if inner.goals.len() <= MAX_GOALS {
            return;
        }
        let mut list: Vec<(String, bool, f64)> = inner
            .goals
            .iter()
            .map(|(id, g)| {
                let done = g.status == GOAL_MET || g.status == GOAL_FAILED || g.status == GOAL_ABANDONED;
                (id.clone(), done, g.importance + g.priority * 0.2)
            })
            .collect();
        list.sort_by(|a, b| {
            if a.1 != b.1 {
                return b.1.cmp(&a.1); // finished goals go first
            }
            a.2.total_cmp(&b.2)
        });
        let drop_n = list.len() - MAX_GOALS;
        for (id, _, _) in list.into_iter().take(drop_n) {
            if inner.goals.contains_key(&id) {
                inner.goal_removed.insert(id.clone());
            }
            inner.goals.remove(&id);
            inner.goal_dirty.remove(&id);
        }
    }
}

/// goalRank orders goals in lists: live ones before waiting, failed and met.
pub fn goal_rank(status: &str) -> i32 {
    match status {
        GOAL_IN_PROGRESS => 0,
        GOAL_ACTIVE => 1,
        GOAL_BLOCKED => 2,
        GOAL_WAITING => 3,
        GOAL_FAILED => 4,
        GOAL_MET => 5,
        _ => 6,
    }
}

/// The statuses of a goal still in play.
pub fn is_open_status(status: &str) -> bool {
    status == GOAL_ACTIVE || status == GOAL_IN_PROGRESS || status == GOAL_WAITING || status == GOAL_BLOCKED
}

fn resume_kind_rank(kind: &str) -> i32 {
    match kind {
        GOAL_SUBGOAL => 0,
        GOAL_TASK => 1,
        GOAL_SHORT_TERM => 2,
        _ => 3,
    }
}

/// goalMatches reports whether a task works toward a goal: the goal's content
/// words are mostly in the task, or the task names the goal's words, or it
/// does the goal's action on the goal's concept.
fn goal_matches(g: &Goal, f: &SemanticFrame, task_toks: &[String], text_norm: &str) -> bool {
    let title_norm = tokenize(&g.title).join(" ").to_lowercase();
    if title_norm.is_empty() {
        return false;
    }
    if !text_norm.is_empty() && (text_norm.contains(&title_norm) || title_norm.contains(text_norm)) {
        return true;
    }
    let goal_toks = content_tokens(&g.title);
    if goal_toks.is_empty() {
        return false;
    }
    let mut in_task: HashSet<&str> = HashSet::new();
    for w in task_toks {
        in_task.insert(w.as_str());
    }
    let mut hits = 0usize;
    for w in &goal_toks {
        for t in &in_task {
            if w == t || (w.chars().count() >= 3 && (t.contains(w.as_str()) || w.contains(*t))) {
                hits += 1;
                break;
            }
        }
    }
    let ratio = hits as f64 / goal_toks.len() as f64;
    if ratio >= 0.5 || (hits >= 2 && ratio >= 0.34) {
        return true;
    }
    if let Some(intent) = &f.intent {
        let concept_match = !g.concept_id.is_empty() && (intent.concept_id == g.concept_id || intent.act_on == g.concept_id);
        let action_match = !g.action_id.is_empty() && intent.action_id == g.action_id;
        if concept_match && (action_match || g.action_id.is_empty()) {
            return true;
        }
    }
    false
}

fn re_resume() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^\s*(?:please\s+)?(?:continue|resume|carry\s+on|keep\s+going|go\s+on|proceed|next(?:\s+step)?|do\s+the\s+next\s+(?:thing|step|task))(?:\s+(?:please|now|where\s+i\s+left\s+off))?\s*[?.!]*\s*$")
            .expect("valid regex")
    })
}

/// Reports whether a message asks to continue what was left undone
/// ("continue", "resume", "what's next", "next step").
pub fn is_resume_request(text: &str) -> bool {
    re_resume().is_match(text.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{FakeReporter, TempDir, new_test_space};
    use std::time::Duration;

    fn meta() -> RevisionMeta {
        RevisionMeta::default()
    }

    #[test]
    fn goal_tree_and_progress() {
        let m = ConceptMemory::new();
        let parent = m
            .create_goal(Goal {
                kind: GOAL_TASK.into(),
                title: "tidy the desktop".into(),
                command: "tidy the desktop".into(),
                status: GOAL_IN_PROGRESS.into(),
                source: "engine".into(),
                ..Default::default()
            })
            .expect("parent");
        assert!(parent.id.is_empty() == false && parent.progress == 0.0, "parent = {:?}", parent);
        let sub1 = m
            .create_goal(Goal {
                kind: GOAL_SUBGOAL.into(),
                parent_id: parent.id.clone(),
                title: "close the terminal".into(),
                command: "close the terminal".into(),
                status: GOAL_IN_PROGRESS.into(),
                source: "engine".into(),
                ..Default::default()
            })
            .expect("sub1");
        let sub2 = m
            .create_goal(Goal {
                kind: GOAL_SUBGOAL.into(),
                parent_id: parent.id.clone(),
                title: "minimize the browser".into(),
                command: "minimize the browser".into(),
                status: GOAL_IN_PROGRESS.into(),
                source: "engine".into(),
                ..Default::default()
            })
            .expect("sub2");
        let subs = m.child_goals(&parent.id);
        assert_eq!(subs.len(), 2, "children = {:?}", subs);
        m.complete_goal(&sub1.id, "terminal closed");
        let p = m.get_goal(&parent.id).expect("parent");
        assert!(
            (p.progress - 0.5).abs() < 1e-9 && p.status == GOAL_IN_PROGRESS,
            "parent after one child = {:?}",
            p
        );
        m.complete_goal(&sub2.id, "browser minimized");
        let p = m.get_goal(&parent.id).expect("parent");
        assert!(
            (p.progress - 1.0).abs() < 1e-9 && p.status == GOAL_MET && !is_zero_time(&p.completed_at),
            "parent after both children = {:?}",
            p
        );
    }

    #[test]
    fn long_term_goal_linking_and_progress() {
        let g = crate::seed_graph();
        let m = ConceptMemory::new();
        let f = parse_semantics(&g, "my goal is to organize my files");
        let created = m.apply_semantics(&f, "t1", "");
        assert!(
            created.len() == 1 && created[0].kind == GOAL_LONG_TERM,
            "long-term goal = {:?}",
            created
        );
        let lt = created[0].clone();
        let task_frame = parse_semantics(&g, "search for files in Documents");
        let linked = m.link_task_to_goals("t1", "ep-1", &task_frame);
        assert!(
            linked.len() == 1 && linked[0].id == lt.id && linked[0].status == GOAL_IN_PROGRESS,
            "linked = {:?} (task frame intent {:?})",
            linked,
            task_frame.intent
        );
        assert!(linked[0].task_ids.iter().any(|t| t == "t1"), "task id not recorded: {:?}", linked[0].task_ids);
        // The task goal becomes a subgoal of the long-term one: completing it
        // finishes the long-term goal.
        let sub = m
            .create_goal(Goal {
                kind: GOAL_TASK.into(),
                parent_id: lt.id.clone(),
                title: "search for files in Documents".into(),
                command: "search for files in Documents".into(),
                status: GOAL_IN_PROGRESS.into(),
                source: "engine".into(),
                task_ids: vec!["t1".into()],
                ..Default::default()
            })
            .expect("sub goal");
        m.complete_goal(&sub.id, "found 2 files");
        let got = m.get_goal(&lt.id).expect("long-term goal");
        assert!(got.status == GOAL_MET && got.progress == 1.0, "long-term goal after its task = {:?}", got);
        // An unrelated task does not link to it.
        let l = m.link_task_to_goals("t2", "", &parse_semantics(&g, "open the calculator"));
        assert!(l.is_empty(), "unrelated task linked to {:?}", l);
    }

    #[test]
    fn recurring_goal_stays_active() {
        let g = crate::seed_graph();
        let m = ConceptMemory::new();
        let created = m.apply_semantics(&parse_semantics(&g, "remember to back up my documents every Friday"), "t1", "");
        assert!(
            created.len() == 1 && created[0].recurring && created[0].kind == GOAL_LONG_TERM,
            "recurring goal = {:?}",
            created
        );
        let lt = created[0].clone();
        let linked = m.link_task_to_goals("t2", "", &parse_semantics(&g, "copy my documents to the backup drive"));
        assert_eq!(linked.len(), 1, "recurring goal not linked: {:?}", linked);
        let sub = m
            .create_goal(Goal {
                kind: GOAL_TASK.into(),
                parent_id: lt.id.clone(),
                title: "copy my documents".into(),
                status: GOAL_IN_PROGRESS.into(),
                source: "engine".into(),
                ..Default::default()
            })
            .expect("sub goal");
        m.complete_goal(&sub.id, "copied");
        let got = m.get_goal(&lt.id).expect("recurring goal");
        assert!(got.status != GOAL_MET, "a recurring goal must not be done forever: {:?}", got);
        assert_eq!(got.progress, 1.0, "recurring progress = {}", got.progress);
        // Next week's task is linked again and the goal is in progress.
        let again = m.link_task_to_goals("t3", "", &parse_semantics(&g, "copy my documents to the backup drive"));
        assert!(
            again.len() == 1 && again[0].status == GOAL_IN_PROGRESS,
            "next occurrence = {:?}",
            again
        );
    }

    #[test]
    fn goal_mention_dedupe() {
        let g = crate::seed_graph();
        let m = ConceptMemory::new();
        m.apply_semantics(&parse_semantics(&g, "my goal is to organize my files"), "t1", "");
        let created = m.apply_semantics(&parse_semantics(&g, "my goal is to organize my files"), "t2", "");
        assert_eq!(created.len(), 1, "created = {:?}", created);
        let long = m.long_term_goals();
        assert_eq!(long.len(), 1, "the same goal stored twice: {:?}", long);
        assert_eq!(long[0].task_ids.len(), 2, "task ids = {:?}", long[0].task_ids);
    }

    #[test]
    fn resumable_goal() {
        let g = crate::seed_graph();
        let m = ConceptMemory::new();
        let waiting = m
            .create_goal(Goal {
                kind: GOAL_SHORT_TERM.into(),
                title: "open firefox later".into(),
                command: "open firefox".into(),
                status: GOAL_WAITING.into(),
                source: "user".into(),
                ..Default::default()
            })
            .expect("waiting goal");
        let got = m.resumable_goal(Some(&g)).expect("resumable goal");
        assert_eq!(got.id, waiting.id, "resumable = {:?}, want {:?}", got, waiting);
        // A goal whose command the resolver cannot map is not resumable.
        let m2 = ConceptMemory::new();
        m2.create_goal(Goal {
            kind: GOAL_SHORT_TERM.into(),
            title: "organize my life".into(),
            command: "organize my life".into(),
            status: GOAL_WAITING.into(),
            source: "user".into(),
            ..Default::default()
        });
        assert!(m2.resumable_goal(Some(&g)).is_none(), "unresolvable command resumed");
        for text in ["continue", "resume", "carry on", "keep going", "next step"] {
            assert!(is_resume_request(text), "{:?} should ask to resume", text);
        }
        for text in ["continue reading", "open the next window", "resume the download", "what's next?", "what should I do next?"] {
            assert!(!is_resume_request(text), "{:?} is not a resume request", text);
        }
        // "what's next?" asks about the next goal instead of running it.
        let q = parse_question("what's next?", "", "").expect("question");
        assert!(q.kind == "goal" && q.query == "next", "what's next? question = {:?}", q);
    }

    #[test]
    fn resume_request_picks_goal_and_links_it() {
        let s = new_test_space();
        s.memory().apply_semantics(&parse_semantics(s.graph(), "remember to update the system later"), "t1", "");
        // The reminder is a waiting short-term goal with a runnable command.
        let (res, _msg) = resume_request(&s);
        let Some((cmd, goal)) = res else {
            panic!("resume_request returned nothing");
        };
        assert!(!cmd.is_empty(), "resume_request command is empty");
        assert_eq!(goal.status, GOAL_IN_PROGRESS, "resumed goal status = {}, want in-progress", goal.status);
        // With nothing left to resume the message says what goals there are.
        let s2 = new_test_space();
        let (res2, msg) = resume_request(&s2);
        assert!(res2.is_none() && msg.contains("No goals"), "empty resume = ok={} msg={:?}", res2.is_some(), msg);
    }

    #[test]
    fn goal_persistence_and_resume_across_restart() {
        let g = crate::seed_graph();
        let dir = TempDir::new("goals-restart");
        let path = dir.join("space.db");
        let _ = meta();
        let s = open(&path, "").expect("open");
        let m = s.memory();
        let created = m.apply_semantics(&parse_semantics(&g, "my goal is to organize my files"), "t1", "");
        assert_eq!(created.len(), 1, "created = {:?}", created);
        let waiting = m
            .create_goal(Goal {
                kind: GOAL_SHORT_TERM.into(),
                title: "update the system later".into(),
                command: "update the system".into(),
                status: GOAL_WAITING.into(),
                source: "user".into(),
                ..Default::default()
            })
            .expect("waiting goal");
        s.close().expect("close");
        let s2 = open(&path, "").expect("reopen");
        let m2 = s2.memory();
        let long = m2.long_term_goals();
        assert!(
            long.len() == 1 && long[0].id == created[0].id,
            "long-term goals after restart = {:?}",
            long
        );
        let got = m2.resumable_goal(Some(s2.graph().as_ref())).expect("resumable after restart");
        assert!(
            got.id == waiting.id && got.command == "update the system",
            "resumable after restart = {:?}",
            got
        );
        let _ = s2.close();
    }

    #[test]
    fn goal_and_memory_questions_answered() {
        let s = new_test_space();
        let m = s.memory();
        let g = s.graph();
        m.apply_semantics(&parse_semantics(g, "my goal is to organize my files"), "t1", "");
        m.apply_semantics(&parse_semantics(g, "remember that the spare key is under the blue pot"), "t1", "");
        m.apply_semantics(&parse_semantics(g, "never close the terminal"), "t1", "");
        let rep = FakeReporter::new();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "q1".into(),
            request: "what are my goals?".into(),
            reporter: Some(rep.clone()),
            no_sentinel: true,
            ..Default::default()
        });

        let ans = r.goal_answer(&Question { kind: "goal".into(), ..Default::default() });
        assert!(ans.contains("organize my files") && ans.contains("Long-term goals"), "goal answer = {:?}", ans);
        let ans = r.memory_answer(&Question {
            kind: "memory".into(),
            text: "what did I ask you to remember?".into(),
            ..Default::default()
        });
        assert!(
            ans.contains("spare key") && ans.contains("never close the terminal"),
            "memory answer = {:?}",
            ans
        );
        let ans = r.memory_answer(&Question {
            kind: "memory".into(),
            text: "what do you know about the spare key?".into(),
            ..Default::default()
        });
        assert!(ans.contains("spare key"), "recall answer = {:?}", ans);
        // After a task, "what was I doing?" reports it.
        r.ep_mut().request = "open the calculator".into();
        r.ep_mut().target = Some(Box::new(Resolution {
            concept_id: "desktop.calculator".into(),
            action_id: "act.open".into(),
            ..Default::default()
        }));
        r.ep_mut().outcome = STATUS_COMPLETED.into();
        r.ep_mut().summary = "calculator opened".into();
        r.record_task_memory();
        let ans = r.memory_answer(&Question {
            kind: "memory".into(),
            text: "what was I doing?".into(),
            ..Default::default()
        });
        assert!(
            ans.contains("open the calculator") && ans.contains("calculator opened"),
            "last task answer = {:?}",
            ans
        );
        let ans = r.goal_answer(&Question { kind: "goal".into(), query: "next".into(), ..Default::default() });
        assert!(
            ans.contains("Next:") || ans.contains("goals") || ans.contains("No goals"),
            "next answer = {:?}",
            ans
        );
    }

    #[test]
    fn finish_semantic_task() {
        let s = new_test_space();
        let msg = "remember that the printer is on the second floor";
        let frame = parse_semantics(s.graph(), msg);
        assert!(semantic_only_kind(&frame), "frame kind = {}, want semantic-only", frame.kind);
        finish_semantic_task(&s, "t-remember", msg, Some(frame), "").expect("finish_semantic_task");
        let ins = s.memory().elements_of_kind(ELEM_INSTRUCTION);
        assert!(
            ins.len() == 1 && ins[0].text.contains("printer") && ins[0].tier == TIER_LONG,
            "remembered elements = {:?}",
            ins
        );
        let tl = s.memory().snapshot().timeline;
        assert!(
            tl.len() >= 2 && tl[tl.len() - 1].kind == "task-end" && tl[0].kind == "task-start",
            "timeline not bracketed: {:?}",
            tl
        );
        let note = tl[tl.len() - 1].note.clone();
        assert!(note.contains("Remembered"), "confirmation = {:?}", note);

        // A goal statement creates a goal and answers without acting.
        let msg2 = "my goal is to organize my files";
        let frame2 = parse_semantics(s.graph(), msg2);
        finish_semantic_task(&s, "t-goal", msg2, Some(frame2), "").expect("finish_semantic_task(goal)");
        let long = s.memory().long_term_goals();
        assert!(
            long.len() == 1 && long[0].title.contains("organize my files"),
            "long-term goals = {:?}",
            long
        );
        let tl = s.memory().snapshot().timeline;
        let note2 = tl[tl.len() - 1].note.clone();
        assert!(note2.contains("Goal noted"), "goal confirmation = {:?}", note2);
    }

    #[test]
    fn stored_constraint_blocks_forbidden_action() {
        let s = new_test_space();
        let g = s.graph();
        s.memory().apply_semantics(&parse_semantics(g, "never close the terminal"), "t1", "");
        let c = s
            .memory()
            .constraint_blocks("act.close", "desktop.terminal")
            .expect("constraint should block closing the terminal");
        assert!(c.text.contains("terminal"), "constraint text = {:?}", c.text);
        assert!(s.memory().constraint_blocks("act.close", "desktop.window").is_none(), "constraint must not block closing another window");
        assert!(s.memory().constraint_blocks("act.open", "desktop.terminal").is_none(), "constraint must not block opening the terminal");
        // The runner refuses the forbidden command before touching the screen.
        let rep = FakeReporter::new();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "t2".into(),
            request: "close the terminal".into(),
            reporter: Some(rep.clone()),
            no_sentinel: true,
            ..Default::default()
        });
        let _ = r.run(&Ctx::background());
        assert!(
            rep.status() == STATUS_BROKEN && rep.detail().contains("never close the terminal"),
            "status={:?} detail={:?}",
            rep.status(),
            rep.detail()
        );
        // Forgetting the constraint lets the command through again (to the point
        // where it needs a screen).
        let n = s.memory().forget_elements_matching("terminal");
        assert_ne!(n, 0, "constraint not forgotten");
        assert!(s.memory().constraint_blocks("act.close", "desktop.terminal").is_none(), "constraint still blocks after forgetting");
    }

    #[test]
    fn goal_expiry_prunes_transient_only() {
        let m = ConceptMemory::new();
        let old = m
            .create_goal(Goal {
                kind: GOAL_SUBGOAL.into(),
                title: "old step".into(),
                status: GOAL_FAILED.into(),
                source: "engine".into(),
                ..Default::default()
            })
            .expect("old step");
        let long = m
            .create_goal(Goal {
                kind: GOAL_LONG_TERM.into(),
                title: "forever goal".into(),
                status: GOAL_ACTIVE.into(),
                source: "user".into(),
                ..Default::default()
            })
            .expect("forever goal");
        {
            let mut inner = m.lock();
            let past = Utc::now() - chrono::Duration::hours(1);
            inner.goals.get_mut(&old.id).expect("old").expires_at = past;
            inner.goals.get_mut(&long.id).expect("long").expires_at = past; // even if set, a long-term goal never expires
            let now = Utc::now();
            m.prune_goals(&mut inner, now);
        }
        assert!(m.get_goal(&old.id).is_none(), "expired transient goal was kept");
        assert!(m.get_goal(&long.id).is_some(), "long-term goal was pruned");
    }

    #[test]
    fn goal_id_num_parses_generated_ids() {
        assert_eq!(goal_id_num("goal-7"), Some(7));
        assert_eq!(goal_id_num("goal-x"), None);
        assert_eq!(goal_id_num("other-1"), None);
    }
}
