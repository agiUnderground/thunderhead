package conceptspace

import (
	"context"
	"fmt"
	"image"
	"strings"
	"time"

	"thunderhead/internal/config"
	executionengine "thunderhead/internal/execution-engine"
)

// ---- Acting on an entry of an open menu ---------------------------------------
//
// A menu entry is acted on the way a person does it: the pointer is moved
// INTO the entry first (a pointer parked outside the menu, or a click that
// lands outside it, closes the menu), then the entry is clicked — or the
// pointer rests on it to hover it. The outcome is verified on the screen: for
// a submenu/category the menu stays open and its content (or a new submenu)
// appears; for a program entry its window opens. A click that merely closed
// the menu is a failure — never success.

// menuEntryStep handles a click/open/hover on an entry inside an open menu.
// It reports handled=false when no menu is open or the named thing is not an
// entry of the open menu (the normal ways then run).
func (r *Runner) menuEntryStep(ctx context.Context, res *Resolution, actOn string) (bool, error) {
	if r == nil || res == nil || r.deps.Actuator == nil || ctx.Err() != nil {
		return false, nil
	}
	hover := res.ActionID == "act.move" && (res.Params["hover"] == true || containsAnyToken(res.Tokens, "hover", "hovering", "point"))
	switch {
	case hover:
	case res.ActionID == "act.click" || res.ActionID == "act.open":
	case res.ActionID == "act.close-tab" || res.ActionID == "act.close" || res.ActionID == "act.close-others" || res.ActionID == "act.reopen-closed-tab":
		// "click on Close other tabs", "click on Reopen closed tab": with the
		// tab's own menu open these act on an entry of that menu (the strip
		// wording otherwise names the tabs themselves).
		if tabMenuEntryKind(res.Tokens) == "" {
			return false, nil
		}
	default:
		return false, nil
	}
	// A request about the menu itself ("open the applications menu", "close
	// the menu") is not an entry of the menu.
	if res.ConceptID == CMenu || res.ConceptID == "desktop.applications-menu" || r.s.graph.IsA(res.ConceptID, CMenu) ||
		actOn == CMenu || actOn == "desktop.applications-menu" || actOn == CApplicationsButton || r.s.graph.IsA(actOn, CMenu) {
		return false, nil
	}
	if res.ActionID == "act.click" && (res.ConceptID == "desktop.desktop" || res.ConceptID == "display") && menuEntryNameFromRequest(res) == "" {
		return false, nil
	}
	// "open the python tab": a tab picked by its name or place on the strip is
	// the browser's own tab, not an entry of some open menu — a browser bubble
	// drawn inside the window (Chromium's "Restore pages?" notice after an
	// unclean shutdown) is no menu to click a tab in.
	if tabSearchIsNotAMenuEntry(r.s.graph, res) {
		return false, nil
	}
	// Only when a menu is part of what is on screen, or the request
	// explicitly asks for an entry/submenu or a hover: everything else stays
	// on its normal ways. The screen is looked at fresh: the last frame of
	// the task before (or a cheap verification poll) may be from before the
	// menu was opened — a menu left open on the desktop is still there.
	r.setPhase(PhaseObserve)
	obs := r.observe(ctx, true)
	if obs == nil {
		return false, ctx.Err()
	}
	menus := r.menuRectsFor(ctx, obs, true)
	if len(menus) == 0 {
		if !hover {
			return false, nil
		}
		// A hover with no menu open: the pointer still rests on the thing
		// itself (never a window drag of it).
		return true, r.hoverTarget(ctx, res, actOn)
	}
	// "click on Close other tabs" (the tab's own menu open): the words name
	// an entry of that menu, and what it does is seen on the tab strip.
	if handled, err := r.tabMenuEntryStep(ctx, res, obs, menus); handled {
		return true, err
	}
	inst := r.menuEntryInstance(ctx, obs, res, actOn, menus)
	if inst == nil {
		// No printed label was read inside the menu yet (a shell popup whose
		// text no prober ran over): read the menu's lines from the pixels.
		var lines []string
		inst, lines = r.menuEntryByReading(ctx, obs, res, actOn, menus)
		if inst == nil && res.Params["menuEntry"] != true {
			// What the reader saw of the open menu is kept on the episode: a
			// silent fall-back to the other ways hid a menu that was open
			// and whose entry was only misread.
			r.event("explore", res.ConceptID, "pixel.menu",
				fmt.Sprintf("the open menu reads %q: no %s entry in it", strings.Join(lines, " | "), menuEntryLabel(res)))
		}
	}
	if inst == nil {
		if res.Params["menuEntry"] == true {
			// The request names an entry of the open menu ("settings
			// submenu") and the menu has no such entry: report it honestly,
			// leaving the menu open — never click something else in it.
			label := menuEntryLabel(res)
			why := fmt.Sprintf("the open menu has no %s entry", label)
			r.event("judge", res.ConceptID, "", why)
			r.ep.Expectations = []*ExpectationState{{ConceptID: "desktop.menu-entry", ConceptName: label + " entry in the open menu", Relation: "menu-entry-present", MinMs: 0, MaxMs: 0, Status: "missed"}}
			return true, r.fail(ctx, fmt.Sprintf("%s did not succeed: %s", label, why))
		}
		// A hover over a name the open menu does not list ("hover over
		// multimedia" on a menu that has no such entry, the request naming
		// no concept of its own): say so honestly instead of falling back
		// to the other ways and ending in a blank "no usable way".
		if hover && (res.ConceptID == "" || res.ConceptID == "display" || res.ConceptID == "desktop") && menuEntryNameFromRequest(res) != "" {
			label := menuEntryLabel(res)
			why := fmt.Sprintf("the open menu has no %s entry", label)
			r.event("judge", res.ConceptID, "", why)
			r.ep.Expectations = []*ExpectationState{{ConceptID: "desktop.menu-entry", ConceptName: label + " entry in the open menu", Relation: "menu-entry-present", MinMs: 0, MaxMs: 0, Status: "missed"}}
			return true, r.fail(ctx, fmt.Sprintf("hover over %s did not succeed: %s", label, why))
		}
		// A hover over something that is not in the menu, or an "open"
		// that may not be about the menu entry: the normal ways run.
		return false, nil
	}
	entry := menuEntryRect(obs, inst.Rect, menus)
	px, py := inst.Rect.Center()
	if !entry.Empty() && !entry.ContainsPoint(px, py) {
		px, py = entry.Center()
	}
	pt := image.Pt(px, py)
	if hover {
		return true, r.hoverMenuEntry(ctx, res, inst, entry, pt)
	}
	if err := r.clickMenuEntry(ctx, res, actOn, inst, entry, pt); err != nil {
		// The request was not about an entry of the menu (it only happened
		// to be open when a program was asked for): a click that did not
		// open it is not the end of the task — the menu is put away and the
		// normal ways run.
		if res.Params["menuEntry"] != true {
			r.closeOpenMenu(ctx)
			return false, nil
		}
		return true, err
	}
	return true, nil
}

