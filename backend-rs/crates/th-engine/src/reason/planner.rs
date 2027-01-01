//! Port of `backend/internal/execution-engine/concept-space/v1/planner.go`.
//!
//! Backward chaining: a fast probabilistic reverse search from the target
//! (action, act-on) back to the current world state (what is on screen plus
//! local tool availability), ranking candidate paths by expected utility.

use crate::*;

use serde::{Deserialize, Serialize};

/// SubgoalStep is one concrete or abstract step on a backward-chained path
/// from the current desktop state to the target goal state.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubgoalStep {
    pub goal: String,
    pub target: String,
    pub plan: Plan,
    pub p: f64,
    /// Rough time/effort cost in seconds.
    pub approx_cost: f64,
    /// 0..1
    pub risk: f64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub why: String,
}

/// GoalPlan is a complete ranked candidate path from current state to target
/// goal, produced by reverse search in the concept graph.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GoalPlan {
    pub feasible: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub blocker: String,
    pub steps: Vec<SubgoalStep>,
    pub total_p: f64,
    pub total_cost: f64,
    pub risk: f64,
    pub utility: f64,
    pub primary: Plan,
}

impl Space {
    /// Performs fast probabilistic reverse search from the target
    /// (res.ActionID, res.ActOn) back to the current world state (onScreen +
    /// ConceptMemory + local tool availability). It checks critical blockers
    /// first, expands prerequisites up to depth 2, estimates approximate
    /// cost/risk from graph durations & criticality, and ranks candidate paths
    /// by expected utility.
    pub fn backward_plan(&self, res: Option<&Resolution>, on_screen: Option<&dyn Fn(&str) -> bool>, active_de: &str) -> Vec<GoalPlan> {
        let res = match res {
            Some(r) => r,
            None => return Vec::new(),
        };
        let mut target = res.act_on.clone();
        if target.is_empty() {
            target = res.concept_id.clone();
        }
        let raw_plans = self.plans(&res.action_id, &target);
        if raw_plans.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<GoalPlan> = Vec::new();
        for p in raw_plans {
            let gp = self.evaluate_plan_backward(res, &target, &p, on_screen, active_de, 0);
            if gp.feasible {
                out.push(gp);
            }
        }
        out.sort_by(|a, b| {
            if (a.utility - b.utility).abs() > 1e-4 {
                return b.utility.total_cmp(&a.utility);
            }
            b.total_p.total_cmp(&a.total_p)
        });
        // Beam cap: keep the top 8 most promising paths.
        if out.len() > 8 {
            out.truncate(8);
        }
        out
    }

