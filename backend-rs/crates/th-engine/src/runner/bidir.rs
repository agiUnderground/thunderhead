//! Port of `backend/internal/execution-engine/concept-space/v1/bidir.go`.
//!
//! Bidirectional planning: current state → desired state. The current state
//! is what the engine sees now (identified concepts, the window manager's
//! windows, installed commands); the desired state is what the task asks for.
//! Forward steps are executable ways in the state; backward steps are the
//! producers of what the goal still lacks; the two meet when a forward state
//! makes the goal executable.

use crate::*;

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

/// One request on a path (Go's `planStep`).
#[derive(Clone, Debug, Default)]
pub struct PlanStep {
    pub request: String,
    pub produces: String,
    pub why: String,
}

/// The state as a set of facts: concepts on screen, commands installed (Go's
/// `planFacts`).
#[derive(Clone, Debug, Default)]
pub struct PlanFacts {
    /// Any evidence: a window, an icon, a menu entry naming it.
    pub on_screen: HashSet<String>,
    /// The thing itself (a window, a running program), not what stands for it.
    pub thing: HashSet<String>,
}

/// Whether a prober names a thing by what stands for it (an icon, a menu
/// entry, a label): enough to open it, not to act inside it (Go's
/// `representativeProbers`).
fn is_representative_prober(id: &str) -> bool {
    matches!(
        id,
        "pixel.prototype" | "pixel.icon" | "pixel.launcher" | "pixel.letters" | "pixel.desktop-icon" | "pixel.entropy"
    )
}

/// Whether `id` is the environment itself — the desktop environment or the
/// screen. Its parts are not thereby on screen: a desktop environment has the
/// panel, the icons and the application finder among its parts, and it is
/// always there (Go's `planFacts.envWhole`).
fn env_whole(g: &Graph, id: &str) -> bool {
    id == "desktop-environment" || id == "desktop" || id == "display" || g.is_a(id, "desktop-environment")
}

impl PlanFacts {
    /// Whether the thing itself is on screen (a window or a running program),
    /// not merely an icon or a menu entry that stands for it (Go's
    /// `hasThing`).
    pub fn has_thing(&self, g: &Graph, concept_id: &str) -> bool {
        if concept_id.is_empty() || self.thing.contains(concept_id) {
            return true;
        }
        let wholes = g.ancestors_has_part(concept_id);
        for id in &self.thing {
            // A kind of it, or a whole it is a part of (the calculator's
            // buttons are there when the calculator is).
            if g.is_a(id, concept_id) || (wholes.contains(id) && !env_whole(g, id)) {
                return true;
            }
        }
        false
    }

    /// Whether a fact holds; a kind's presence counts for its kinds' subkinds
    /// only through the graph's is-a (a terminal on screen is a program on
    /// screen) (Go's `has`).
    pub fn has(&self, g: &Graph, concept_id: &str) -> bool {
        if concept_id.is_empty() || self.on_screen.contains(concept_id) {
            return true;
        }
        let wholes = g.ancestors_has_part(concept_id);
        for id in &self.on_screen {
            // A kind of it is there, or a whole it is a part of (an opened
            // calculator has its buttons on screen).
            if g.is_a(id, concept_id) || (wholes.contains(id) && !env_whole(g, id)) {
                return true;
            }
        }
        self.has_thing(g, concept_id)
    }
}

impl Graph {
    /// Lists the wholes a concept is a part of, directly first, then their
    /// wholes (breadth-first; a part of a part is still in the whole) (Go's
    /// `AncestorsHasPart`).
    pub fn ancestors_has_part(&self, id: &str) -> HashSet<String> {
        let mut out: HashSet<String> = HashSet::new();
        let mut frontier: Vec<String> = vec![id.to_string()];
        for _ in 0..3 {
            if frontier.is_empty() {
                break;
            }
            let mut next: Vec<String> = Vec::new();
            for cur in &frontier {
                for e in self.in_(cur, REL_HAS_PART) {
                    if !out.contains(&e.from) && e.from != id {
                        out.insert(e.from.clone());
                        next.push(e.from.clone());
                    }
                }
            }
            frontier = next;
        }
        out
    }
}

/// The name of a concept, or its short name when the graph does not know it
/// (Go's `nameOf`).
pub fn name_of(g: &Graph, id: &str) -> String {
    match g.get(id) {
        Some(c) => c.name.clone(),
        None => short_name(id),
    }
}

