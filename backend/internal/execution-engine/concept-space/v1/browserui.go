package conceptspace

import (
	"context"
	"fmt"
	"image"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"time"

	xdraw "golang.org/x/image/draw"
)

// ---- The browser's own interface and the page it shows -------------------------
//
// A browser window is read from its pixels the way the concept space describes
// it: under the window's title bar sits the tab strip (tabs, and the new-tab
// button at its right end), under that the toolbar with the address bar — the
// wide field whose text is the address of the page shown — and below that the
// page itself. The address bar's text is the site shown: the current context a
// request about the page belongs to ("download latest stable kernel" while
// kernel.org is open is about the files listed on that page).

type browserChromeProber struct{}

func (browserChromeProber) ID() string   { return "pixel.browser" }
func (browserChromeProber) Kind() string { return "pixel" }
func (browserChromeProber) Desc() string {
	return "Reads a browser window's chrome from its pixels: the tab strip and its new-tab button, the address bar (with the site it shows) and the page below."
}
func (browserChromeProber) Needs() []string { return nil }

func (p browserChromeProber) Probe(ctx context.Context, obs *Observation, px *Pixels, scope Scope) ([]*Evidence, error) {
	s := scope.Space
	if s == nil || ctx.Err() != nil {
		return nil, nil
	}
	g := s.graph
	// The layer model is the true stacking order: what lies under another
	// window's text is not this window's chrome.
	lm := obs.Layers()
	var out []*Evidence
	for _, w := range x11WindowsOf(obs) {
		if ctx.Err() != nil {
			return out, ctx.Err()
		}
		if !w.app() || w.Minimized || w.Width < 400 || w.Height < 240 {
			continue
		}
		name := programNamedBy(g, w)
		if name == "" || !g.IsA(name, "desktop.web-browser") {
			continue
		}
		wr := w.rect().Clamp(obs.W, obs.H)
		if wr.Area() == 0 {
			continue
		}
		// Only the text this window itself shows is the window's chrome: a
		// line that runs out of the window (another window's row, merged by
		// the letter reader across the screen) or that lies under a window
		// in front of this one is not this browser's.
		z, hasZ := 0, false
		if wl := lm.FindWindow(w.ID); wl != nil {
			z, hasZ = wl.Z, true
		}
		own := func(r Rect) bool {
			if r.Empty() || !wr.ContainsRect(r) {
				return false
			}
			if hasZ && len(lm.Covering(r, z)) > 0 {
				return false
			}
			return true
		}
		out = append(out, p.readWindow(ctx, s, obs, px, wr, own)...)
	}
	return out, nil
}

// browserChromeRows splits the text lines in the top of a browser window into
// the rows a person sees: the window title (a centered line alone in its
// title bar), the tab strip (the row of tab labels — at the very top of the
// window when the browser draws its own decorations, as Chromium does) and
// the small marks among them (the new-tab "+", a tab's close "x"). It
// returns the bottom of the title bar, the tab labels (left to right) and the
// small marks. Only lines that are the window's own (own) are read.
func browserChromeRows(labels, headers []*Evidence, wr Rect, own func(Rect) bool, readText func(Rect) string) (titleBottom int, tabs, marks []*Evidence, newTab Rect) {
	if wr.W() < 200 {
		return wr.Y0 + 30, nil, nil, Rect{}
	}
	mine := func(r Rect) bool {
		if r.Empty() || !wr.ContainsRect(r) {
			return false
		}
		if own != nil && !own(r) {
			return false
		}
		return true
	}
	// The window title: a line centered in the top of the window (the title
	// bar is about 28 px high; a tab label is left-aligned, not centered).
	// A browser that draws its own tab strip at the top of the window has a
	// row of tab labels there: one of them may sit near the middle of the
	// window when several tabs are open, but a title is alone in its row (bar
	// the window's own small button glyphs).
	// leftMates counts the labels of the same row that lie to the left of r:
	// a window title is the first thing on its title bar (its icon is a small
	// mark), while a tab that happens to sit near the middle of a window has
	// tabs to its left.
	leftMates := func(r Rect) int {
		n := 0
		for _, l := range labels {
			o := l.Rect
			if !mine(o) || o.H() < 6 || o.W() < 8 {
				continue
			}
			if o.W() <= 30 && o.H() <= 28 {
				continue // a mark (a window button's glyph, a tab's close x)
			}
			if o.Y1 <= r.Y0 || o.Y0 >= r.Y1 {
				continue
			}
			// The pieces of one line (a label read twice, a box inside it, a
			// whole row merged into one label) are that line, not labels
			// beside it.
			if o.ContainsRect(r) || o.Overlaps(r) {
				continue
			}
			if o.X0 < r.X0 {
				n++
			}
		}
		return n
	}
	titleBottom = 0
	var title Rect
	centerX := wr.X0 + wr.W()/2
	for _, l := range labels {
		r := l.Rect
		if !mine(r) {
			continue
		}
		cx, _ := r.Center()
		if r.Y0 > wr.Y0+24 || r.H() > 36 || r.W() > wr.W()*2/3 {
			continue
		}
		if abs64(cx-centerX) > wr.W()/5 {
			continue
		}
		if leftMates(r) > 0 {
			continue // a row of tab labels, not a title
		}
		if title.Empty() || r.Y0 < title.Y0 || (r.Y0 == title.Y0 && r.W() > title.W()) {
			title = r
		}
	}
	if !title.Empty() {
		titleBottom = title.Y1 + 4
	}
	// Else a thin window header band (the window manager's title bar).
	if titleBottom == 0 {
		for _, h := range headers {
			hr := h.Rect
			if hr.Y0 < wr.Y0-8 || hr.Y0 > wr.Y0+12 || hr.W() < wr.W()*3/4 || hr.H() > 46 || hr.Y1 <= wr.Y0 {
				continue
			}
			if hr.Y1 > titleBottom {
				titleBottom = hr.Y1
			}
		}
	}
	if titleBottom == 0 {
		titleBottom = wr.Y0 + min(30, max(14, wr.H()/12))
	}
	// The tab strip: the row of labels at the top of the window (under any
	// title bar) with the most labels on it — a tab's title, its close mark,
	// the new-tab button. The toolbar row below it holds the address bar's
	// own text and the navigation buttons, and is not the tab strip.
	tabTop := wr.Y0
	if !title.Empty() {
		tabTop = title.Y1 + 2
	}
	type rowCluster struct {
		cy    int
		items []*Evidence
	}
	var clusters []rowCluster
	for _, l := range labels {
		r := l.Rect
		if !mine(r) || r.Y0 < tabTop || r.Y0 > wr.Y0+80 || r.H() < 6 || r.W() < 8 {
			continue
		}
		if !title.Empty() && (title.ContainsRect(r) || r.IoU(title) >= 0.4) {
			continue
		}
		_, cy := r.Center()
		placed := false
		for i := range clusters {
			if abs64(cy-clusters[i].cy) <= 10 {
				clusters[i].items = append(clusters[i].items, l)
				placed = true
				break
			}
		}
		if !placed {
			clusters = append(clusters, rowCluster{cy: cy, items: []*Evidence{l}})
		}
	}
	// The tab strip is the topmost row of labels under the title bar: a row
	// of tab titles (each with its close mark, and the new-tab "+" at its
	// end). A row with more labels further down is the toolbar (navigation
	// buttons, the address bar's text, the menu) — in a maximized window the
	// toolbar holds more labels than the tabs and must not be taken for the
	// strip.
	var cands []*Evidence
	sort.SliceStable(clusters, func(i, j int) bool { return clusters[i].cy < clusters[j].cy })
	best := -1
	for i := range clusters {
		if len(clusters[i].items) >= 2 {
			best = i
			break
		}
	}
	if best < 0 && len(clusters) > 0 {
		best = 0
	}
	if best >= 0 {
		cands = clusters[best].items
	}
	// Small marks (a tab's close "x", the new-tab "+", the tab-search button)
	// are not tabs.
	var big []*Evidence
	for _, l := range cands {
		r := l.Rect
		if r.W() <= 30 && r.H() <= 28 {
			marks = append(marks, l)
			continue
		}
		big = append(big, l)
	}
	// A label that contains other labels is the whole tab row merged into one
	// line, not a tab of its own.
	var kept []*Evidence
	for _, a := range big {
		container := false
		for _, b := range big {
			if a == b {
				continue
			}
			if a.Rect.ContainsRect(b.Rect) && b.Rect.Area()*2 <= a.Rect.Area() {
				container = true
				break
			}
		}
		if !container {
			kept = append(kept, a)
		}
	}
	// Labels that overlap one another are one tab (the reader may split a
	// tab's label in two): keep the widest of each overlapping cluster.
	used := make([]bool, len(kept))
	for i, a := range kept {
		if used[i] {
			continue
		}
		used[i] = true
		bestTab := a
		for j := i + 1; j < len(kept); j++ {
			if used[j] {
				continue
			}
			b := kept[j]
			if a.Rect.Overlaps(b.Rect) && (a.Rect.IoU(b.Rect) > 0.05 || a.Rect.ContainsRect(b.Rect) || b.Rect.ContainsRect(a.Rect)) {
				used[j] = true
				if b.Rect.W() > bestTab.Rect.W() {
					bestTab = b
				}
			}
		}
		tabs = append(tabs, bestTab)
	}
	sort.SliceStable(tabs, func(i, j int) bool { return tabs[i].Rect.X0 < tabs[j].Rect.X0 })
	// A tab's title read in two pieces ("Search - Wikipedia" split at its
	// words) is one tab: the pieces sit a few pixels apart in the same row,
	// while one tab is separated from the next by its close mark and the next
	// tab's favicon.
	tabs = mergeCloseLabels(tabs, 24)
	// The new-tab "+" ends the strip: what lies to its right in the tab row
	// is the window's own controls (minimize, maximize, close), not a tab.
	if readText != nil {
		for _, l := range marks {
			if strings.Contains(readText(l.Rect), "+") {
				if newTab.Empty() || l.Rect.X0 < newTab.X0 {
					newTab = l.Rect
				}
			}
		}
	}
	if !newTab.Empty() {
		kept := tabs[:0]
		for _, t := range tabs {
			if t.Rect.X0 >= newTab.X0 {
				continue
			}
			kept = append(kept, t)
		}
		tabs = kept
	}
	return titleBottom, tabs, marks, newTab
}