    fn evaluate_plan_backward(
        &self,
        res: &Resolution,
        target: &str,
        p: &Plan,
        on_screen: Option<&dyn Fn(&str) -> bool>,
        active_de: &str,
        depth: i32,
    ) -> GoalPlan {
        let mut gp = GoalPlan { feasible: true, primary: p.clone(), total_p: clamp(p.p, 0.05, 0.99), ..Default::default() };
        let mut cost = self.approx_step_cost(target, p);
        let risk = self.approx_step_risk(p);
        let mut prereqs: Vec<SubgoalStep> = Vec::new();

        // 1. Check command availability if this way runs a command.
        if p.command {
            let has_installed = self.has_installed_command(target, &res.action_id, active_de);
            if !has_installed {
                // Heavily demote ways whose commands aren't installed here.
                gp.total_p *= 0.15;
                cost += 4.0;
            } else {
                // Locally installed commands are fast and reliable.
                gp.total_p = 0.96f64.min(gp.total_p * 1.15);
                cost *= 0.7;
            }
        }

        // 2. Backward-chain explicit prerequisite (p.Requires) if not already
        // on screen.
        if !p.requires.is_empty()
            && p.requires != target
            && p.requires != res.concept_id
            && on_screen.map(|f| !f(&p.requires)).unwrap_or(true)
        {
            if depth < 2 {
                let sub_plans = self.plans("act.open", &p.requires);
                if !sub_plans.is_empty() {
                    // Pick highest-probability way to bring the prerequisite
                    // on screen.
                    let best_sub = sub_plans[0].clone();
                    let mut sub_cost = self.approx_step_cost(&p.requires, &best_sub);
                    if best_sub.command && self.has_installed_command(&p.requires, "act.open", active_de) {
                        sub_cost *= 0.7;
                    }
                    prereqs.push(SubgoalStep {
                        goal: "act.open".into(),
                        target: p.requires.clone(),
                        plan: best_sub.clone(),
                        p: clamp(best_sub.p, 0.1, 0.95),
                        approx_cost: sub_cost,
                        risk: 0.0,
                        why: format!("prerequisite: bring {} on screen first", short_name(&p.requires)),
                    });
                    gp.total_p *= clamp(best_sub.p, 0.2, 0.95);
                    cost += sub_cost;
                } else {
                    // Prerequisite has no known way to open: low feasibility.
                    gp.total_p *= 0.2;
                    cost += 5.0;
                }
            }
        }

        // 3. Backward-chain producer of a non-part target (e.g.
        // applications-menu produced by clicking applications-button) when
        // not currently on screen.
        if !p.target.is_empty()
            && !p.part
            && p.primitive != "act.run"
            && on_screen.map(|f| !f(&p.target)).unwrap_or(true)
        {
            let (prod_from, prod_act, prod_p) = self.best_producer(&p.target, on_screen);
            if !prod_from.is_empty() {
                let prod_cost = 0.8;
                prereqs.push(SubgoalStep {
                    goal: prod_act.clone(),
                    target: prod_from.clone(),
                    plan: Plan { goal: prod_act.clone(), primitive: prod_act.clone(), p: prod_p, ..Default::default() },
                    p: prod_p,
                    approx_cost: prod_cost,
                    risk: 0.0,
                    why: format!("produce {} via {} on {}", short_name(&p.target), short_name(&prod_act), short_name(&prod_from)),
                });
                gp.total_p *= clamp(prod_p, 0.2, 0.95);
                cost += prod_cost;
            } else {
                cost += 1.5;
            }
        }

        let main_step = SubgoalStep {
            goal: p.goal.clone(),
            target: target.to_string(),
            plan: p.clone(),
            p: clamp(p.p, 0.05, 0.99),
            approx_cost: cost,
            risk,
            why: p.note.clone(),
        };
        prereqs.push(main_step);
        gp.steps = prereqs;
        gp.total_cost = round_to(cost, 2);
        gp.risk = round_to(risk, 2);
        gp.total_p = round_to(gp.total_p, 3);
        // Expected utility: favor high probability, low latency/cost, low
        // risk.
        gp.utility = round_to(gp.total_p / (0.35 + gp.total_cost * 0.18 + gp.risk * 2.0), 4);
        gp
    }

    /// Estimates step effort in seconds using graph duration metadata and
    /// primitive type.
    pub fn approx_step_cost(&self, target: &str, p: &Plan) -> f64 {
        let mut base = 1.0f64;
        match p.primitive.as_str() {
            "act.key" => base = 0.35,
            "act.click" | "act.double-click" | "act.right-click" => base = 0.65,
            "act.type" => base = 0.85,
            "act.run" => base = 0.75,
            "act.drag" => base = 1.4,
            _ => {}
        }
        if let Some((_, max_ms, true)) = self.duration_ms(target) {
            if max_ms > 0 {
                // Approximate expected wait ~ 25% of max duration.
                base += max_ms as f64 * 0.00025;
            }
        }
        base
    }

    /// Maps criticality metadata to a 0..1 risk score.
    pub fn approx_step_risk(&self, p: &Plan) -> f64 {
        if let Some(l) = p.params.get("criticality").and_then(|v| v.as_str()) {
            if !l.is_empty() {
                return critical_rank(l) as f64 * 0.25;
            }
        }
        if let Some(a) = self.graph().get(&p.primitive) {
            if let Some(l) = a.attributes.get("criticality").and_then(|v| v.as_str()) {
                if !l.is_empty() {
                    return critical_rank(l) as f64 * 0.25;
                }
            }
        }
        0.05
    }