// tabSearchIsNotAMenuEntry reports whether a request picks a browser tab by its
// name or place on the strip ("open the python tab", "click the second tab"):
// that is the strip's own tab, never an entry of an open menu (a menu entry
// the request names is a menuEntry parameter or a tab-menu entry like "Close
// other tabs").
func tabSearchIsNotAMenuEntry(g *Graph, res *Resolution) bool {
	if res == nil {
		return false
	}
	if res.ActionID != "act.click" && res.ActionID != "act.open" && res.ActionID != "act.enable" && res.ActionID != "act.select" {
		return false // only a click/open is ever judged a menu entry
	}
	if res.Params["menuEntry"] == true || tabMenuEntryKind(res.Tokens) != "" {
		return false
	}
	if res.ConceptID != "browser.tab" && !g.IsA(res.ConceptID, "browser.tab") {
		return false
	}
	return res.Params["select"] != nil || res.Params["tabPos"] != nil
}

// x11PopupMenus lists the menu popups the X server's window tree has that the
// host's window list omits: override-redirect popup windows (the desktop
// shell's launcher menu, a right-click menu) drawn over the desktop. It is
// only consulted when the frame has a real window list (a live runner), so a
// synthetic observation never reaches out to an X server.
func x11PopupMenus(obs *Observation) []Rect {
	if obs == nil || obs.Windows == "" || len(x11WindowsOf(obs)) == 0 {
		return nil
	}
	snap, err := X11Snapshot(*config.Display)
	if err != nil || snap == "" {
		return nil
	}
	return popupMenuRects(snap, obs.W, obs.H)
}

// popupMenuRects lists the rectangles of the override-redirect menu popups in
// an X11 snapshot JSON: the surfaces the window manager does not manage.
func popupMenuRects(snap string, w, h int) []Rect {
	var o Observation
	o.Windows = snap
	var out []Rect
	for _, win := range x11WindowsOf(&o) {
		if !win.OverrideRedirect || win.Minimized || win.Width < 60 || win.Height < 40 {
			continue
		}
		t := strings.ToLower(win.Type)
		if !strings.Contains(t, "menu") && !strings.Contains(t, "popup") && !strings.Contains(t, "dropdown") {
			continue
		}
		if r := win.rect().Clamp(w, h); !r.Empty() {
			out = append(out, r)
		}
	}
	return out
}

// menuRectsOf lists the open menu surfaces of a frame: what the menu prober
// sees from the pixels, plus the popup/menu layers the layer model knows (an
// X11 popup menu, a desktop shell's launcher window).
func menuRectsOf(obs *Observation) []Rect {
	if obs == nil {
		return nil
	}
	var out []Rect
	seen := map[Rect]bool{}
	add := func(r Rect, conf float64) {
		if r.Empty() || conf < 0.5 || seen[r] || r.W() < 40 || r.H() < 24 {
			return
		}
		if int64(r.Area())*10 >= int64(obs.W)*int64(obs.H)*9 {
			return // the whole screen is not a menu
		}
		seen[r] = true
		out = append(out, r)
	}
	for _, e := range obs.Evidence(CMenu) {
		if e != nil {
			add(e.Rect, e.Conf)
		}
	}
	if lm := obs.Layers(); lm != nil {
		for _, l := range lm.Layers {
			if l.Kind == LayerMenu || l.Kind == LayerContextMenu || l.Kind == LayerWindowMenu || l.Kind == LayerPopup {
				add(l.Rect, l.Confidence)
			}
		}
	}
	return out
}

func inAnyRect(rects []Rect, x, y int) bool {
	for _, r := range rects {
		if r.ContainsPoint(x, y) {
			return true
		}
	}
	return false
}