// mergeCloseLabels joins labels of one row that sit closer together than gap
// pixels (the reader split one line in two): a tab's title in two pieces.
func mergeCloseLabels(labels []*Evidence, gap int) []*Evidence {
	if len(labels) < 2 {
		return labels
	}
	out := []*Evidence{labels[0]}
	for _, l := range labels[1:] {
		last := out[len(out)-1]
		overlapY := l.Rect.Y0 < last.Rect.Y1 && l.Rect.Y1 > last.Rect.Y0
		if overlapY && l.Rect.X0-last.Rect.X1 <= gap && l.Rect.X0 >= last.Rect.X0 {
			merged := Rect{X0: last.Rect.X0, Y0: min(last.Rect.Y0, l.Rect.Y0), X1: max(last.Rect.X1, l.Rect.X1), Y1: max(last.Rect.Y1, l.Rect.Y1)}
			out[len(out)-1] = &Evidence{ConceptID: last.ConceptID, ProberID: last.ProberID, Conf: last.Conf, Rect: merged, At: last.At, Details: last.Details}
			continue
		}
		out = append(out, l)
	}
	return out
}

// browserFocusSpot finds a spot in a browser window that gives it the
// keyboard focus without changing what it shows: the empty piece of the tab
// strip just right of the new-tab "+". A click on a tab label switches to that
// tab, and a click on the page may follow a link; the strip itself does
// nothing but focus (and drag) the window.
func (r *Runner) browserFocusSpot(ctx context.Context, wr Rect) (int, int, bool) {
	if r == nil || r.s == nil || wr.Empty() {
		return 0, 0, false
	}
	obs := r.actionObservation()
	if obs == nil {
		return 0, 0, false
	}
	_ = r.s.ensureEvidence(ctx, obs, "browser.tab-new-button", 0)
	for _, e := range obs.Evidence("browser.tab-new-button") {
		cx, cy := e.Rect.Center()
		if !wr.ContainsPoint(cx, cy) {
			continue
		}
		x := e.Rect.X1 + 20
		if x > wr.X1-120 {
			x = e.Rect.X1 + 6
		}
		if x < wr.X1-40 {
			return x, cy, true
		}
	}
	return 0, 0, false
}

// browserChanged reports whether a browser window differs between two frames:
// its chrome (the tab strip and the toolbar — a tab added or closed, another
// page's address) or the page below it (another page shown, the page redrawn).
// A site loaded is confirmed by the site in the address bar instead.
func browserChanged(obs, ref *Observation, r Rect) (bool, string) {
	if obs == nil || ref == nil || ref.W != obs.W || ref.H != obs.H || r.Area() == 0 {
		return false, ""
	}
	r = r.Clamp(obs.W, obs.H)
	chrome := Rect{X0: r.X0, Y0: r.Y0, X1: r.X1, Y1: r.Y0 + min(100, max(50, r.H()/6))}.Clamp(obs.W, obs.H)
	if f := changedFraction(obs, ref, chrome, 2); f >= 0.02 {
		return true, fmt.Sprintf("the browser's tabs and toolbar changed (%.1f%% of the chrome's pixels)", f*100)
	}
	page := Rect{X0: r.X0, Y0: chrome.Y1, X1: r.X1, Y1: r.Y1}.Clamp(obs.W, obs.H)
	if page.H() >= 40 {
		if f := changedFraction(obs, ref, page, 3); f >= 0.008 {
			return true, fmt.Sprintf("the page changed (%.1f%% of its pixels)", f*100)
		}
		before, after := textInk(ref, r), textInk(obs, r)
		if abs64(int(before*1000)-int(after*1000)) >= 10 {
			return true, fmt.Sprintf("the page's text changed (%.2f%% ink before, %.2f%% after)", before*100, after*100)
		}
	}
	return false, ""
}

