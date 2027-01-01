//! Port of `backend/internal/execution-engine/concept-space/v1/mistake.go`.
//!
//! Mistakes: an action that did not reach its goal may still have done
//! something — the difference between "the expected state was not observed"
//! and "an unwanted state was caused" is the difference between a miss and a
//! mistake. A mistake is named as one, undone where the engine can, and the
//! way that caused it is weakened like any failed way — but the task is not
//! given up on.

use crate::*;

use chrono::Utc;
use std::collections::HashSet;
use std::time::Duration;

/// The goals whose nature is to make a window disappear.
pub const CLOSING_GOALS: &[&str] = &[
    "act.close",
    "act.minimize",
    "act.close-all",
    "act.close-others",
    "act.minimize-all",
    "act.show-desktop",
    "act.quit",
];

/// Reports whether a goal is one whose nature is to make a window disappear.
pub fn is_closing_goal(goal: &str) -> bool {
    CLOSING_GOALS.contains(&goal)
}

impl Runner {
    /// The application windows that were on screen before the action and are
    /// gone now (closed, not minimized), for an action that was not meant to
    /// close anything.
    pub fn lost_windows(&self, obs: Option<&Observation>, plan: &Plan) -> Vec<X11Window> {
        let obs = match obs {
            Some(o) if !is_closing_goal(&plan.goal) && !self.x11_before.is_empty() => o,
            _ => return Vec::new(),
        };
        let now: HashSet<u32> = x11_windows_of(obs).iter().map(|w| w.id).collect();
        let mut lost: Vec<X11Window> = Vec::new();
        for w in &self.x11_before {
            if w.id != 0 && w.app() && !w.minimized && !w.title.is_empty() && !now.contains(&w.id) {
                lost.push(w.clone());
            }
        }
        lost
    }

    /// Looks for what an action broke: a window it made disappear is reopened
    /// (its program is known to the concept space by the window's name), and
    /// what happened is reported. Returns `(note, corrected)`.
    pub fn correct_mistake(&mut self, ctx: &Ctx, res: &Resolution, plan: &Plan) -> (String, bool) {
        let _ = res;
        let obs = match self.observe(ctx, true) {
            Some(o) => o,
            None => return (String::new(), false),
        };
        let lost = self.lost_windows(Some(&obs), plan);
        if lost.is_empty() {
            return (String::new(), false);
        }
        let mut notes: Vec<String> = Vec::new();
        let mut corrected = true;
        let goal_verb = plan.goal.strip_prefix("act.").unwrap_or(&plan.goal).to_string();
        for w in lost {
            let cid = program_named_by(self.s.graph(), &w);
            let mut title = w.title.clone();
            if title.chars().count() > 40 {
                title = format!("{}…", title.chars().take(40).collect::<String>());
            }
            if cid.is_empty() || self.deps.actuator.is_none() {
                notes.push(format!(
                    "mistake: {:?} was closed by the {}, and it is not known how to reopen it",
                    title, goal_verb
                ));
                corrected = false;
                continue;
            }
            let mut name = cid.clone();
            if let Some(c) = self.s.graph().get(&cid) {
                if !c.name.is_empty() {
                    name = c.name.clone();
                }
            }
            self.event(
                "mistake",
                &cid,
                "x11.windows",
                &format!("the {} closed {:?} instead of {}ing it: reopened", goal_verb, title, goal_verb),
            );
            self.s
                .memory()
                .record_event("mistake", &cid, &name, &format!("{} closed {:?}; reopened", plan.goal, w.title), 0);
            if !self.reopen_program(ctx, &cid, &name) {
                corrected = false;
                notes.push(format!(
                    "mistake: {:?} was closed by the {}; reopening the {} failed",
                    title, goal_verb, name
                ));
                continue;
            }
            notes.push(format!(
                "mistake: {:?} was closed by the {} — the {} was reopened",
                title, goal_verb, name
            ));
        }
        (notes.join("; "), corrected)
    }

    /// Starts a program by its command and waits for one of its windows to be
    /// on screen again.
    pub fn reopen_program(&mut self, ctx: &Ctx, concept_id: &str, name: &str) -> bool {
        let cmds = self.commands_for(
            &Resolution { concept_id: concept_id.to_string(), act_on: concept_id.to_string(), action_id: "act.open".into(), concept_name: name.to_string(), ..Default::default() },
            &Plan { command: true, ..Default::default() },
        );
        if cmds.is_empty() {
            return false;
        }
        let act = match self.deps.actuator.clone() {
            Some(a) => a,
            None => return false,
        };
        if act.run(ctx, &cmds[0]).is_err() {
            return false;
        }
        let deadline = scaled_deadline(Duration::from_secs(6));
        while Utc::now() < deadline {
            if ctx.is_done() {
                return false;
            }
            sleep_ctx(ctx, Duration::from_millis(250));
            let obs = match self.observe(ctx, false) {
                Some(o) => o,
                None => return false,
            };
            for w in self.x11_program_windows(&obs, concept_id) {
                if !w.minimized {
                    self.event("self-correct", concept_id, "x11.windows", &format!("{} is on screen again ({})", name, w.title));
                    return true;
                }
            }
        }
        false
    }
}
