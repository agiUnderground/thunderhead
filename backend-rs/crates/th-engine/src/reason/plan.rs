//! Port of `backend/internal/execution-engine/concept-space/v1/plan.go`.
//!
//! Ways of reaching a goal on a concept (`means` edges of the graph), the
//! acting extent of an instance with its parts, and the runner's `onScreen`
//! check.

use crate::*;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The actions the engine can perform directly; every other action is a goal
/// reached through `means` edges of the concept graph.
pub const PRIMITIVES: &[&str] = &[
    "act.click",
    "act.double-click",
    "act.right-click",
    "act.key",
    "act.type",
    "act.move",
    "act.scroll",
    "act.drag",
    "act.wait",
    "act.run",
];

/// Reports whether an action can be performed directly.
pub fn is_primitive(action_id: &str) -> bool {
    PRIMITIVES.contains(&action_id)
}

/// Plan is one way of pursuing a goal on a concept: which primitive action
/// performs it, with which parameters, and how probable that way is.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Plan {
    pub goal: String,
    pub primitive: String,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub params: HashMap<String, Value>,
    pub p: f64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Concept that must exist on screen for this way.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub requires: String,
    /// Kind of target this way is for ("" = any).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub scope: String,
    /// The way acts on an instance of this concept that represents the target.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub target: String,
    /// The way needs a command text (knowledge about the environment).
    #[serde(skip_serializing_if = "is_false")]
    pub command: bool,
    /// The target of the way is a part of the thing acted on (its close
    /// button).
    #[serde(skip_serializing_if = "is_false")]
    pub part: bool,
    /// The way belongs to the thing's kind (a calculator moved as a program):
    /// generalization.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub via: String,
    /// The graph edge this way comes from (what outcomes teach).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub edge_id: String,
}

impl Space {
    /// Reports whether a way written for a scope applies to a target: the
    /// target is that kind, or it has it as a part (a program has a window, so
    /// what can be done to a window can be done to the program).
    pub fn scope_matches(&self, target: &str, scope: &str) -> bool {
        scope.is_empty() || self.graph().is_a(target, scope) || self.graph().has_part_to(target, scope)
    }

    /// Reports whether a concept is a part (directly, or through the parts of
    /// its parts: a window's header's close button) of a target, or a kind of
    /// it.
    pub fn part_of(&self, whole: &str, part: &str) -> bool {
        let g = self.graph();
        if g.is_a(whole, part) {
            return true;
        }
        // A subkind named under its kind (the close button under the window
        // button) is the part; a menu entry is a label, but not thereby a part
        // of every window that has a label. A bare namespace ("desktop")
        // claims nothing: the kind must itself be a thing of two names or
        // more, or the desktop's applications menu would be "part" of every
        // page of a desktop environment (which has the desktop as a part), and
        // no menu way would ever be tried for a settings page.
        let is_kind = |id: &str| id == part || (id.contains('.') && part.starts_with(&format!("{}.", id)));
        let mut frontier = vec![whole.to_string()];
        let mut seen: HashSet<String> = HashSet::from([whole.to_string()]);
        for _depth in 0..4 {
            if frontier.is_empty() {
                break;
            }
            let mut next: Vec<String> = Vec::new();
            for id in &frontier {
                for cid in g.lineage(id) {
                    for e in g.out(&cid, REL_HAS_PART) {
                        if is_kind(&e.to) {
                            return true;
                        }
                        if seen.insert(e.to.clone()) {
                            next.push(e.to.clone());
                        }
                    }
                }
            }
            frontier = next;
        }
        false
    }

    /// Returns the identified instances of the target concept that lie on an
    /// instance of the representative concept: the icons or launchers known
    /// (by learned or taught pixel patterns) to be the target. Each pair is
    /// `(target, representative)`.
    pub fn representatives(
        &self,
        ctx: &Ctx,
        obs: Option<&Arc<Observation>>,
        target: &str,
        representative: &str,
    ) -> Vec<(Arc<Instance>, Arc<Instance>)> {
        let mut out: Vec<(Arc<Instance>, Arc<Instance>)> = Vec::new();
        let obs = match obs {
            Some(o) => o,
            None => return out,
        };
        let ev = self.new_evaluator(obs);
        let reps = ev.evaluate(ctx, representative, 12);
        for t in ev.evaluate(ctx, target, 12) {
            if !t.identified {
                continue;
            }
            for rp in &reps {
                if !rp.identified {
                    continue;
                }
                if t.rect.iou(&rp.rect) >= 0.3
                    || t.rect.containment_of(&rp.rect) >= 0.5
                    || rp.rect.containment_of(&t.rect) >= 0.5
                {
                    out.push((t.clone(), rp.clone()));
                    break;
                }
            }
        }
        out
    }

