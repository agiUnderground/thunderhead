package conceptspace

import (
	"context"
	"fmt"
	"sort"
	"strconv"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- The tab strip as a whole: which tab is active, picking one tab ---------
//
// The strip's labels are read from the pixels (browserTabRects); which of
// them is the tab shown is read from the strip itself: Chromium draws the
// active tab as a lighter fill on the tinted strip (Firefox as a white face
// on the grey one), so the tab whose face is the lightest is the active one;
// when the faces do not tell (a strip of one colour), the window's title
// (the active tab's page title) names it.

// browserStrip is one browser window's tab strip as read from a frame.
type browserStrip struct {
	w      x11Window
	tabs   []Rect
	labels []string
	active int // index of the tab shown, -1 when it could not be told
}

// tabLabels reads the text of each tab rect from the browser prober's own
// tab evidence (the label read against the tab's own fill).
func tabLabels(obs *Observation, tabs []Rect) []string {
	type ev struct {
		r Rect
		t string
	}
	var evs []ev
	for _, e := range obs.Evidence("browser.tab") {
		if e.ProberID == "pixel.browser" && !e.Rect.Empty() {
			evs = append(evs, ev{e.Rect, e.DetailString("text")})
		}
	}
	out := make([]string, len(tabs))
	for i, r := range tabs {
		var parts []string
		for _, e := range evs {
			if e.r == r || (r.ContainsRect(e.r) && e.r.Area()*4 >= r.Area()/4) {
				parts = append(parts, e.t)
			}
		}
		out[i] = strings.Join(parts, " ")
		if out[i] == "" {
			// The rect came from the text prober's own label: read it there.
			for _, l := range obs.Evidence("desktop.label") {
				if l.Rect == r {
					out[i] = l.DetailString("text")
					break
				}
			}
		}
	}
	return out
}

// tabFaceLight is how light a tab's face is: the lightest of the pixels
// sampled inside the tab around its label (above and below it, near both
// ends and between them). The lightest, not the average: a favicon or a
// close glyph the label's box includes is dark on every tab, while the
// active tab's face — the strip between the glyphs — is the lighter fill.
func tabFaceLight(px *Pixels, r Rect, wr Rect) (int, bool) {
	best := -1
	y0, y1 := r.Y0-3, r.Y1+3
	xs := []int{r.X0 + 3, r.X0 + r.W()/4, r.X0 + r.W()/2, r.X0 + 3*r.W()/4, r.X1 - 3}
	for _, y := range []int{y0, y1, (r.Y0 + r.Y1) / 2} {
		if y < 0 {
			continue
		}
		for _, x := range xs {
			if !wr.ContainsPoint(x, y) {
				continue
			}
			c := px.At(x, y)
			l := (int(c.R) + int(c.G) + int(c.B)) / 3
			if l > best {
				best = l
			}
		}
	}
	return best, best >= 0
}

// activeTabIndex tells which tab of the strip is the one shown: the tab
// whose face is the lightest, clearly lighter than the next one (the active
// tab's lighter fill); else the tab whose label the window title names; else
// -1.
func activeTabIndex(px *Pixels, wr Rect, tabs []Rect, labels []string, title string) int {
	if len(tabs) == 0 {
		return -1
	}
	if len(tabs) == 1 {
		return 0
	}
	type lit struct{ idx, light int }
	var lights []lit
	for i, r := range tabs {
		if l, ok := tabFaceLight(px, r, wr); ok {
			lights = append(lights, lit{i, l})
		}
	}
	if len(lights) == len(tabs) {
		sort.SliceStable(lights, func(a, b int) bool { return lights[a].light > lights[b].light })
		if lights[0].light-lights[1].light >= 6 {
			return lights[0].idx
		}
	}
	return tabNamedByTitle(labels, title)
}

// tabNamedByTitle is the tab whose label the window's title carries (the
// title is the active tab's page title plus the browser's name): every word
// of the label is a word of the title, the longest such label wins; -1 when
// none is.
func tabNamedByTitle(labels []string, title string) int {
	t := readerNorm(browserTitleCore(title))
	if t == "" {
		return -1
	}
	tw := strings.Fields(t)
	best, bestHits, bestLen := -1, 0, 0
	for i, l := range labels {
		lw := strings.Fields(readerNorm(l))
		if len(lw) == 0 {
			continue
		}
		hits := 0
		for _, w := range lw {
			if len(w) < 2 {
				continue
			}
			for _, x := range tw {
				if w == x || (len(w) >= 4 && len(x) >= 4 && editDistance(w, x) <= 1) {
					hits++
					break
				}
			}
		}
		// Most of the label's words in the title (the reader garbles one of
		// them now and then: "Example=main" for "Example Domain"); the
		// label with the most words found wins, the longer one on a tie.
		if hits > 0 && hits*10 >= len(lw)*5 && (hits > bestHits || (hits == bestHits && len(lw) > bestLen)) {
			best, bestHits, bestLen = i, hits, len(lw)
		}
	}
	return best
}

// browserTitleCore strips the browser's own name from a window title: the
// part after the last " - " / " — " when it names the browser.
func browserTitleCore(title string) string {
	for _, sep := range []string{" — ", " - "} {
		if i := strings.LastIndex(title, sep); i > 0 {
			tail := strings.ToLower(title[i+len(sep):])
			if strings.Contains(tail, "chrom") || strings.Contains(tail, "firefox") || strings.Contains(tail, "falkon") || strings.Contains(tail, "brave") || strings.Contains(tail, "browser") || strings.Contains(tail, "mozilla") {
				return title[:i]
			}
		}
	}
	return title
}

// browserStripOf reads the tab strip of one browser window from a frame.
func (r *Runner) browserStripOf(ctx context.Context, obs *Observation, w x11Window) *browserStrip {
	wr := w.rect()
	tabs := r.browserTabRects(ctx, obs, wr)
	if len(tabs) == 0 {
		return nil
	}
	labels := tabLabels(obs, tabs)
	px := &Pixels{obs: obs, prober: "pixel.browser"}
	return &browserStrip{w: w, tabs: tabs, labels: labels, active: activeTabIndex(px, wr, tabs, labels, w.Title)}
}

// activeBrowserStrip reads the strip of the browser window the person is
// looking at: the active browser window, else the one with the most tabs.
func (r *Runner) activeBrowserStrip(ctx context.Context, obs *Observation) *browserStrip {
	wins := r.browserWindows(obs)
	if len(wins) == 0 {
		return nil
	}
	var best *browserStrip
	for _, w := range wins {
		s := r.browserStripOf(ctx, obs, w)
		if s == nil {
			continue
		}
		// The tab shown whose label was not read (a tab at the far left) is
		// put back from its lighter face: every tab action needs its place.
		s = ensureActiveTabInStrip(obs, s)
		if best == nil || (s.w.Active && !best.w.Active) || (s.w.Active == best.w.Active && len(s.tabs) > len(best.tabs)) {
			best = s
		}
	}
	return best
}

// tabClickPoint is where a click on a tab shows it: inside its label, right
// of the label's start (the previous tab's close mark and the favicon read
// into the left of a tab's label; a click there is not the title).
func tabClickPoint(r Rect) (int, int) {
	x := r.X0 + r.W()*6/10
	if x <= r.X0+8 {
		x = r.X0 + r.W()/2
	}
	return x, r.Y0 + r.H()/2
}

// tabLabelMatches scores how well a tab's label reads as the selector words.
func tabLabelMatches(label string, sel []string) int {
	n := 0
	hay := readerNorm(label)
	for _, w := range sel {
		w = readerNorm(w)
		if len(w) >= 2 && wordReadAs(w, hay) {
			n++
		}
	}
	return n
}

// pickTab is the tab a request names: by its label's words (select) or by
// its place on the strip (tabPos: last, first, nth:N, next, previous,
// active). -1 and a reason when there is no such tab.
func (st *browserStrip) pickTab(sel, pos string) (int, string) {
	n := len(st.tabs)
	if n == 0 {
		return -1, "the browser's tab strip could not be read"
	}
	if sel != "" {
		words := strings.Fields(sel)
		best, bestScore := -1, 0
		for i, l := range st.labels {
			if s := tabLabelMatches(l, words); s > bestScore || (s > 0 && s == bestScore && best >= 0 && len(st.labels[i]) < len(st.labels[best])) {
				best, bestScore = i, s
			}
		}
		if best < 0 {
			return -1, fmt.Sprintf("no tab on the strip reads as %q (the tabs are: %s)", sel, strings.Join(st.labels, ", "))
		}
		return best, ""
	}
	switch pos {
	case "", "active":
		if st.active < 0 {
			return -1, fmt.Sprintf("which tab is the active one could not be told (the tabs are: %s)", strings.Join(st.labels, ", "))
		}
		return st.active, ""
	case "last":
		return n - 1, ""
	case "first":
		return 0, ""
	case "next", "previous":
		if st.active < 0 {
			return -1, fmt.Sprintf("which tab is the active one could not be told, so the %s tab is not known (the tabs are: %s)", pos, strings.Join(st.labels, ", "))
		}
		i := st.active + 1
		if pos == "previous" {
			i = st.active - 1
		}
		if i < 0 || i >= n {
			edge := "last"
			if pos == "previous" {
				edge = "first"
			}
			return -1, fmt.Sprintf("the active tab is the %s one: there is no tab %s it", edge, map[string]string{"next": "after", "previous": "before"}[pos])
		}
		return i, ""
	default:
		if strings.HasPrefix(pos, "nth:") {
			if k, err := strconv.Atoi(pos[4:]); err == nil {
				if k < 1 || k > n {
					return -1, fmt.Sprintf("the strip has %d tab(s): there is no %s tab", n, ordinalName(k))
				}
				return k - 1, ""
			}
		}
	}
	return -1, fmt.Sprintf("the tab %q was not understood", pos)
}

// showTab clicks a tab's label and waits until that tab is the one shown:
// the window title changed to its page, or the strip's lightest face moved
// onto it. The click itself may show the tab already (the title is read
// again right after it).
func (r *Runner) showTab(ctx context.Context, st *browserStrip, idx int, obs *Observation) (*browserStrip, bool) {
	if r.deps.Actuator == nil {
		return st, false
	}
	cx, cy := tabClickPoint(st.tabs[idx])
	_ = r.deps.Actuator.MoveTo(ctx, cx, cy)
	sleepCtx(ctx, 60*time.Millisecond)
	if err := r.deps.Actuator.Click(ctx, cx, cy); err != nil {
		r.event("act", "browser.tab", "", fmt.Sprintf("the tab at (%d,%d) could not be clicked: %v", cx, cy, err))
		return st, false
	}
	r.event("act", "browser.tab", "", fmt.Sprintf("clicked the tab %q at (%d,%d) to show it", st.labels[idx], cx, cy))
	titleBefore := st.w.Title
	deadline := time.Now().Add(scaledWait(3500))
	var last *browserStrip
	for time.Now().Before(deadline) {
		sleepCtx(ctx, 200*time.Millisecond)
		o2 := r.observe(ctx, true)
		if o2 == nil {
			break
		}
		w2 := x11WindowInObs(o2, st.w.ID)
		if w2 == nil || w2.Minimized {
			break
		}
		s2 := r.browserStripOf(ctx, o2, *w2)
		if s2 == nil || len(s2.tabs) == 0 {
			continue
		}
		last = s2
		if s2.active == idx || (w2.Title != "" && w2.Title != titleBefore) {
			return s2, true
		}
	}
	return last, false
}

// tabBySite refines a tab picked by its label when the request names a site
// ("the tab with example.org") and several tabs read the same ("Example
// Domain" is both example.com and example.org; narrow tabs show only the
// first words of a title): each candidate is shown and the site in the
// address bar is read; the first whose site is the named one is it. The
// candidate shown last stays shown when none matched.
func (r *Runner) tabBySite(ctx context.Context, st *browserStrip, idx int, sel string) (*browserStrip, int, bool) {
	if !strings.Contains(sel, ".") || idx < 0 || st == nil {
		return st, idx, false
	}
	words := strings.Fields(sel)
	score := tabLabelMatches(st.labels[idx], words)
	if score == 0 {
		return st, idx, false
	}
	var cands []int
	for i, l := range st.labels {
		if i != st.active && tabLabelMatches(l, words) >= score {
			cands = append(cands, i)
		}
	}
	if len(cands) == 0 {
		return st, idx, false
	}
	if len(cands) > 8 {
		cands = cands[:8]
	}
	cur := st
	for _, c := range cands {
		s2, ok := r.showTab(ctx, cur, c, nil)
		if !ok || s2 == nil {
			continue
		}
		cur = s2
		o2 := r.observe(ctx, true)
		if o2 == nil {
			break
		}
		for _, ev := range o2.Evidence("web.site") {
			if site := ev.DetailString("site"); site != "" && siteShownMatches(site, sel) {
				r.event("met", "browser.tab", "pixel.browser", fmt.Sprintf("the tab %q shows %s in its address bar: the tab named", s2.labels[c], site))
				return s2, c, true
			}
		}
	}
	// No candidate shows the site: the tab shown first is shown again.
	if cur != nil && st.active >= 0 && cur.active != st.active && cur.w.ID == st.w.ID {
		if back, ok := r.showTab(ctx, cur, st.active, nil); ok && back != nil {
			cur = back
		}
	}
	return cur, idx, false
}

// switchBrowserTab shows the tab the request names ("switch to the tab with
// wikipedia", "go to the next tab", "show the last tab"): the tab is picked
// on the strip, its label clicked, and the switch confirmed — the tab is the
// one shown (its face is the active one, or the window title names its page).
func (r *Runner) switchBrowserTab(ctx context.Context, res *Resolution) error {
	sel, _ := res.Params["select"].(string)
	pos, _ := res.Params["tabPos"].(string)
	r.setPhase(PhaseObserve)
	obs := r.observe(ctx, true)
	if obs == nil {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		return r.fail(ctx, "switch tab did not succeed: the screen could not be captured")
	}
	r.dismissSessionDialog(ctx)
	st := r.activeBrowserStrip(ctx, obs)
	if st == nil {
		return r.fail(ctx, "switch tab did not succeed: no browser window with a readable tab strip is open")
	}
	idx, why := st.pickTab(sel, pos)
	byElim := false
	if idx < 0 && sel != "" && pos == "" {
		// The labels do not read as the site named: the new-tab pages hold
		// no site, so when one tab is the only page tab that one is it.
		if i, ok := tabElimination(st); ok {
			idx, why, byElim = i, "", true
		}
	}
	if idx < 0 && sel != "" && pos == "" && (strings.Contains(sel, ".") || stripHasEmptyPage(st)) {
		// The labels are all garbled: show the page tabs and read the site
		// each address bar shows (only when the strip has new-tab/blank
		// pages, or the selector is a site address — a strip of named pages
		// never needs a click to look for a tab that is not there).
		if cur, _, site, ok := r.tabShowingSite(ctx, st, sel); ok {
			msg := fmt.Sprintf("%s: switched to the tab showing %s — it is the one shown now (%d tab(s) on the strip)", epRequest(r), site, len(cur.tabs))
			r.event("met", "browser.tab", "pixel.browser", msg)
			r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", msg, 0)
			return r.finish(executionengine.StatusCompleted, msg)
		}
	}
	if idx < 0 {
		r.event("missed", "browser.tab", "", why)
		return r.fail(ctx, "switch tab did not succeed: "+why)
	}
	if idx == st.active {
		if byElim {
			// The only page tab is the one shown already: confirm by the site
			// its address bar shows (when it can be read).
			if site := r.siteShownIn(ctx, st.w); site != "" && !siteMatchesSelector(site, sel) {
				return r.fail(ctx, fmt.Sprintf("switch tab did not succeed: the only page tab on the strip shows %s, not %q", site, sel))
			}
		}
		name := st.labels[idx]
		if byElim {
			name = "showing " + sel
			if site := r.siteShownIn(ctx, st.w); site != "" {
				name = site
			}
		}
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: the tab %q is already the one shown (%d tab(s) on the strip)", epRequest(r), name, len(st.tabs)))
	}
	r.event("observe", "browser.tab", "pixel.browser", fmt.Sprintf("the strip shows %d tab(s) (%s); the active one is %q; showing %q", len(st.tabs), strings.Join(st.labels, " | "), labelAt(st.labels, st.active), st.labels[idx]))
	r.subtask(2, fmt.Sprintf("Click the tab %q on the strip", st.labels[idx]), true, nil)
	r.setPhase(PhaseAct)
	st2, idx2, bySite := r.tabBySite(ctx, st, idx, sel)
	if ctx.Err() != nil {
		return r.cancel(ctx)
	}
	if bySite {
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: switched to the tab %q (it shows %s) — it is the one shown now (%d tab(s) on the strip)", epRequest(r), st2.labels[idx2], sel, len(st2.tabs)))
	}
	var ok bool
	if st2 != nil && st2.w.ID == st.w.ID && st2.active == idx {
		ok = true
	} else {
		if st2 != nil && st2.w.ID == st.w.ID {
			st = st2
		}
		st2, ok = r.showTab(ctx, st, idx, obs)
	}
	if ctx.Err() != nil {
		return r.cancel(ctx)
	}
	if !ok {
		shown := ""
		if st2 != nil && st2.active >= 0 && st2.active < len(st2.labels) {
			shown = fmt.Sprintf("; %q is shown instead", st2.labels[st2.active])
		}
		r.event("missed", "browser.tab", "", "the tab did not become the one shown"+shown)
		return r.fail(ctx, fmt.Sprintf("switch tab did not succeed: the tab %q was clicked but did not become the one shown%s", st.labels[idx], shown))
	}
	if byElim {
		// Confirm the tab picked by elimination by the site in its address bar.
		if site := r.siteShownIn(ctx, st.w); site != "" {
			if !siteMatchesSelector(site, sel) {
				r.event("missed", "browser.tab", "", fmt.Sprintf("the only page tab shows %s, not %q", site, sel))
				return r.fail(ctx, fmt.Sprintf("switch tab did not succeed: the only page tab on the strip (the tab %q) shows %s, not %q", st.labels[idx], site, sel))
			}
			msg := fmt.Sprintf("%s: switched to the tab showing %s (the only page tab; the others are new tabs) — it is the one shown now (%d tab(s) on the strip)", epRequest(r), site, len(st2.tabs))
			r.event("met", "browser.tab", "pixel.browser", msg)
			r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", msg, 0)
			return r.finish(executionengine.StatusCompleted, msg)
		}
		msg := fmt.Sprintf("%s: switched to the tab %q (the only page tab; the others are new tabs) — it is the one shown now (%d tab(s) on the strip)", epRequest(r), st.labels[idx], len(st2.tabs))
		r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", msg, 0)
		return r.finish(executionengine.StatusCompleted, msg)
	}
	r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", fmt.Sprintf("showed the tab %q", st.labels[idx]), 0)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: switched to the tab %q — it is the one shown now (%d tab(s) on the strip)", epRequest(r), st.labels[idx], len(st2.tabs)))
}

