package conceptspace

import (
	"context"
	crand "crypto/rand"
	"errors"
	"fmt"
	"image"
	"image/color"
	"image/png"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"time"
)

// Reaching what is not on screen. Nothing here knows any concept: the
// runner asks the graph where a thing comes from (what expects it after
// which action), which commands do a thing (and how likely each is here),
// and how a window is carried — the graph holds the knowledge.

// windowsBefore lists the windows identified on the latest frame.
func (r *Runner) windowsBefore() []*Instance {
	obs := r.s.LatestFrame()
	if obs == nil {
		return nil
	}
	var out []*Instance
	for _, inst := range r.s.NewEvaluator(obs).Evaluate(context.Background(), CWindow, 16) {
		if inst.Identified {
			out = append(out, inst)
		}
	}
	return out
}

// existedBefore reports whether a rect is one of the windows identified
// before the action.
func (r *Runner) existedBefore(rect Rect) bool {
	// The same thing: a menu that opened inside a window that was already
	// there is new, so only a real overlap of the two counts.
	for _, b := range r.before {
		if b.Rect.IoU(rect) >= 0.5 {
			return true
		}
	}
	return false
}

// available reports whether a concept can be acted on now: it is on
// screen, or it is the desktop or the display, which always are.
func (r *Runner) available(id string) bool {
	return id == "desktop" || id == "display" || r.onScreen(id)
}

// produce brings on screen what a way needs but cannot find. The graph
// says what expects that thing after which action on what: the
// applications button expects the applications menu after a click, the
// desktop expects its run dialog after a key. The expecting thing, when it
// is on screen, is acted on through its own way, and the expectation is
// verified like any other. It reports whether the thing now exists.
func (r *Runner) produce(ctx context.Context, res *Resolution, plan Plan) bool {
	need := plan.Target
	if need == "" || ctx.Err() != nil {
		return false
	}
	if r.identifiedNow(need) {
		return true // it is on screen already (a menu left open, a dialog)
	}
	r.produced[need] = true
	g := r.s.graph
	// What produces it: the thing itself, and what holds it directly as a
	// part (a menu holds its entries). An expectation of a *kind* of it (a
	// launcher expects "a window" after a click) does not produce this
	// particular thing and is not followed.
	sources := []string{need}
	for _, e := range g.In(need, RelHasPart) {
		sources = append(sources, e.From)
	}
	type source struct {
		from, action string
		edge         *Edge
	}
	var cands []source
	for _, cid := range uniqStrings(sources) {
		for _, e := range g.In(cid, RelExpect) {
			if !r.available(e.From) || e.From == need {
				continue
			}
			for _, a := range e.MetaStrings("after") {
				cands = append(cands, source{e.From, a, e})
			}
		}
	}
	sort.SliceStable(cands, func(i, j int) bool { return r.s.EdgeProb(cands[i].edge) > r.s.EdgeProb(cands[j].edge) })
	if len(cands) == 0 {
		r.event("reach", need, "", fmt.Sprintf("%s is not on screen, and nothing on screen is known to produce it", shortName(need)))
	}
	for _, c := range cands {
		if ctx.Err() != nil {
			return false
		}
		var way *Plan
		for _, p := range r.s.Plans(c.action, c.from) {
			if p.Primitive == "act.wait" || (p.Command && len(r.commandsFor(res, p)) == 0) {
				continue
			}
			way = &p
			break
		}
		if way == nil {
			r.event("reach", need, "", fmt.Sprintf("%s would produce the %s, but no way to %s it is known", shortName(c.from), shortName(need), shortName(c.action)))
			continue
		}
		if key := c.edge.MetaString("key"); key != "" {
			if _, ok := way.Params["key"].(string); !ok {
				way.Params["key"] = key
			}
		}
		name := shortName(c.from)
		if concept, ok := g.Get(c.from); ok && concept.Name != "" {
			name = concept.Name
		}
		what := shortName(need)
		if concept, ok := g.Get(need); ok && concept.Name != "" {
			what = concept.Name
		}
		r.event("reach", need, "", fmt.Sprintf("%s is not on screen; the %s produces it: %s", what, name, r.describePlan(*way)))
		r.subtask(2, fmt.Sprintf("No %s on screen: %s to get it", what, r.describePlan(*way)), true, nil)
		inst := r.recognize(ctx, c.from)
		if inst == nil {
			r.event("reach", c.from, "", fmt.Sprintf("the %s is not on screen either", name))
			continue
		}
		syn := &Resolution{ConceptID: c.from, ConceptName: name, ActionID: c.action, ActionName: c.action, ActOn: c.from, By: "graph", Confidence: r.s.EdgeProb(c.edge), Reason: "to get " + what}
		ok, att := r.actAndVerify(ctx, syn, *way, inst, 0)
		if ok {
			r.event("reach", need, "", fmt.Sprintf("%s now on screen", what))
			return true
		}
		r.event("reach", c.from, "", fmt.Sprintf("did not get the %s: %s", what, att.Note))
	}
	return false
}

