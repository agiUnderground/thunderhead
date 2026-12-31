package conceptspace

import (
	"context"
	"fmt"
	"image"
	"strings"
)

// ---- Bidirectional planning: current state → desired state ------------------------------
//
// The current state is what the engine sees now (identified concepts, the
// window manager's windows, installed commands); the desired state is what
// the task asks for, read from the target and the action's expected result.
// The search runs from both ends and meets in the middle:
//
//   - forward: a step is executable when its way's requirements hold in the
//     state; executing it adds what it is expected to produce;
//   - backward: from what the goal still lacks, the producers of that are
//     found (what expects it after an action, what shows it, what installs it);
//   - the two connect when a forward state makes the goal executable; the
//     vector is read forward as the chain of requests, each then resolved,
//     acted and verified by the engine like any step.
//
// Only steps that produce something the goal (transitively) needs are
// expanded — the supervisor's cut on dumb steps.

// PlanPathFor plans, for a tool, from the live screen: the requests that lead
// from the current state to one where the request's goal is executable.
func PlanPathFor(s *Space, request string, capture func(ctx context.Context) (image.Image, error), windows func(ctx context.Context) (string, error)) []string {
	res := ResolveLocal(s.Graph(), request)
	if res == nil {
		return nil
	}
	r := NewRunner(RunnerDeps{Space: s, Request: request, Capture: capture, Windows: windows, NoSentinel: true})
	obs := r.observe(context.Background(), true)
	var out []string
	f := r.planFacts(obs)
	ok, missing := r.goalExecutable(res, f)
	if !ok {
		out = append(out, "?"+missing)
		for _, prod := range r.producers(missing, res) {
			out = append(out, fmt.Sprintf("%s%s", map[bool]string{true: "+", false: "-"}[r.executable(prod.request, f)], prod.request))
		}
	}
	for _, st := range r.planPath(res, f) {
		out = append(out, st.request)
	}
	return out
}

// planStep is one request on the path.
type planStep struct {
	request  string
	produces string
	why      string
}

// planFacts is the state as a set of facts: concepts on screen, commands installed.
type planFacts struct {
	onScreen map[string]bool // any evidence: a window, an icon, a menu entry naming it
	thing    map[string]bool // the thing itself (a window, a running program), not what stands for it
	r        *Runner
}

// representativeProbers name a thing by what stands for it (an icon, a menu
// entry, a label): enough to open it, not to act inside it.
var representativeProbers = map[string]bool{"pixel.prototype": true, "pixel.icon": true, "pixel.launcher": true, "pixel.letters": true, "pixel.desktop-icon": true, "pixel.entropy": true}

func (r *Runner) planFacts(obs *Observation) *planFacts {
	f := &planFacts{onScreen: map[string]bool{}, thing: map[string]bool{}, r: r}
	if obs == nil {
		return f
	}
	// What is on screen is what the last look identified — not every piece of
	// evidence a prober ever proposed: the entropy prober names a concept for
	// any high-entropy patch, and counting that as "on screen" made the
	// planner believe every program, icon and menu was already there (so no
	// step was ever planned and "open firefox" never reached installing it).
	instances := r.seen
	if len(instances) == 0 {
		instances = r.ep.OnScreen
	}
	if len(instances) > 0 {
		for _, inst := range instances {
			if !inst.Identified {
				continue
			}
			prober := ""
			if inst.Anchor != nil {
				prober = inst.Anchor.ProberID
			}
			f.onScreen[inst.ConceptID] = true
			if !representativeProbers[prober] {
				f.thing[inst.ConceptID] = true
			}
		}
	}
	// What the frame's own readers see is on screen too: the page a browser
	// shows and the site in its address bar are read by the browser's prober,
	// not among the salient instances, and a request about the page's content
	// ("click on About") needs no step to bring the page there — it is there.
	for _, e := range obs.AllEvidence() {
		if e.Conf < 0.5 {
			continue // a weak proposal is not a thing on screen
		}
		f.onScreen[e.ConceptID] = true
		if !representativeProbers[e.ProberID] {
			f.thing[e.ConceptID] = true
		}
	}
	for _, w := range x11WindowsOf(obs) {
		if w.app() && !w.Minimized {
			f.onScreen[CWindow], f.thing[CWindow] = true, true
			f.onScreen["program"], f.thing["program"] = true, true
			if c := programNamedBy(r.s.graph, w); c != "" {
				f.onScreen[c], f.thing[c] = true, true
				// A browser window shows a web page: the site, the page and
				// its content (its links and text) are on screen — a frame
				// that was not re-read (the screen did not change since the
				// last look) carries no evidence of them, and without them a
				// request about the page ("click on About") planned steps to
				// bring a page there that was already shown.
				if r.s.graph.IsA(c, "desktop.web-browser") {
					for _, id := range []string{"web.site", "web.page", "browser.viewport", "web.page.link", "web.page.text"} {
						f.onScreen[id], f.thing[id] = true, true
					}
				}
			}
		}
	}
	return f
}