// readWindow reads one browser window's chrome: tabs, new-tab button, address
// bar (and the site it shows) and the page area below them.
func (p browserChromeProber) readWindow(ctx context.Context, s *Space, obs *Observation, px *Pixels, wr Rect, own func(Rect) bool) []*Evidence {
	var out []*Evidence
	mine := func(r Rect) bool {
		if r.Empty() || !wr.ContainsRect(r) {
			return false
		}
		if own != nil && !own(r) {
			return false
		}
		return true
	}
	// The text lines in the top of the window: the title bar's own title,
	// the tab strip under it, then the toolbar (the address bar).
	_ = s.ensureEvidence(ctx, obs, "desktop.window-header", 0)
	_ = s.ensureEvidence(ctx, obs, "desktop.label", 0)
	vocab := s.words()
	readText := func(r Rect) string {
		return strings.TrimSpace(readLine(px, r.Pad(2), vocab).Text)
	}
	titleBottom, tabLabels, _, newTabMark := browserChromeRows(obs.Evidence("desktop.label"), obs.Evidence("desktop.window-header"), wr, own, readText)
	var tabRects []Rect
	var newTab *Evidence
	var tabs []*Evidence
	for _, l := range tabLabels {
		r := l.Rect
		tabs = append(tabs, &Evidence{ConceptID: "browser.tab", ProberID: p.ID(), Conf: 0.75, Rect: r, At: time.Now(),
			Details: map[string]any{"contentRect": rectDetails(r), "text": l.DetailString("text"), "note": "a tab of the browser's tab strip"}})
		tabRects = append(tabRects, r)
	}
	if !newTabMark.Empty() {
		nr := newTabMark.Pad(4).Clamp(obs.W, obs.H)
		newTab = &Evidence{ConceptID: "browser.tab-new-button", ProberID: p.ID(), Conf: 0.85, Rect: nr, At: time.Now(),
			Details: map[string]any{"text": "+", "contentRect": rectDetails(newTabMark), "note": "the new-tab button at the right end of the tabs"}}
	}
	// The toolbar under the tabs: the text lines below the tab strip (the
	// address bar's text or placeholder). The reading that is a web address
	// ("kernel.org", "https://…") wins; without one the longest text line is
	// the address bar's placeholder ("Search with DuckDuckGo or enter
	// address" on a new tab) — the field is the address bar still, the site
	// is not known yet.
	type chromeText struct {
		rect Rect
		text string
	}
	var urlCands []chromeText
	tabBottom := titleBottom
	for _, r := range tabRects {
		tabBottom = max(tabBottom, r.Y1)
	}
	for _, l := range obs.Evidence("desktop.label") {
		r := l.Rect
		if !mine(r) {
			continue
		}
		// The address bar's text is in the toolbar row, right under the tab
		// strip — not a heading further down the page.
		if r.Y0 < tabBottom-6 || r.Y0 > tabBottom+55 || r.W() < 20 {
			continue
		}
		if txt := readAddressBarText(obs, px, r, vocab); txt != "" {
			urlCands = append(urlCands, chromeText{rect: r, text: txt})
		}
	}
	var urlLabel *Rect
	var site, address string
	for _, c := range urlCands {
		if host := hostInReading(c.text); host != "" {
			rr := c.rect
			urlLabel, site, address = &rr, host, c.text
			break
		}
	}
	if urlLabel == nil {
		for _, c := range urlCands {
			if urlLabel == nil || len([]rune(c.text)) > len([]rune(address)) {
				rr := c.rect
				urlLabel, address = &rr, c.text
			}
		}
	}
	if len(tabRects) > 0 {
		y0, y1 := tabRects[0].Y0, tabRects[0].Y1
		for _, r := range tabRects {
			y0, y1 = min(y0, r.Y0), max(y1, r.Y1)
		}
		bar := Rect{X0: wr.X0 + 2, Y0: y0 - 4, X1: wr.X1 - 2, Y1: y1 + 4}.Intersection(wr)
		out = append(out, &Evidence{ConceptID: "browser.tab-bar", ProberID: p.ID(), Conf: 0.75, Rect: bar, At: time.Now(),
			Details: map[string]any{"shape": "rectangle", "shapeConf": 0.8, "note": "the row of browser tabs under the title bar"}})
		out = append(out, tabs...)
		if newTab != nil {
			out = append(out, newTab)
		}
	}
	// The address bar: the field around the address text. A browser whose
	// address bar shows no text at all (a new tab's empty omnibox) still has
	// the field: it is read from its outline in the toolbar row.
	var urlBar Rect
	if urlLabel != nil {
		urlBar = addressField(px, *urlLabel, wr)
	}
	if urlBar.Area() == 0 {
		urlBar = browserAddressField(px, wr, tabBottom)
	}
	if urlBar.Area() == 0 && urlLabel != nil {
		urlBar = urlLabel.Pad(6).Intersection(wr)
	}
	if urlBar.Area() > 0 {
		urlBar = urlBar.Intersection(wr)
		out = append(out, &Evidence{ConceptID: "browser.url-bar", ProberID: p.ID(), Conf: 0.85, Rect: urlBar, At: time.Now(),
			Details: map[string]any{"shape": "rectangle", "shapeConf": 0.8, "text": address, "url": address, "site": site,
				"contentRect": rectDetails(urlBar), "note": "the address bar: the field showing the page's address"}})
		// The site shown is on screen: its address is written in the bar (an
		// empty address bar — a new tab — shows no site yet).
		if site != "" {
			out = append(out, &Evidence{ConceptID: "web.site", ProberID: p.ID(), Conf: 0.85, Rect: urlBar, At: time.Now(),
				Details: map[string]any{"site": site, "domain": site, "url": address, "text": address,
					"contentRect": rectDetails(urlBar), "note": "the site shown in the browser's address bar"}})
		}
	}
	// The page: what lies under the chrome.
	pageTop := tabBottom + 4
	if urlBar.Area() > 0 {
		pageTop = urlBar.Y1 + 2
	} else if tabBottom <= titleBottom {
		pageTop = titleBottom + 60
	}
	page := Rect{X0: wr.X0, Y0: pageTop, X1: wr.X1, Y1: wr.Y1}.Clamp(obs.W, obs.H)
	if page.H() >= 60 && page.W() >= 200 {
		out = append(out, &Evidence{ConceptID: "browser.viewport", ProberID: p.ID(), Conf: 0.75, Rect: page, At: time.Now(),
			Details: map[string]any{"shape": "rectangle", "shapeConf": 0.8, "site": site, "note": "the page area shown under the browser's chrome"}})
		out = append(out, &Evidence{ConceptID: "web.page", ProberID: p.ID(), Conf: 0.75, Rect: page, At: time.Now(),
			Details: map[string]any{"site": site, "url": address, "note": "the web page the browser shows"}})
	}
	return out
}

// browserAddressField reads the address bar's field from a browser window's
// pixels when its text says nothing (a new tab's empty omnibox): the wide
// rounded field that sits in the toolbar row under the tabs. It is drawn as
// an outline (Chromium: a border around a field of the toolbar's own colour)
// or as a filled band of its own colour (Firefox), so the field's top and
// bottom edges show as long horizontal changes across the toolbar row. The
// rows of long horizontal changes are grouped by where they span; the widest
// group as tall as a field, above the page, is the address bar.
func browserAddressField(px *Pixels, wr Rect, top int) Rect {
	x0, x1 := wr.X0+2, wr.X1-2
	if x1-x0 < 200 {
		return Rect{}
	}
	y0 := max(wr.Y0+2, top+2)
	y1 := min(wr.Y1, y0+96)
	if y1-y0 < 20 {
		return Rect{}
	}
	minW := (x1 - x0) * 30 / 100
	type edgeRow struct{ y, x0, x1 int }
	var rows []edgeRow
	for y := y0; y < y1; y++ {
		best0, best1, start := -1, -1, -1
		for x := x0; x <= x1; x++ {
			changed := x < x1 && dist(px.At(x, y), px.At(x, y-1)) > 12
			if changed {
				if start < 0 {
					start = x
				}
				continue
			}
			if start >= 0 {
				if x-start > best1-best0 {
					best0, best1 = start, x
				}
				start = -1
			}
		}
		if best0 < 0 || best1-best0 < minW {
			continue
		}
		// A change across the whole window is a band boundary (the tab
		// strip ending, the page starting), not a field.
		if best0 <= x0 && best1 >= x1-1 {
			continue
		}
		rows = append(rows, edgeRow{y, best0, best1})
	}
	if len(rows) == 0 {
		return Rect{}
	}
	tol := max(12, (x1-x0)/40)
	type group struct{ x0, x1, y0, y1 int }
	var groups []group
	for _, r := range rows {
		placed := false
		for i := range groups {
			g := &groups[i]
			if abs64(r.x0-g.x0) <= tol && abs64(r.x1-g.x1) <= tol {
				g.x0, g.x1 = min(g.x0, r.x0), max(g.x1, r.x1)
				g.y0, g.y1 = min(g.y0, r.y), max(g.y1, r.y)
				placed = true
				break
			}
		}
		if !placed {
			groups = append(groups, group{r.x0, r.x1, r.y, r.y})
		}
	}
	var best Rect
	for _, g := range groups {
		h := g.y1 - g.y0 + 1
		if h < 16 || h > 70 {
			continue
		}
		if g.x1-g.x0 < minW {
			continue
		}
		if best.Empty() || g.x1-g.x0 > best.W() {
			best = Rect{X0: g.x0, Y0: g.y0, X1: g.x1, Y1: g.y1 + 1}.Intersection(wr)
		}
	}
	return best
}