// openCategory opens the submenu of the open menu that shows the target: the
// graph says what shows it (every settings page is shown by "Settings", the
// category of the applications menu); when that thing's name is an entry of
// the open menu, the entry is clicked and its submenu appears — the way a
// person reads a menu: category first, then the page.
func (r *Runner) openCategory(ctx context.Context, res *Resolution) bool {
	obs := r.s.LatestFrame()
	if obs == nil || r.deps.Actuator == nil || !r.onScreen(CMenu) {
		return false
	}
	var menus []Rect
	for _, m := range obs.Evidence(CMenu) {
		if m.Conf >= 0.5 {
			menus = append(menus, m.Rect)
		}
	}
	if len(menus) == 0 {
		return false
	}
	var names []string
	for _, e := range r.s.graph.In(res.ConceptID, RelShows) {
		if c, ok := r.s.graph.Get(e.From); ok && c.Name != "" {
			names = append(names, c.Name)
		}
	}
	for _, alias := range []string{"settings", "preferences", "system", "accessories", "administration"} {
		names = append(names, alias)
	}
	opened := map[string]bool{}
	if r.ep != nil {
		_ = opened
	}
	for _, l := range obs.Evidence("desktop.label") {
		t := strings.ToLower(l.DetailString("text"))
		if t == "" {
			continue
		}
		inMenu := false
		for _, m := range menus {
			if m.ContainsPoint((l.Rect.X0+l.Rect.X1)/2, (l.Rect.Y0+l.Rect.Y1)/2) {
				inMenu = true
				break
			}
		}
		if !inMenu {
			continue
		}
		for _, n := range names {
			nn := strings.ToLower(n)
			if len(nn) < 4 || len(t) < 3 {
				continue
			}
			if t != nn && !(strings.HasPrefix(t, nn) || strings.HasPrefix(nn, t)) && !(len(t) >= 4 && strings.HasPrefix(nn, t[:len(t)-1])) {
				continue // the letter reader may drop or add a letter; a shared prefix of most of the word is enough
			}
			if r.categoryTried[l.Rect] {
				continue
			}
			if r.categoryTried == nil {
				r.categoryTried = map[Rect]bool{}
			}
			r.categoryTried[l.Rect] = true
			cx, cy := l.Rect.Center()
			r.event("reach", res.ConceptID, "", fmt.Sprintf("the %s shows it: open that category of the menu (click the entry at %s)", n, fmtRect(l.Rect)))
			r.subtask(2, fmt.Sprintf("Open the %s category of the menu", n), true, nil)
			_ = r.deps.Actuator.MoveTo(ctx, cx, cy)
			sleepCtx(ctx, 200*time.Millisecond)
			_ = r.deps.Actuator.Click(ctx, cx, cy)
			sleepCtx(ctx, 500*time.Millisecond)
			r.observe(ctx, true)
			return true
		}
	}
	return false
}

// identifiedNow reports whether any instance of a concept is identified on
// the latest frame.
func (r *Runner) identifiedNow(conceptID string) bool {
	obs := r.s.LatestFrame()
	if obs == nil {
		return false
	}
	for _, inst := range r.s.NewEvaluator(obs).Evaluate(context.Background(), conceptID, r.s.config.MaxAnchors) {
		if inst.Identified {
			return true
		}
	}
	return false
}

// closeAfter closes a menu or dialog a way opened and left open, through the
// graph's own way of closing it (a key), before the next way is tried.
func (r *Runner) closeAfter(ctx context.Context, plan Plan) {
	t := plan.Target
	if t == "" || ctx.Err() != nil {
		return
	}
	if !r.s.graph.IsA(t, CMenu) && !r.s.graph.IsA(t, "desktop.dialog") && t != CMenu {
		return
	}
	if !r.onScreen(t) || t != CMenu && !r.s.graph.IsA(t, CMenu) && !r.s.graph.IsA(t, "desktop.dialog") {
		return
	}
	// What the pixels took for a menu may be an application's window (the
	// Application Finder: a search field over a list): Escape would close
	// the window, not a menu. A "menu" that is a window the window manager
	// lists is left alone.
	if t == CMenu {
		if obs := r.s.LatestFrame(); obs != nil {
			for _, inst := range r.ep.OnScreen {
				if inst.Identified && inst.ConceptID == CMenu {
					for _, w := range x11WindowsOf(obs) {
						if w.app() && !w.OverrideRedirect && w.rect().IoU(inst.Rect) >= 0.5 {
							r.event("reach", CMenu, "", fmt.Sprintf("the menu at %s is the window %q the window manager lists: not closed with Escape", fmtRect(inst.Rect), w.Title))
							return
						}
					}
				}
			}
		}
	}
	for _, p := range r.s.Plans("act.close", t) {
		if p.Primitive != "act.key" {
			continue
		}
		key, _ := p.Params["key"].(string)
		var mods []string
		if k, m, ok := normalizeKey(key); ok {
			key, mods = k, m
		}
		if key == "" {
			continue
		}
		r.recordAction(t, r.conceptName(t), fmt.Sprintf("close %s: %s", r.conceptName(t), key))
		_ = r.deps.Actuator.TapKey(ctx, key, mods)
		sleepCtx(ctx, 400*time.Millisecond)
		r.failed = nil
		return
	}
}

// activeDE returns the detected desktop environment (from the graph, working
// memory, on-screen env prober, or standard XDG environment variables).
func (r *Runner) activeDE() string {
	if de := strings.ToLower(r.s.graph.DE()); de != "" {
		return de
	}
	if f, ok := r.s.Memory().GetFact("env.de"); ok {
		if s, ok := f.Value.(string); ok && s != "" {
			return strings.ToLower(s)
		}
	}
	for _, envVar := range []string{"XDG_CURRENT_DESKTOP", "DESKTOP_SESSION", "XDG_SESSION_DESKTOP"} {
		v := strings.ToLower(os.Getenv(envVar))
		switch {
		case strings.Contains(v, "kde") || strings.Contains(v, "plasma"):
			return "kde"
		case strings.Contains(v, "xfce"):
			return "xfce"
		case strings.Contains(v, "gnome"):
			return "gnome"
		case strings.Contains(v, "mate"):
			return "mate"
		case strings.Contains(v, "cinnamon"):
			return "cinnamon"
		}
	}
	return ""
}

// commandBinary extracts the primary executable name from a shell command line
// (skipping shell keywords like "for"/"if", variable assignments like
// "mon=$(...)", and env prefixes like "DEBIAN_FRONTEND=noninteractive").
func commandBinary(cmd string) string {
	keywords := map[string]bool{
		"for": true, "in": true, "do": true, "done": true, "if": true, "then": true,
		"else": true, "fi": true, "while": true, "case": true, "env": true, "sudo": true,
	}
	// Strip $(...) subshells so inner pipelines (e.g. mon=$(xrandr | awk ...))
	// don't hide the main executable (xfconf-query).
	var stripped strings.Builder
	depth := 0
	for i := 0; i < len(cmd); i++ {
		if i+1 < len(cmd) && cmd[i] == '$' && cmd[i+1] == '(' {
			depth++
			i++
			continue
		}
		if depth > 0 {
			if cmd[i] == '(' {
				depth++
			} else if cmd[i] == ')' {
				depth--
			}
			continue
		}
		stripped.WriteByte(cmd[i])
	}
	for _, stmt := range strings.FieldsFunc(stripped.String(), func(r rune) bool { return r == ';' || r == '&' || r == '|' }) {
		inForList := false // "for d in <words>": the words are values, not commands
		for _, f := range strings.Fields(stmt) {
			switch f {
			case "for", "while", "until":
				inForList = true
				continue
			case "do":
				inForList = false
				continue
			}
			if inForList || keywords[f] {
				continue
			}
			if strings.HasPrefix(f, "{") {
				return f
			}
			if strings.Contains(f, "=") || strings.HasPrefix(f, "$") || strings.HasPrefix(f, "-") || len(f) == 1 {
				continue
			}
			return strings.Trim(f, `"'()`)
		}
	}
	return ""
}