func (f *planFacts) clone() *planFacts {
	n := &planFacts{onScreen: map[string]bool{}, thing: map[string]bool{}, r: f.r}
	for k, v := range f.onScreen {
		n.onScreen[k] = v
	}
	for k, v := range f.thing {
		n.thing[k] = v
	}
	return n
}

// envWhole reports whether a whole is the environment itself — the desktop
// environment or the screen. Its parts are not thereby on screen: a desktop
// environment has the panel, the icons and the application finder among its
// parts, and it is always there (counting it as "the whole is on screen, so
// its part is too" made the planner believe the application finder, the
// launcher and every icon were already on screen).
func (f *planFacts) envWhole(id string) bool {
	g := f.r.s.graph
	return id == "desktop-environment" || id == "desktop" || id == "display" || g.IsA(id, "desktop-environment")
}

// hasThing reports the thing itself on screen (a window or a running
// program), not merely an icon or a menu entry that stands for it.
func (f *planFacts) hasThing(conceptID string) bool {
	if conceptID == "" || f.thing[conceptID] {
		return true
	}
	wholes := f.r.s.graph.AncestorsHasPart(conceptID)
	for id, ok := range f.thing {
		if !ok {
			continue
		}
		// A kind of it, or a whole it is a part of (the calculator's buttons
		// are there when the calculator is).
		if f.r.s.graph.IsA(id, conceptID) || (wholes[id] && !f.envWhole(id)) {
			return true
		}
	}
	return false
}

// has reports a fact; a kind's presence counts for its kinds' subkinds only
// through the graph's is-a (a terminal on screen is a program on screen).
func (f *planFacts) has(conceptID string) bool {
	if conceptID == "" || f.onScreen[conceptID] {
		return true
	}
	wholes := f.r.s.graph.AncestorsHasPart(conceptID)
	for id, ok := range f.onScreen {
		// A kind of it is there, or a whole it is a part of (an opened
		// calculator has its buttons on screen).
		if ok && (f.r.s.graph.IsA(id, conceptID) || (wholes[id] && !f.envWhole(id))) {
			return true
		}
	}
	return f.hasThing(conceptID)
}