func labelAt(labels []string, i int) string {
	if i < 0 || i >= len(labels) {
		return "?"
	}
	return labels[i]
}

// tabCloseMark finds the close "x" of a tab on the strip: the small mark read
// as x/× right of the tab's label (within a tab's width of it, before the
// next tab's label). ok is false when the strip shows none there (a narrow
// tab hides its close mark until the pointer rests on it).
func tabCloseMark(obs *Observation, st *browserStrip, idx int) (Rect, bool) {
	if st == nil || idx < 0 || idx >= len(st.tabs) {
		return Rect{}, false
	}
	label := st.tabs[idx]
	limit := label.X1 + 150
	if idx+1 < len(st.tabs) {
		limit = min(limit, st.tabs[idx+1].X0)
	}
	_, cy := label.Center()
	best, bestX := Rect{}, -1
	for _, l := range obs.Evidence("desktop.label") {
		r := l.Rect
		if r.W() > 14 || r.H() > 14 || r.X0 <= label.X1-2 || r.X0 >= limit {
			continue
		}
		if _, my := r.Center(); abs64(my-cy) > 8 {
			continue
		}
		switch strings.ToLower(strings.TrimSpace(l.DetailString("text"))) {
		case "x", "×", "x)", "(x", "✕", "*":
		default:
			continue
		}
		if bestX < 0 || r.X0 < bestX {
			best, bestX = r, r.X0
		}
	}
	return best, bestX >= 0
}