// likely first: the target's (and action's) `done-by` edges, prioritized by
// whether the command's binary is actually installed on this machine and
// whether it matches the active desktop environment.
func (r *Runner) commandsFor(res *Resolution, plan Plan) []string {
	if !plan.Command {
		return nil
	}
	target := res.ActOn
	if res.ActionID == "act.set" {
		target = res.ConceptID
	}
	de := r.activeDE()
	type cand struct {
		cmd       string
		p         float64
		edge      *Edge
		installed bool
		install   bool // installs the program with a package manager: last resort
		deMatch   int  // 2 = matches active DE, 1 = generic, 0 = other DE
		named     bool // the request names this very command ("open thunar")
		delegate  bool // hands off to the desktop's default; not the program itself
		skip      bool
		why       string
	}
	var cands []cand
	seen := map[string]bool{}
	sources := append([]string{target}, r.s.graph.Lineage(target)...)
	if res.ActionID != "" {
		sources = append(sources, res.ActionID)
	}
	for _, cid := range sources {
		fromKind := cid != target
		for _, e := range r.s.graph.Out(cid, RelDoneBy) {
			cmd := e.MetaString("cmd")
			if cmd == "" || seen[cmd] {
				continue
			}
			// A kind's own command starts the kind's program, not this one:
			// a web browser's "exo-open --launch WebBrowser" opens whatever
			// browser the desktop has, which is not Firefox. A command
			// inherited from a kind is kept only when it is a template
			// ({name}, {installer} …) or names this program.
			if fromKind && r.s.graph.IsA(target, "program") && !strings.Contains(cmd, "{") && !r.namesProgramCmd(target, cmd) {
				continue
			}
			// If an edge is scoped to a specific action (e.g. act.update vs act.upgrade),
			// only use it for that action.
			if ea := e.MetaString("action"); ea != "" && res.ActionID != "" && ea != res.ActionID {
				continue
			}
			seen[cmd] = true
			c := cand{cmd: cmd, p: r.s.EdgeProb(e), edge: e, deMatch: 1, named: r.namesCmd(res, cmd), delegate: e.MetaBool("delegate")}
			req := strings.ToLower(e.MetaString("requires"))
			if req != "" && req != "none" {
				switch {
				case de != "" && req == de:
					c.deMatch = 2
				case strings.HasPrefix(req, "distro."):
					// A distribution-family command (Ubuntu's chromium is a
					// snap stub, Fedora's is a package…): used only on that
					// family (Ubuntu is a Debian-family distribution, so a
					// distro.debian way applies there too). An unknown
					// distribution does not skip it.
					fam := hostDistroFamily()
					if fam == "" || fam == req || r.s.graph.IsA(fam, req) {
						c.deMatch = 2
					} else {
						c.deMatch = 0
						c.skip = true
						c.why = req
					}
				case r.onScreen(req):
					c.deMatch = 2
				case de != "" && (req == "xfce" || req == "kde" || req == "gnome" || req == "mate" || req == "cinnamon"):
					c.deMatch = 0
					c.skip = true
					c.why = req
				default:
					c.deMatch = 0
				}
			}
			// Check whether the command's primary executable is installed locally.
			first := commandBinary(cmd)
			c.install = strings.Contains(cmd, "{installer}")
			switch {
			case strings.HasPrefix(first, "{name}"):
				// "{name}" is the program's own name as a command: installed
				// only when that command is (an uninstalled program's own
				// name looked like a template that "is installed", which
				// made the installer count as unnecessary).
				name := ""
				if cc, ok := r.s.graph.Get(target); ok {
					name = strings.ToLower(cc.Name)
					if strings.ContainsAny(name, " ") {
						name = strings.ToLower(shortName(cc.ID))
					}
				}
				c.installed = name != "" && commandWorksCached(name)
			case strings.HasPrefix(first, "{"):
				c.installed = true // template resolved later by fillCommand ({installer}, {downloader}, …)
			case first != "":
				// A command that exists but cannot run (a snap stub for a
				// program that needs snapd) is not the program installed.
				c.installed = commandWorksCached(first)
			}
			cands = append(cands, c)
		}
	}
	sort.SliceStable(cands, func(i, j int) bool {
		if cands[i].named != cands[j].named {
			return cands[i].named
		}
		if cands[i].installed != cands[j].installed {
			return cands[i].installed
		}
		// A command that starts the program itself comes before a launcher
		// that only asks the desktop for its default ("exo-open …").
		if cands[i].delegate != cands[j].delegate {
			return !cands[i].delegate
		}
		if cands[i].deMatch != cands[j].deMatch {
			return cands[i].deMatch > cands[j].deMatch
		}
		return cands[i].p > cands[j].p
	})
	// Check if at least one non-skipped command is installed locally; if so,
	// drop uninstalled commands so we never waste seconds on missing binaries.
	anyInstalled := false
	for _, c := range cands {
		if !c.skip && c.installed && !c.install {
			anyInstalled = true
			break
		}
	}
	var out []string
	for _, c := range cands {
		// Installing a program is the last resort: never while a command that
		// starts it is installed (it was tried after a mere verification miss).
		if c.install && anyInstalled {
			r.event("plan", target, "", fmt.Sprintf("command %q skipped: the program is installed", c.cmd))
			continue
		}
		if c.skip {
			if concept, ok := r.s.graph.Get(c.why); ok {
				r.event("plan", target, "", fmt.Sprintf("command %q skipped: for %s", c.cmd, concept.Name))
			}
			continue
		}
		if anyInstalled && !c.installed {
			continue
		}
		out = append(out, rootBrowserFlags(c.cmd))
	}
	return out
}