// planRequirement is what a way needs before it can run: "" when nothing.
func (r *Runner) planRequirement(res *Resolution, p Plan, f *planFacts) string {
	// Opening a program needs the program to exist on this computer: a
	// program that is not installed is not in the menu, has no icon to
	// click and no command to run — every way relies on it, so what every
	// way lacks is the program itself (installing it comes first).
	// "command:<program>" is the fact an install produces: a planned install
	// in the simulated state satisfies it, so the path search can get past
	// this point (checking the machine itself would never see a planned step).
	if res.ActionID == "act.open" && r.s.graph.IsA(res.ActOn, "program") && res.ActOn != "program" {
		if !f.has("command:"+res.ActOn) && !r.anyCommandInstalled(res.ActOn) {
			return "command:" + res.ActOn
		}
	} else if p.Command {
		if len(r.commandsFor(res, p)) == 0 {
			return "command:" + res.ActOn // the way needs a command for the target: none installed
		}
		// A command that needs a browser ({browser} {url}: open a site) cannot
		// run on a computer with no browser installed: what the way lacks is a
		// web browser — put on the computer first, then the site opens in it.
		if miss := r.wayMissingProgram(res, p, f); miss != "" {
			return miss
		}
	}
	if p.Requires != "" && !f.has(p.Requires) && p.Requires != res.ConceptID && p.Requires != res.ActOn {
		return p.Requires
	}
	// A way that acts through a launcher or an icon needs one known to be
	// this program: a launcher on screen stands for some other program until
	// its pattern has been taught or learned (the engine never guesses which
	// icon is which). Without one the way is not usable, and what is left is
	// the program's own command (or installing it first).
	if p.Target == "desktop.launcher" || p.Target == "desktop.icon" {
		if !f.hasThing(res.ActOn) && !r.s.hasRepresentative(res.ActOn) {
			return "representative:" + res.ActOn
		}
	}
	if p.Target != "" && !p.Part && p.Primitive != "act.run" && !f.has(p.Target) {
		return p.Target
	}
	// A pointer action on the thing itself (click the icon, drag the window)
	// needs the thing — or what stands for it — on screen.
	if p.Target == "" && !p.Part && (p.Primitive == "act.click" || p.Primitive == "act.double-click" || p.Primitive == "act.right-click" || p.Primitive == "act.drag") && !f.has(res.ActOn) {
		return res.ActOn
	}
	return ""
}

// wayMissingProgram reports the program a way's command template needs and
// this computer does not have: a command written with {browser} (opening a
// site, a web search) with no browser installed — "a web browser" is what
// has to be brought first ("install web browser": the browser's own release
// archive or its package). A program the plan already put on the computer
// (its "command:<concept>" fact in the simulated state) is not missing again.
func (r *Runner) wayMissingProgram(res *Resolution, p Plan, f *planFacts) string {
	for _, c := range r.commandsFor(res, p) {
		if !strings.Contains(c, "{browser}") {
			continue
		}
		if f != nil && f.has("command:desktop.web-browser") {
			return ""
		}
		if !r.anyCommandInstalled("desktop.web-browser") {
			return "desktop.web-browser"
		}
	}
	return ""
}

// goalExecutable reports whether the goal action can run in the state, and
// what its best way still lacks.
func (r *Runner) goalExecutable(res *Resolution, f *planFacts) (bool, string) {
	actOn := res.ActOn
	best := ""
	plans := r.s.Plans(res.ActionID, actOn)
	// A way that needs nothing on screen — a command run where the desktop
	// runs commands — makes the goal executable whatever is visible: changing
	// the background colour is a command, the desktop does not have to be a
	// thing on screen to be changed.
	for _, p := range plans {
		if p.Primitive == "act.run" && r.planRequirement(res, p, f) == "" {
			return true, ""
		}
	}
	// What is acted on must be there, unless the action brings it there
	// itself (opening, installing) or runs without it (a command on the host,
	// a key, a question).
	switch res.ActionID {
	case "act.open", "act.install", "act.run", "act.key", "act.ask", "act.wait", "act.undo", "act.print":
	default:
		// The thing must be on screen — as itself, or as the icon/launcher
		// that stands for it when the request is about that icon ("right
		// click the icon"), which is what the action is then done to.
		if !f.has(actOn) && !f.hasThing(actOn) && !(r.s.graph.IsA(actOn, "program") && f.hasThing(CWindow)) {
			return false, actOn
		}
	}
	for _, p := range plans {
		if miss := r.planRequirement(res, p, f); miss == "" {
			return true, ""
		} else if best == "" {
			best = miss
		}
	}
	return false, best
}