impl Runner {
    /// The state as a set of facts: what the last look identified, what the
    /// frame's own readers see, and the window manager's windows (Go's
    /// `planFacts`).
    pub fn plan_facts(&self, obs: Option<&Arc<Observation>>) -> PlanFacts {
        let mut f = PlanFacts::default();
        let Some(obs) = obs else {
            return f;
        };
        // What is on screen is what the last look identified — not every
        // piece of evidence a prober ever proposed: the entropy prober names
        // a concept for any high-entropy patch, and counting that as "on
        // screen" made the planner believe every program, icon and menu was
        // already there.
        let mut instances: Vec<Arc<Instance>> = self.seen.clone();
        if instances.is_empty() {
            if let Some(ep) = self.ep.as_ref() {
                instances = ep.on_screen.clone();
            }
        }
        for inst in &instances {
            if !inst.identified {
                continue;
            }
            let prober = inst.anchor.as_ref().map(|a| a.prober_id.as_str()).unwrap_or("");
            f.on_screen.insert(inst.concept_id.clone());
            if !is_representative_prober(prober) {
                f.thing.insert(inst.concept_id.clone());
            }
        }
        // What the frame's own readers see is on screen too: the page a
        // browser shows and the site in its address bar are read by the
        // browser's prober, not among the salient instances.
        for e in obs.all_evidence() {
            if e.conf < 0.5 {
                continue; // a weak proposal is not a thing on screen
            }
            f.on_screen.insert(e.concept_id.clone());
            if !is_representative_prober(&e.prober_id) {
                f.thing.insert(e.concept_id.clone());
            }
        }
        let g = self.s.graph();
        for w in x11_windows_of(obs) {
            if w.app() && !w.minimized {
                f.on_screen.insert(C_WINDOW.to_string());
                f.thing.insert(C_WINDOW.to_string());
                f.on_screen.insert("program".to_string());
                f.thing.insert("program".to_string());
                let c = program_named_by(g, &w);
                if !c.is_empty() {
                    f.on_screen.insert(c.clone());
                    f.thing.insert(c.clone());
                    // A browser window shows a web page: the site, the page
                    // and its content are on screen — a frame that was not
                    // re-read carries no evidence of them.
                    if g.is_a(&c, "desktop.web-browser") {
                        for id in ["web.site", "web.page", "browser.viewport", "web.page.link", "web.page.text"] {
                            f.on_screen.insert(id.to_string());
                            f.thing.insert(id.to_string());
                        }
                    }
                }
            }
        }
        f
    }

    /// What a way needs before it can run: "" when nothing (Go's
    /// `planRequirement`).
    pub fn plan_requirement(&mut self, res: &Resolution, p: &Plan, f: &PlanFacts) -> String {
        let g = self.s.graph().clone();
        // Opening a program needs the program to exist on this computer: a
        // program that is not installed is not in the menu, has no icon to
        // click and no command to run — every way relies on it, so what every
        // way lacks is the program itself (installing it comes first).
        // "command:<program>" is the fact an install produces: a planned
        // install in the simulated state satisfies it.
        if res.action_id == "act.open" && g.is_a(&res.act_on, "program") && res.act_on != "program" {
            let fact = format!("command:{}", res.act_on);
            if !f.has(&g, &fact) && !self.any_command_installed(&res.act_on) {
                return fact;
            }
        } else if p.command {
            if self.commands_for(res, p).is_empty() {
                return format!("command:{}", res.act_on); // the way needs a command for the target: none installed
            }
            // A command that needs a browser ({browser} {url}: open a site)
            // cannot run on a computer with no browser installed: what the
            // way lacks is a web browser.
            let miss = self.way_missing_program(res, p, Some(f));
            if !miss.is_empty() {
                return miss;
            }
        }
        if !p.requires.is_empty() && !f.has(&g, &p.requires) && p.requires != res.concept_id && p.requires != res.act_on {
            return p.requires.clone();
        }
        // A way that acts through a launcher or an icon needs one known to be
        // this program: a launcher on screen stands for some other program
        // until its pattern has been taught or learned.
        if p.target == "desktop.launcher" || p.target == "desktop.icon" {
            if !f.has_thing(&g, &res.act_on) && !self.s.has_representative(&res.act_on) {
                return format!("representative:{}", res.act_on);
            }
        }
        if !p.target.is_empty() && !p.part && p.primitive != "act.run" && !f.has(&g, &p.target) {
            return p.target.clone();
        }
        // A pointer action on the thing itself (click the icon, drag the
        // window) needs the thing — or what stands for it — on screen.
        if p.target.is_empty()
            && !p.part
            && matches!(p.primitive.as_str(), "act.click" | "act.double-click" | "act.right-click" | "act.drag")
            && !f.has(&g, &res.act_on)
        {
            return res.act_on.clone();
        }
        String::new()
    }