// hostInReading finds a web address (a domain) in a text read from a window:
// "kernel.org" in "()) kemeI.org", "https://example.com/a" in its reading.
// "" when the text names no address.
func hostInReading(text string) string {
	for _, tok := range strings.Fields(strings.ToLower(text)) {
		tok = strings.Trim(tok, "()[]{}<>\"'.,;:!?|/\\")
		if i := strings.Index(tok, "://"); i >= 0 {
			tok = tok[i+3:]
		}
		if i := strings.IndexAny(tok, "/?#"); i >= 0 {
			tok = tok[:i]
		}
		// A misread glyph next to the address ("v,ikipedia.org") leaves
		// punctuation inside the token: the host's own characters are kept.
		tok = strings.Map(func(r rune) rune {
			if r >= 'a' && r <= 'z' || r >= '0' && r <= '9' || r == '.' || r == '-' || r == '_' {
				return r
			}
			return -1
		}, tok)
		if host, ok := hostLike(tok); ok {
			return host
		}
	}
	return ""
}

// hostLike reports whether a token is a domain name ("kernel.org", "www.example.co.uk").
func hostLike(tok string) (string, bool) {
	if len(tok) < 4 || !strings.Contains(tok, ".") {
		return "", false
	}
	parts := strings.Split(tok, ".")
	if len(parts) < 2 {
		return "", false
	}
	for _, p := range parts {
		if p == "" {
			return "", false
		}
		for _, r := range p {
			if !(r >= 'a' && r <= 'z' || r >= '0' && r <= '9' || r == '-' || r == '_') {
				return "", false
			}
		}
	}
	tld := parts[len(parts)-1]
	if len(tld) < 2 || len(tld) > 8 || domainFileExt[tld] {
		return "", false
	}
	for _, r := range tld {
		if r < 'a' || r > 'z' {
			return "", false
		}
	}
	return tok, true
}

// readAddressBarText reads the text of a candidate address-bar label. The
// label a text prober gives for an address field spans the whole field (the
// field's own tone is a band), most of it empty: the widest ink run of the
// label is the text, and it is read on its own. A small address (the browser
// chrome's ~11 px URL text) is read at double size: at 11 px the letter model
// loses letters ("fmebsd.om" for "freebsd.org"); at 22 px it reads them. The
// text of a label that is not an address field (a tab label, a placeholder)
// is read the same way and falls back to the plain read.
func readAddressBarText(obs *Observation, px *Pixels, r Rect, vocab map[string]bool) string {
	r = r.Clamp(obs.W, obs.H)
	if r.W() < 8 || r.H() < 5 {
		return ""
	}
	bg := lineBackground(px, r)
	ink := inkRun(px, r, bg)
	if ink.W() < 8 || ink.H() < 4 {
		ink = r
	}
	if ink.H() <= 16 {
		if sub := scaledObservation(obs, ink.Pad(3), 2); sub != nil {
			sp := &Pixels{obs: sub}
			if t := strings.TrimSpace(readLine(sp, Rect{0, 0, sub.W, sub.H}, vocab).Text); t != "" {
				return t
			}
		}
	}
	if t := strings.TrimSpace(readLine(px, ink.Pad(2), vocab).Text); t != "" {
		return t
	}
	return strings.TrimSpace(readLine(px, r.Pad(2), vocab).Text)
}

// textSpan is a word (or run of text) read off the screen with its box.
type textSpan struct {
	Rect Rect
	Text string
}

// readInkSpans reads the text of a label rectangle into words with their
// boxes: the label is trimmed to its widest ink run (a field's label spans the
// field, the text is a small part of it) and a small text is read at double
// size, where the letter model reads the letters it loses at 11 px.
func readInkSpans(obs *Observation, px *Pixels, r Rect, vocab map[string]bool) []textSpan {
	r = r.Clamp(obs.W, obs.H)
	if r.W() < 8 || r.H() < 5 {
		return nil
	}
	bg := lineBackground(px, r)
	ink := inkRun(px, r, bg)
	if ink.W() < 8 || ink.H() < 4 {
		ink = r
	}
	if ink.H() <= 16 {
		src := ink.Pad(3).Clamp(obs.W, obs.H)
		if sub := scaledObservation(obs, src, 2); sub != nil {
			sp := &Pixels{obs: sub}
			rd := readLine(sp, Rect{0, 0, sub.W, sub.H}, vocab)
			if spans := spansOfReading(rd, 2, src.X0, src.Y0); len(spans) > 0 {
				return spans
			}
		}
	}
	rd := readLine(px, ink.Pad(2), vocab)
	return spansOfReading(rd, 1, 0, 0)
}

// spansOfReading turns a reading's words into screen rectangles.
func spansOfReading(rd reading, scale, offX, offY int) []textSpan {
	var out []textSpan
	for _, w := range rd.Words {
		var sb strings.Builder
		for _, it := range w {
			sb.WriteRune(it.s.best)
		}
		r := wordRect(w)
		if r.Area() == 0 {
			continue
		}
		txt := strings.TrimSpace(sb.String())
		if txt == "" {
			continue
		}
		if scale > 1 {
			r = Rect{X0: offX + r.X0/scale, Y0: offY + r.Y0/scale, X1: offX + (r.X1+scale-1)/scale, Y1: offY + (r.Y1+scale-1)/scale}
		} else {
			r = Rect{X0: r.X0 + offX, Y0: r.Y0 + offY, X1: r.X1 + offX, Y1: r.Y1 + offY}
		}
		out = append(out, textSpan{Rect: r, Text: txt})
	}
	return out
}

// inkRun is the widest horizontal run of ink columns inside r (gaps up to
// half the box height bridged), tightened to the ink rows: where the text of
// a label that spans a whole field actually is.
func inkRun(px *Pixels, r Rect, bg rgb) Rect {
	r = r.Clamp(px.obs.W, px.obs.H)
	if r.W() <= 0 || r.H() <= 0 {
		return Rect{}
	}
	colInk := make([]bool, r.W())
	for x := r.X0; x < r.X1; x++ {
		for y := r.Y0; y < r.Y1; y++ {
			if dist(px.At(x, y), bg) > 24 {
				colInk[x-r.X0] = true
				break
			}
		}
	}
	gapMax := max(6, r.H()/2)

	best := Rect{}
	bestW := 0
	start, last := -1, -1
	closeRun := func() {
		if start >= 0 && last-start+1 > bestW {
			bestW = last - start + 1
			best = Rect{X0: r.X0 + start, Y0: r.Y0, X1: r.X0 + last + 1, Y1: r.Y1}
		}
		start, last = -1, -1
	}
	for i, c := range colInk {
		if c {
			if start < 0 {
				start = i
			}
			last = i
			continue
		}
		if start >= 0 && i-last > gapMax {
			closeRun()
		}
	}
	closeRun()
	if best.Empty() {
		return Rect{}
	}
	// Tighten the rows to the ink inside the chosen columns.
	y0, y1 := best.Y1, best.Y0
	for y := r.Y0; y < r.Y1; y++ {
		for x := best.X0; x < best.X1; x++ {
			if dist(px.At(x, y), bg) > 24 {
				if y < y0 {
					y0 = y
				}
				if y > y1 {
					y1 = y
				}
				break
			}
		}
	}
	if y1 < y0 {
		return best
	}
	return Rect{X0: best.X0, Y0: y0, X1: best.X1, Y1: y1 + 1}
}