    /// Lists the ways of reaching a goal on a target, most promising first:
    /// methods written for the target's kind come before generic ones, then by
    /// probability. A primitive goal is its own single plan. Nothing here is
    /// specific to a concept: it all comes from `means` edges of the graph. A
    /// thing with no way of its own uses the way of its kind — a calculator is
    /// a program, and a program's window is moved by its header — so
    /// everything true of the kind holds for it (generalization); such plans
    /// carry the kind in `via`.
    pub fn plans(&self, goal: &str, target: &str) -> Vec<Plan> {
        let plans = self.plans_for(goal, target);
        if !plans.is_empty() {
            return plans;
        }
        for kind in self.graph().lineage(target) {
            if kind == target {
                continue;
            }
            let mut plans = self.plans_for(goal, &kind);
            if !plans.is_empty() {
                for p in plans.iter_mut() {
                    p.via = kind.clone();
                    p.part = !p.target.is_empty() && self.part_of(target, &p.target);
                }
                return plans;
            }
        }
        Vec::new()
    }

    fn plans_for(&self, goal: &str, target: &str) -> Vec<Plan> {
        let g = self.graph();
        let visual_only = self.config().visual_only;
        let mut plans: Vec<Plan> = Vec::new();
        for e in g.out(goal, REL_MEANS) {
            if !is_primitive(&e.to) {
                continue;
            }
            if visual_only && e.meta_bool("host") {
                continue; // hands only: the screen is the way
            }
            let scope = e.meta_string("scope");
            if !self.scope_matches(target, &scope) {
                continue;
            }
            // The cursor's own motion (move → move) moves the cursor, never
            // the thing named with "move": a window is moved by dragging, not
            // by it.
            if e.to == "act.move" && e.from == "act.move" && target != "desktop.cursor" && !g.is_a(target, "desktop.cursor") {
                continue;
            }
            let mut params: HashMap<String, Value> = HashMap::new();
            for (k, v) in &e.meta {
                if k != "scope" && k != "requires" && k != "note" {
                    params.insert(k.clone(), v.clone());
                }
            }
            let cmd = params.get("command").and_then(|v| v.as_bool()).unwrap_or(false);
            params.remove("command");
            let tgt = e.meta_string("target");
            plans.push(Plan {
                goal: goal.to_string(),
                primitive: e.to.clone(),
                params,
                p: round_to(self.edge_prob(&e), 3),
                note: e.meta_string("note"),
                requires: e.meta_string("requires"),
                scope,
                part: !tgt.is_empty() && self.part_of(target, &tgt),
                target: tgt,
                command: cmd,
                edge_id: e.id.clone(),
                via: String::new(),
            });
        }
        plans.sort_by(|a, b| {
            let as_ = !a.scope.is_empty();
            let bs = !b.scope.is_empty();
            if as_ != bs {
                return bs.cmp(&as_);
            }
            b.p.total_cmp(&a.p)
        });
        if !plans.is_empty() {
            return plans;
        }
        // A primitive goal is its own single plan (the cursor's move, a
        // click).
        if is_primitive(goal) {
            // The plan's own (empty) parameter map: the action adds to it
            // what the request named (a scroll's direction and speed), and the
            // plan's description then says it.
            return vec![Plan { goal: goal.to_string(), primitive: goal.to_string(), params: HashMap::new(), p: 1.0, ..Default::default() }];
        }
        plans
    }