// insideMenu reports whether something lies in an open menu: its center is in
// the menu and most of it is too. A panel button the menu's bounding box
// merely touches (the Applications button above the dropdown that hangs from
// it) is not an entry of the menu.
func insideMenu(rects []Rect, r Rect) bool {
	if r.Empty() {
		return false
	}
	cx, cy := r.Center()
	for _, m := range rects {
		if !m.ContainsPoint(cx, cy) {
			continue
		}
		if int64(m.Intersection(r).Area())*10 >= int64(r.Area())*6 {
			return true
		}
	}
	return false
}

// menuEntryRect returns the menu-entry row the label sits in (the whole row
// is the clickable menu item), else the label's own rect.
func menuEntryRect(obs *Observation, label Rect, menus []Rect) Rect {
	cx, cy := label.Center()
	best := Rect{}
	for _, e := range obs.Evidence("desktop.menu-entry") {
		if e == nil {
			continue
		}
		ex, ey := e.Rect.Center()
		if !inAnyRect(menus, cx, cy) && !inAnyRect(menus, ex, ey) {
			continue
		}
		if e.Rect.ContainsPoint(cx, cy) && (best.Empty() || e.Rect.Area() < best.Area()) {
			best = e.Rect
		}
	}
	if best.Empty() {
		return label
	}
	return best
}

// menuEntryByReading reads the text lines of the open menu surfaces from the
// pixels and finds the line naming the target ("Falkon", "Settings"): a shell
// popup window (KDE's launcher) is not a window prober's scope, so its labels
// are read here directly.
func (r *Runner) menuEntryByReading(ctx context.Context, obs *Observation, res *Resolution, actOn string, menus []Rect) (*Instance, []string) {
	if obs == nil || len(menus) == 0 || ctx.Err() != nil {
		return nil, nil
	}
	ids := []string{}
	for _, id := range []string{res.ConceptID, actOn, res.ActOn} {
		if id == "" || id == "display" || id == "desktop" || containsString(ids, id) {
			continue
		}
		if c, ok := r.s.graph.Get(id); !ok || c.Kind == KindAction {
			continue
		}
		ids = append(ids, id)
	}
	lit := menuEntryNameFromRequest(res)
	if len(ids) == 0 && lit == "" {
		return nil, nil
	}
	// The names the target is called by (name and aliases, lower case).
	names := map[string][]string{}
	for _, id := range ids {
		c, ok := r.s.graph.Get(id)
		if !ok {
			continue
		}
		var list []string
		for _, n := range append([]string{c.Name}, c.Aliases...) {
			n = strings.ToLower(strings.TrimSpace(n))
			if len([]rune(n)) >= 4 {
				list = append(list, n)
			}
		}
		names[id] = list
	}
	// A request that names something which is not a concept ("open
	// multimedia", "hover over system") still names the entry of the open
	// menu: the words left after the action are read against the menu's
	// lines, so the entry is found by what it says rather than by a concept
	// the graph happens to have.
	if lit != "" && len([]rune(lit)) >= 3 && !containsString(ids, "literal") {
		ids = append(ids, "literal")
		names["literal"] = []string{lit}
	}
	px := &Pixels{obs: obs, prober: "pixel.menu-entry"}
	vocab := r.s.words()
	var seen []string
	// match grades which of the requested names a line of text says: the
	// literal name the request gave counts highest, then the concept's own
	// name, then its other names (aliases).
	match := func(txt string, rect Rect) (*Instance, int) {
		bestScore := 0
		bestID := ""
		for _, id := range ids {
			sc := menuEntryScore(txt, "", names[id])
			if id == "literal" {
				sc = menuEntryScore(txt, lit, nil)
			}
			if sc > bestScore {
				bestScore, bestID = sc, id
			}
		}
		if bestScore <= 0 || bestID == "" {
			return nil, 0
		}
		cn := bestID
		if c, ok := r.s.graph.Get(bestID); ok && c.Name != "" {
			cn = c.Name
		}
		return &Instance{ID: "menu-read:" + bestID, ConceptID: bestID, ConceptName: cn, Rect: rect,
			Anchor: &Evidence{ConceptID: bestID, ProberID: "pixel.letters", Conf: 0.8, Rect: rect}, Posterior: 0.8, Identified: true, EvaluatedAt: time.Now()}, bestScore
	}
	var bestInst *Instance
	bestScore := 0
	consider := func(txt string, rect Rect) {
		if inst, sc := match(txt, rect); inst != nil && sc > bestScore {
			bestInst, bestScore = inst, sc
		}
	}
	// The labels the letter prober already read inside the menu come first:
	// the prober has run over this frame, so an entry's text is there.
	for _, l := range obs.Evidence("desktop.label") {
		if l == nil || l.Rect.Empty() {
			continue
		}
		cx, cy := l.Rect.Center()
		if !inAnyRect(menus, cx, cy) {
			continue
		}
		txt := strings.ToLower(strings.TrimSpace(l.DetailString("text")))
		if txt == "" {
			continue
		}
		seen = append(seen, txt)
		consider(txt, l.Rect)
	}
	if bestInst != nil && bestScore >= 10 {
		return bestInst, seen // a line that is the name outright: no need to read the rest
	}
	// Then the menu's lines read straight from the pixels: a shell popup
	// window whose text no prober ran over is not a window prober's scope.
	for _, menu := range menus {
		_, lines := px.TextLines(menu, 3)
		for _, ln := range lines {
			if ln.Rect.W() < 20 || ln.Rect.H() < 6 {
				continue
			}
			rd := readLine(px, ln.Rect.Pad(2), vocab)
			txt := strings.ToLower(strings.TrimSpace(rd.Text))
			if txt == "" {
				continue
			}
			seen = append(seen, txt)
			consider(txt, ln.Rect)
		}
	}
	return bestInst, seen
}