// scaledObservation returns a view of the part r of obs scaled by sc (nearest
// neighbour: the glyph shapes stay crisp): a small text read at double size.
func scaledObservation(obs *Observation, r Rect, sc int) *Observation {
	if obs == nil || obs.Img == nil || sc < 2 {
		return nil
	}
	r = r.Clamp(obs.W, obs.H)
	if r.W() < 4 || r.H() < 4 {
		return nil
	}
	src := image.Rect(r.X0, r.Y0, r.X1, r.Y1)
	if !src.In(obs.Img.Bounds()) {
		return nil
	}
	dst := image.NewRGBA(image.Rect(0, 0, r.W()*sc, r.H()*sc))
	xdraw.NearestNeighbor.Scale(dst, dst.Bounds(), obs.Img, src, xdraw.Src, nil)
	return NewObservation(0, dst, nil)
}

// addressField grows an address bar's text to the field around it: the uniform
// field colour around the text line, bounded by the toolbar the field sits in.
func addressField(px *Pixels, label, wr Rect) Rect {
	bg := lineBackground(px, label)
	same := func(x, y int) bool {
		if x < wr.X0 || x >= wr.X1 || y < wr.Y0 || y >= wr.Y1 {
			return false
		}
		return dist(px.At(x, y), bg) <= 12
	}
	// A row just above the text is empty field: the field's ends are read
	// there (the text's own rows have ink in the way).
	y := label.Y0 - 3
	if y < wr.Y0 {
		y = (label.Y0 + label.Y1) / 2
	}
	lx0, lx1 := label.X0, label.X1
	for i := 0; i < 1200 && lx0 > wr.X0 && same(lx0-1, y); i++ {
		lx0--
	}
	for i := 0; i < 1600 && lx1 < wr.X1 && same(lx1, y); i++ {
		lx1++
	}
	// Vertically: a column clear of the text, just right of it.
	x := label.X1 + 24
	if x >= lx1 {
		x = (label.X1 + lx1) / 2
	}
	if x <= lx0 || x >= lx1 {
		return Rect{}
	}
	ty0, ty1 := label.Y0, label.Y1
	for i := 0; i < 80 && ty0 > wr.Y0 && same(x, ty0-1); i++ {
		ty0--
	}
	for i := 0; i < 80 && ty1 < wr.Y1 && same(x, ty1); i++ {
		ty1++
	}
	field := Rect{X0: lx0, Y0: ty0, X1: lx1, Y1: ty1}
	if field.W() < label.W()*2 || field.H() < 16 || field.H() > 90 {
		return Rect{}
	}
	return field
}

// pageTextProber reads the text lines of the page a browser shows and finds
// the links on them: words whose ink is coloured like a link (a saturated
// blue), or that name a file to download. The page's rows are read together so
// a link carries the text of its whole row ("stable: 7.3.11 … [tarball] …"):
// what a request names ("the stable kernel") picks its row, and the link on
// that row is the thing acted on.
type pageTextProber struct{}

func (pageTextProber) ID() string   { return "pixel.page-text" }
func (pageTextProber) Kind() string { return "pixel" }
func (pageTextProber) Desc() string {
	return "Reads the text of the page a browser shows — on the page's paper and on its coloured bars — and finds its links and buttons: the words that open or download something."
}
func (pageTextProber) Needs() []string { return []string{"web.page"} }

func (p pageTextProber) Probe(ctx context.Context, obs *Observation, px *Pixels, scope Scope) ([]*Evidence, error) {
	s := scope.Space
	if s == nil || ctx.Err() != nil {
		return nil, nil
	}
	page := scope.Rect.Clamp(obs.W, obs.H)
	if page.W() < 120 || page.H() < 60 {
		return nil, nil
	}
	// The page's text lines: bands of ink across the page area (the page's
	// own background, not the window's — a maximised browser window is mostly
	// page, and the tab bar's colour would hide the lines).
	bg := regionColor(px, page)
	// The page's coloured bars (a navigation bar, a header, a footer) are
	// backgrounds of their own: their text is read against the bar's fill
	// below, never as part of the page's bands (to the paper the whole bar
	// is ink, and its gaps read as letters).
	bars := colorBars(px, page, bg)
	inBar := func(b Rect) bool {
		for _, bar := range bars {
			if is := b.Intersection(bar); is.Area()*2 >= b.Area() {
				return true
			}
		}
		return false
	}
	bands := textBands(px, page, bg)
	if len(bands) == 0 {
		bands = nil
	}
	vocab := s.words()
	tp := textProber{}
	var out []*Evidence
	// The bars first: a navigation bar's items are what a request about the
	// page names, and the page's own rows are many and slow to read.
	for i, bar := range bars {
		if ctx.Err() != nil {
			return out, ctx.Err()
		}
		if i >= 3 {
			break // the top bars are what is looked at; a page can have many coloured sections
		}
		p.probeBar(ctx, obs, px, page, bar, bg, vocab, &out)
	}
	// The page's rows are read from the top down within a budget: a long
	// text page has hundreds of labels, and a request about the page names
	// what is near the top far more often than what is far down it.
	deadline := time.Now().Add(pageTextBudget)
	read := 0
	textBlocks := 0
	for _, band := range bands {
		if ctx.Err() != nil {
			return out, ctx.Err()
		}
		if band.H() < 6 || inBar(band) {
			continue
		}
		if time.Now().After(deadline) {
			break
		}
		if read >= 24 {
			break // the page is long: the top rows are what is looked at
		}
		read++
		labels := tp.probeBand(px, band, bg)
		var rowTexts []string
		type wordBox struct {
			rect Rect
			text string
		}
		var wordBoxes []wordBox
		for _, l := range labels {
			rd := readLine(px, l.Rect, vocab)
			txt := strings.TrimSpace(rd.Text)
			if txt == "" {
				continue
			}
			rowTexts = append(rowTexts, txt)
			for _, w := range rd.Words {
				r := wordRect(w)
				if r.Area() == 0 {
					continue
				}
				var sb strings.Builder
				for _, it := range w {
					sb.WriteRune(it.s.best)
				}
				wordBoxes = append(wordBoxes, wordBox{rect: r, text: sb.String()})
			}
		}
		if len(rowTexts) == 0 {
			continue
		}
		rowText := strings.Join(rowTexts, " ")
		// The row as a block of page text: where it is and what it says (the
		// top rows of the page are what is looked at: a page has hundreds).
		if rowRect := rowTextRect(band, labels); rowRect.Area() > 0 && textBlocks < 8 {
			textBlocks++
			out = append(out, &Evidence{ConceptID: "web.page.text-block", ProberID: p.ID(), Conf: 0.62, Rect: rowRect, At: time.Now(),
				Details: map[string]any{"text": rowText, "line": rowText, "words": len(wordBoxes),
					"contentRect": rectDetails(rowRect), "note": "a row of text on the page"}})
		}
		for _, wb := range wordBoxes {
			word := strings.Trim(wb.text, "()[]{}<>.,;:!?'\"")
			if len([]rune(word)) < 3 {
				continue
			}
			// A word written on a filled box of its own colour is a button of
			// the page: the box is what is clicked, and its label names it.
			if box, fill, ok := buttonAround(px, wb.rect, bg, page); ok {
				cc := nearestColorFamily(fill)
				label := readButtonLabel(px, box, fill, vocab)
				if label == "" {
					label = word
				}
				out = append(out, &Evidence{ConceptID: "web.page.button", ProberID: p.ID(), Conf: 0.84, Rect: box, At: time.Now(),
					Details: map[string]any{"text": label, "word": label, "line": rowText, "row": rowText,
						"color": cc, "fill": []int{int(fill.R), int(fill.G), int(fill.B)},
						"contentRect": rectDetails(box), "note": "a button on the page (a filled box with a label)"}})
				continue
			}
			if !linkColoured(px, wb.rect, bg) {
				continue
			}
			rect := wb.rect.Pad(3).Clamp(obs.W, obs.H)
			// A link that names a file (an archive: "tarball", "tar.xz", "zip")
			// is a download link: it is the more credible candidate to act on.
			isfile := wordNamesFile(s.graph, word)
			conf := 0.82
			if isfile {
				conf = 0.87
			}
			out = append(out, &Evidence{ConceptID: "web.page.link", ProberID: p.ID(), Conf: conf, Rect: rect, At: time.Now(),
				Details: map[string]any{"text": wb.text, "word": word, "line": rowText, "row": rowText,
					"file": isfile, "contentRect": rectDetails(wb.rect),
					"note": "a link on the page (a word coloured like a link)"}})
		}
	}
	return out, nil
}