// runningAsRoot reports whether the engine runs as root (a container): a
// Chromium-based browser refuses to start as root without --no-sandbox.
var runningAsRoot = func() bool { return os.Geteuid() == 0 }

// chromiumFamily reports whether a command launches a Chromium/Chrome
// browser (by the binary it runs, whatever its arguments).
func chromiumFamily(cmd string) bool {
	switch filepath.Base(commandBinary(cmd)) {
	case "chromium", "chromium-browser", "google-chrome", "google-chrome-stable", "brave-browser":
		return true
	}
	return false
}

// browserLaunchFlags adds what a Chromium-family browser needs to open
// straight into a usable window on a fresh profile: without --no-first-run a
// new profile shows the full-screen "Start Chromium" welcome screen — no tab
// strip, no address bar, the page's own button the only way on — so no site
// can be opened and no tab counted until someone clicks it. Any user, root
// or not.
func browserLaunchFlags(cmd string) string {
	if strings.Contains(cmd, "--no-first-run") || !chromiumFamily(cmd) {
		return cmd
	}
	return cmd + " --no-first-run"
}

// rootBrowserFlags adds --no-sandbox to a Chromium/Chrome launch command when
// running as root: without it the browser exits at once ("Running as root
// without --no-sandbox is not supported") and no window can open. --test-type
// keeps the browser from showing its "unsupported command-line flag" warning
// bar for it. A normal (non-root) session launches the browser with only the
// fresh-profile flags (browserLaunchFlags).
func rootBrowserFlags(cmd string) string {
	cmd = browserLaunchFlags(cmd)
	if !runningAsRoot() || strings.Contains(cmd, "--no-sandbox") {
		return cmd
	}
	if chromiumFamily(cmd) {
		if strings.Contains(cmd, "--test-type") {
			return cmd + " --no-sandbox"
		}
		return cmd + " --no-sandbox --test-type"
	}
	return cmd
}

// browserCommand is the command that opens an address in a browser: an
// installed browser's own binary first (chromium, firefox, google-chrome — the
// programs the ways know and the engine itself installs, a Chromium snapshot
// in /usr/local/bin included), and only when none is installed the desktop's
// generic opener (xdg-open). xdg-open cannot open a browser installed from
// its own archive (a Chromium snapshot has no .desktop entry): on Xfce it
// falls back to "www-browser" and fails in a terminal window ("Failed to
// execute child process www-browser: No such file or directory").
func (r *Runner) browserCommand() string {
	for _, tool := range []string{"chromium", "firefox", "google-chrome", "chromium-browser", "brave-browser"} {
		if toolAvailable(tool) {
			return tool
		}
	}
	if toolAvailable("xdg-open") {
		return "xdg-open"
	}
	return ""
}

// fasterInstallCommand fills in an install command for the package manager
// that will run it. By default a package manager pulls in every recommended
// package of the program: on a fresh container that is two to five times as
// many packages as the program needs — GIMP is 84 packages and ~2-3 minutes
// with recommends, 42 packages and ~1 minute without — and a program works
// the same without them (VLC's interface and output plugins, its
// dependencies, stay: 119 packages without the recommends, 216 with). The
// non-interactive front end is set for apt so a package that asks a question
// never blocks the install; dnf and zypper get their own "no weak
// dependencies" flags. A command that already carries its choice (the
// release-archive ways name --no-install-recommends themselves) is left as
// written.
func fasterInstallCommand(tool, cmd string) string {
	if strings.Contains(cmd, "{installer}") {
		cmd = strings.ReplaceAll(cmd, "{installer}", tool)
	}
	if !strings.Contains(cmd, "install") {
		return cmd
	}
	switch tool {
	case "apt-get", "apt":
		if !strings.Contains(cmd, "--no-install-recommends") {
			cmd = addArgAfterVerb(cmd, "install", "--no-install-recommends")
		}
		if !strings.Contains(cmd, "DEBIAN_FRONTEND=") {
			cmd = "DEBIAN_FRONTEND=noninteractive " + cmd
		}
	case "dnf", "yum":
		if !strings.Contains(cmd, "install_weak_deps") {
			cmd = addArgAfterVerb(cmd, "install", "--setopt=install_weak_deps=False")
		}
	case "zypper":
		if !strings.Contains(cmd, "--no-recommends") {
			cmd = addArgAfterVerb(cmd, "install", "--no-recommends")
		}
	}
	return cmd
}

// addArgAfterVerb inserts an argument right after a command word ("install"
// in `apt-get install -y gimp`), keeping the rest of the command as written.
func addArgAfterVerb(cmd, verb, arg string) string {
	re := regexp.MustCompile(`(\b` + regexp.QuoteMeta(verb) + `)(\s+)`)
	if !re.MatchString(cmd) {
		return cmd
	}
	return re.ReplaceAllString(cmd, "${1} "+arg+"${2}")
}