    /// Reports the program a way's command template needs and this computer
    /// does not have: a command written with {browser} with no browser
    /// installed (Go's `wayMissingProgram`).
    pub fn way_missing_program(&mut self, res: &Resolution, p: &Plan, f: Option<&PlanFacts>) -> String {
        let g = self.s.graph().clone();
        for c in self.commands_for(res, p) {
            if !c.contains("{browser}") {
                continue;
            }
            if let Some(f) = f {
                if f.has(&g, "command:desktop.web-browser") {
                    return String::new();
                }
            }
            if !self.any_command_installed("desktop.web-browser") {
                return "desktop.web-browser".to_string();
            }
        }
        String::new()
    }

    /// Whether the goal action can run in the state, and what its best way
    /// still lacks (Go's `goalExecutable`).
    pub fn goal_executable(&mut self, res: &Resolution, f: &PlanFacts) -> (bool, String) {
        let act_on = res.act_on.clone();
        let mut best = String::new();
        let plans = self.s.plans(&res.action_id, &act_on);
        // A way that needs nothing on screen — a command run where the
        // desktop runs commands — makes the goal executable whatever is
        // visible.
        for p in &plans {
            if p.primitive == "act.run" && self.plan_requirement(res, p, f).is_empty() {
                return (true, String::new());
            }
        }
        // What is acted on must be there, unless the action brings it there
        // itself (opening, installing) or runs without it.
        match res.action_id.as_str() {
            "act.open" | "act.install" | "act.run" | "act.key" | "act.ask" | "act.wait" | "act.undo" | "act.print" => {}
            _ => {
                let g = self.s.graph();
                if !f.has(g, &act_on) && !f.has_thing(g, &act_on) && !(g.is_a(&act_on, "program") && f.has_thing(g, C_WINDOW)) {
                    return (false, act_on);
                }
            }
        }
        for p in &plans {
            let miss = self.plan_requirement(res, p, f);
            if miss.is_empty() {
                return (true, String::new());
            } else if best.is_empty() {
                best = miss;
            }
        }
        (false, best)
    }

