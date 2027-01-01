//! Port of `backend/internal/execution-engine/concept-space/v1/semantic_engine.go`.
//!
//! How the engine acts on the semantic reading of a message: a message that
//! only states something to keep (a goal, a preference, a constraint, a
//! request to remember, feedback) is applied to semantic memory and answered
//! instead of being done; a task's clauses become goals; and what a task named
//! is kept in memory for "what was I doing?" and "the folder I created".

use crate::*;
use std::sync::Arc;

/// semanticOnlyKind reports whether a message only states something to keep —
/// a goal, a preference, a constraint, a request to remember, feedback. Such
/// a message is applied to semantic memory and answered; nothing is done on
/// the desktop for it.
pub fn semantic_only_kind(f: &SemanticFrame) -> bool {
    matches!(f.kind.as_str(), SEM_GOAL | SEM_PREFERENCE | SEM_CONSTRAINT | SEM_REMEMBER | SEM_FEEDBACK)
}

/// semanticConfirmation is the answer to a message that was kept, not done:
/// it says what was remembered so the user knows it took.
pub fn semantic_confirmation(f: Option<&SemanticFrame>, created: &[Goal]) -> String {
    let Some(f) = f else {
        return "Noted.".to_string();
    };
    match f.kind.as_str() {
        SEM_REMEMBER => {
            if let Some(rm) = &f.remember {
                if rm.forgetting {
                    return format!("Forgotten: {}", rm.value);
                }
                if !rm.value.is_empty() {
                    return format!("Remembered: {}", rm.value);
                }
            }
            "Noted.".to_string()
        }
        SEM_PREFERENCE => match f.preferences.first() {
            Some(p) => format!("Preference remembered: {}.", p.text),
            None => "Preference remembered.".to_string(),
        },
        SEM_CONSTRAINT => match f.constraints.first() {
            Some(c) => format!("Understood — I will not do that: {}.", c.text),
            None => "Understood; that is noted as a constraint.".to_string(),
        },
        SEM_FEEDBACK => match &f.feedback {
            Some(fb) if fb.verdict == "right" => "Glad that was right.".to_string(),
            Some(fb) if fb.verdict == "stop" => "Stopped.".to_string(),
            _ => "Feedback noted.".to_string(),
        },
        SEM_GOAL => {
            let mut items: Vec<String> = Vec::new();
            for g in created.iter().take(4) {
                let mut label = "short-term".to_string();
                if g.kind == GOAL_LONG_TERM {
                    label = "long-term".to_string();
                }
                if g.recurring {
                    label += ", recurring";
                }
                items.push(format!("{} ({})", g.title, label));
            }
            if items.is_empty() {
                for gm in f.goals.iter().take(4) {
                    let label = if gm.kind == GOAL_LONG_TERM { "long-term" } else { "short-term" };
                    items.push(format!("{} ({})", gm.text, label));
                }
            }
            if items.is_empty() {
                return "Goal noted.".to_string();
            }
            format!("Goal noted: {}.", items.join("; "))
        }
        _ => "Noted.".to_string(),
    }
}

/// finishSemanticTask records a task that only deposited something in memory:
/// it is bracketed on the world timeline like any task, applied to semantic
/// memory between the brackets, and ends completed with the confirmation.
///
/// The Go function takes the task manager's `*executionengine.Task` and
/// `*Dependencies` (for the task id and the reporter). `th-engine` cannot see
/// the task crate (that crate depends on this one), so the task is named by
/// its id here and the task's own reporter is not attached to the runner;
/// the caller on the task side wraps the runner if it needs the report.
pub fn finish_semantic_task(s: &Arc<Space>, task_id: &str, request: &str, frame: Option<SemanticFrame>, msg: &str) -> anyhow::Result<()> {
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: task_id.to_string(),
        request: request.to_string(),
        context: request.to_string(),
        no_sentinel: true,
        ..Default::default()
    });
    let episode_id = r.ep.as_ref().map(|ep| ep.id.clone()).unwrap_or_default();
    if let Some(ep) = r.ep.as_mut() {
        ep.semantics = frame.map(Box::new);
    }
    r.s.memory().record_event("task-start", "", "", &format!("request: {request}"), 0);
    let empty = SemanticFrame::default();
    let semantics = r.ep.as_ref().and_then(|ep| ep.semantics.as_deref()).unwrap_or(&empty);
    let created = r.s.memory().apply_semantics(semantics, task_id, &episode_id);
    let msg = if msg.is_empty() { semantic_confirmation(Some(semantics), &created) } else { msg.to_string() };
    r.finish("completed", &msg)
}