// fillCommand substitutes what the request names into a command line: the
// program's own name ({name}), the color ({color}) and a flat image of it
// ({image}).
func (r *Runner) fillCommand(res *Resolution, cmd string) (string, error) {
	// Tools are interchangeable: the knowledge says which tools can do a
	// thing, the machine says which of them it has — the first one present
	// is used, and the way is skipped when none is.
	if strings.Contains(cmd, "{downloader}") {
		tool := pickTool([]string{"curl", "wget", "aria2c"})
		if tool == "" {
			return "", fmt.Errorf("no download tool (curl, wget, aria2c) is installed")
		}
		cmd = strings.ReplaceAll(cmd, "{downloader}", tool)
	}
	installing := strings.Contains(cmd, "{installer}")
	if installing {
		tool := pickTool([]string{"apt-get", "apt", "dnf", "yum", "pacman", "zypper"})
		if tool == "" {
			return "", fmt.Errorf("no package manager (apt, dnf, pacman, zypper) is installed")
		}
		cmd = fasterInstallCommand(tool, cmd)
	}
	if strings.Contains(cmd, "{browser}") {
		tool := r.browserCommand()
		if tool == "" {
			return "", fmt.Errorf("no web browser command is installed")
		}
		cmd = strings.ReplaceAll(cmd, "{browser}", rootBrowserFlags(tool))
	}
	// Opening a named file or place ("open /root/shopping.txt in a text
	// editor"): the program's command gets the path as its argument
	// ("mousepad /root/shopping.txt") when the command does not name it
	// itself.
	if res.ActionID == "act.open" {
		if p, _ := res.Params["path"].(string); p != "" && !strings.Contains(cmd, "{path}") && !strings.Contains(cmd, "{name}") && !strings.Contains(cmd, "{url}") && !strings.Contains(cmd, "{domain}") {
			cmd = strings.TrimSpace(cmd) + " " + shellQuote(expandPath(p))
		}
	}
	if !strings.Contains(cmd, "{") {
		return cmd, nil
	}
	target := res.ActOn
	if res.ActionID == "act.set" {
		target = res.ConceptID
	}
	if strings.Contains(cmd, "{name}") {
		// The name the request gave, else the thing's own name (a program
		// installed under its name).
		name, _ := res.Params["name"].(string)
		if name == "" {
			if c, ok := r.s.graph.Get(target); ok {
				name = strings.ToLower(c.Name)
				if strings.ContainsAny(name, " ") {
					name = strings.ToLower(shortName(c.ID))
				}
			}
		}
		if installing {
			// Installing: the package is named after the program's command
			// (firefox, thunar, galculator), not after its description
			// ("web browser" is not a package).
			if pkg := launchPackage(r, target); pkg != "" {
				name = pkg
			}
		}
		if strings.ContainsAny(name, "\"'`$;&|<>") {
			return "", fmt.Errorf("not a usable name: %q", name)
		}
		// If a target directory path was specified (e.g. "create dir foo in /tmp"),
		// join path and name so mkdir/touch creates it in the requested place.
		if p, _ := res.Params["path"].(string); p != "" && (res.ActionID == "act.create") {
			name = filepath.Join(expandPath(p), name)
		}
		// Quote names containing spaces safely for sh -c.
		if strings.ContainsAny(name, " \t") {
			name = "'" + strings.ReplaceAll(name, "'", `'\''`) + "'"
		}
		cmd = strings.ReplaceAll(cmd, "{name}", name)
	}
	// A website address: the domain as given and the full address (with its
	// scheme — https when none was written: a browser opens a bare domain
	// over the web).
	if strings.Contains(cmd, "{url}") || strings.Contains(cmd, "{domain}") {
		url, _ := res.Params["url"].(string)
		domain, _ := res.Params["domain"].(string)
		if url == "" {
			url = domain
		}
		if domain == "" {
			domain = url
		}
		if u := strings.TrimSpace(url); u != "" {
			if !strings.Contains(u, "://") {
				// A local page or a device on the network (an IP host, a
				// host with a port: "127.0.0.1:8001", "192.168.1.10") is
				// served over plain HTTP: a browser would not fail it on TLS.
				scheme := "https://"
				if siteIsLocalOrPort(u) {
					scheme = "http://"
				}
				u = scheme + u
			}
			if strings.ContainsAny(u, "\"'`$;&|<> \t") {
				return "", fmt.Errorf("not a usable website address: %q", u)
			}
			cmd = strings.ReplaceAll(cmd, "{url}", u)
		}
		if d := strings.TrimSpace(domain); d != "" {
			if strings.ContainsAny(d, "\"'`$;&|<> \t/") {
				return "", fmt.Errorf("not a usable domain name: %q", d)
			}
			cmd = strings.ReplaceAll(cmd, "{domain}", d)
		}
	}
	if value, ok := res.Params["value"].(string); ok && value != "" {
		hex := ""
		if value == "random" {
			// A random color is picked once and remembered on the request:
			// the command that checks a tool and the command that runs (and a
			// retry) all use the same color.
			hex, _ = res.Params["valueHex"].(string)
			if hex == "" {
				hex = randomHexColor()
				res.Params["valueHex"] = hex
			}
		} else if c, ok := r.s.graph.Get(value); ok && c.Attributes != nil {
			hex, _ = c.Attributes["rgb"].(string)
		}
		if hex != "" {
			cmd = strings.ReplaceAll(cmd, "{color}", hex)
			if strings.Contains(cmd, "{image}") {
				path, err := r.colorImage(hex)
				if err != nil {
					return "", err
				}
				cmd = strings.ReplaceAll(cmd, "{image}", path)
			}
		}
	}
	if strings.Contains(cmd, "{color}") || strings.Contains(cmd, "{image}") {
		return "", fmt.Errorf("the request names no color for the command")
	}

	return cmd, nil
}

// siteIsLocalOrPort reports whether a written website address is a local
// page or a device on the network — an IP host, "localhost" or a host with
// an explicit port — which is served over plain HTTP.
func siteIsLocalOrPort(u string) bool {
	host := siteAddressHost(u)
	if host == "" {
		return false
	}
	h, port := splitHostPort(host)
	if port != "" || h == "localhost" {
		return true
	}
	return isIPv4Host(h)
}

// randomHexColor returns a random #rrggbb color (a color chosen for a
// request that asked for one, "change background to random color").
func randomHexColor() string {
	var b [3]byte
	if _, err := crand.Read(b[:]); err != nil {
		n := time.Now().UnixNano()
		b = [3]byte{byte(n), byte(n >> 8), byte(n >> 16)}
	}
	return fmt.Sprintf("#%02x%02x%02x", b[0], b[1], b[2])
}