    /// The requests that make a missing fact true: an action that expects the
    /// fact afterwards, a thing that shows it, the install for a missing
    /// command (Go's `producers`).
    pub fn producers(&self, missing: &str, _res: &Resolution) -> Vec<PlanStep> {
        let mut out: Vec<PlanStep> = Vec::new();
        let g = self.s.graph();
        if let Some(target) = missing.strip_prefix("command:") {
            if let Some(c) = g.get(target) {
                if g.is_a(target, "program") {
                    out.push(PlanStep {
                        request: format!("install {}", c.name),
                        produces: missing.to_string(),
                        why: format!("{} is not installed; the package manager puts it on the computer", c.name),
                    });
                }
            }
            return out;
        }
        let mut seen: HashSet<String> = HashSet::new();
        // The thing's own opening first (what a person would do), then its
        // whole's opening, then whatever else expects or shows it.
        if let Some(c) = g.get(missing) {
            if c.taskable {
                if let Some((id, _)) = primary_affordance(g, missing) {
                    if id == "act.open" {
                        let req = format!("open {}", c.name.to_lowercase());
                        seen.insert(req.clone());
                        out.push(PlanStep {
                            request: req,
                            produces: missing.to_string(),
                            why: format!("the {} is opened for this", c.name),
                        });
                    }
                }
                // A program (or a kind of program: "web browser") that this
                // computer does not have yet is installed first.
                if g.is_a(missing, "program") {
                    let req = format!("install {}", c.name.to_lowercase());
                    if !seen.contains(&req) {
                        seen.insert(req.clone());
                        out.push(PlanStep {
                            request: req,
                            produces: format!("command:{missing}"),
                            why: format!("{} is not installed; the package manager puts it on the computer", c.name),
                        });
                    }
                }
            }
        }
        // A part (a button, a field, a pad) comes with its whole — up through
        // the parts to the first whole a request can open.
        for whole in g.ancestors_has_part(missing) {
            if let Some(c) = g.get(&whole) {
                if c.taskable {
                    let req = format!("open {}", c.name.to_lowercase());
                    if !seen.contains(&req) {
                        seen.insert(req.clone());
                        out.push(PlanStep {
                            request: req,
                            produces: missing.to_string(),
                            why: format!(
                                "the {} is part of the {}: the {} is opened",
                                name_of(g, missing),
                                c.name,
                                c.name
                            ),
                        });
                    }
                    break;
                }
            }
        }
        // What expects the missing thing after one of its actions.
        for e in g.edges() {
            if e.relation != REL_EXPECT || e.to != missing {
                continue;
            }
            for a in e.meta_strings("after") {
                let Some(act) = g.get(&a) else { continue };
                if act.kind != KIND_ACTION {
                    continue;
                }
                let Some(from) = g.get(&e.from) else { continue };
                if !from.taskable {
                    continue;
                }
                let alias = act.aliases.first().cloned().unwrap_or_default();
                let req = format!("{} {}", alias.to_lowercase(), from.name.to_lowercase()).trim().to_string();
                if !seen.contains(&req) {
                    seen.insert(req.clone());
                    out.push(PlanStep {
                        request: req,
                        produces: missing.to_string(),
                        why: format!(
                            "{} is expected after {} {}",
                            format!("{} {}", short_name(missing), name_of(g, missing)).trim(),
                            act.name,
                            from.name
                        ),
                    });
                }
            }
        }
        // What shows it (a file manager shows files; a terminal shows a
        // prompt).
        for e in g.edges() {
            if e.relation != REL_SHOWS || e.to != missing {
                continue;
            }
            let Some(from) = g.get(&e.from) else { continue };
            if !from.taskable {
                continue;
            }
            let req = format!("open {}", from.name.to_lowercase());
            if !seen.contains(&req) {
                seen.insert(req.clone());
                out.push(PlanStep {
                    request: req,
                    produces: missing.to_string(),
                    why: format!("{} is shown by the {}", name_of(g, missing), from.name),
                });
            }
        }
        out
    }

    /// What a request adds to the state once done: the concepts its action
    /// expects afterwards, and the thing itself when it is an opening (Go's
    /// `producesOf`).
    pub fn produces_of(&self, req: &str) -> Vec<String> {
        let g = self.s.graph();
        let Some(res) = resolve_local(g, req) else {
            return Vec::new();
        };
        let mut out: Vec<String> = Vec::new();
        let mut cids = vec![res.act_on.clone()];
        cids.extend(g.lineage(&res.act_on));
        for cid in cids {
            for e in g.out(&cid, REL_EXPECT) {
                for a in e.meta_strings("after") {
                    if a == res.action_id {
                        out.push(e.to.clone());
                    }
                }
            }
        }
        if res.action_id == "act.open" || res.action_id == "act.install" {
            out.push(res.act_on.clone());
            if res.action_id == "act.install" {
                out.push(format!("command:{}", res.act_on));
            }
        }
        out
    }

    /// Whether a request can run now (Go's `executable`).
    pub fn executable(&mut self, req: &str, f: &PlanFacts) -> bool {
        let Some(res) = resolve_local(self.s.graph(), req) else {
            return false;
        };
        if res.action_id == "act.install" {
            // Installing runs in the engine itself (the package manager): it
            // needs nothing on screen, only a package manager on the computer.
            let tools = ["apt-get", "apt", "dnf", "yum", "pacman", "zypper"].map(|s| s.to_string());
            return !pick_tool(&tools).is_empty();
        }
        self.goal_executable(&res, f).0
    }

    /// Adds a request's products to a state (Go's `apply`).
    pub fn apply(&self, req: &str, f: &PlanFacts) -> PlanFacts {
        let mut n = f.clone();
        for p in self.produces_of(req) {
            n.on_screen.insert(p.clone());
            if !p.starts_with("command:") {
                n.thing.insert(p); // what a step produces is the thing, not an icon of it
            }
        }
        n
    }