// pageTextBudget is how long the page's own rows are read for on one frame;
// the coloured bars are read before it starts.
const pageTextBudget = 20 * time.Second

// rowTextRect is the box of a page's text row: the union of its labels.
func rowTextRect(band Rect, labels []*Evidence) Rect {
	r := Rect{}
	for _, l := range labels {
		if l == nil || l.Rect.Empty() {
			continue
		}
		r = unionRect(r, l.Rect)
	}
	if r.Empty() {
		return Rect{}
	}
	return r.Pad(2)
}

// buttonAround reports whether a word sits inside a filled box of its own
// colour — a button on a page: a filled rectangle (a shade that is not the
// page's paper) with the word written on it. It returns the box and its fill
// colour.
func buttonAround(px *Pixels, word Rect, bg rgb, page Rect) (Rect, rgb, bool) {
	word = word.Clamp(px.obs.W, px.obs.H)
	if word.W() < 6 || word.H() < 5 {
		return Rect{}, rgb{}, false
	}
	wmx, _ := word.Center()
	midY := word.Y0 + word.H()/2
	probes := [][2]int{
		{wmx, word.Y0 - 3}, {wmx, word.Y1 + 2},
		{word.X0 - 3, midY}, {word.X1 + 2, midY},
		{wmx, word.Y0 - 5}, {wmx, word.Y1 + 4},
		{word.X0 - 5, midY}, {word.X1 + 4, midY},
	}
	fill, found, fx, fy := rgb{}, false, 0, 0
	for _, q := range probes {
		if !page.ContainsPoint(q[0], q[1]) {
			continue
		}
		c := px.At(q[0], q[1])
		if dist(c, bg) > 30 {
			fill, found, fx, fy = c, true, q[0], q[1]
			break
		}
	}
	if !found {
		return Rect{}, rgb{}, false
	}
	same := func(c rgb) bool { return dist(c, fill) <= 26 }
	box := growFilledBox(px, page, fx, fy, same)
	if box.W() < word.W()+6 || box.H() < word.H()+4 {
		return Rect{}, rgb{}, false
	}
	if box.W() > 520 || box.H() > 120 {
		return Rect{}, rgb{}, false
	}
	if !box.ContainsRect(word) {
		return Rect{}, rgb{}, false
	}
	// The box is filled, not an outline: the fill covers a real share of it
	// (the label's ink is the rest).
	if fillShare(px, box, same) < 0.35 {
		return Rect{}, rgb{}, false
	}
	// Its corners are the fill colour too (a rounded or square filled box).
	for _, q := range [][2]int{{box.X0 + 1, box.Y0 + 1}, {box.X1 - 2, box.Y0 + 1}, {box.X0 + 1, box.Y1 - 2}, {box.X1 - 2, box.Y1 - 2}} {
		if !same(px.At(q[0], q[1])) {
			return Rect{}, rgb{}, false
		}
	}
	return box, fill, true
}

// readButtonLabel reads the label written inside a button: the label's ink
// on the button's own fill (a filled box is a background of its own — read
// against the page's paper the whole box is ink). The inner part of the box
// (clear of its border) is taken, the label's ink found against the fill, and
// that box read as a line.
func readButtonLabel(px *Pixels, box Rect, fill rgb, vocab map[string]bool) string {
	tbox := buttonInkBox(px, box, fill)
	if tbox.Empty() {
		return ""
	}
	rd := readLine(px, tbox.Pad(3), vocab)
	return strings.TrimSpace(rd.Text)
}

// buttonInkBox is the box of a button's label: the extent of the pixels
// inside the button (clear of its border) that differ from its fill.
func buttonInkBox(px *Pixels, box Rect, fill rgb) Rect {
	inner := box.Pad(-5)
	if inner.W() < 8 || inner.H() < 5 {
		inner = box.Pad(-2)
	}
	if inner.W() < 4 || inner.H() < 4 {
		return Rect{}
	}
	x0, y0, x1, y1 := inner.X1, inner.Y1, inner.X0, inner.Y0
	n := 0
	for y := inner.Y0; y < inner.Y1; y++ {
		for x := inner.X0; x < inner.X1; x++ {
			if dist(px.At(x, y), fill) > 45 {
				n++
				if x < x0 {
					x0 = x
				}
				if x > x1 {
					x1 = x
				}
				if y < y0 {
					y0 = y
				}
				if y > y1 {
					y1 = y
				}
			}
		}
	}
	if n < 4 {
		return Rect{}
	}
	return Rect{X0: x0, Y0: y0, X1: x1 + 1, Y1: y1 + 1}
}

// growFilledBox grows the filled box of one colour around a point inside it:
// the run of that colour on its row, then its height at a column inside the
// run, then the run again at the top row (clear of the label's ink) and the
// height at its edge.
func growFilledBox(px *Pixels, area Rect, x, y int, same func(rgb) bool) Rect {
	const maxW, maxH = 520, 140
	lx, rx := x, x
	for lx-1 >= area.X0 && x-lx < maxW && same(px.At(lx-1, y)) {
		lx--
	}
	for rx+1 < area.X1 && rx-x < maxW && same(px.At(rx+1, y)) {
		rx++
	}
	cx := min(lx+2, rx)
	ty, by := y, y
	for ty-1 >= area.Y0 && y-ty < maxH && same(px.At(cx, ty-1)) {
		ty--
	}
	for by+1 < area.Y1 && by-y < maxH && same(px.At(cx, by+1)) {
		by++
	}
	ry := min(ty+1, by)
	lx2, rx2 := cx, cx
	for lx2-1 >= area.X0 && cx-lx2 < maxW && same(px.At(lx2-1, ry)) {
		lx2--
	}
	for rx2+1 < area.X1 && rx2-cx < maxW && same(px.At(rx2+1, ry)) {
		rx2++
	}
	cx2 := min(lx2+2, rx2)
	ty2, by2 := ry, ry
	for ty2-1 >= area.Y0 && ry-ty2 < maxH && same(px.At(cx2, ty2-1)) {
		ty2--
	}
	for by2+1 < area.Y1 && by2-ry < maxH && same(px.At(cx2, by2+1)) {
		by2++
	}
	return Rect{X0: lx2, Y0: ty2, X1: rx2 + 1, Y1: by2 + 1}
}