// closeShownTab sends Ctrl+W to the browser window and confirms it on the
// strip: one tab fewer (or the window gone with its last tab, or the title
// naming another page). Returns the strip's count now.
func (r *Runner) closeShownTab(ctx context.Context, w x11Window, tabsBefore int, titleBefore string) (*browserStrip, bool, string) {
	if r.deps.Actuator == nil {
		return nil, false, "no actuator"
	}
	if err := r.deps.Actuator.TapKey(ctx, "w", []string{"ctrl"}); err != nil {
		return nil, false, fmt.Sprintf("ctrl+w could not be sent: %v", err)
	}
	r.s.Memory().RecordAction("browser.tab", "browser tab", "ctrl+w to close the current tab")
	deadline := time.Now().Add(scaledWait(3500))
	var last *browserStrip
	lastTitle := titleBefore
	for time.Now().Before(deadline) {
		sleepCtx(ctx, 220*time.Millisecond)
		o2 := r.observe(ctx, true)
		if o2 == nil {
			break
		}
		w2 := x11WindowInObs(o2, w.ID)
		if w2 == nil || w2.Minimized {
			return &browserStrip{w: w}, true, "the browser window closed with its last tab"
		}
		s2 := r.browserStripOf(ctx, o2, *w2)
		if s2 == nil {
			continue
		}
		last = s2
		lastTitle = w2.Title
		if len(s2.tabs) < tabsBefore || (w2.Title != "" && w2.Title != titleBefore) {
			return s2, true, ""
		}
	}
	now := tabsBefore
	if last != nil {
		now = len(last.tabs)
	}
	return last, false, fmt.Sprintf("the tab did not close (the strip still shows %d tab(s), title %q)", now, lastTitle)
}