// menuEntryWords are the words of a menu request that say nothing about
// which entry is meant: the verb, the prepositions, and the generic menu
// words.
var menuEntryWords = map[string]bool{
	"open": true, "click": true, "press": true, "tap": true, "push": true, "hit": true,
	"hover": true, "hovering": true, "point": true, "rest": true, "move": true, "select": true,
	"over": true, "on": true, "at": true, "onto": true, "upon": true, "into": true, "to": true,
	"the": true, "a": true, "an": true, "of": true, "in": true, "for": true,
	"entry": true, "item": true, "menu": true, "submenu": true, "import": true,
	"mouse": true, "pointer": true, "cursor": true, "please": true, "now": true, "then": true,
}

// menuEntryNameFromRequest returns the name a request gives of an entry of an
// open menu when the target is not a known concept: the unknown program name
// ("open multimedia"), or the words left after the action and the prepositions
// ("hover over system" → "system"). Empty when the request names nothing
// beyond the action ("open", "click").
func menuEntryNameFromRequest(res *Resolution) string {
	if res == nil {
		return ""
	}
	if n, ok := res.Params["name"].(string); ok {
		if n = strings.ToLower(strings.TrimSpace(n)); n != "" {
			return n
		}
	}
	var words []string
	for _, w := range res.Tokens {
		w = strings.ToLower(strings.TrimSpace(w))
		if w == "" || menuEntryWords[w] {
			continue
		}
		words = append(words, w)
	}
	if len(words) == 0 {
		return ""
	}
	return strings.Join(words, " ")
}

// menuNameScore grades how well a line of menu text names a wanted entry:
// the line is the name (3), it starts with the name (2), the name is one of
// its words (1). The literal name the request itself gave is graded on the
// same scale and outranks a concept's other names: "hover over settings"
// names the Settings entry of the menu, not the "Settings Manager" or
// "Settings Editor" line of a submenu that merely starts with the word.
func menuNameScore(txt, name string) int {
	txt = strings.ToLower(strings.TrimSpace(txt))
	name = strings.ToLower(strings.TrimSpace(name))
	if txt == "" || name == "" {
		return 0
	}
	if txt == name {
		return 3
	}
	tw := wordSplit.FindAllString(txt, -1)
	nw := wordSplit.FindAllString(name, -1)
	if len(tw) == 0 || len(nw) == 0 {
		return 0
	}
	if len(tw) == len(nw) {
		ok := true
		for i := range nw {
			if !wordSimilar(tw[i], nw[i]) {
				ok = false
				break
			}
		}
		if ok {
			return 3
		}
	}
	if len(tw) > len(nw) {
		ok := true
		for i := range nw {
			if !wordSimilar(tw[i], nw[i]) {
				ok = false
				break
			}
		}
		if ok {
			return 2
		}
	}
	if len(nw) == 1 {
		for _, w := range tw {
			if wordSimilar(w, nw[0]) {
				return 1
			}
		}
	} else if containsSimilarPhrase(tw, nw) {
		return 1
	}
	return 0
}

// menuEntryScore grades how well a read line names the entry wanted: a line
// that is the name outright (10, +2 when it is the literal words of the
// request) outweighs one that merely starts with it (4) or has it as a word
// (1). The literal words of the request are given that bonus, so "hover over
// settings" picks the "Settings" line over "Settings Manager" in a submenu
// while "open settings manager" picks the "Settings Manager" line.
func menuEntryScore(txt, literal string, names []string) int {
	best := 0
	score := func(name string, bonus int) {
		sc := menuNameScore(txt, name)
		if sc == 0 {
			return
		}
		w := sc
		switch sc {
		case 3:
			w = 10 + bonus
		case 2:
			w = 4 + bonus
		case 1:
			w = 1 + bonus
		}
		if w > best {
			best = w
		}
	}
	if literal != "" {
		score(literal, 2)
	}
	for _, n := range names {
		score(n, 0)
	}
	return best
}

// wordSimilar reports whether a word read off the screen is the word wanted:
// the same letters, or one or two letters off as the letter reader misreads
// them ("Terrninal" for "Terminal": the rn/m lookalike, a doubled letter).
func wordSimilar(read, want string) bool {
	a, b := compactForMatch(read), compactForMatch(want)
	if a == "" || b == "" {
		return false
	}
	if a == b {
		return true
	}
	n := min(len(a), len(b))
	if n < 4 {
		return false
	}
	maxDist := 1
	switch {
	case n >= 8:
		maxDist = 3 // the reader drops and swaps letters in a long word ("tbrrninal")
	case n >= 6:
		maxDist = 2
	}
	if abs64(len(a)-len(b)) > maxDist {
		return false
	}
	return editDistance(a, b) <= maxDist
}