// fillShare is the share of a grid of samples inside r that have the fill
// colour.
func fillShare(px *Pixels, r Rect, same func(rgb) bool) float64 {
	if r.W() <= 0 || r.H() <= 0 {
		return 0
	}
	n, hit := 0, 0
	for j := 0; j < 4; j++ {
		y := r.Y0 + (2*j+1)*r.H()/8
		for i := 0; i < 8; i++ {
			x := r.X0 + (2*i+1)*r.W()/16
			n++
			if same(px.At(x, y)) {
				hit++
			}
		}
	}
	if n == 0 {
		return 0
	}
	return float64(hit) / float64(n)
}

// wordRect is the box of one word of a reading (all its glyphs).
func wordRect(w []glyphItem) Rect {
	r := Rect{}
	for _, it := range w {
		r = unionRect(r, it.g.Rect)
	}
	return r
}

func unionRect(a, b Rect) Rect {
	if a.Empty() {
		return b
	}
	if b.Empty() {
		return a
	}
	return Rect{X0: min(a.X0, b.X0), Y0: min(a.Y0, b.Y0), X1: max(a.X1, b.X1), Y1: max(a.Y1, b.Y1)}
}

// linkColoured reports whether a word's ink is coloured like a link: the ink
// pixels read bluer than they read red (a link is drawn in the link colour,
// body text in the text colour).
func linkColoured(px *Pixels, r Rect, bg rgb) bool {
	r = r.Clamp(px.obs.W, px.obs.H)
	if r.Area() == 0 {
		return false
	}
	rs, gs, bs, n := 0, 0, 0, 0
	for y := r.Y0; y < r.Y1; y++ {
		for x := r.X0; x < r.X1; x++ {
			c := px.At(x, y)
			if dist(c, bg) <= 60 {
				continue
			}
			rs += int(c.R)
			gs += int(c.G)
			bs += int(c.B)
			n++
		}
	}
	if n < 6 {
		return false
	}
	rAvg, gAvg, bAvg := rs/n, gs/n, bs/n
	// A link is drawn in the link colour: blue when not yet visited, violet
	// once visited — its ink is coloured, blue over green, never grey.
	if bAvg < gAvg+10 {
		return false
	}
	if bAvg >= rAvg+14 {
		return true // blue link
	}
	return rAvg >= gAvg+12 && bAvg >= rAvg-12 // visited (violet) link
}

// wordNamesFile reports whether a word names a file or an archive ("tarball",
// "tar.xz", "zip"): a word of the graph's file concepts.
func wordNamesFile(g *Graph, word string) bool {
	if g == nil {
		return false
	}
	w := strings.ToLower(strings.Trim(word, "()[]{}<>.,;:!?'\""))
	if len(w) < 3 {
		return false
	}
	for _, c := range g.Concepts() {
		if !g.IsA(c.ID, "file") {
			continue
		}
		for _, a := range append([]string{c.Name}, c.Aliases...) {
			al := strings.ToLower(strings.TrimSpace(a))
			if len(al) < 3 || strings.ContainsAny(al, " ") {
				continue
			}
			if w == al || strings.HasPrefix(w, al) || strings.HasPrefix(al, w) {
				return true
			}
		}
	}
	return false
}

// ---- Acting on the page: the link the request names ----------------------------

// browserNewTabWanted reports whether the request asks for the page to be
// opened in a new tab of the browser ("open example.com in a new tab", "in
// another tab"): the way focuses the address bar with Ctrl+L, and a new tab
// is opened first with Ctrl+T.
func browserNewTabWanted(text string) bool {
	tokens := Tokenize(strings.ToLower(text))
	newTab, tab := false, false
	for _, t := range tokens {
		switch t {
		case "new", "another", "fresh", "second":
			newTab = true
		case "tab", "tabs":
			tab = true
		}
	}
	return newTab && tab
}

// planKeySequence reads a way's "keys" parameter: key combinations pressed in
// order before the text is typed (Ctrl+T opens a new tab, Ctrl+L focuses the
// address bar).
func planKeySequence(params map[string]any) []string {
	switch v := params["keys"].(type) {
	case []string:
		return v
	case []any:
		var out []string
		for _, x := range v {
			if s, ok := x.(string); ok && strings.TrimSpace(s) != "" {
				out = append(out, s)
			}
		}
		return out
	}
	return nil
}

// selectorWords are the request's words that pick the thing acted on: all of
// them but the action's own and the site's name (the site is the page shown,
// not what on it is picked).
func (r *Runner) selectorWords() []string {
	if r.ep.Target != nil {
		if sel, _ := r.ep.Target.Params["select"].(string); sel != "" {
			return strings.Fields(sel)
		}
	}
	return nil
}

// instanceTextMatch counts the selector words the instance's own text — the
// word it reads and the line of the page it lies on — contains; a link that
// names a file is a download link. The words are compared as the letter
// reader may have read them ("DocumentatI-on" is "documentation").
func (r *Runner) instanceTextMatch(inst *Instance) int {
	if inst == nil || inst.Anchor == nil {
		return 0
	}
	sel := r.selectorWords()
	if len(sel) == 0 {
		return 0
	}
	hay := readerNorm(inst.Anchor.DetailString("line") + " " + inst.Anchor.DetailString("text") + " " + inst.Anchor.DetailString("word"))
	if hay == "" {
		return 0
	}
	n := 0
	for _, w := range sel {
		w = readerNorm(w)
		if len(w) >= 3 && wordReadAs(w, hay) {
			n++
		}
	}
	if n > 0 && inst.Anchor.DetailBool("file") {
		n++
	}
	return n
}

// readerNorm reads a word the way the letter reader may have written it:
// lower case, its marks turned to spaces ("DocumentatI-on" is two words to
// compare), and its classic misreads folded (l / I / 1 read as i, rn as m),
// so a request's word and a page's reading can be compared.
func readerNorm(s string) string {
	var b strings.Builder
	for _, r := range strings.ToLower(s) {
		if isASCIILetter(r) || isASCIIDigit(r) {
			b.WriteRune(r)
		} else {
			b.WriteRune(' ')
		}
	}
	s = strings.ReplaceAll(b.String(), "rn", "m")
	return strings.Join(strings.Fields(strings.NewReplacer("l", "i", "1", "i").Replace(s)), " ")
}

// wordReadAs reports whether a request's word (normalized) is among a page
// reading's words: the same word, or one the letter reader got a letter or
// two wrong ("abbut" for "about", "kemel" for "kernel"), or a prefix of a
// longer one.
func wordReadAs(w, hay string) bool {
	if w == "" || hay == "" {
		return false
	}
	if strings.Contains(hay, w) {
		return true
	}
	for _, h := range strings.Fields(hay) {
		if len(w) >= 5 && abs64(len(h)-len(w)) <= 2 && editDistance(h, w) <= min(2, len(w)/4) {
			return true
		}
		if len(w) >= 4 && h != "" && (strings.HasPrefix(h, w) || strings.HasPrefix(w, h)) {
			return true
		}
	}
	return false
}

// ---- A downloaded file -----------------------------------------------------------