// closeNamedBrowserTab closes the tab the request names ("close the tab with
// kernel", "close the last tab"): the tab is shown by a click on its label
// and then closed with Ctrl+W like the active tab; the strip shows one tab
// less afterwards. The tab shown already is closed directly.
func (r *Runner) closeNamedBrowserTab(ctx context.Context, res *Resolution) error {
	sel, _ := res.Params["select"].(string)
	pos, _ := res.Params["tabPos"].(string)
	obs := r.observe(ctx, true)
	if obs == nil {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		return r.fail(ctx, "close browser tab did not succeed: the screen could not be captured")
	}
	r.dismissSessionDialog(ctx)
	st := r.activeBrowserStrip(ctx, obs)
	if st == nil {
		return r.fail(ctx, "close browser tab did not succeed: no browser window with a readable tab strip is open")
	}
	idx, why := st.pickTab(sel, pos)
	byElim := false
	if idx < 0 && sel != "" && pos == "" {
		// The labels do not read as the site named: the new-tab pages hold
		// no site, so when one tab is the only page tab that one is it.
		if i, ok := tabElimination(st); ok {
			idx, why, byElim = i, "", true
		}
	}
	if idx < 0 && sel != "" && pos == "" && (strings.Contains(sel, ".") || stripHasEmptyPage(st)) {
		if cur, i, site, ok := r.tabShowingSite(ctx, st, sel); ok {
			st, idx, why, byElim = cur, i, "", true
			r.event("met", "browser.tab", "pixel.browser", fmt.Sprintf("the tab showing %s is the %s tab", site, sel))
		}
	}
	if idx < 0 {
		r.event("missed", "browser.tab", "", why)
		return r.fail(ctx, "close browser tab did not succeed: "+why)
	}
	if idx == st.active {
		if byElim {
			// Never close a real page by elimination without checking it is
			// the site named: the address bar of the tab shown says which.
			if site := r.siteShownIn(ctx, st.w); site != "" && !siteMatchesSelector(site, sel) {
				return r.fail(ctx, fmt.Sprintf("close browser tab did not succeed: the only page tab on the strip shows %s, not %q; nothing was closed", site, sel))
			}
		}
		return r.closeBrowserTab(ctx, res)
	}
	before := len(st.tabs)
	r.event("observe", "browser.tab", "pixel.browser", fmt.Sprintf("the strip shows %d tab(s) (%s); the active one is %q; closing the tab named %q", before, strings.Join(st.labels, " | "), labelAt(st.labels, st.active), selOrPos(sel, pos)))
	r.subtask(2, fmt.Sprintf("Show the tab %q, then close it (Ctrl+W)", selOrPos(sel, pos)), true, nil)
	r.setPhase(PhaseAct)
	st2, idx2, bySite := r.tabBySite(ctx, st, idx, sel)
	if ctx.Err() != nil {
		return r.cancel(ctx)
	}
	if st2 != nil && st2.w.ID == st.w.ID {
		st = st2
	}
	name := labelAt(st.labels, idx)
	if bySite {
		idx, name = idx2, sel
	} else if byElim && st.active != idx {
		// A tab picked by elimination is shown first (never closed unseen):
		// the site in its address bar is what confirms it is the one named.
		if _, ok := r.showTab(ctx, st, idx, obs); !ok {
			return r.fail(ctx, fmt.Sprintf("close browser tab did not succeed: the tab %q could not be shown (the click on its label did not switch to it)", name))
		}
	} else if st.active != idx {
		// The tab's own close mark ends it without showing it first: a click
		// on the "x" at the tab's right end. The strip shows one tab less
		// and the tab shown stays as it was.
		if mark, ok := tabCloseMark(obs, st, idx); ok && r.deps.Actuator != nil {
			mx, my := mark.Center()
			r.event("act", "browser.tab", "browser.tab-close", fmt.Sprintf("clicking the close mark of the tab %q at (%d,%d)", name, mx, my))
			_ = r.deps.Actuator.MoveTo(ctx, mx, my)
			sleepCtx(ctx, 80*time.Millisecond)
			if err := r.deps.Actuator.Click(ctx, mx, my); err == nil {
				sleepCtx(ctx, 200*time.Millisecond)
				after, ok, why := r.closeConfirm(ctx, st.w, before, st.w.Title)
				if ok {
					msg := fmt.Sprintf("closed the tab %q by its close mark: %s", name, stripNow(after, before))
					r.event("met", "browser.tab", "pixel.browser", msg, 150, 3500, 0)
					r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", msg, 0)
					return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s", epRequest(r), msg))
				}
				r.event("explore", "browser.tab", "", "the close mark did not close the tab ("+why+"): the tab is shown and closed with ctrl+w")
			}
		}
		if _, ok := r.showTab(ctx, st, idx, obs); !ok {
			return r.fail(ctx, fmt.Sprintf("close browser tab did not succeed: the tab %q could not be shown (the click on its label did not switch to it)", name))
		}
	}
	if byElim {
		// A tab picked by elimination closes only when its address bar shows
		// the site named (or shows no site that can be read).
		if site := r.siteShownIn(ctx, st.w); site != "" {
			if !siteMatchesSelector(site, sel) {
				r.event("missed", "browser.tab", "", fmt.Sprintf("the only page tab shows %s, not %q", site, sel))
				return r.fail(ctx, fmt.Sprintf("close browser tab did not succeed: the only page tab on the strip shows %s, not %q; nothing was closed", site, sel))
			}
			name = site
		} else {
			name = sel + " (the only page tab)"
		}
	}
	sleepCtx(ctx, 150*time.Millisecond)
	titleBefore := st.w.Title
	actStart := time.Now()
	after, ok, why := r.closeShownTab(ctx, st.w, before, titleBefore)
	if ctx.Err() != nil {
		return r.cancel(ctx)
	}
	if !ok {
		r.event("missed", "browser.tab", "", why)
		return r.fail(ctx, "close browser tab did not succeed: the tab "+name+" was shown but "+why)
	}
	msg := fmt.Sprintf("closed the tab %q: %s", name, stripNow(after, before))
	r.event("met", "browser.tab", "pixel.browser", msg, 150, 3500, time.Since(actStart).Milliseconds())
	r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", msg, time.Since(actStart).Milliseconds())
	r.subtask(4, msg, false, nil)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s", epRequest(r), msg))
}