    /// Checks quickly whether at least one done-by command for target/action
    /// is installed on this computer (with DE awareness).
    pub fn has_installed_command(&self, target: &str, action_id: &str, active_de: &str) -> bool {
        let g = self.graph();
        let mut sources = vec![target.to_string()];
        sources.extend(g.lineage(target));
        if !action_id.is_empty() {
            sources.push(action_id.to_string());
        }
        for cid in &sources {
            for e in g.out(cid, REL_DONE_BY) {
                let cmd = e.meta_string("cmd");
                if cmd.is_empty() {
                    continue;
                }
                let ea = e.meta_string("action");
                if !ea.is_empty() && !action_id.is_empty() && ea != action_id {
                    continue;
                }
                let req = e.meta_string("requires").to_lowercase();
                if !req.is_empty()
                    && req != "none"
                    && !active_de.is_empty()
                    && req != active_de
                    && (req == "xfce" || req == "kde" || req == "gnome" || req == "mate" || req == "cinnamon")
                {
                    continue;
                }
                let bin = command_binary(&cmd);
                if bin.is_empty() {
                    continue;
                }
                if bin.starts_with('{') || tool_available(&bin) {
                    return true;
                }
            }
        }
        false
    }

    /// Finds the highest-probability concept currently available on screen
    /// that produces `need` via a RelExpect edge.
    pub fn best_producer(&self, need: &str, on_screen: Option<&dyn Fn(&str) -> bool>) -> (String, String, f64) {
        let g = self.graph();
        let mut sources = vec![need.to_string()];
        for e in g.in_(need, REL_HAS_PART) {
            sources.push(e.from.clone());
        }
        let mut best_from = String::new();
        let mut best_act = String::new();
        let mut best_p = 0.0f64;
        for cid in uniq_strings(&sources) {
            for e in g.in_(&cid, REL_EXPECT) {
                if e.from == need {
                    continue;
                }
                if e.from != "desktop" && e.from != "display" && on_screen.map(|f| !f(&e.from)).unwrap_or(false) {
                    continue;
                }
                let p = self.edge_prob(&e);
                for a in e.meta_strings("after") {
                    if p > best_p {
                        best_from = e.from.clone();
                        best_act = a;
                        best_p = p;
                    }
                }
            }
        }
        (best_from, best_act, best_p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approx_step_cost_follows_the_primitive() {
        let s = Space::new_space_with(None, "", Default::default(), false).expect("space");
        let cost = |prim: &str| s.approx_step_cost("x", &Plan { primitive: prim.into(), ..Default::default() });
        assert_eq!(cost("act.key"), 0.35);
        assert_eq!(cost("act.click"), 0.65);
        assert_eq!(cost("act.type"), 0.85);
        assert_eq!(cost("act.run"), 0.75);
        assert_eq!(cost("act.drag"), 1.4);
        assert_eq!(cost("other"), 1.0);
    }

    #[test]
    fn approx_step_risk_uses_criticality() {
        let s = Space::new_space_with(None, "", Default::default(), false).expect("space");
        let mut params = std::collections::HashMap::new();
        params.insert("criticality".to_string(), serde_json::json!("high"));
        let risk = s.approx_step_risk(&Plan { primitive: "act.click".into(), params, ..Default::default() });
        assert_eq!(risk, critical_rank("high") as f64 * 0.25);
        assert_eq!(s.approx_step_risk(&Plan::default()), 0.05);
    }

    #[test]
    fn backward_plan_ranks_by_utility() {
        let s = Space::new_space_with(None, "", Default::default(), false).expect("space");
        // "act.open" on the file manager has a means edge to act.click.
        let res = Resolution { action_id: "act.open".into(), concept_id: "app.thunar".into(), ..Default::default() };
        let plans = s.backward_plan(Some(&res), None, "");
        assert!(!plans.is_empty(), "no backward plan for open app.thunar");
        for w in plans.windows(2) {
            assert!(w[0].utility >= w[1].utility - 1e-9, "not sorted by utility: {:?}", plans);
        }
        assert!(plans[0].feasible);
        assert!(!plans[0].steps.is_empty());
        assert_eq!(plans[0].steps.last().map(|st| st.goal.as_str()), Some("act.open"));
    }
}