// colorImage writes a small image of one color, for desktops whose
// background is set as a picture.
func (r *Runner) colorImage(hex string) (string, error) {
	dir := filepath.Join(os.TempDir(), "concept-space")
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return "", err
	}
	path := filepath.Join(dir, "color"+strings.ReplaceAll(strings.ToLower(hex), "#", "")+".png")
	if _, err := os.Stat(path); err == nil {
		return path, nil
	}
	rgbv, ok := parseHexColor(hex)
	if !ok {
		return "", fmt.Errorf("not a color: %s", hex)
	}
	img := image.NewRGBA(image.Rect(0, 0, 32, 32))
	for y := 0; y < 32; y++ {
		for x := 0; x < 32; x++ {
			img.Set(x, y, color.RGBA{rgbv.R, rgbv.G, rgbv.B, 255})
		}
	}
	f, err := os.Create(path)
	if err != nil {
		return "", err
	}
	defer f.Close()
	if err := png.Encode(f, img); err != nil {
		return "", err
	}
	return path, nil
}

// dragGeometry is where a window is grabbed (its header, away from its
// buttons) and where that point goes so the window lands where the request
// says: a corner, a point, or a shift.
func (r *Runner) dragGeometry(res *Resolution, plan Plan, inst *Instance) (gx, gy, tx, ty int, err error) {
	screen := obsRectSize(r)
	// A window the window manager lists: its whole frame is what moves or
	// resizes, kept inside the work area — never a word or a menu line read
	// on it (a fragment whose height is not the window's).
	if obs := r.actionObservation(); obs != nil {
		if w := r.x11WindowFor(obs, inst); w != nil {
			return r.windowDragGeometry(res, plan, inst, *w, screen)
		}
	}
	// A corner grab resizes: the window's bottom-right corner is dragged to
	// the requested size (width/height, or smaller), by the requested amount.
	if grab, _ := plan.Params["grab"].(string); grab == "bottom-right" {
		// "wider by 300px", "a third taller": deltas in pixels or as a fraction
		// of the window; width/height name the new size outright.
		dx, dy := 0, 0 // only what was asked changes ("shorter" must not also widen)
		if n := intParam(res.Params, "dx"); n != 0 {
			dx = n
		}
		if n := intParam(res.Params, "dy"); n != 0 {
			dy = n
		}
		if f, ok := res.Params["fx"].(float64); ok && f != 0 {
			dx = int(f * float64(inst.Rect.W()))
		}
		if f, ok := res.Params["fy"].(float64); ok && f != 0 {
			dy = int(f * float64(inst.Rect.H()))
		}
		if f, ok := res.Params["toFx"].(float64); ok && f != 0 && dx == 0 { // "a third wider": a fraction of the window
			dx = int(f * float64(inst.Rect.W()))
		}
		if f, ok := res.Params["toFy"].(float64); ok && f != 0 && dy == 0 {
			dy = int(f * float64(inst.Rect.H()))
		}
		if dx == 0 && dy == 0 {
			dx, dy = 160, 120 // a plain "resize" grows a little
		}
		if w, ok := res.Params["width"].(int); ok && w > 100 {
			dx = w - inst.Rect.W()
		}
		if h, ok := res.Params["height"].(int); ok && h > 80 {
			dy = h - inst.Rect.H()
		}
		if d, _ := res.Params["direction"].(string); d == "smaller" {
			dx, dy = -120, -90
		}
		// Human perception: a resized window stays usable and on screen.
		dx = max(200-inst.Rect.W(), min(screen.X1-8-inst.Rect.X1, dx))
		dy = max(120-inst.Rect.H(), min(screen.Y1-8-inst.Rect.Y1, dy))
		// The frame's outer edge is the resize handle; a few pixels further in is the body.
		gx, gy := inst.Rect.X1-2, inst.Rect.Y1-2
		return gx, gy, min(screen.X1-4, gx+dx), min(screen.Y1-4, gy+dy), nil
	}
	extent := inst.Rect
	if r.recogRef != nil {
		extent = r.s.ExtentOn(context.Background(), r.recogRef, inst)
	}
	header := Rect{X0: extent.X0, Y0: extent.Y0, X1: extent.X1, Y1: extent.Y0 + max(12, extent.H()/10)}
	if r.recogRef != nil {
		if h := r.s.findInside(context.Background(), r.recogRef, "desktop.window-header", extent.Pad(4)); h != nil {
			header = h.Rect
		}
	}
	// Not on a button: the first of a few points along the header that
	// lies in no identified window button.
	var buttons []Rect
	if r.recogRef != nil {
		for _, b := range r.s.NewEvaluator(r.recogRef).Evaluate(context.Background(), "desktop.window-button", 12) {
			if b.Identified && header.Pad(6).ContainsRect(b.Rect) {
				buttons = append(buttons, b.Rect.Pad(6))
			}
		}
	}
	_, gy = header.Center()
	gx = header.X0
	for _, fx := range []float64{0.15, 0.3, 0.45, 0.6, 0.75} {
		x := header.X0 + int(fx*float64(header.W()))
		free := true
		for _, b := range buttons {
			if b.ContainsPoint(x, gy) {
				free = false
				break
			}
		}
		if free {
			gx = x
			break
		}
	}
	if buttonsCoverAll(buttons, header) {
		gx, gy = header.Center()
	}
	// Where the window's corner goes.
	originX, originY := inst.Rect.X0, inst.Rect.Y0
	params := plan.Params
	if params == nil {
		params = map[string]any{}
	}
	if v, ok := res.Params["corner"].(string); ok && v != "" {
		if _, ok := params["corner"]; !ok {
			params["corner"] = v
		}
	}
	for _, k := range []string{"toX", "toY", "dx", "dy"} {
		if v, ok := res.Params[k].(int); ok {
			if _, ok := params[k]; !ok {
				params[k] = v
			}
		}
	}
	for _, k := range []string{"fx", "fy", "toFx", "toFy"} {
		if v, ok := res.Params[k].(float64); ok {
			params[k] = v
		}
	}
	margin := 16
	topMargin := margin
	if r.recogRef != nil {
		for _, pn := range r.recogRef.Evidence("desktop.panel") {
			if pn.Rect.Y0 <= 8 && pn.Rect.Y1 < screen.H()/4 && pn.Rect.Y1+6 > topMargin {
				topMargin = pn.Rect.Y1 + 6
			}
		}
	}
	switch params["corner"] {
	case "top-left":
		originX, originY = margin, topMargin
	case "top-right":
		originX, originY = max(margin, screen.X1-inst.Rect.W()-margin), topMargin
	case "bottom-left":
		originX, originY = margin, max(topMargin, screen.Y1-inst.Rect.H()-margin)
	case "bottom-right":
		originX, originY = max(margin, screen.X1-inst.Rect.W()-margin), max(topMargin, screen.Y1-inst.Rect.H()-margin)
	case "center", "middle":
		originX, originY = (screen.W()-inst.Rect.W())/2, max(topMargin, (screen.H()-inst.Rect.H())/2)
	case "top-center":
		originX, originY = (screen.W()-inst.Rect.W())/2, topMargin
	case "bottom-center":
		originX, originY = (screen.W()-inst.Rect.W())/2, max(topMargin, screen.Y1-inst.Rect.H()-margin)
	case "left-center":
		originX, originY = margin, max(topMargin, (screen.H()-inst.Rect.H())/2)
	case "right-center":
		originX, originY = max(margin, screen.X1-inst.Rect.W()-margin), max(topMargin, (screen.H()-inst.Rect.H())/2)
	}
	if x, y := intParam(params, "toX"), intParam(params, "toY"); x != 0 && y != 0 {
		originX, originY = x, y
	}
	if dx, dy := intParam(params, "dx"), intParam(params, "dy"); dx != 0 || dy != 0 {
		originX, originY = inst.Rect.X0+dx, inst.Rect.Y0+dy
	}
	// Fractions of the screen: "by a third" moves, "to the left third" places.
	if f, ok := params["fx"].(float64); ok && f != 0 {
		originX = inst.Rect.X0 + int(f*float64(screen.W()))
	}
	if f, ok := params["fy"].(float64); ok && f != 0 {
		originY = inst.Rect.Y0 + int(f*float64(screen.H()))
	}
	if f, ok := params["toFx"].(float64); ok && f != 0 {
		if f < 0 {
			originX = int(-f * float64(screen.W()))
		} else {
			originX = int((1-f)*float64(screen.W())) - inst.Rect.W()
		}
	}
	if f, ok := params["toFy"].(float64); ok && f != 0 {
		if f < 0 {
			originY = int(-f * float64(screen.H()))
		} else {
			originY = int((1-f)*float64(screen.H())) - inst.Rect.H()
		}
	}
	// Human perception: a moved window stays whole on the screen and under the
	// panel, as a person would leave it — unless the request says otherwise.
	if !explicitlyOffscreen(res) {
		if inst.Rect.W() <= screen.W()-2*margin {
			originX = max(margin, min(screen.X1-inst.Rect.W()-margin, originX))
		} else {
			originX = max(0, min(screen.X1-inst.Rect.W(), originX))
		}
		if inst.Rect.H() <= screen.H()-topMargin-margin {
			originY = max(topMargin, min(screen.Y1-inst.Rect.H()-margin, originY))
		} else {
			originY = max(0, min(screen.Y1-inst.Rect.H(), originY))
		}
	}
	if originX == inst.Rect.X0 && originY == inst.Rect.Y0 {
		return 0, 0, 0, 0, errAlreadyThere
	}
	tx = max(8, min(screen.X1-8, gx+(originX-inst.Rect.X0)))
	ty = max(topMargin, min(screen.Y1-8, gy+(originY-inst.Rect.Y0)))
	plan.Params = params
	return gx, gy, tx, ty, nil
}