// producers are the requests that make a missing fact true: an action that
// expects the fact afterwards, a thing that shows it, the install for a
// missing command.
func (r *Runner) producers(missing string, res *Resolution) []planStep {
	var out []planStep
	g := r.s.graph
	if strings.HasPrefix(missing, "command:") {
		target := strings.TrimPrefix(missing, "command:")
		if c, ok := g.Get(target); ok && g.IsA(target, "program") {
			out = append(out, planStep{request: "install " + c.Name, produces: missing, why: fmt.Sprintf("%s is not installed; the package manager puts it on the computer", c.Name)})
		}
		return out
	}
	seen := map[string]bool{}
	// The thing's own opening first (what a person would do), then its
	// whole's opening, then whatever else expects or shows it.
	if c, ok := g.Get(missing); ok && c.Taskable {
		if id, _, ok := primaryAffordance(g, missing); ok && id == "act.open" {
			req := "open " + strings.ToLower(c.Name)
			seen[req] = true
			out = append(out, planStep{request: req, produces: missing, why: fmt.Sprintf("the %s is opened for this", c.Name)})
		}
		// A program (or a kind of program: "web browser") that this computer
		// does not have yet is installed first: the package manager (or the
		// program's own release archive) puts it on the computer.
		if g.IsA(missing, "program") {
			req := "install " + strings.ToLower(c.Name)
			if !seen[req] {
				seen[req] = true
				out = append(out, planStep{request: req, produces: "command:" + missing, why: fmt.Sprintf("%s is not installed; the package manager puts it on the computer", c.Name)})
			}
		}
	}
	// A part (a button, a field, a pad) comes with its whole — up through the
	// parts to the first whole a request can open.
	for whole := range g.AncestorsHasPart(missing) {
		if c, ok := g.Get(whole); ok && c.Taskable {
			req := "open " + strings.ToLower(c.Name)
			if !seen[req] {
				seen[req] = true
				out = append(out, planStep{request: req, produces: missing, why: fmt.Sprintf("the %s is part of the %s: the %s is opened", nameOf(g, missing), c.Name, c.Name)})
			}
			break
		}
	}
	// What expects the missing thing after one of its actions.
	for _, e := range g.Edges() {
		if e.Relation != RelExpect || e.To != missing {
			continue
		}
		for _, a := range e.MetaStrings("after") {
			act, ok := g.Get(a)
			if !ok || act.Kind != KindAction {
				continue
			}
			from, ok := g.Get(e.From)
			if !ok || !from.Taskable {
				continue
			}
			req := strings.TrimSpace(strings.ToLower(act.Aliases[0]) + " " + strings.ToLower(from.Name))
			if !seen[req] {
				seen[req] = true
				out = append(out, planStep{request: req, produces: missing, why: fmt.Sprintf("%s is expected after %s %s", strings.TrimSpace(shortName(missing)+" "+nameOf(g, missing)), act.Name, from.Name)})
			}
		}
	}
	// What shows it (a file manager shows files; a terminal shows a prompt).
	for _, e := range g.Edges() {
		if e.Relation != RelShows || e.To != missing {
			continue
		}
		from, ok := g.Get(e.From)
		if !ok || !from.Taskable {
			continue
		}
		req := "open " + strings.ToLower(from.Name)
		if !seen[req] {
			seen[req] = true
			out = append(out, planStep{request: req, produces: missing, why: fmt.Sprintf("%s is shown by the %s", nameOf(g, missing), from.Name)})
		}
	}
	return out
}

// AncestorsHasPart lists the wholes a concept is a part of, directly first,
// then their wholes (breadth-first, a part of a part is still in the whole).
func (g *Graph) AncestorsHasPart(id string) map[string]bool {
	out := map[string]bool{}
	frontier := []string{id}
	for depth := 0; depth < 3 && len(frontier) > 0; depth++ {
		var next []string
		for _, cur := range frontier {
			for _, e := range g.In(cur, RelHasPart) {
				if !out[e.From] && e.From != id {
					out[e.From] = true
					next = append(next, e.From)
				}
			}
		}
		frontier = next
	}
	return out
}

func nameOf(g *Graph, id string) string {
	if c, ok := g.Get(id); ok {
		return c.Name
	}
	return shortName(id)
}