    /// Computes the acting extent of an instance on an observation, including
    /// the parts of the concept (and of its own parts, two levels down) that
    /// were identified there and touch it: a program's window, and that
    /// window's header above it.
    pub fn extent_on(&self, ctx: &Ctx, obs: Option<&Arc<Observation>>, inst: &Instance) -> Rect {
        let mut r = extent_with_parts(inst);
        let obs = match obs {
            Some(o) => o,
            None => return r,
        };
        let g = self.graph();
        let mut concepts: HashSet<String> = HashSet::new();
        let mut parts: Vec<String> = Vec::new();
        fn collect(g: &Graph, id: &str, depth: i32, concepts: &mut HashSet<String>, parts: &mut Vec<String>) {
            if depth > 2 {
                return;
            }
            for cid in g.lineage(id) {
                for e in g.out(&cid, REL_HAS_PART) {
                    if e.p < 0.5 || concepts.contains(&e.to) {
                        continue;
                    }
                    concepts.insert(e.to.clone());
                    parts.push(e.to.clone());
                    collect(g, &e.to, depth + 1, concepts, parts);
                }
            }
        }
        collect(g, &inst.concept_id, 0, &mut concepts, &mut parts);
        for part in &parts {
            let _ = self.ensure_evidence(ctx, obs, part, 0);
            for c in self.new_evaluator(obs).evaluate(ctx, part, 12) {
                if c.identified {
                    r = merge_part(r, c.rect);
                }
            }
        }
        r
    }

    /// Returns the identified instance of a concept that lies inside a region
    /// on an observation (e.g. the close button inside a window), or that
    /// mostly coincides with it.
    pub fn find_inside(&self, ctx: &Ctx, obs: Option<&Arc<Observation>>, concept_id: &str, within: Rect) -> Option<Arc<Instance>> {
        let obs = obs?;
        let mut best: Option<Arc<Instance>> = None;
        for inst in self.new_evaluator(obs).evaluate(ctx, concept_id, 12) {
            if !inst.identified {
                continue;
            }
            if within.pad(3).contains_rect(&inst.rect) {
                return Some(inst);
            }
            // A part drawn at the edge of its whole may stick out by a few
            // pixels (a close button drawn to the window's border, a title bar
            // one pixel wider than the detected body): its centre is in the
            // extent and most of it lies there — that is the part inside the
            // whole.
            let (cx, cy) = inst.rect.center();
            if within.pad(8).contains_point(cx, cy) && within.containment_of(&inst.rect) >= 0.6 {
                if best.is_none() {
                    best = Some(inst);
                }
                continue;
            }
            if within.iou(&inst.rect) >= 0.5 && best.as_ref().map(|b| within.iou(&inst.rect) > within.iou(&b.rect)).unwrap_or(true) {
                best = Some(inst);
            }
        }
        best
    }
}

/// Returns the rect an instance acts on: its own rect grown by the parts
/// confirmed on it that touch it (a window's header above its body). Only the
/// evidence recorded in the instance's own chain is used.
pub fn extent_with_parts(inst: &Instance) -> Rect {
    let mut r = inst.rect;
    for item in &inst.chain {
        if item.status != STATUS_SATISFIED || (item.relation != REL_HAS_PART && item.relation != REL_LOCATED) {
            continue;
        }
        for ev in &item.evidence {
            r = merge_part(r, ev.rect);
        }
    }
    r
}

/// Grows `r` by an adjacent part `e` of comparable size.
pub fn merge_part(r: Rect, e: Rect) -> Rect {
    let touching = (e.y1 - r.y0).abs() <= 4
        || (r.y1 - e.y0).abs() <= 4
        || (e.x1 - r.x0).abs() <= 4
        || (r.x1 - e.x0).abs() <= 4
        || r.overlaps(&e);
    if !touching {
        return r;
    }
    // Only parts of comparable width/height are merged (not a whole panel
    // behind a small button).
    if e.w() >= r.w() * 50 / 100 && e.h() <= r.h() + 80 || e.h() >= r.h() * 50 / 100 && e.w() <= r.w() + 80 {
        return Rect::new(r.x0.min(e.x0), r.y0.min(e.y0), r.x1.max(e.x1), r.y1.max(e.y1));
    }
    r
}

/// Returns a screen point next to a rectangle (to click outside it).
pub fn outside_point(r: Rect, screen: Rect) -> (i32, i32) {
    let mut x = r.x1 + 80;
    let mut y = r.y0 + r.h() / 3;
    if x >= screen.x1 {
        x = r.x0 - 80;
    }
    if x < 0 {
        let (cx, _) = r.center();
        x = cx;
        y = r.y1 + 60;
        if y >= screen.y1 {
            y = r.y0 - 60;
        }
    }
    if y < 0 {
        y = 0;
    }
    (x, y)
}