func buttonsCoverAll(buttons []Rect, header Rect) bool {
	if len(buttons) == 0 {
		return false
	}
	y0 := header.Y0 + header.H()/2
	for _, fx := range []float64{0.15, 0.3, 0.45, 0.6, 0.75} {
		x := header.X0 + int(fx*float64(header.W()))
		free := true
		for _, b := range buttons {
			if b.ContainsPoint(x, y0) {
				free = false
			}
		}
		if free {
			return false
		}
	}
	return true
}

// windowDragGeometry is where the pointer grabs a window's frame and where
// that point goes for the window to land at the requested place/size: the
// whole frame has to be at the requested place, kept inside the work area
// (the screen minus panels), not a fragment of it.
func (r *Runner) windowDragGeometry(res *Resolution, plan Plan, inst *Instance, w x11Window, screen Rect) (gx, gy, tx, ty int, err error) {
	obs := r.actionObservation()
	work := desktopWorkArea(obs)
	if work.Empty() {
		work = screen
	}
	cur := w.rect()
	target, perr := placeTargetFree(res, plan, cur, work, obs, w.ID)
	if errors.Is(perr, errAlreadyThere) {
		return 0, 0, 0, 0, errAlreadyThere
	}
	if perr != nil {
		return 0, 0, 0, 0, perr
	}
	resize := res.ActionID == "act.resize" || plan.Params["grab"] == "bottom-right"
	if resize {
		gx, gy = cur.X1-2, cur.Y1-2
		tx = gx + (target.W() - cur.W())
		ty = gy + (target.H() - cur.H())
	} else {
		gx, gy = r.headerGrabPoint(obs, cur)
		tx = gx + (target.X0 - cur.X0)
		ty = gy + (target.Y0 - cur.Y0)
	}
	tx = max(4, min(screen.X1-4, tx))
	ty = max(4, min(screen.Y1-4, ty))
	plan.Params = geometryParams(res, plan)
	return gx, gy, tx, ty, nil
}