/// resumeRequest returns the command a "continue"/"resume" message stands
/// for: the command of the next goal left undone (marked in-progress). When
/// there is none, the first item is `None` and the message says what the
/// remembered goals are.
pub fn resume_request(s: &Space) -> (Option<(String, Goal)>, String) {
    let m = s.memory();
    if let Some(g) = m.resumable_goal(Some(s.graph())) {
        let updated = m.update_goal(&g.id, |gg| gg.status = GOAL_IN_PROGRESS.to_string()).unwrap_or_else(|| g.clone());
        return (Some((g.command, updated)), String::new());
    }
    (None, goal_summary_text(Some(m)))
}

/// goalSummaryText is the plain-text answer to "what are my goals?".
pub fn goal_summary_text(m: Option<&ConceptMemory>) -> String {
    let Some(m) = m else {
        return "No goals are remembered yet.".to_string();
    };
    let long = m.long_term_goals();
    let short = m.short_term_goals();
    let mut parts: Vec<String> = Vec::new();
    if !long.is_empty() {
        let items: Vec<String> = long
            .iter()
            .take(6)
            .map(|g| format!("{} ({}{})", g.title, g.status, goal_progress_suffix(g)))
            .collect();
        parts.push(format!("Long-term goals: {}.", items.join("; ")));
    }
    if !short.is_empty() {
        let items: Vec<String> = short.iter().take(6).map(|g| format!("{} ({})", g.title, g.status)).collect();
        parts.push(format!("Short-term goals: {}.", items.join("; ")));
    }
    if parts.is_empty() {
        return "No goals are remembered yet.".to_string();
    }
    parts.join(" ")
}

/// goalProgressSuffix says how far a goal is ("42% done", "all steps done").
pub fn goal_progress_suffix(g: &Goal) -> String {
    if g.progress > 0.0 && g.progress < 1.0 {
        return format!(", {}% done", (g.progress * 100.0 + 0.5) as i64);
    }
    if g.progress >= 1.0 && g.status != GOAL_MET {
        return ", all steps done".to_string();
    }
    String::new()
}

/// taskGoalFor creates the goal of a task. A task that works toward a
/// long-term goal becomes one of its subgoals (so the long-term goal's
/// progress follows), and a recurring goal that was met opens again.
pub fn task_goal_for(s: &Space, task_id: &str, request: &str, frame: Option<&SemanticFrame>) -> Option<Goal> {
    if frame.is_some_and(|f| f.kind == SEM_QUESTION) {
        return None; // a question is not a task to achieve
    }
    let m = s.memory();
    let mut parent = String::new();
    if let Some(frame) = frame {
        for g in m.link_task_to_goals(task_id, "", frame) {
            if g.kind == GOAL_LONG_TERM {
                parent = g.id.clone();
                break;
            }
        }
    }
    let (imp, prio) = match frame {
        Some(f) => (round(clamp(f.importance, 0.3, 1.0), 3.0), round(clamp(f.importance, 0.3, 1.0), 3.0)),
        None => (0.5, 0.5),
    };
    let mut g = Goal {
        kind: GOAL_TASK.to_string(),
        parent_id: parent,
        title: request.to_string(),
        command: request.to_string(),
        status: GOAL_IN_PROGRESS.to_string(),
        priority: prio,
        importance: imp,
        source: "engine".to_string(),
        task_ids: vec![task_id.to_string()],
        ..Default::default()
    };
    if let Some(intent) = frame.and_then(|f| f.intent.as_ref()) {
        g.action_id = intent.action_id.clone();
        g.concept_id = intent.concept_id.clone();
        g.act_on = intent.act_on.clone();
    }
    m.create_goal(g)
}