// containsSimilarPhrase reports whether a phrase's words appear in order in
// the words read, each the same word or one the reader misread a letter in.
func containsSimilarPhrase(words, phrase []string) bool {
	if len(phrase) == 0 || len(phrase) > len(words) {
		return false
	}
	for i := 0; i+len(phrase) <= len(words); i++ {
		ok := true
		for j := range phrase {
			if !wordSimilar(words[i+j], phrase[j]) {
				ok = false
				break
			}
		}
		if ok {
			return true
		}
	}
	return false
}

// menuEntryInstance finds the named thing as an entry of an open menu: its
// label read inside a menu rect (the letters prober names every concept the
// text mentions), else a recognized instance inside the menu.
func (r *Runner) menuEntryInstance(ctx context.Context, obs *Observation, res *Resolution, actOn string, menus []Rect) *Instance {
	var ids []string
	for _, id := range []string{res.ConceptID, actOn, res.ActOn} {
		if id == "" || id == "display" || id == "desktop" || containsString(ids, id) {
			continue
		}
		if c, ok := r.s.graph.Get(id); !ok || c.Kind == KindAction {
			continue
		}
		ids = append(ids, id)
	}
	lit := menuEntryNameFromRequest(res)
	for _, id := range ids {
		var best *Instance
		bestScore := 0
		var names []string
		if c, ok := r.s.graph.Get(id); ok {
			names = append([]string{c.Name}, c.Aliases...)
		}
		for _, e := range obs.Evidence(id) {
			if e == nil || e.Conf < 0.35 || e.Rect.Empty() {
				continue
			}
			if !insideMenu(menus, e.Rect) {
				continue
			}
			name := id
			if c, ok := r.s.graph.Get(id); ok {
				name = c.Name
			}
			inst := &Instance{ID: "menu:" + e.ID, ConceptID: id, ConceptName: name, Rect: e.Rect, Anchor: e, Posterior: e.Conf, Identified: true, EvaluatedAt: time.Now()}
			// A label that is a name outright ("Settings") beats a more
			// confident line that only starts with it ("Settings Manager",
			// "Settings Editor"): the entry named is the first one.
			sc := menuEntryScore(e.DetailString("text"), lit, names)
			if best == nil || sc > bestScore || (sc == bestScore && e.Conf > best.Posterior) {
				best, bestScore = inst, sc
			}
		}
		if best != nil {
			return best
		}
	}
	for _, id := range ids {
		for _, inst := range r.s.NewEvaluator(obs).Evaluate(ctx, id, 12) {
			if !inst.Identified {
				continue
			}
			if insideMenu(menus, inst.Rect) {
				return inst
			}
		}
	}
	return nil
}

// movePointerInto moves the pointer into a rect and confirms the pointer is
// there when the X server can report it.
func (r *Runner) movePointerInto(ctx context.Context, target Rect, x, y int) bool {
	if err := r.deps.Actuator.MoveTo(ctx, x, y); err != nil {
		r.event("act", "desktop.cursor", "", fmt.Sprintf("the pointer could not be moved into %v: %v", target, err))
		return false
	}
	sleepCtx(ctx, 120*time.Millisecond)
	if cur, ok := r.deps.Cursor(); ok {
		if !target.Pad(4).ContainsPoint(cur.X, cur.Y) {
			r.event("act", "desktop.cursor", "", fmt.Sprintf("the pointer is at (%d,%d), not inside the menu item %v", cur.X, cur.Y, target))
			return false
		}
	}
	return true
}

// menuEntryLabel is the name of the entry a request acts on: the concept's
// name, or the words the request itself used when the concept is only the
// screen placeholder ("hover over system" → "system", never "display").
func menuEntryLabel(res *Resolution) string {
	if res == nil {
		return ""
	}
	if lit := menuEntryNameFromRequest(res); lit != "" && (res.ConceptID == "" || res.ConceptID == "display" || res.ConceptID == "desktop.desktop") {
		return lit
	}
	return res.ConceptName
}

// menuStillOpen looks for a menu that the observation's own evidence does not
// carry: a frame the pixel probers did not run over again (unchanged pixels,
// or a fresh frame read before the menu surface was recognized). The frames
// before it with the same pixels are walked back, and once the frame itself
// is probed for a menu surface. An empty list read as "the menu closed"
// reported a menu that stayed open as closed.
func (r *Runner) menuStillOpen(ctx context.Context, obs *Observation, probed bool) []Rect {
	return r.menuRectsFor(ctx, obs, !probed)
}

// menuRectsFor returns the open menu surfaces of a frame, looking for them
// the way a person does: what the frame itself carries (its pixel evidence
// and its layers), then the frames before it showing the same pixels (an
// unchanged frame is not probed again, so a menu that stayed open has no
// fresh evidence of its own), then one probe of this frame for a menu
// surface (the pixels, or the window list), and finally the X server's own
// window tree — the window manager's client list names managed clients only,
// so an open applications menu or submenu (an override-redirect popup) is
// found there even when no pixel prober confirms it on this frame. A menu
// that is visibly open must not be read as closed because one frame carried
// no evidence for it.
func (r *Runner) menuRectsFor(ctx context.Context, obs *Observation, probe bool) []Rect {
	if obs == nil {
		return nil
	}
	if ms := menuRectsOf(obs); len(ms) > 0 {
		return ms
	}
	if obs.SamePixels {
		for i := int64(1); i <= 12; i++ {
			prev := r.s.Frame(obs.ID - i)
			if prev == nil || !prev.HasSamePixels(obs) {
				break // the screen changed since: the menu it showed is gone
			}
			if ms := menuRectsOf(prev); len(ms) > 0 {
				return ms
			}
		}
	}
	if probe {
		_ = r.s.ensureEvidence(ctx, obs, CMenu, 0)
		if ms := menuRectsOf(obs); len(ms) > 0 {
			return ms
		}
	}
	if ms := x11PopupMenus(obs); len(ms) > 0 {
		r.event("explore", CMenu, "x11.windows", fmt.Sprintf("a popup menu is open at %v (the window tree's override-redirect menu)", ms[0]))
		return ms
	}
	return nil
}