    /// The chain of requests from the current state to one in which the goal
    /// is executable: forward expansion of executable steps that produce what
    /// the goal needs (backward from its missing facts), breadth-first, depth
    /// ≤ 3. Empty when no path is found (Go's `planPath`).
    pub fn plan_path(&mut self, res: &Resolution, f: &PlanFacts) -> Vec<PlanStep> {
        if self.goal_executable(res, f).0 {
            return Vec::new();
        }
        struct Node {
            f: PlanFacts,
            steps: Vec<PlanStep>,
            depth: i32,
        }
        // Backward: what the goal lacks, and what lacks producing those (2
        // levels).
        let mut needed: HashSet<String> = HashSet::new();
        let mut missing: Vec<String> = Vec::new();
        // What the goal lacks: its target itself (nothing to act on), and what
        // each of its ways needs.
        let (_, m) = self.goal_executable(res, f);
        if !m.is_empty() && !f.has_thing(self.s.graph(), &m) {
            needed.insert(m.clone());
            missing.push(m);
        }
        let plans = self.s.plans(&res.action_id, &res.act_on);
        for p in &plans {
            let m = self.plan_requirement(res, p, f);
            if !m.is_empty() && !needed.contains(&m) {
                needed.insert(m.clone());
                missing.push(m);
            }
        }
        let direct_missing: Vec<String> = missing.clone();
        for _ in 0..2 {
            let mut next: Vec<String> = Vec::new();
            for m in &missing {
                for prod in self.producers(m, res) {
                    for p in self.produces_of(&prod.request) {
                        if !needed.contains(&p) && !f.has(self.s.graph(), &p) {
                            needed.insert(p.clone());
                            next.push(p);
                        }
                    }
                }
            }
            missing = next;
        }
        let mut queue: VecDeque<Node> = VecDeque::new();
        queue.push_back(Node { f: f.clone(), steps: Vec::new(), depth: 0 });
        let mut seen: HashSet<String> = HashSet::new();
        while let Some(n) = queue.pop_front() {
            if n.depth >= 3 {
                continue;
            }
            // Forward: requests executable now that produce what the goal
            // lacks directly; only when none is, those producing what the
            // missing things need in turn. The thing's own opening leads.
            let mut direct: HashSet<String> = HashSet::new();
            for m in &direct_missing {
                direct.insert(m.clone());
            }
            let mut cands: Vec<PlanStep> = Vec::new();
            for tier in 0..2 {
                if !cands.is_empty() {
                    break;
                }
                for need in &needed {
                    if (tier == 0) != direct.contains(need) {
                        continue;
                    }
                    for prod in self.producers(need, res) {
                        if self.executable(&prod.request, &n.f) && !seen.contains(&prod.request) {
                            cands.push(prod);
                        }
                    }
                }
            }
            if cands.len() > 4 {
                cands.truncate(4);
            }
            for c in cands {
                seen.insert(c.request.clone());
                let nf = self.apply(&c.request, &n.f);
                let mut steps = n.steps.clone();
                steps.push(c);
                if self.goal_executable(res, &nf).0 {
                    return steps;
                }
                queue.push_back(Node { f: nf, steps, depth: n.depth + 1 });
            }
        }
        Vec::new()
    }
}