// closeOtherBrowserTabs closes every tab but the one shown ("close all tabs
// except the active one", "close other tabs"): the tabs right of it from the
// right end, then the tabs left of it from the left end, each shown and
// closed with Ctrl+W, the strip measured again after each — one tab stays.
func (r *Runner) closeOtherBrowserTabs(ctx context.Context, res *Resolution) error {
	obs := r.observe(ctx, true)
	if obs == nil {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		return r.fail(ctx, "close the other tabs did not succeed: the screen could not be captured")
	}
	r.dismissSessionDialog(ctx)
	st := r.activeBrowserStrip(ctx, obs)
	if st == nil {
		return r.fail(ctx, "close the other tabs did not succeed: no browser window with a readable tab strip is open")
	}
	if st.active < 0 {
		return r.fail(ctx, fmt.Sprintf("close the other tabs did not succeed: which tab is the active one could not be told (the tabs are: %s)", strings.Join(st.labels, ", ")))
	}
	if len(st.tabs) == 1 {
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: the tab %q is the only one on the strip — nothing to close", epRequest(r), st.labels[st.active]))
	}
	keep := st.active
	before := len(st.tabs)
	kept := st.labels[keep]
	r.event("observe", "browser.tab", "pixel.browser", fmt.Sprintf("the strip shows %d tab(s) (%s); keeping the active one %q, closing the other %d", before, strings.Join(st.labels, " | "), kept, before-1))
	r.subtask(2, fmt.Sprintf("Close %d tab(s), keeping %q", before-1, kept), true, nil)
	closed := 0
	why := ""
	w := st.w
	cur := st
	for i := 0; i < 40; i++ {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		n := len(cur.tabs)
		if n <= 1 {
			break
		}
		if keep >= n {
			keep = n - 1
		}
		target := n - 1
		if keep == n-1 {
			target = 0
		}
		r.setPhase(PhaseAct)
		st2, ok := r.showTab(ctx, cur, target, nil)
		if !ok {
			why = fmt.Sprintf("the tab %q at place %d could not be shown", labelAt(cur.labels, target), target+1)
			break
		}
		if st2 != nil && st2.w.ID == w.ID {
			cur = st2
		}
		sleepCtx(ctx, 150*time.Millisecond)
		titleBefore := cur.w.Title
		r.event("act", "browser.tab", "", fmt.Sprintf("sent ctrl+w to close the tab %q (%d tab(s) before)", labelAt(cur.labels, target), n))
		after, closedOK, closeWhy := r.closeShownTab(ctx, w, n, titleBefore)
		if !closedOK {
			why = closeWhy
			if after != nil {
				cur = after
			}
			break
		}
		if after != nil && len(after.tabs) > 0 {
			cur = after
		}
		if target < keep {
			keep--
		}
		closed++
	}
	if closed == 0 {
		if why == "" {
			why = "no tab closed"
		}
		r.event("missed", "browser.tab", "", why)
		return r.fail(ctx, "close the other tabs did not succeed: "+why)
	}
	now := len(cur.tabs)
	msg := fmt.Sprintf("closed %d tab(s), %d left on the strip (%d before)", closed, now, before)
	if now != 1 || (cur.active >= 0 && cur.active < len(cur.labels) && cur.labels[cur.active] != kept) {
		msg += "; " + why
		r.event("missed", "browser.tab", "", msg)
		return r.fail(ctx, "close the other tabs did not fully succeed: "+msg)
	}
	r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", msg, 0)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s — the tab %q stays", epRequest(r), msg, kept))
}

// reopenBrowserTab reopens the tab closed last ("reopen the closed tab",
// Ctrl+Shift+T) and confirms it: the strip shows one tab more, or the window
// that closed with its last tab is back.
func (r *Runner) reopenBrowserTab(ctx context.Context, res *Resolution) error {
	obs := r.observe(ctx, true)
	if obs == nil {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		return r.fail(ctx, "reopen the closed tab did not succeed: the screen could not be captured")
	}
	r.dismissSessionDialog(ctx)
	wins := r.browserWindows(obs)
	if len(wins) == 0 {
		return r.fail(ctx, "reopen the closed tab did not succeed: no browser window is open")
	}
	var best *browserStrip
	var bestW x11Window
	for _, w := range wins {
		s := r.browserStripOf(ctx, obs, w)
		if s == nil {
			continue
		}
		if best == nil || (s.w.Active && !best.w.Active) || (s.w.Active == best.w.Active && len(s.tabs) > len(best.tabs)) {
			best, bestW = s, w
		}
	}
	before := 0
	if best != nil {
		before = len(best.tabs)
		bestW = best.w
	} else {
		bestW = wins[0]
	}
	r.focusBrowserWindow(ctx, bestW, nil)
	actStart := time.Now()
	if err := r.deps.Actuator.TapKey(ctx, "t", []string{"ctrl", "shift"}); err != nil {
		return r.fail(ctx, fmt.Sprintf("reopen the closed tab did not succeed: ctrl+shift+t could not be sent: %v", err))
	}
	r.event("act", "browser.tab", "", fmt.Sprintf("sent ctrl+shift+t to %s to reopen the tab closed last (%d tab(s) before)", bestW.Title, before))
	r.s.Memory().RecordAction("browser.tab", "browser tab", "ctrl+shift+t to reopen the tab closed last")
	deadline := time.Now().Add(scaledWait(3500))
	for time.Now().Before(deadline) {
		sleepCtx(ctx, 220*time.Millisecond)
		o2 := r.observe(ctx, true)
		if o2 == nil {
			break
		}
		for _, w2 := range r.browserWindows(o2) {
			s2 := r.browserStripOf(ctx, o2, w2)
			if s2 == nil || len(s2.tabs) == 0 {
				continue
			}
			if (w2.ID == bestW.ID && len(s2.tabs) > before) || (w2.ID != bestW.ID && before == 0) {
				r.event("met", "browser.tab", "pixel.browser", fmt.Sprintf("the tab strip shows %d tab(s) now, %d before: the closed tab is back", len(s2.tabs), before), 150, 3500, time.Since(actStart).Milliseconds())
				r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", fmt.Sprintf("reopened the closed tab: %d tab(s) now, %d before", len(s2.tabs), before), time.Since(actStart).Milliseconds())
				shown := ""
				if s2.active >= 0 && s2.active < len(s2.labels) {
					shown = fmt.Sprintf("; the tab %q is shown", s2.labels[s2.active])
				}
				return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: ctrl+shift+t reopened the closed tab — the tab strip shows %d tab(s) now (%d before)%s", epRequest(r), len(s2.tabs), before, shown))
			}
		}
	}
	r.event("missed", "browser.tab", "", "no tab came back on the strip")
	return r.fail(ctx, "reopen the closed tab did not succeed: ctrl+shift+t was sent but the tab strip shows no more tab than before")
}