// clickMenuEntry moves the pointer into the menu item, clicks it where it
// lies, and verifies that the click did something: the submenu/category
// opened (the menu stayed open and changed) or the entry's window opened.
// A menu that merely closed is a failure.
func (r *Runner) clickMenuEntry(ctx context.Context, res *Resolution, actOn string, inst *Instance, entry Rect, pt image.Point) error {
	label := menuEntryLabel(res)
	menuBefore := menuRectsOf(r.s.LatestFrame())
	textsBefore := menuTexts(r.s.LatestFrame(), menuBefore)
	winsBefore := map[uint32]bool{}
	if f := r.s.LatestFrame(); f != nil {
		for _, w := range x11WindowsOf(f) {
			winsBefore[w.ID] = true
		}
	}
	r.setPhase(PhaseAct)
	cx, cy := pt.X, pt.Y
	if entry.Empty() {
		entry = inst.Rect
	}
	if !r.movePointerInto(ctx, entry, cx, cy) {
		return r.fail(ctx, fmt.Sprintf("the pointer could not be placed on the %s entry of the menu to click it", label))
	}
	if err := r.deps.Actuator.Click(ctx, cx, cy); err != nil {
		return r.fail(ctx, fmt.Sprintf("click on the %s entry of the menu did not succeed: %v", label, err))
	}
	r.event("act", "desktop.menu-entry", "", fmt.Sprintf("clicked the %s entry of the menu at (%d,%d), the pointer inside the item %v", label, cx, cy, entry))
	r.s.Memory().RecordAction("desktop.menu-entry", "menu entry", fmt.Sprintf("clicked the %s entry at (%d,%d)", label, cx, cy))
	r.ep.Attempts = append(r.ep.Attempts, Attempt{Index: 1, Rect: entry, ActionID: CAbstractActClick, At: time.Now(), PlanEdge: "human:menu-entry", Goal: res.ActionID, ConceptID: "desktop.menu-entry"})

	exp := &ExpectationState{ConceptID: "desktop.menu-entry", ConceptName: label + " opened from the menu", Relation: "menu-entry-open", MinMs: 150, MaxMs: 8000, Status: "waiting"}
	r.ep.Expectations = []*ExpectationState{exp}
	r.event("expect", "desktop.menu-entry", "", fmt.Sprintf("%s opened from the menu (its window, or a submenu with the menu still open) in 0.3–8.0s", label), exp.MinMs, exp.MaxMs, 0)
	r.setPhase(PhaseVerify)
	r.subtask(4, fmt.Sprintf("Verify the %s entry opened (window or submenu; the menu is not merely closed)", label), true, nil)

	actStart := time.Now()
	deadline := actStart.Add(scaledWait(exp.MaxMs))
	menusAfter := 0
	probedMenu := false
	var newWin *x11Window
	sleepCtx(ctx, 250*time.Millisecond)
	for ctx.Err() == nil {
		obs := r.observe(ctx, true)
		if obs == nil {
			break
		}
		// 1. A window the click opened (the program entry launched).
		for _, w := range x11WindowsOf(obs) {
			if !w.app() || w.Minimized || w.Title == "" || winsBefore[w.ID] || w.Width < 120 || w.Height < 80 {
				continue
			}
			if r.looksLikeMenu(r.s.NewEvaluator(obs), w.rect()) {
				continue
			}
			w2 := w
			newWin = &w2
			break
		}
		if newWin != nil {
			exp.Status = "met"
			exp.ActualMs = time.Since(actStart).Milliseconds()
			exp.Posterior = 0.95
			r.event("met", "desktop.menu-entry", "x11.windows", fmt.Sprintf("the %s entry opened its window: %q (%s)", label, newWin.Title, newWin.Class), exp.MinMs, exp.MaxMs, exp.ActualMs)
			r.subtask(4, fmt.Sprintf("The %s entry opened %q", label, newWin.Title), false, nil)
			r.s.Memory().RecordEvent("goal-met", res.ConceptID, label, fmt.Sprintf("menu entry opened %q", newWin.Title), exp.ActualMs)
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: clicked its entry in the menu; the window %q opened after %dms", label, newWin.Title, exp.ActualMs))
		}
		// 2. The menu is still open: a submenu/category opened (a new menu
		// rect, or the menu's contents changed).
		menusNow := r.menuRectsFor(ctx, obs, !probedMenu)
		probedMenu = true
		menusAfter = len(menusNow)
		if len(menusNow) > 0 {
			sub := false
			for _, m := range menusNow {
				if !overlapsAny(m, menuBefore) {
					sub = true
					break
				}
			}
			if !sub {
				textsNow := menuTexts(obs, menusNow)
				if submenuTextsChanged(textsBefore, textsNow) {
					sub = true
				}
			}
			if sub {
				exp.Status = "met"
				exp.ActualMs = time.Since(actStart).Milliseconds()
				exp.Posterior = 0.9
				r.event("met", "desktop.menu-entry", "pixel.menu", fmt.Sprintf("the menu stayed open and opened the %s submenu (menu changed / a new menu appeared)", label), exp.MinMs, exp.MaxMs, exp.ActualMs)
				r.subtask(4, fmt.Sprintf("The %s submenu opened; the menu stayed open", label), false, nil)
				r.s.Memory().RecordEvent("goal-met", res.ConceptID, label, "menu entry opened a submenu; the menu stayed open", exp.ActualMs)
				msg := fmt.Sprintf("%s: clicked its entry in the menu; the submenu opened and the menu stayed open after %dms", label, exp.ActualMs)
				// A program was asked for ("open settings") and its entry is a
				// category whose submenu opened — the program's own window did
				// not. The submenu is a category list, not the program on
				// screen: the menu and submenu are put away when the task ends
				// so the next task ("open a terminal", "open settings") starts
				// from a clean screen and a 'already so' is never read from a
				// leftover submenu. A category asked for as a category ("open
				// system", "hover over settings") is the outcome itself: it
				// stays open.
				if res.Params["menuEntry"] != true && r.s.graph.IsA(res.ConceptID, "program") && res.ConceptID != "program" {
					r.closeOpenMenu(ctx)
					msg = fmt.Sprintf("%s: clicked its entry in the menu; the %s entry is a category, its submenu opened, and the menu is closed again so the next task starts from a clean screen after %dms", label, label, exp.ActualMs)
					r.event("act", "desktop.menu-entry", "", fmt.Sprintf("the %s entry opened a category submenu, not the program: the menu is put away", label))
				}
				return r.finish(executionengine.StatusCompleted, msg)
			}
		}
		if time.Now().After(deadline) {
			break
		}
		sleepCtx(ctx, 250*time.Millisecond)
	}
	if ctx.Err() != nil {
		return r.cancel(ctx)
	}
	exp.Status = "missed"
	exp.ActualMs = time.Since(actStart).Milliseconds()
	why := fmt.Sprintf("the click on the %s entry did not open it", label)
	if menusAfter == 0 {
		why = fmt.Sprintf("the menu closed without opening the %s entry (the click landed outside the menu item, or the menu was already dismissed)", label)
	} else {
		why = fmt.Sprintf("the %s entry did nothing: the menu is still open and unchanged", label)
	}
	r.event("missed", "desktop.menu-entry", "", why, exp.MinMs, exp.MaxMs, exp.ActualMs)
	r.subtask(4, why, false, nil)
	return r.fail(ctx, fmt.Sprintf("%s did not succeed: %s", label, why))
}