/// Plans, for a tool, from the live screen: the requests that lead from the
/// current state to one where the request's goal is executable (Go's
/// `PlanPathFor`).
pub fn plan_path_for(
    s: &Arc<Space>,
    request: &str,
    capture: Option<Arc<dyn Fn(&Ctx) -> anyhow::Result<Arc<Frame>> + Send + Sync>>,
    windows: Option<Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync>>,
) -> Vec<String> {
    let Some(res) = resolve_local(s.graph(), request) else {
        return Vec::new();
    };
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        request: request.to_string(),
        capture,
        windows,
        no_sentinel: true,
        ..Default::default()
    });
    let ctx = Ctx::background();
    let obs = r.observe(&ctx, true);
    let mut out: Vec<String> = Vec::new();
    let f = r.plan_facts(obs.as_ref());
    let (ok, missing) = r.goal_executable(&res, &f);
    if !ok {
        out.push(format!("?{missing}"));
        for prod in r.producers(&missing, &res) {
            let sign = if r.executable(&prod.request, &f) { "+" } else { "-" };
            out.push(format!("{sign}{}", prod.request));
        }
    }
    for st in r.plan_path(&res, &f) {
        out.push(st.request);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph_with_wholes() -> Graph {
        let g = Graph::new();
        for id in ["part", "whole", "outer", "other"] {
            g.add_concept(Concept { id: id.to_string(), name: id.to_string(), ..Default::default() });
        }
        g.add_edge("whole", "part", REL_HAS_PART, 0.9, std::collections::HashMap::new());
        g.add_edge("outer", "whole", REL_HAS_PART, 0.9, std::collections::HashMap::new());
        g.add_edge("other", "part", REL_IS_A, 0.9, std::collections::HashMap::new());
        g.add_edge("unrelated", "part", REL_HAS_PART, 0.9, std::collections::HashMap::new());
        // The concept "unrelated" does not exist: its edge carries no whole.
        g
    }

    #[test]
    fn ancestors_has_part_walks_up_three_levels() {
        let g = graph_with_wholes();
        let wholes = g.ancestors_has_part("part");
        assert!(wholes.contains("whole"));
        assert!(wholes.contains("outer"), "a part of a part is still in the whole");
        assert!(!wholes.contains("other"), "is-a is not has-part");
        assert!(!wholes.contains("part"), "the concept is not its own whole");
        assert!(g.ancestors_has_part("part").contains("unrelated"));
    }

    #[test]
    fn name_of_falls_back_to_the_short_name() {
        let g = Graph::new();
        g.add_concept(Concept { id: "desktop.terminal".to_string(), name: "Terminal".to_string(), ..Default::default() });
        assert_eq!(name_of(&g, "desktop.terminal"), "Terminal");
        assert_eq!(name_of(&g, "x.y.unknown"), "unknown");
    }

    #[test]
    fn facts_answer_has_and_has_thing_through_the_graph() {
        let g = graph_with_wholes();
        let mut f = PlanFacts::default();
        f.thing.insert("whole".to_string());
        // The part is there when its whole is.
        assert!(f.has_thing(&g, "part"));
        assert!(f.has(&g, "part"));
        assert!(!f.has_thing(&g, "other"));
        assert!(f.has_thing(&g, ""), "an empty concept is always there");
    }
}

#[cfg(test)]
mod browser_page_nav_tests {
    use super::*;
    use crate::test_support::*;

    /// A browser window on screen shows a web page: the page (and its links)
    /// are facts of the current state even when the frame carries no evidence
    /// of them (an unchanged screen is not re-read), so a request about the
    /// page's content is executed directly.
    ///
    /// Go: `TestPlanFactsBrowserWindowShowsAPage` (browser_page_nav_test.go).
    #[test]
    fn test_plan_facts_browser_window_shows_a_page() {
        let s = new_test_space();
        let r = Runner::new(RunnerDeps { space: Some(s.clone()), ..Default::default() });
        let wj = layer_test_x11(&[X11Window {
            id: 30,
            title: "The FreeBSD Project - Chromium".to_string(),
            class: "Chromium-browser".to_string(),
            instance: "chromium".to_string(),
            type_: "normal".to_string(),
            x: 0,
            y: 27,
            width: 1920,
            height: 1053,
            stack_rank: 1,
            ..Default::default()
        }]);
        let obs = ObsHelper::new(&wj);
        let f = r.plan_facts(Some(&obs));
        assert!(f.has(s.graph(), "web.page.link"), "a browser window on screen does not put the page's links in the current state");
        // Without a browser window the page facts are not assumed.
        let obs2 = ObsHelper::new(r#"{"windows":[]}"#);
        let empty = r.plan_facts(Some(&obs2));
        assert!(!empty.has(s.graph(), "web.page.link"), "page links claimed on screen with no browser window open");
    }

    /// Builds an observation with a window list and the default 1920×1080
    /// frame size (Go's `&Observation{Windows: wj, W: 1920, H: 1080}`).
    struct ObsHelper;
    impl ObsHelper {
        fn new(windows: &str) -> Arc<Observation> {
            let o = Observation::new_with_pix(0, None, None, Vec::new(), 1920, 1080, false);
            o.set_windows(windows);
            Arc::new(o)
        }
    }
}