// newBrowserWindow opens another window of the browser open now ("open a
// new window", Ctrl+N) and confirms it: the window manager lists one more
// browser window.
func (r *Runner) newBrowserWindow(ctx context.Context, res *Resolution) error {
	obs := r.observe(ctx, true)
	if obs == nil {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		return r.fail(ctx, "open a new window did not succeed: the screen could not be captured")
	}
	r.dismissSessionDialog(ctx)
	wins := r.browserWindows(obs)
	if len(wins) == 0 {
		return r.fail(ctx, "open a new window did not succeed: no browser window is open to open another window of")
	}
	before := map[uint32]bool{}
	for _, w := range x11WindowsOf(obs) {
		before[w.ID] = true
	}
	var best x11Window = wins[0]
	for _, w := range wins[1:] {
		if w.Active && !best.Active {
			best = w
		}
	}
	r.focusBrowserWindow(ctx, best, nil)
	actStart := time.Now()
	if err := r.deps.Actuator.TapKey(ctx, "n", []string{"ctrl"}); err != nil {
		return r.fail(ctx, fmt.Sprintf("open a new window did not succeed: ctrl+n could not be sent: %v", err))
	}
	r.event("act", "browser.window", "", fmt.Sprintf("sent ctrl+n to %s to open a new window of the browser", best.Title))
	r.s.Memory().RecordAction("browser.window", "browser window", "ctrl+n to open a new window of the browser")
	deadline := time.Now().Add(scaledWait(4000))
	for time.Now().Before(deadline) {
		sleepCtx(ctx, 250*time.Millisecond)
		o2 := r.observe(ctx, true)
		if o2 == nil {
			break
		}
		for _, w2 := range r.browserWindows(o2) {
			if !before[w2.ID] {
				r.event("met", "browser.window", "x11.windows", fmt.Sprintf("a new browser window is up: %q", w2.Title), 150, 4000, time.Since(actStart).Milliseconds())
				r.s.Memory().RecordEvent("goal-met", "browser.window", "browser window", "a new browser window opened (ctrl+n)", time.Since(actStart).Milliseconds())
				return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: ctrl+n opened a new window of the browser (%q)", epRequest(r), w2.Title))
			}
		}
	}
	r.event("missed", "browser.window", "x11.windows", "no new browser window appeared")
	return r.fail(ctx, "open a new window did not succeed: ctrl+n was sent but no new browser window appeared")
}

// tabsAnswer answers a question about the browser's tabs from its strip:
// which tab is active, what tabs are open, how many.
func (r *Runner) tabsAnswer(ctx context.Context, res *Resolution, q *Question) string {
	obs := r.observe(ctx, true)
	if obs == nil {
		return ""
	}
	if len(r.browserWindows(obs)) == 0 {
		return "No browser window is open."
	}
	st := r.activeBrowserStrip(ctx, obs)
	if st == nil || len(st.tabs) == 0 {
		return "A browser window is open, but its tab strip could not be read."
	}
	n := len(st.tabs)
	if q.NewTabs {
		newTabs, unreadable := newTabCount(st)
		if newTabs == 0 && unreadable == 0 {
			return fmt.Sprintf("No new tab is open in the browser window (%d tab(s): %s)%s.", n, strings.Join(st.labels, ", "), activeSuffix(st))
		}
		if unreadable > 0 {
			return fmt.Sprintf("%d new tab(s) are open in the browser window (%d tab(s) in all: %s); %d tab(s) show no readable title%s.", newTabs, n, strings.Join(st.labels, ", "), unreadable, activeSuffix(st))
		}
		return fmt.Sprintf("%d new tab(s) are open in the browser window (%d tab(s) in all: %s)%s.", newTabs, n, strings.Join(st.labels, ", "), activeSuffix(st))
	}
	if q.Count {
		return fmt.Sprintf("%d tab(s) are open in the browser window%s.", n, activeSuffix(st))
	}
	if q.Active {
		if st.active < 0 {
			return fmt.Sprintf("The browser shows %d tab(s) (%s), but which one is active could not be told.", n, strings.Join(st.labels, ", "))
		}
		r.event("met", "browser.tab-active", "pixel.browser", fmt.Sprintf("the active tab is %q (%d tab(s): %s)", st.labels[st.active], n, strings.Join(st.labels, " | ")))
		if n == 1 {
			return fmt.Sprintf("The active tab is %q — the only tab open.", st.labels[st.active])
		}
		return fmt.Sprintf("The active tab is %q (%d tab(s) open: %s).", st.labels[st.active], n, strings.Join(st.labels, ", "))
	}
	return fmt.Sprintf("%d tab(s) are open: %s%s.", n, strings.Join(st.labels, ", "), activeSuffix(st))
}

// siteAnswer says what the browser's address bar shows: the address and the
// site, read from the address bar of the browser window in front.
func (r *Runner) siteAnswer(ctx context.Context) string {
	obs := r.observe(ctx, true)
	if obs == nil {
		return ""
	}
	_ = r.s.ensureEvidence(ctx, obs, "browser.url-bar", 0)
	wins := r.browserWindows(obs)
	if len(wins) == 0 {
		return "No browser window is open."
	}
	// The address bar of the browser window in front, else of any browser
	// window (the one whose reading is the longest).
	var best *Evidence
	bestActive := false
	for _, e := range obs.Evidence("browser.url-bar") {
		cx, cy := e.Rect.Center()
		for _, w := range wins {
			if !w.rect().ContainsPoint(cx, cy) {
				continue
			}
			better := best == nil ||
				(w.Active && !bestActive) ||
				(w.Active == bestActive && len(e.DetailString("text")) > len(best.DetailString("text")))
			if better {
				best, bestActive = e, w.Active
			}
		}
	}
	if best == nil || strings.TrimSpace(best.DetailString("text")) == "" {
		return "The browser's address bar could not be read."
	}
	text := strings.TrimSpace(best.DetailString("text"))
	site := best.DetailString("site")
	if site != "" && !strings.Contains(strings.ToLower(text), strings.ToLower(site)) {
		text += " (" + site + ")"
	}
	r.event("met", "browser.url-bar", "pixel.browser", fmt.Sprintf("the address bar shows %q", text))
	return fmt.Sprintf("The address bar shows %q.", text)
}

func activeSuffix(st *browserStrip) string {
	if st.active < 0 || st.active >= len(st.labels) {
		return ""
	}
	return fmt.Sprintf("; the active one is %q", st.labels[st.active])
}

// stripNow phrases the strip's count after a tab closed.
func stripNow(st *browserStrip, before int) string {
	if st == nil || len(st.tabs) == 0 {
		return fmt.Sprintf("the tab strip shows no tab now (%d before)", before)
	}
	return fmt.Sprintf("the tab strip shows %d tab(s) now (%d before)", len(st.tabs), before)
}

// selOrPos names the tab a request picked for the report.
func selOrPos(sel, pos string) string {
	if sel != "" {
		return sel
	}
	return pos
}