// menuTexts collects the text read inside the menu rects of a frame.
func menuTexts(obs *Observation, menus []Rect) map[string]bool {
	out := map[string]bool{}
	if obs == nil {
		return out
	}
	for _, l := range obs.Evidence("desktop.label") {
		if l == nil {
			continue
		}
		cx, cy := l.Rect.Center()
		if !inAnyRect(menus, cx, cy) {
			continue
		}
		t := strings.ToLower(strings.TrimSpace(l.DetailString("text")))
		if t != "" {
			out[t] = true
		}
	}
	return out
}

// textsChanged reports whether a menu's read text changed (a category or
// submenu replaced what the menu lists).
func textsChanged(before, after map[string]bool) bool {
	if len(before) == 0 && len(after) == 0 {
		return false
	}
	for t := range after {
		if !before[t] {
			return true
		}
	}
	for t := range before {
		if !after[t] {
			return true
		}
	}
	return false
}

// submenuTextsChanged reports whether a menu's contents were replaced by
// another list (a category opened its submenu): most of what was listed is
// gone and other entries are there. A single line read differently between
// two frames is the letter reader's noise — the menu did not change.
func submenuTextsChanged(before, after map[string]bool) bool {
	union := map[string]bool{}
	for t := range before {
		union[t] = true
	}
	for t := range after {
		union[t] = true
	}
	if len(union) < 2 {
		return false
	}
	changed := 0
	for t := range union {
		if before[t] != after[t] {
			changed++
		}
	}
	return changed >= 2 && changed*2 >= len(union)
}

// closeOpenMenu puts away a menu that is open on screen (the graph's own way
// of closing a menu, Escape) so the ways after it start from a clean screen.
func (r *Runner) closeOpenMenu(ctx context.Context) {
	if r == nil || r.deps.Actuator == nil || ctx.Err() != nil {
		return
	}
	obs := r.s.LatestFrame()
	if obs == nil || len(r.menuRectsFor(ctx, obs, false)) == 0 {
		return
	}
	// A submenu takes one Escape of its own before the menu it hangs off
	// closes: key until no menu surface is left (the X window tree names the
	// popups even when a frame carries no pixel evidence of them).
	for i := 0; i < 3; i++ {
		r.event("act", CMenu, "", "close the open menu (Escape) before the normal ways")
		_ = r.deps.Actuator.TapKey(ctx, "escape", nil)
		sleepCtx(ctx, 200*time.Millisecond)
		f := r.observe(ctx, false)
		if f == nil || len(r.menuRectsFor(ctx, f, false)) == 0 {
			break
		}
	}
}