// producesOf is what a request adds to the state once done: the concepts its
// action expects afterwards, and the thing itself when it is an opening.
func (r *Runner) producesOf(req string) []string {
	res := ResolveLocal(r.s.graph, req)
	if res == nil {
		return nil
	}
	var out []string
	for _, cid := range append([]string{res.ActOn}, r.s.graph.Lineage(res.ActOn)...) {
		for _, e := range r.s.graph.Out(cid, RelExpect) {
			for _, a := range e.MetaStrings("after") {
				if a == res.ActionID {
					out = append(out, e.To)
				}
			}
		}
	}
	if res.ActionID == "act.open" || res.ActionID == "act.install" {
		out = append(out, res.ActOn)
		if res.ActionID == "act.install" {
			out = append(out, "command:"+res.ActOn)
		}
	}
	return out
}

// executable reports whether a request can run now.
func (r *Runner) executable(req string, f *planFacts) bool {
	res := ResolveLocal(r.s.graph, req)
	if res == nil {
		return false
	}
	if res.ActionID == "act.install" {
		// Installing runs in the engine itself (the package manager): it
		// needs nothing on screen, only a package manager on the computer.
		return pickTool([]string{"apt-get", "apt", "dnf", "yum", "pacman", "zypper"}) != ""
	}
	ok, _ := r.goalExecutable(res, f)
	return ok
}

// apply adds a request's products to a state.
func (r *Runner) apply(req string, f *planFacts) *planFacts {
	n := f.clone()
	for _, p := range r.producesOf(req) {
		n.onScreen[p] = true
		if !strings.HasPrefix(p, "command:") {
			n.thing[p] = true // what a step produces is the thing, not an icon of it
		}
	}
	return n
}

// planPath is the chain of requests from the current state to one in which the
// goal is executable: forward expansion of executable steps that produce what
// the goal needs (backward from its missing facts), breadth-first, depth ≤ 3.
// nil when no path is found.
func (r *Runner) planPath(res *Resolution, f *planFacts) []planStep {
	if ok, _ := r.goalExecutable(res, f); ok {
		return nil
	}
	type node struct {
		f     *planFacts
		steps []planStep
		depth int
	}
	// Backward: what the goal lacks, and what lacks producing those (2 levels).
	needed := map[string]bool{}
	var missing []string
	// What the goal lacks: its target itself (nothing to act on), and what
	// each of its ways needs.
	if _, m := r.goalExecutable(res, f); m != "" && !f.hasThing(m) {
		needed[m] = true
		missing = append(missing, m)
	}
	for _, p := range r.s.Plans(res.ActionID, res.ActOn) {
		if m := r.planRequirement(res, p, f); m != "" && !needed[m] {
			needed[m] = true
			missing = append(missing, m)
		}
	}
	directMissing := append([]string{}, missing...)
	for level := 0; level < 2; level++ {
		var next []string
		for _, m := range missing {
			for _, prod := range r.producers(m, res) {
				for _, p := range r.producesOf(prod.request) {
					if !needed[p] && !f.has(p) {
						needed[p] = true
						next = append(next, p)
					}
				}
			}
		}
		missing = next
	}
	queue := []node{{f: f}}
	seen := map[string]bool{}
	for len(queue) > 0 {
		n := queue[0]
		queue = queue[1:]
		if n.depth >= 3 {
			continue
		}
		// Forward: requests executable now that produce what the goal lacks
		// directly; only when none is, those producing what the missing
		// things need in turn. The thing's own opening leads.
		direct := map[string]bool{}
		for _, m := range directMissing {
			direct[m] = true
		}
		var cands []planStep
		for tier := 0; tier < 2 && len(cands) == 0; tier++ {
			for need := range needed {
				if (tier == 0) != direct[need] {
					continue
				}
				for _, prod := range r.producers(need, res) {
					if r.executable(prod.request, n.f) && !seen[prod.request] {
						cands = append(cands, prod)
					}
				}
			}
		}
		if len(cands) > 4 {
			cands = cands[:4]
		}
		for _, c := range cands {
			seen[c.request] = true
			nf := r.apply(c.request, n.f)
			steps := append(append([]planStep{}, n.steps...), c)
			if ok, _ := r.goalExecutable(res, nf); ok {
				return steps
			}
			queue = append(queue, node{f: nf, steps: steps, depth: n.depth + 1})
		}
	}
	return nil
}