// rightClickBrowserTab opens the context menu of the tab the request names
// ("right click on the tab with wikipedia"): a right click on its label, the
// menu confirmed on the screen (a menu surface by the strip). The tab itself
// is not shown; the entries of its menu ("Close tab", "Close other tabs")
// are clicked by the menu-entry path afterwards.
func (r *Runner) rightClickBrowserTab(ctx context.Context, res *Resolution) error {
	sel, _ := res.Params["select"].(string)
	pos, _ := res.Params["tabPos"].(string)
	r.setPhase(PhaseObserve)
	obs := r.observe(ctx, true)
	if obs == nil {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		return r.fail(ctx, "right click on the tab did not succeed: the screen could not be captured")
	}
	r.dismissSessionDialog(ctx)
	st := r.activeBrowserStrip(ctx, obs)
	if st == nil {
		return r.fail(ctx, "right click on the tab did not succeed: no browser window with a readable tab strip is open")
	}
	idx, why := st.pickTab(sel, pos)
	if idx < 0 {
		r.event("missed", "browser.tab", "", why)
		return r.fail(ctx, "right click on the tab did not succeed: "+why)
	}
	if r.deps.Actuator == nil {
		return r.fail(ctx, "right click on the tab did not succeed: no actuator")
	}
	r.event("observe", "browser.tab", "pixel.browser", fmt.Sprintf("the strip shows %d tab(s) (%s); opening the menu of %q", len(st.tabs), strings.Join(st.labels, " | "), st.labels[idx]))
	r.subtask(2, fmt.Sprintf("Right-click the tab %q on the strip", st.labels[idx]), true, nil)
	r.setPhase(PhaseAct)
	cx, cy := tabClickPoint(st.tabs[idx])
	_ = r.deps.Actuator.MoveTo(ctx, cx, cy)
	sleepCtx(ctx, 60*time.Millisecond)
	menuBefore := len(popupMenus(x11WindowsOf(obs)))
	menuRectBefore := len(x11PopupMenus(obs))
	if err := r.deps.Actuator.RightClick(ctx, cx, cy); err != nil {
		return r.fail(ctx, fmt.Sprintf("right click on the tab did not succeed: the tab at (%d,%d) could not be right-clicked: %v", cx, cy, err))
	}
	r.event("act", "browser.tab", "", fmt.Sprintf("right-clicked the tab %q at (%d,%d)", st.labels[idx], cx, cy))
	r.s.Memory().RecordAction("browser.tab", "browser tab", "right click on a tab of the strip to open its menu")
	actStart := time.Now()
	// The window manager lists a menu as soon as it maps (a cheap look); the
	// pixels are read only when the list shows none (a menu the manager does
	// not name). A right click that opens nothing is sent once more (the
	// pointer may have arrived on the tab in the same instant).
	deadline := time.Now().Add(scaledWait(4000))
	retried := false
	for time.Now().Before(deadline) {
		sleepCtx(ctx, 150*time.Millisecond)
		o2 := r.observe(ctx, false)
		if o2 == nil {
			break
		}
		if menus := popupMenus(x11WindowsOf(o2)); len(menus) > menuBefore {
			r.event("met", "browser.tab-menu", "x11.windows", fmt.Sprintf("the tab's menu is open (%s)", menus[len(menus)-1]), 80, 4000, time.Since(actStart).Milliseconds())
			r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", "the tab's context menu opened", time.Since(actStart).Milliseconds())
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: opened the menu of the tab %q (right click on its label); its entries (Close, Close other tabs, Reopen closed tab) can be clicked now", epRequest(r), st.labels[idx]))
		}
		// The host's window list names managed clients only: the menu
		// Chromium opens for a tab is an override-redirect popup the X
		// server's own window tree carries (the same list the menu-entry
		// step falls back to).
		if rects := x11PopupMenus(o2); len(rects) > menuRectBefore {
			rect := rects[len(rects)-1]
			r.event("met", "browser.tab-menu", "x11.windows", fmt.Sprintf("the tab's menu is open (an override-redirect popup %dx%d at (%d,%d))", rect.W(), rect.H(), rect.X0, rect.Y0), 80, 4000, time.Since(actStart).Milliseconds())
			r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", "the tab's context menu opened", time.Since(actStart).Milliseconds())
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: opened the menu of the tab %q (right click on its label); its entries (Close, Close other tabs, Reopen closed tab) can be clicked now", epRequest(r), st.labels[idx]))
		}
		if !retried && time.Since(actStart) > scaledWait(1200) {
			retried = true
			_ = r.deps.Actuator.MoveTo(ctx, cx+2, cy)
			sleepCtx(ctx, 120*time.Millisecond)
			if err := r.deps.Actuator.RightClick(ctx, cx+2, cy); err == nil {
				r.event("act", "browser.tab", "", fmt.Sprintf("no menu yet: right-clicked the tab %q again at (%d,%d)", st.labels[idx], cx+2, cy))
			}
		}
	}
	o2 := r.observe(ctx, true)
	_ = r.s.ensureEvidence(ctx, o2, CMenu, 0)
	if menus := menuRectsOf(o2); len(menus) > 0 {
		r.event("met", "browser.tab-menu", CMenu, fmt.Sprintf("the tab's menu is open (%d menu(s) on screen)", len(menus)), 80, 4000, time.Since(actStart).Milliseconds())
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: opened the menu of the tab %q (right click on its label); its entries (Close, Close other tabs, Reopen closed tab) can be clicked now", epRequest(r), st.labels[idx]))
	}
	r.event("missed", "browser.tab-menu", CMenu, "no menu opened by the tab")
	return r.fail(ctx, fmt.Sprintf("right click on the tab did not succeed: the tab %q was right-clicked but no menu opened", st.labels[idx]))
}

// popupMenus names the menu windows the window manager lists (override-redirect
// popups of type menu, or menus the list names by kind).
func popupMenus(ws []x11Window) []string {
	var out []string
	for _, w := range ws {
		t := strings.ToLower(w.Type)
		if t == "menu" || (w.OverrideRedirect && (t == "popup" || t == "dropdown-menu" || t == "context-menu")) {
			out = append(out, fmt.Sprintf("%q %dx%d at (%d,%d)", w.Class, w.Width, w.Height, w.X, w.Y))
		}
	}
	return out
}

// closeConfirm measures the strip after a close (the close mark was clicked):
// one tab fewer, or the window gone with its last tab, or the title naming
// another page (the tab shown was the one closed).
func (r *Runner) closeConfirm(ctx context.Context, w x11Window, tabsBefore int, titleBefore string) (*browserStrip, bool, string) {
	deadline := time.Now().Add(scaledWait(3500))
	var last *browserStrip
	for time.Now().Before(deadline) {
		o2 := r.observe(ctx, true)
		if o2 == nil {
			break
		}
		w2 := x11WindowInObs(o2, w.ID)
		if w2 == nil || w2.Minimized {
			return &browserStrip{w: w}, true, "the browser window closed with its last tab"
		}
		s2 := r.browserStripOf(ctx, o2, *w2)
		if s2 == nil {
			continue
		}
		last = s2
		if len(s2.tabs) < tabsBefore || (w2.Title != "" && w2.Title != titleBefore) {
			return s2, true, ""
		}
	}
	now := tabsBefore
	if last != nil {
		now = len(last.tabs)
	}
	return last, false, fmt.Sprintf("the strip still shows %d tab(s)", now)
}

// ---- Clicking an entry of the tab's own menu -----------------------------------
//
// "right click on the tab with wikipedia" opens Chromium's tab menu; "click on
// Close other tabs" (or "Close", "Reopen closed tab") then names an entry of
// that menu. The entry's line is read inside the open menu, clicked where it
// lies, and what it did is confirmed on the tab strip: one tab fewer, only the
// active tab left, or a tab back.