// headerGrabPoint is a point on the window's header away from its buttons
// (the first of a few points along the header that lies on no button).
func (r *Runner) headerGrabPoint(obs *Observation, win Rect) (int, int) {
	header := Rect{X0: win.X0, Y0: win.Y0, X1: win.X1, Y1: win.Y0 + min(34, max(12, win.H()/10))}
	if obs != nil {
		if h := r.s.findInside(context.Background(), obs, "desktop.window-header", win.Pad(6)); h != nil && h.Rect.W() >= win.W()*60/100 && h.Rect.H() <= max(60, win.H()/2) {
			header = h.Rect
		}
	}
	_, gy := header.Center()
	var buttons []Rect
	if obs != nil {
		for _, b := range r.s.NewEvaluator(obs).Evaluate(context.Background(), "desktop.window-button", 12) {
			if b.Identified && header.Pad(6).ContainsRect(b.Rect) {
				buttons = append(buttons, b.Rect.Pad(6))
			}
		}
	}
	gx := header.X0
	for _, fx := range []float64{0.15, 0.3, 0.45, 0.6, 0.75} {
		x := header.X0 + int(fx*float64(header.W()))
		free := true
		for _, b := range buttons {
			if b.ContainsPoint(x, gy) {
				free = false
				break
			}
		}
		if free {
			gx = x
			break
		}
	}
	if buttonsCoverAll(buttons, header) {
		gx, gy = header.Center()
	}
	return gx, gy
}

// dragExpectation is where the window should be after the drag.
func (r *Runner) dragExpectation(res *Resolution, plan Plan, inst *Instance) *ExpectationState {
	obs := r.actionObservation()
	screen := obsRectSize(r)
	work := desktopWorkArea(obs)
	if work.Empty() {
		work = screen
	}
	// A window the window manager lists is judged by its whole frame: where
	// the request put it, whole inside the work area (when the window
	// manager's minimum size kept it larger than asked, the size it reached
	// is what is expected, and it is said plainly).
	if w := r.x11WindowFor(obs, inst); w != nil {
		target, err := placeTargetFree(res, plan, w.rect(), work, obs, w.ID)
		if errors.Is(err, errAlreadyThere) {
			target = w.rect()
			err = nil
		}
		if err != nil {
			return nil
		}
		clamped := false
		if r.lastGeom != nil && r.lastGeom.ID == w.ID && r.lastGeom.Clamped {
			target = r.lastGeom.Actual
			clamped = true
		}
		resize := res.ActionID == "act.resize" || plan.Params["grab"] == "bottom-right"
		relation := "at-rect"
		if resize {
			relation = "resized"
		}
		name := inst.ConceptName
		if name == "" {
			name = "window"
		}
		if clamped && r.lastGeom.Note != "" {
			name = name + " " + r.lastGeom.Note
		}
		matchSize := resize || res.ActionID == "act.tile" || res.ActionID == "act.maximize" || res.ActionID == "act.center"
		return &ExpectationState{ConceptID: CWindow, ConceptName: name, Relation: relation, Rect: target,
			WindowID: w.ID, MatchSize: matchSize, InsideWork: !explicitlyOffscreen(res), MinMs: 200, MaxMs: 3500}
	}
	gx, gy, tx, ty, err := r.dragGeometry(res, plan, inst)
	if err != nil {
		return nil
	}
	_ = gx
	_ = gy
	expected := inst.Rect
	if plan.Goal == "act.resize" {
		expected.X1, expected.Y1 = tx+6, ty+6 // the corner landed where the drag ended
	} else {
		expected.X0 += tx - gx
		expected.Y0 += ty - gy
		expected.X1 += tx - gx
		expected.Y1 += ty - gy
	}
	// What must be at the expected place is the thing that was dragged: a
	// window, or the icon itself ("drag the home icon to the bottom right":
	// a tooltip appearing under the pointer is not the icon moving).
	if r.s.graph.IsA(inst.ConceptID, CWindow) || inst.ConceptID == CWindow {
		if c, ok := r.s.graph.Get(CWindow); ok {
			return &ExpectationState{ConceptID: CWindow, ConceptName: c.Name, Relation: "at-rect", Rect: expected, MinMs: 200, MaxMs: 3500}
		}
		return &ExpectationState{ConceptID: CWindow, ConceptName: "window", Relation: "at-rect", Rect: expected, MinMs: 200, MaxMs: 3500}
	}
	return &ExpectationState{ConceptID: inst.ConceptID, ConceptName: inst.ConceptName, Relation: "at-rect", Rect: expected, MinMs: 300, MaxMs: 3500}
}

// namesCmd reports whether the request names this command's program.
func (r *Runner) namesCmd(res *Resolution, cmd string) bool {
	bin := strings.ToLower(commandBinary(cmd))
	if bin == "" {
		return false
	}
	for _, t := range res.Tokens {
		if t == bin || strings.HasPrefix(bin, t) && len(t) >= 4 || strings.HasPrefix(t, bin) && len(bin) >= 4 {
			return true
		}
	}
	return false
}

// errAlreadyThere: the window is already where the request would put it.
var errAlreadyThere = errors.New("already there")

// explicitlyOffscreen reports whether the request asks for a window to leave
// the screen or be partly hidden — the one case where it should not stay whole.
func explicitlyOffscreen(res *Resolution) bool {
	for _, t := range res.Tokens {
		switch t {
		case "offscreen", "off-screen", "outside", "hidden", "partly", "partially", "beyond", "past", "overhang":
			return true
		}
	}
	return false
}

// namesProgramCmd reports whether a command line starts a program by one of
// the program's own names (the binary is the program or one of its aliases).
func (r *Runner) namesProgramCmd(conceptID, cmd string) bool {
	fields := strings.Fields(cmd)
	if len(fields) == 0 {
		return false
	}
	bin := strings.ToLower(fields[0])
	if i := strings.LastIndexByte(bin, '/'); i >= 0 {
		bin = bin[i+1:]
	}
	if bin == "" {
		return false
	}
	for _, n := range r.programNames(conceptID) {
		if n == "" {
			continue
		}
		if strings.Contains(bin, n) || strings.Contains(n, bin) {
			return true
		}
	}
	return false
}

// launchPackage is the name a program's package is installed under: the
// binary of the first way to start it (firefox, thunar, mousepad).
func launchPackage(r *Runner, target string) string {
	for _, c := range r.commandsFor(&Resolution{ConceptID: target, ActOn: target, ActionID: "act.open", ConceptName: target}, Plan{Command: true}) {
		if strings.Contains(c, "{") {
			continue
		}
		if b := commandBinary(c); b != "" && !strings.ContainsAny(b, "{}") {
			return b
		}
	}
	return ""
}