impl Runner {
    /// Reports whether any identified instance of a concept is currently known
    /// (from the last full observation, or from working memory before the
    /// first observation of a follow-up clause).
    pub fn on_screen(&self, concept_id: &str) -> bool {
        if let Some(ep) = &self.ep {
            if !ep.on_screen.is_empty() {
                for inst in &ep.on_screen {
                    if inst.identified && (inst.concept_id == concept_id || self.s.graph().is_a(&inst.concept_id, concept_id)) {
                        return true;
                    }
                }
                return false;
            }
        }
        !self.s.memory().present(concept_id, self.s.graph()).is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primitives_are_the_direct_actions() {
        assert!(is_primitive("act.click"));
        assert!(is_primitive("act.run"));
        assert!(!is_primitive("act.open"));
        assert_eq!(PRIMITIVES.len(), 10);
    }

    #[test]
    fn merge_part_grows_by_touching_parts() {
        let body = Rect::new(100, 120, 500, 400);
        let header = Rect::new(100, 96, 500, 120);
        assert_eq!(merge_part(body, header), Rect::new(100, 96, 500, 400));
        let far = Rect::new(100, 600, 500, 640);
        assert_eq!(merge_part(body, far), body);
        // A large, far taller area behind a small thing is not merged.
        let button = Rect::new(10, 200, 30, 220);
        assert_eq!(merge_part(button, Rect::new(0, 0, 1920, 400)), button);
    }

    #[test]
    fn outside_point_stays_on_screen() {
        let screen = Rect::new(0, 0, 1920, 1080);
        let r = Rect::new(100, 100, 400, 300);
        assert_eq!(outside_point(r, screen), (480, 166));
        // Near the right edge it goes to the left of the rect.
        let r = Rect::new(1800, 100, 1900, 300);
        assert_eq!(outside_point(r, screen), (1720, 166));
        // Full-width: below the rect.
        let r = Rect::new(50, 100, 1900, 300);
        assert_eq!(outside_point(r, screen), (975, 360));
    }
}

/// Go: `r3z_fixes_test.go` — `TestFillPlanCommandDescribesTheFilledCommand`.
#[cfg(test)]
mod r3z_fill_plan_tests {
    use super::*;
    use crate::test_support::*;

    /// A command way is described to the user with the command it really
    /// runs, never with its template's placeholders: "go to freebsd.org" used
    /// to finish with "open website by run a command ({browser} {url}),
    /// website confirmed after …" in the task detail.
    #[test]
    fn fill_plan_command_describes_the_filled_command() {
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "go to kernel.org".to_string(),
            ..Default::default()
        });
        let res = resolve_local(s.graph(), "go to kernel.org")
            .expect("go to kernel.org did not resolve");
        let mut plan = Plan {
            goal: "act.open".to_string(),
            primitive: "act.run".to_string(),
            command: true,
            params: HashMap::from([
                ("cmd".to_string(), Value::String("{browser} {url}".to_string())),
                ("host".to_string(), Value::Bool(true)),
            ]),
            ..Default::default()
        };
        let cmd = r
            .fill_plan_command(&res, &mut plan)
            .unwrap_or_else(|e| panic!("fillPlanCommand: {e}"));
        assert!(
            !cmd.contains('{'),
            "the filled command still has a placeholder: {cmd:?}"
        );
        let got = r.describe_plan(&plan);
        assert!(
            !(got.contains("{url}") || got.contains("{browser}")),
            "the way is described with its template: {got:?}"
        );
        assert!(
            got.contains("kernel.org"),
            "describePlan = {got:?}, want the site's address"
        );
        assert!(
            got.contains(&cmd),
            "describePlan = {got:?}, want the filled command {cmd:?}"
        );
        // A plan with no cmd param at all is left alone.
        let mut other = Plan {
            goal: "act.open".to_string(),
            primitive: "act.run".to_string(),
            params: HashMap::new(),
            ..Default::default()
        };
        r.fill_plan_command(&res, &mut other)
            .unwrap_or_else(|e| panic!("fillPlanCommand with no template: {e}"));
        assert!(
            !other.params.contains_key("cmd"),
            "a plan with no cmd got one: {:?}",
            other.params
        );
    }
}