/// subgoalFor makes one clause of a task a subgoal of the task goal. A clause
/// that states a goal already known by its words reuses that goal instead of
/// storing the same intent twice.
pub fn subgoal_for(s: &Space, task_id: &str, task_goal: Option<&Goal>, clause: &str, frame: Option<&SemanticFrame>) -> Option<Goal> {
    let task_goal = task_goal?;
    let m = s.memory();
    let norm_clause = tokenize(clause).join(" ").to_lowercase();
    if let Some(frame) = frame {
        for gm in &frame.goals {
            let norm_goal = tokenize(&gm.text).join(" ").to_lowercase();
            if norm_goal.is_empty() || !(norm_goal == norm_clause || norm_clause.contains(&norm_goal)) {
                continue;
            }
            for g in m.short_term_goals() {
                if tokenize(&g.title).join(" ").to_lowercase() != norm_goal {
                    continue;
                }
                m.update_goal(&g.id, |gg| {
                    gg.parent_id = task_goal.id.clone();
                    if gg.status == GOAL_ACTIVE || gg.status == GOAL_WAITING {
                        gg.status = GOAL_IN_PROGRESS.to_string();
                    }
                });
                if let Some(u) = m.get_goal(&g.id) {
                    return Some(u);
                }
            }
        }
    }
    let mut g = Goal {
        kind: GOAL_SUBGOAL.to_string(),
        parent_id: task_goal.id.clone(),
        title: clause.to_string(),
        command: clause.to_string(),
        status: GOAL_IN_PROGRESS.to_string(),
        priority: 0.5,
        importance: 0.5,
        source: "engine".to_string(),
        task_ids: vec![task_id.to_string()],
        ..Default::default()
    };
    if let Some(intent) = frame.and_then(|f| f.intent.as_ref()) {
        g.action_id = intent.action_id.clone();
        g.concept_id = intent.concept_id.clone();
        g.act_on = intent.act_on.clone();
    }
    m.create_goal(g)
}

/// completeGoalIf marks a goal met (nil-safe: a question has no goal).
pub fn complete_goal_if(m: Option<&ConceptMemory>, g: Option<&Goal>, evidence: &str) {
    if let (Some(m), Some(g)) = (m, g) {
        m.complete_goal(&g.id, evidence);
    }
}

/// failGoalIf marks a goal failed (nil-safe: a question has no goal).
pub fn fail_goal_if(m: Option<&ConceptMemory>, g: Option<&Goal>, evidence: &str) {
    if let (Some(m), Some(g)) = (m, g) {
        m.fail_goal(&g.id, evidence);
    }
}

impl Runner {
    /// recordTaskMemory keeps what the task was and what it named in semantic
    /// memory: "what was I doing?" / "the folder I created" have something
    /// to read afterwards.
    pub fn record_task_memory(&mut self) {
        let m = self.s.memory().clone();
        let Some(ep) = self.ep.as_mut() else {
            return;
        };
        let ep = &*ep;
        let (target, action) = match &ep.target {
            Some(t) => (t.concept_id.clone(), t.action_id.clone()),
            None => (String::new(), String::new()),
        };
        // A question is not a task the user gave: "what was I doing?" / "what
        // did you do?" still have the last thing that was asked of the engine.
        // The last task is durable (one element, always under the same key), so
        // the question is answered after a restart too.
        let is_question = ep.semantics.as_ref().is_some_and(|s| s.kind == SEM_QUESTION) || ep.target.as_ref().is_some_and(|t| t.action_id == "act.ask");
        if !is_question {
            m.remember_element(SemanticElement {
                kind: ELEM_TASK.to_string(),
                key: "last.task".to_string(),
                text: ep.request.clone(),
                value: Some(serde_json::json!({"outcome": ep.outcome, "summary": ep.summary, "conceptId": target, "actionId": action})),
                importance: 0.5,
                confidence: 0.9,
                source: "engine".to_string(),
                tier: TIER_LONG.to_string(),
                task_ids: vec![self.deps.task_id.clone()],
                ..Default::default()
            });
        }
        if let Some(res) = &ep.target {
            for k in ["name", "path", "query", "text", "value"] {
                let Some(v) = res.params.get(k).and_then(|v| v.as_str()) else {
                    continue;
                };
                if v.trim().is_empty() {
                    continue;
                }
                let (tier, imp) = match k {
                    "text" | "value" => (TIER_SHORT, 0.55),
                    _ => (TIER_LONG, 0.75),
                };
                m.remember_element(SemanticElement {
                    kind: ELEM_VALUE.to_string(),
                    text: v.to_string(),
                    concept_id: res.concept_id.clone(),
                    importance: imp,
                    confidence: 0.85,
                    source: "action".to_string(),
                    tier: tier.to_string(),
                    task_ids: vec![self.deps.task_id.clone()],
                    evidence: vec![format!("{} {k}", res.action_id)],
                    ..Default::default()
                });
            }
        }
    }
}