// downloadsDir is the desktop user's download folder (~/Downloads, or the XDG
// download folder xfce records in user-dirs.dirs).
func downloadsDir() string {
	home, err := os.UserHomeDir()
	if err != nil || home == "" {
		return ""
	}
	if b, err := os.ReadFile(filepath.Join(home, ".config", "user-dirs.dirs")); err == nil {
		for _, line := range strings.Split(string(b), "\n") {
			line = strings.TrimSpace(line)
			if strings.HasPrefix(line, "XDG_DOWNLOAD_DIR=") {
				v := strings.Trim(strings.TrimPrefix(line, "XDG_DOWNLOAD_DIR="), `"`)
				v = strings.ReplaceAll(v, "$HOME", home)
				if st, err := os.Stat(v); err == nil && st.IsDir() {
					return v
				}
			}
		}
	}
	d := filepath.Join(home, "Downloads")
	if st, err := os.Stat(d); err == nil && st.IsDir() {
		return d
	}
	return ""
}

var downloadWatch struct {
	mu    sync.Mutex
	size  map[string]int64
	since map[string]time.Time
}

// newDownloadSince reports a file in the downloads folder that appeared after
// t and whose size has stopped growing: the browser writes a download as it
// comes, so a size that holds for a moment is a finished file.
func newDownloadSince(t time.Time) (string, bool) {
	dir := downloadsDir()
	if dir == "" {
		return "", false
	}
	entries, err := os.ReadDir(dir)
	if err != nil {
		return "", false
	}
	downloadWatch.mu.Lock()
	defer downloadWatch.mu.Unlock()
	if downloadWatch.size == nil {
		downloadWatch.size, downloadWatch.since = map[string]int64{}, map[string]time.Time{}
	}
	for _, e := range entries {
		if e.IsDir() || strings.HasPrefix(e.Name(), ".") {
			continue
		}
		p := filepath.Join(dir, e.Name())
		st, err := os.Stat(p)
		if err != nil || st.Size() == 0 {
			continue
		}
		// A file that was already here before the click is not this download.
		if st.ModTime().Before(t.Add(-2 * time.Second)) {
			continue
		}
		if !downloadWatch.since[p].IsZero() && downloadWatch.size[p] == st.Size() {
			if time.Since(downloadWatch.since[p]) >= 1500*time.Millisecond {
				return p, true
			}
			continue
		}
		downloadWatch.size[p] = st.Size()
		downloadWatch.since[p] = time.Now()
	}
	return "", false
}

// sameSite reports whether two site names are the same site, allowing for
// the letter reader's misreads of the address bar ("kernel.org" read as
// "kerneI.org").
// siteShownMatches reports whether the site read off the browser's address
// bar is the site that was asked for: the same host (a leading "www." is
// ignored), tolerating the letter reader's confusions ("exampIe.com").
func siteShownMatches(shown, want string) bool {
	host := func(s string) string {
		s = strings.ToLower(strings.TrimSpace(s))
		if i := strings.Index(s, "://"); i >= 0 {
			s = s[i+3:]
		}
		if i := strings.IndexAny(s, "/?#"); i >= 0 {
			s = s[:i]
		}
		s = strings.TrimPrefix(s, "www.")
		s = strings.ReplaceAll(s, "rn", "m")
		s = strings.NewReplacer("l", "i", "1", "i").Replace(s)
		return strings.Trim(s, ".")
	}
	a, b := host(shown), host(want)
	if a == "" || b == "" {
		return false
	}
	if a == b {
		return true
	}
	// A misread host is still the same site: one wrong or missing letter on
	// a short name ("vikipedia.org", "exampIe.com"), two on a long one where
	// the reader drops a letter too ("fmebsd.org" for "freebsd.org"). Another
	// site is never matched: "example.org" is 3 letters from "example.com".
	maxD := 1
	if len(a) >= 6 && len(b) >= 6 {
		maxD = 2
	}
	if abs64(len(a)-len(b)) <= maxD && editDistance(a, b) <= maxD {
		return true
	}
	// The last label of an address is its shortest and least legible part
	// ("org" read "ofg" in a small address bar): one wrong letter there is
	// forgiven when what the reader made of it is no TLD anyone uses and the
	// rest of the host is the wanted one.
	ai, bi := strings.LastIndexByte(a, '.'), strings.LastIndexByte(b, '.')
	if ai > 0 && bi > 0 && knownTLD(b[bi+1:]) && !knownTLD(a[ai+1:]) &&
		abs64(ai-bi) <= maxD && editDistance(a[:ai], b[:bi]) <= maxD && editDistance(a[ai+1:], b[bi+1:]) == 1 {
		return true
	}
	return false
}

// knownTLDs are the top-level domains a person names a site by; a host whose
// last label is none of them was misread by the letter reader.
var knownTLDs = map[string]bool{}

func init() {
	for _, t := range strings.Fields("com org net edu gov int mil io dev app co info biz me tv cc ws ai cloud xyz pro eu uk de fr jp au ca nl es it se no fi ch at be dk pl cz hu ru br in cn kr tw hk sg nz mx ar cl za us") {
		knownTLDs[t] = true
	}
}

func knownTLD(label string) bool { return knownTLDs[label] }

// editDistance is the Levenshtein distance between two short strings.
func editDistance(a, b string) int {
	ar, br := []rune(a), []rune(b)
	prev := make([]int, len(br)+1)
	cur := make([]int, len(br)+1)
	for j := range prev {
		prev[j] = j
	}
	for i := 1; i <= len(ar); i++ {
		cur[0] = i
		for j := 1; j <= len(br); j++ {
			cost := 1
			if ar[i-1] == br[j-1] {
				cost = 0
			}
			cur[j] = min(prev[j]+1, min(cur[j-1]+1, prev[j-1]+cost))
		}
		prev, cur = cur, prev
	}
	return prev[len(br)]
}

func sameSite(a, b string) bool {
	label := func(s string) string {
		s = strings.ToLower(strings.TrimSpace(s))
		if i := strings.IndexAny(s, "/?#"); i >= 0 {
			s = s[:i]
		}
		if parts := strings.Split(s, "."); len(parts) > 0 {
			return parts[0]
		}
		return s
	}
	return sameSiteName(label(a), label(b))
}

// browserPageArea is the page area of the browser window that shows an
// evidence at r: the window the evidence lies in, minus its chrome (the tabs
// and the toolbar at the top). When no window manager lists the window the
// rectangle itself is the page.
func browserPageArea(obs *Observation, r Rect) Rect {
	box := r
	cx, cy := r.Center()
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Minimized || w.OverrideRedirect || w.Width < 200 || w.Height < 120 {
			continue
		}
		if w.rect().ContainsPoint(cx, cy) {
			box = w.rect()
			break
		}
	}
	box = box.Clamp(obs.W, obs.H)
	if box.W() < 200 || box.H() < 120 {
		return box
	}
	chromeH := min(100, max(50, box.H()/6))
	return Rect{X0: box.X0, Y0: box.Y0 + chromeH, X1: box.X1, Y1: box.Y1}.Clamp(obs.W, obs.H)
}

// pageLoadedSince reports whether the page area changed since ref (the frame
// taken before the action): the browser shows a new, loaded page rather than
// the one that was there.
func pageLoadedSince(obs, ref *Observation, page Rect) bool {
	if obs == nil || ref == nil || page.W() < 100 || page.H() < 60 {
		return false
	}
	if f := changedFraction(obs, ref, page, 3); f >= 0.008 {
		return true
	}
	before, after := textInk(ref, page), textInk(obs, page)
	return abs64(int(before*1000)-int(after*1000)) >= 10
}

// pageSettled reports whether the page area stopped changing between two
// looks: nothing is left to load (the loading indicator is gone).
func pageSettled(obs, prev *Observation, page Rect) bool {
	if obs == nil || prev == nil || page.W() < 100 || page.H() < 60 {
		return true
	}
	return changedFraction(obs, prev, page, 3) <= 0.002
}