// hoverMenuEntry moves the pointer into a menu entry and rests it there (a
// hover): the menu stays open, the pointer is on the entry, and a submenu
// opens when the entry has one.
func (r *Runner) hoverMenuEntry(ctx context.Context, res *Resolution, inst *Instance, entry Rect, pt image.Point) error {
	label := menuEntryLabel(res)
	if entry.Empty() {
		entry = inst.Rect
	}
	menuBefore := menuRectsOf(r.s.LatestFrame())
	r.setPhase(PhaseAct)
	cx, cy := pt.X, pt.Y
	if !r.movePointerInto(ctx, entry, cx, cy) {
		return r.fail(ctx, fmt.Sprintf("the pointer could not be moved onto the %s entry of the menu", label))
	}
	r.event("act", "desktop.menu-entry", "", fmt.Sprintf("moved the pointer into the %s entry of the menu at (%d,%d)", label, cx, cy))
	r.s.Memory().RecordAction("desktop.menu-entry", "menu entry", fmt.Sprintf("hovered the %s entry at (%d,%d)", label, cx, cy))
	r.ep.Attempts = append(r.ep.Attempts, Attempt{Index: 1, Rect: entry, ActionID: "act.move", At: time.Now(), PlanEdge: "human:menu-hover", Goal: "act.move", ConceptID: "desktop.menu-entry"})

	exp := &ExpectationState{ConceptID: "desktop.menu-entry", ConceptName: "pointer on the " + label + " entry", Relation: "menu-entry-hover", MinMs: 100, MaxMs: 8000, Status: "waiting"}
	r.ep.Expectations = []*ExpectationState{exp}
	r.event("expect", "desktop.menu-entry", "", fmt.Sprintf("the pointer rests on the %s entry with the menu still open in 0.1–8.0s", label), exp.MinMs, exp.MaxMs, 0)
	r.setPhase(PhaseVerify)
	actStart := time.Now()
	deadline := actStart.Add(scaledWait(exp.MaxMs))
	probedMenu := false
	for ctx.Err() == nil {
		sleepCtx(ctx, 200*time.Millisecond)
		obs := r.observe(ctx, true)
		if obs == nil {
			break
		}
		menusNow := r.menuRectsFor(ctx, obs, !probedMenu)
		probedMenu = true
		if len(menusNow) == 0 {
			// The frame may simply not have been read yet: the menu is
			// checked until the deadline before the pointer move is called
			// out as having closed it.
			if time.Now().Before(deadline) {
				continue
			}
			r.event("missed", "desktop.menu-entry", "", "the menu closed when the pointer moved into the entry", exp.MinMs, exp.MaxMs, time.Since(actStart).Milliseconds())
			exp.Status = "missed"
			return r.fail(ctx, fmt.Sprintf("hover over %s did not succeed: the menu closed when the pointer moved to the entry", label))
		}
		sub := false
		for _, m := range menusNow {
			if !overlapsAny(m, menuBefore) {
				sub = true
				break
			}
		}
		onEntry := true
		if cur, ok := r.deps.Cursor(); ok {
			onEntry = entry.Pad(4).ContainsPoint(cur.X, cur.Y)
		}
		if onEntry {
			exp.Status = "met"
			exp.ActualMs = time.Since(actStart).Milliseconds()
			exp.Posterior = 0.9
			msg := fmt.Sprintf("%s: moved the pointer onto its entry in the menu at (%d,%d); the menu stayed open", label, cx, cy)
			if sub {
				msg = fmt.Sprintf("%s: moved the pointer onto its entry in the menu at (%d,%d); the submenu opened and the menu stayed open", label, cx, cy)
			}
			r.event("met", "desktop.menu-entry", "", msg, exp.MinMs, exp.MaxMs, exp.ActualMs)
			r.subtask(4, msg, false, nil)
			r.s.Memory().RecordEvent("goal-met", res.ConceptID, label, "pointer hovered over the menu entry; the menu stayed open", exp.ActualMs)
			return r.finish(executionengine.StatusCompleted, msg)
		}
		if time.Now().After(deadline) {
			break
		}
	}
	if ctx.Err() != nil {
		return r.cancel(ctx)
	}
	exp.Status = "missed"
	return r.fail(ctx, fmt.Sprintf("hover over %s did not succeed: the pointer did not end on the entry (the menu closed or moved)", label))
}

// hoverTarget hovers the named thing on screen when no menu is open: the
// pointer is moved onto it (a hover never drags the thing).
func (r *Runner) hoverTarget(ctx context.Context, res *Resolution, actOn string) error {
	inst := r.recognize(ctx, actOn)
	if inst == nil {
		inst = r.recognize(ctx, res.ConceptID)
	}
	if inst == nil {
		return r.fail(ctx, fmt.Sprintf("hover over %s did not succeed: no %s is on screen", res.ConceptName, res.ConceptName))
	}
	r.setPhase(PhaseAct)
	cx, cy := inst.Rect.Center()
	if !r.movePointerInto(ctx, inst.Rect, cx, cy) {
		return r.fail(ctx, fmt.Sprintf("hover over %s did not succeed: the pointer could not be moved onto it", res.ConceptName))
	}
	r.event("act", inst.ConceptID, "", fmt.Sprintf("moved the pointer onto the %s at (%d,%d)", res.ConceptName, cx, cy))
	r.subtask(4, fmt.Sprintf("Pointer moved onto the %s", res.ConceptName), false, nil)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("hover over %s: the pointer rests on it at (%d,%d)", res.ConceptName, cx, cy))
}