// tabMenuEntryKind is the entry of the tab's menu a request names: "reopen",
// "close-others", "close-right" or "close" ("" when the request does not name
// one — only a click on one of these entries, with the menu open).
func tabMenuEntryKind(tokens []string) string {
	click := false
	for _, t := range tokens {
		switch t {
		case "click", "press", "tap", "hit":
			click = true
		}
	}
	if !click {
		return ""
	}
	has := func(want ...string) bool {
		for _, t := range tokens {
			for _, w := range want {
				if t == w || strings.HasPrefix(t, w) && len(t) <= len(w)+2 {
					return true
				}
			}
		}
		return false
	}
	switch {
	case has("reopen", "restore"):
		return "reopen"
	case has("close") && has("other", "others"):
		return "close-others"
	case has("close") && has("right", "rightmost"):
		return "close-right"
	case has("close"):
		return "close"
	}
	return ""
}

// tabMenuLineMatch reports whether a line read inside the menu is the entry
// named by kind.
func tabMenuLineMatch(txt, kind string) bool {
	words := wordSplit.FindAllString(strings.ToLower(txt), -1)
	has := func(want string) bool {
		for _, w := range words {
			if wordSimilar(w, want) {
				return true
			}
		}
		return false
	}
	// The letter reader sometimes drops the spaces between words ("close
	// other tabs" read "closeothertabs"): the line compacted is checked too.
	compact := compactForMatch(txt)
	saw := func(want string) bool { return has(want) || strings.Contains(compact, want) }
	switch kind {
	case "close-others":
		return saw("close") && saw("other")
	case "close-right":
		return saw("close") && saw("right")
	case "reopen":
		return saw("reopen")
	case "close":
		return saw("close") && !saw("other") && !saw("right")
	}
	return false
}

// menuTextLines finds the rows of text inside a menu: a finer scan than
// TextLines (every row, a low ink share, narrow bands kept) so that a short
// entry such as "Close other tabs" — whose ink covers only a few samples of
// a row — is not skipped.
func menuTextLines(px *Pixels, r Rect) []Rect {
	r = r.Clamp(px.obs.W, px.obs.H)
	if r.W() < 40 || r.H() < 20 {
		return nil
	}
	bg := px.RectEstimate(r, 32, 24).Color
	const n = 24
	ink := make([]float64, r.H())
	for y := r.Y0; y < r.Y1; y++ {
		hits := 0
		for i := 0; i < n; i++ {
			x := r.X0 + (2*i+1)*r.W()/(2*n)
			if dist(px.At(x, y), bg) > 48 {
				hits++
			}
		}
		ink[y-r.Y0] = float64(hits) / float64(n)
	}
	var out []Rect
	start, last := -1, -1
	flush := func() {
		if start < 0 {
			return
		}
		if last-start+1 >= 4 && last-start+1 <= 30 {
			out = append(out, Rect{X0: r.X0 + 4, Y0: start, X1: r.X1 - 4, Y1: last + 1})
		}
		start, last = -1, -1
	}
	for i, v := range ink {
		if v >= 0.04 {
			if start < 0 {
				start = r.Y0 + i
			}
			last = r.Y0 + i
		} else if start >= 0 && i+1 < len(ink) && ink[i+1] >= 0.04 {
			// one blank row inside a line does not end it
		} else if start >= 0 {
			flush()
		}
	}
	flush()
	return out
}

// tabMenuEntryStep clicks the entry of the tab's own menu a request names,
// and confirms the effect on the strip. handled=false when the request does
// not name such an entry or the menu shows no such line.
func (r *Runner) tabMenuEntryStep(ctx context.Context, res *Resolution, obs *Observation, menus []Rect) (bool, error) {
	if res == nil || obs == nil || r.deps.Actuator == nil || ctx.Err() != nil {
		return false, nil
	}
	kind := tabMenuEntryKind(res.Tokens)
	if kind == "" {
		return false, nil
	}
	st0 := r.activeBrowserStrip(ctx, obs)
	if st0 == nil {
		return false, nil
	}
	px := &Pixels{obs: obs, prober: "pixel.menu-entry"}
	vocab := r.s.words()
	var line Rect
	found := false
	var read []string
	for _, menu := range menus {
		for _, ln := range menuTextLines(px, menu) {
			rd := readLine(px, ln.Pad(2), vocab)
			txt := strings.ToLower(strings.TrimSpace(rd.Text))
			if txt == "" {
				continue
			}
			read = append(read, txt)
			if tabMenuLineMatch(txt, kind) {
				line, found = ln, true
				break
			}
		}
		if found {
			break
		}
	}
	if !found {
		r.event("explore", res.ConceptID, "pixel.menu", fmt.Sprintf("the open menu reads %q: no %s entry in it", strings.Join(read, " | "), kind))
		return false, nil
	}
	cx, cy := line.Center()
	if err := r.deps.Actuator.MoveTo(ctx, cx, cy); err != nil {
		return true, r.fail(ctx, fmt.Sprintf("click on the %s entry of the tab's menu did not succeed: %v", kind, err))
	}
	sleepCtx(ctx, 80*time.Millisecond)
	if err := r.deps.Actuator.Click(ctx, cx, cy); err != nil {
		return true, r.fail(ctx, fmt.Sprintf("click on the %s entry of the tab's menu did not succeed: %v", kind, err))
	}
	r.event("act", "browser.tab", "browser.tab-menu", fmt.Sprintf("clicked the %s entry of the tab's menu at (%d,%d)", kind, cx, cy))
	before := len(st0.tabs)
	deadline := time.Now().Add(scaledWait(4000))
	last := st0
	for time.Now().Before(deadline) {
		sleepCtx(ctx, 200*time.Millisecond)
		o2 := r.observe(ctx, true)
		if o2 == nil {
			break
		}
		w2 := x11WindowInObs(o2, st0.w.ID)
		if w2 == nil || w2.Minimized {
			if kind == "close" || kind == "close-right" || kind == "close-others" {
				msg := fmt.Sprintf("clicked the %s entry of the tab's menu: the browser window closed with its last tab", kind)
				r.event("met", "browser.tab", "browser.tab-menu", msg, 150, 4000, time.Since(deadline).Milliseconds()+4000)
				r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", msg, 0)
				return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s", epRequest(r), msg))
			}
			break
		}
		s2 := r.browserStripOf(ctx, o2, *w2)
		if s2 == nil {
			continue
		}
		last = s2
		n := len(s2.tabs)
		done := false
		switch kind {
		case "close-others":
			done = n <= 1 || n < before
		case "close", "close-right":
			done = n == before-1 || n < before
		case "reopen":
			done = n == before+1 || n > before
		}
		if done {
			msg := fmt.Sprintf("clicked the %s entry of the tab's menu: %s", kind, stripNow(s2, before))
			r.event("met", "browser.tab", "browser.tab-menu", msg, 150, 4000, 0)
			r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", msg, 0)
			return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s", epRequest(r), msg))
		}
	}
	now := before
	if last != nil {
		now = len(last.tabs)
	}
	why := fmt.Sprintf("the %s entry of the tab's menu did not change the strip (%d tab(s) before, %d now)", kind, before, now)
	r.event("missed", "browser.tab-menu", "browser.tab-menu", why)
	if res.Params["menuEntry"] == true {
		return true, r.fail(ctx, why)
	}
	return false, nil
}
