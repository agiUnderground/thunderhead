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
	// The window's own title bar (what a window manager draws above the
	// page): its header band. A browser under a window manager's title bar
	// (Firefox) has that band and the tab strip under it; one that draws its
	// own tabs at the top of the window (Chromium, with client-side
	// decorations) has its tab strip inside the band.
	var hdr []Rect
	for _, h := range headers {
		hr := h.Rect
		if hr.Y0 < wr.Y0-8 || hr.Y0 > wr.Y0+12 || hr.W() < wr.W()*3/4 || hr.H() > 46 || hr.Y1 <= wr.Y0 {
			continue
		}
		hdr = append(hdr, hr)
	}
	headerBottom := 0
	for _, hr := range hdr {
		headerBottom = max(headerBottom, hr.Y1)
	}
	inHeader := func(r Rect) bool {
		cx, cy := r.Center()
		for _, hr := range hdr {
			if hr.Pad(2).ContainsPoint(cx, cy) {
				return true
			}
		}
		return false
	}
	// The window's own icon at the left end of its title bar is a small
	// picture the text prober may read as a box: it is no tab label and no
	// left mate of the title.
	windowIcon := func(r Rect) bool {
		return inHeader(r) && r.X0 <= wr.X0+48 && r.W() <= 64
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
			if windowIcon(o) {
				continue // the title bar's own picture, not a tab beside the title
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
	if titleBottom == 0 && headerBottom > wr.Y0 {
		titleBottom = headerBottom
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
	// Under a window manager's title bar the topmost row of labels is the
	// title bar's own (its icon, the window title, the window's buttons): the
	// tab strip is the row below the header band. Only when every label of
	// that row lies in the header band and a lower row carries labels is the
	// lower row the strip (a browser that draws its own tabs at the top has
	// them inside the band and keeps its row).
	if best >= 0 && inHeader(clusters[best].items[0].Rect) {
		allIn := true
		for _, it := range clusters[best].items {
			if !inHeader(it.Rect) {
				allIn = false
				break
			}
		}
		// The band is a title bar when it holds a centered title (or nothing
		// but the window's buttons). A browser that draws its own tabs at the
		// very top of the window (Chromium) has them inside that band too: the
		// row of tab titles — the new-tab "+" among them, or several labels
		// spread from the left with no centered title — is the strip itself
		// and keeps its place, even when the toolbar under it carries several
		// labels of its own.
		stripInBand := false
		if allIn {
			bigs, titled, plus := 0, false, false
			for _, it := range clusters[best].items {
				r := it.Rect
				if r.W() <= 30 && r.H() <= 28 {
					if readText != nil && strings.Contains(readText(r), "+") {
						plus = true
					}
					continue
				}
				bigs++
				cx, _ := r.Center()
				if abs64(cx-centerX) <= wr.W()/5 && leftMates(r) == 0 {
					titled = true
				}
			}
			stripInBand = plus || (bigs >= 2 && !titled)
		}
		if allIn && !stripInBand {
			for i := best + 1; i < len(clusters); i++ {
				if len(clusters[i].items) >= 2 && !inHeader(clusters[i].items[0].Rect) {
					best = i
					break
				}
			}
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
		// A wider reading that is still only marks (a tab's close "x" with the
		// new-tab "+" or a tab's edge between them) is the strip's buttons,
		// not a tab: a tab has a title, and a title has letters.
		if txt := ""; readText != nil {
			if txt = readText(r); txt != "" && !hasLetters(txt) {
				marks = append(marks, l)
				continue
			}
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
			// A couple of pixels of slack: a line read whole may be a pixel
			// shorter than the label it swallowed ("Wikipedia, the free
			// encyclopedia" ending one row above "Example Domain").
			if a.Rect.Pad(2).ContainsRect(b.Rect) && b.Rect.Area()*2 <= a.Rect.Area() {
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
				// The better reading wins (a line merged from a close mark and
				// the next tab's title reads as marks); of equal readings the
				// wider box is the tab.
				if textQuality(b.DetailString("text")) > textQuality(bestTab.DetailString("text")) ||
					(textQuality(b.DetailString("text")) == textQuality(bestTab.DetailString("text")) && b.Rect.W() > bestTab.Rect.W()) {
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
	tabs = mergeCloseLabels(tabs, 18)
	// The new-tab "+" ends the strip: what lies to its right in the tab row
	// is the window's own controls (minimize, maximize, close), not a tab.
	if readText != nil {
		for _, l := range marks {
			// Only a small mark is the new-tab button: a wide letterless
			// reading (the strip's marks read as one line) merely contains a
			// "+" among its marks.
			if l.Rect.W() > 30 || l.Rect.H() > 28 {
				continue
			}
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
	labels := obs.Evidence("desktop.label")
	headers := obs.Evidence("desktop.window-header")
	titleBottom, tabLabels, _, newTabMark := browserChromeRows(labels, headers, wr, own, readText)
	if titleBottom-wr.Y0 >= 12 {
		// The text prober reads a band against one background colour and cuts
		// its labels at gaps of two line heights: a tinted (gradient) tab
		// strip with a lighter active tab on it defeats that, and a strip of
		// many narrow tabs (Firefox closes the gap between two tab titles to
		// well under two line heights) is read as one line — the strip's
		// labels are read on their own colours as well (chromeBandLabels) and
		// the strip is sorted again. The band is the strip's own row: the
		// rows the tab labels were found on, else the window's top band (a
		// browser that draws its tabs there, under no title bar of its own).
		sy0, sy1 := 0, 0
		for _, l := range tabLabels {
			if sy0 == 0 || l.Rect.Y0 < sy0 {
				sy0 = l.Rect.Y0
			}
			if l.Rect.Y1 > sy1 {
				sy1 = l.Rect.Y1
			}
		}
		if sy0 > 0 && sy1 > sy0 {
			sy0, sy1 = max(wr.Y0, sy0-4), min(wr.Y1, sy1+4)
		} else {
			sy0, sy1 = wr.Y0+3, titleBottom-1
		}
		for _, r := range chromeBandLabels(px, Rect{X0: wr.X0, Y0: sy0, X1: wr.X1, Y1: sy1}, wr.X0+36, wr.X1-110) {
			if r.H() > 15 {
				// Taller than a line of text: the tab's shaded top rows came
				// with it (a single wide tab at the window's left) and the
				// letter reader reads the edge as marks. Only the text rows
				// are kept: rows whose ink covers part of the width (glyphs),
				// not a solid edge row.
				if t := textRows(px, r); t.H() >= 8 && t.H() < r.H() {
					r = t
				}
			}
			txt := readText(r)
			if l := labelRead(labels, r); l != nil {
				// The text prober read this label already: its reading is kept
				// when it is the better one (a tab's title read against its
				// own fill is often cleaner than against the strip's tint —
				// the active tab's white face next to the previous tab's
				// close mark read as one garbled line).
				if textQuality(l.DetailString("text")) >= textQuality(txt) {
					continue
				}
				l.Rect = r
				l.Details["text"] = txt
				l.Details["contentRect"] = rectDetails(r)
				continue
			}
			labels = append(labels, &Evidence{ConceptID: "desktop.label", ProberID: "pixel.text", Conf: 0.7, Rect: r, At: time.Now(),
				Details: map[string]any{"text": txt, "contentRect": rectDetails(r), "note": "read against the strip's own colour"}})
		}
		titleBottom, tabLabels, _, newTabMark = browserChromeRows(labels, headers, wr, own, readText)
	}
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
	toolbarLabels := obs.Evidence("desktop.label")
	for _, l := range toolbarLabels {
		r := l.Rect
		if !mine(r) {
			continue
		}
		// The address bar's text is in the toolbar row, right under the tab
		// strip — not a heading further down the page. A label a few pixels
		// tall is not a line of text (the icon prober takes pieces of the
		// small address text for names under icons, and reading a sliver
		// yields a host-like garble "r.ql").
		if r.Y0 < tabBottom-6 || r.Y0 > tabBottom+55 || r.W() < 20 || r.H() < 8 {
			continue
		}
		if txt := readAddressBarText(obs, px, r, vocab); txt != "" {
			urlCands = append(urlCands, chromeText{rect: r, text: txt})
		}
	}
	if len(urlCands) == 0 && titleBottom-wr.Y0 >= 12 {
		// The same for the toolbar row: the address bar is a white field on
		// the toolbar, one block to the text prober; its text is read against
		// the field's own colour.
		for _, r := range chromeBandLabels(px, Rect{X0: wr.X0, Y0: titleBottom + 4, X1: wr.X1, Y1: min(wr.Y1, titleBottom+56)}, wr.X0+10, wr.X1-10) {
			if txt := readAddressBarText(obs, px, r, vocab); txt != "" {
				urlCands = append(urlCands, chromeText{rect: r, text: txt})
			}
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
	// No label in the toolbar gave an address (a focused address bar is a
	// filled pill of its own colour, and the text probers read the pill as
	// one band): the field is read directly from its own interior.
	if site == "" {
		if field := browserAddressField(px, wr, tabBottom); field.Area() > 0 {
			if txt := readAddressBarText(obs, px, field, vocab); txt != "" {
				rr := field
				if host := hostInReading(txt); host != "" {
					urlLabel, site, address = &rr, host, txt
				} else if urlLabel == nil || len([]rune(txt)) > len([]rune(address)) {
					urlLabel, address = &rr, txt
				}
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
			// The top and bottom edges of one field span the same columns;
			// when a bubble or a popup covers an end of one edge, the rows
			// still start at the same place and overlap most of the shorter
			// one.
			sameStart := abs64(r.x0-g.x0) <= tol
			sameEnd := abs64(r.x1-g.x1) <= tol
			overlap := min(g.x1, r.x1) - max(g.x0, r.x0)
			wider := max(g.x1-g.x0, r.x1-r.x0)
			if sameStart && (sameEnd || overlap > 0 && wider > 0 && overlap*10 >= wider*7) {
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
		if host, ok := hostInToken(tok); ok {
			return host
		}
	}
	return ""
}

// hostInToken finds the domain in one word read off the address bar: the
// word itself (cut at the path, its punctuation dropped when a glyph was
// misread next to the address: "v,ikipedia.org"), or the part before the
// first character that cannot be in a host name (a misread "/" of the path:
// "duckduckgo.com@q=what+is+vlc").
func hostInToken(tok string) (string, bool) {
	tok = strings.Trim(tok, "()[]{}<>\"'.,;:!?|/\\")
	if i := strings.Index(tok, "://"); i >= 0 {
		tok = tok[i+3:]
	}
	if i := strings.IndexAny(tok, "/?#"); i >= 0 {
		tok = tok[:i]
	}
	hostChars := func(s string) string {
		return strings.Map(func(r rune) rune {
			if r >= 'a' && r <= 'z' || r >= '0' && r <= '9' || r == '.' || r == '-' || r == '_' || r == ':' {
				return r
			}
			return -1
		}, s)
	}
	if host, ok := hostLike(hostChars(tok)); ok {
		return host, true
	}
	for i, r := range tok {
		if r >= 'a' && r <= 'z' || r >= '0' && r <= '9' || r == '.' || r == '-' || r == '_' || r == ':' {
			continue
		}
		if i >= 3 {
			if host, ok := hostLike(hostChars(tok[:i])); ok {
				return host, true
			}
		}
		break
	}
	return "", false
}

// hostLike reports whether a token read off an address bar names a site
// host: a domain name ("kernel.org", "www.example.co.uk"), an IP address or
// "localhost" ("127.0.0.1", "localhost"), or any of those with an explicit
// port ("127.0.0.1:8001", "localhost:8000", "r4a.test:8001"). The host is
// returned as read, port included: the port is part of the site's address.
func hostLike(tok string) (string, bool) {
	if len(tok) < 4 {
		return "", false
	}
	host, port := tok, ""
	if i := strings.LastIndexByte(tok, ':'); i >= 0 {
		host, port = tok[:i], tok[i+1:]
		if port == "" || len(port) > 5 {
			return "", false
		}
		for _, r := range port {
			if r < '0' || r > '9' {
				return "", false
			}
		}
	}
	// An IP host or "localhost": no top-level domain is looked for (127.0.0.1
	// ends in a digit), with or without a port.
	if isIPv4Host(host) || host == "localhost" {
		return tok, true
	}
	// A domain name, with an optional port.
	if !strings.Contains(host, ".") {
		return "", false
	}
	parts := strings.Split(host, ".")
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

// fieldFill is the colour an address field is filled with: the commonest
// tone of the field's own interior (the pills a focused omnibox is drawn
// as). ok is false when the interior is not one tone (a white field on a
// white toolbar: the toolbar's paper already is the background).
func fieldFill(px *Pixels, r Rect) (rgb, bool) {
	inner := Rect{X0: r.X0 + r.W()/8, Y0: r.Y0 + max(2, r.H()/6), X1: r.X1 - r.W()/8, Y1: r.Y1 - max(2, r.H()/6)}
	inner = inner.Clamp(px.obs.W, px.obs.H)
	if inner.W() < 4 || inner.H() < 4 {
		return rgb{}, false
	}
	counts := map[uint32]int{}
	total := 0
	for j := 0; j < 6; j++ {
		y := inner.Y0 + (2*j+1)*inner.H()/12
		for i := 0; i < 24; i++ {
			x := inner.X0 + (2*i+1)*inner.W()/48
			c := px.At(x, y)
			counts[(uint32(c.R>>3)<<10)|(uint32(c.G>>3)<<5)|uint32(c.B>>3)]++
			total++
		}
	}
	bestKey, bestN := uint32(0), 0
	for k, n := range counts {
		if n > bestN {
			bestKey, bestN = k, n
		}
	}
	if bestN*100 < total*60 {
		return rgb{}, false
	}
	// The mean of the samples of that tone.
	var sr, sg, sb, n int
	for j := 0; j < 6; j++ {
		y := inner.Y0 + (2*j+1)*inner.H()/12
		for i := 0; i < 24; i++ {
			x := inner.X0 + (2*i+1)*inner.W()/48
			c := px.At(x, y)
			k := (uint32(c.R>>3) << 10) | (uint32(c.G>>3) << 5) | uint32(c.B>>3)
			if k == bestKey {
				sr, sg, sb, n = sr+int(c.R), sg+int(c.G), sb+int(c.B), n+1
			}
		}
	}
	if n == 0 {
		return rgb{}, false
	}
	return rgb{uint8(sr / n), uint8(sg / n), uint8(sb / n)}, true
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
	readInk := func(ink Rect) string {
		if ink.W() < 8 || ink.H() < 4 {
			return ""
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
		return ""
	}
	ink := inkRun(px, r, bg)
	// The label is an address field itself (a focused bar is a filled pill
	// of its own colour, marked off from the toolbar all around it): the
	// field's own colour is the paper the address is written on, not the
	// toolbar's.
	if ink.W() >= r.W()*9/10 && ink.H() >= r.H()-4 {
		if fb, ok := fieldFill(px, r); ok {
			bg = fb
			ink = inkRun(px, r, bg)
		}
	}
	// The address field carries its own glyphs beside the address (the tune
	// icon, a lock or "Not secure"): a tight run keeps the address alone. The
	// address is what has a host in it; a placeholder ("Search with
	// DuckDuckGo...") is one run of words, read whole by the wider run.
	if inkT := inkRunTight(px, r, bg); hostInReading(readInk(inkT)) != "" {
		return readInk(inkT)
	}
	if t := readInk(ink); t != "" {
		return t
	}
	if t := readInk(inkRun(px, r, bg)); t != "" {
		return t
	}
	return strings.TrimSpace(readLine(px, r.Pad(2), vocab).Text)
}

// labelRead returns the label of the text prober that already read a label
// of the strip band: a label of the same extent covers most of it (nil when
// the band's label is new).
func labelRead(labels []*Evidence, r Rect) *Evidence {
	area := r.Area()
	if area == 0 {
		return nil
	}
	covered := 0
	var best *Evidence
	for _, l := range labels {
		// A label that spans several of the strip's labels (the tab row read
		// as one line) is not a reading of this one: only a label of the same
		// extent reads it.
		if l.Rect.IoU(r) < 0.35 {
			continue
		}
		if o := l.Rect.Intersection(r); o.Area() > 0 {
			covered += o.Area()
			if best == nil || o.Area() > best.Rect.Intersection(r).Area() {
				best = l
			}
		}
	}
	if best != nil && covered*10 < area*6 {
		best = nil
	}
	return best
}

// hasLetters reports whether a reading has a letter in it: a tab's title has
// letters, a line of marks has none.
func hasLetters(s string) bool {
	for _, r := range s {
		if isASCIILetter(r) {
			return true
		}
	}
	return false
}

// textQuality is how much a reading reads as text: its letters and digits
// less the marks among them (a line that begins with a favicon or a close
// mark read as marks — "1@ wikipedia", "x @) Example Domain" — is a worse
// reading of the title than the title alone; a garbled line scores near
// zero).
func textQuality(s string) int {
	n := 0
	for _, r := range s {
		switch {
		case isASCIILetter(r):
			n++
		case r == ' ' || r == '-' || r == '.' || r == ':' || r == '/' || isASCIIDigit(r):
		default:
			n--
		}
	}
	return n
}

// chromeBandLabels finds the lines of ink in a band of a browser's chrome
// that the text prober can miss: a tab strip is a colour gradient (recent
// Chromium builds tint it) and the active tab a lighter fill on it, so no
// single background colour separates the glyphs from the strip — a profile
// against the band's mean colour makes the active tab one wide "ink" block
// and loses its title with it. Each row's own dominant colour (sampled
// across the band, where the strip shows between the tabs) is that row's
// background; a column is ink where it differs from its row's background on
// enough rows; ink columns close together are one label (a tab's favicon and
// title, the address). A wide filled block (the active tab, the address
// field) is read against its own fill the same way. Labels come back left
// to right.
func chromeBandLabels(px *Pixels, band Rect, x0, x1 int) []Rect {
	band = band.Clamp(px.obs.W, px.obs.H)
	x0, x1 = max(x0, band.X0), min(x1, band.X1)
	if band.H() < 6 || x1-x0 < 40 {
		return nil
	}
	return bandLabelsOnOwnGround(px, Rect{X0: x0, Y0: band.Y0, X1: x1, Y1: band.Y1}, 0)
}

// bandLabelsOnOwnRows is chromeBandLabels' worker: the labels of one band
// (depth 0) or of one filled block in it (depth 1); blocks are not looked
// for inside a block.
func bandLabelsOnOwnGround(px *Pixels, band Rect, depth int) []Rect {
	rows := make([]int, 0, band.H())
	for y := band.Y0; y < band.Y1; y++ {
		rows = append(rows, y)
	}
	// Each row's ground: its dominant colour across the band (the strip
	// between the tabs, the field around the address); a row without a clear
	// one keeps the row's above.
	ground := make([]rgb, len(rows))
	prev := regionColor(px, band)
	for i, y := range rows {
		samples := make([]rgb, 0, 64)
		for x := band.X0 + 2; x < band.X1-2; x += max(2, band.W()/64) {
			samples = append(samples, px.At(x, y))
		}
		if cs := dominantOf(samples, 24); cs.Share >= 0.35 {
			prev = cs.Color
		}
		ground[i] = prev
	}
	// The ink columns: pixels off their row's ground on enough rows.
	type col struct{ count, y0, y1 int }
	cols := make([]col, band.W())
	for j := range cols {
		cols[j].y0 = -1
	}
	for j := 0; j < band.W(); j++ {
		x := band.X0 + j
		for i, y := range rows {
			if dist(px.At(x, y), ground[i]) <= 40 {
				continue
			}
			cols[j].count++
			if cols[j].y0 < 0 || y < cols[j].y0 {
				cols[j].y0 = y
			}
			if y > cols[j].y1 {
				cols[j].y1 = y
			}
		}
	}
	// Segments of ink columns; a column needs a few rows of ink (a one-row
	// shade is the gradient, not a glyph).
	type seg struct{ x0, x1, y0, y1, rows int }
	var segs []seg
	for j := 0; j < len(cols); {
		if cols[j].count < 3 {
			j++
			continue
		}
		k := j
		s := seg{x0: band.X0 + j, x1: band.X0 + j, y0: cols[j].y0, y1: cols[j].y1, rows: cols[j].count}
		for k+1 < len(cols) && cols[k+1].count >= 3 {
			k++
			c := cols[k]
			s.x1 = band.X0 + k
			s.y0, s.y1 = min(s.y0, c.y0), max(s.y1, c.y1)
			s.rows = max(s.rows, c.count)
		}
		segs = append(segs, s)
		j = k + 1
	}
	var out []Rect
	var glyphs []seg
	flush := func() {
		// Glyphs close together are one label: a tab's favicon and title, an
		// address; a lone glyph wide enough is one too (the new-tab "+").
		var group []seg
		emit := func() {
			if len(group) == 0 {
				return
			}
			r := Rect{X0: group[0].x0 - 1, X1: group[len(group)-1].x1 + 2, Y0: group[0].y0, Y1: group[0].y1}
			for _, g := range group[1:] {
				r.Y0, r.Y1 = min(r.Y0, g.y0), max(r.Y1, g.y1)
			}
			if (len(group) >= 2 || r.W() >= 9) && r.W() >= 8 && r.H() >= 6 {
				out = append(out, r.Clamp(px.obs.W, px.obs.H))
			}
			group = nil
		}
		for i, g := range glyphs {
			if i > 0 && g.x0-glyphs[i-1].x1-1 > max(6, g.y1-g.y0+1) {
				emit()
			}
			group = append(group, g)
		}
		emit()
		glyphs = nil
	}
	for _, s := range segs {
		wide := s.x1-s.x0+1 >= 40 && s.rows*10 >= len(rows)*5
		if wide && depth == 0 {
			// A filled block of the band (the active tab, the address field):
			// its labels are read against its own fill.
			flush()
			out = append(out, bandLabelsOnOwnGround(px, Rect{X0: s.x0 + 2, Y0: band.Y0, X1: s.x1 - 1, Y1: band.Y1}, depth+1)...)
			continue
		}
		if !wide {
			// A thin line as tall as the band is a tab's edge or a rule, not
			// a glyph: what stands on either side of it is a different label
			// (a tab's close mark beside the next tab's favicon is not one).
			if s.x1-s.x0+1 <= 3 && s.y1-s.y0+1 >= 13 {
				flush()
				continue
			}
			glyphs = append(glyphs, s)
		}
	}
	flush()
	sort.SliceStable(out, func(i, j int) bool { return out[i].X0 < out[j].X0 })
	// Labels one inside the other (the block and a glyph of its edge) are one.
	var kept []Rect
	for i, r := range out {
		inside := false
		for j, o := range out {
			if i != j && o.ContainsRect(r) && (o.Area() > r.Area()) {
				inside = true
				break
			}
		}
		if !inside {
			kept = append(kept, r)
		}
	}
	return kept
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
// the box height bridged), tightened to the ink rows: where the text of a
// label that spans a whole field actually is.
func inkRun(px *Pixels, r Rect, bg rgb) Rect {
	// A word gap (a space) is a share of the line's height: a taller
	// threshold keeps a line of words one run (at 13 px a space is 5-8 px),
	// while the empty field around a short text is far wider still.
	return inkRunGap(px, r, bg, max(6, r.H()))
}

// inkRunTight bridges only glyph-sized gaps (a sixth of the box height): a
// field that carries a small icon beside its text (the browser's address bar)
// keeps the icon and the address apart, so the address is a run of its own.
func inkRunTight(px *Pixels, r Rect, bg rgb) Rect {
	return inkRunGap(px, r, bg, max(4, r.H()/6))
}

// inkRunGap is the widest horizontal run of ink columns inside r (gaps up to
// gapMax bridged), tightened to the ink rows.
func inkRunGap(px *Pixels, r Rect, bg rgb, gapMax int) Rect {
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

// pageContentRect returns the page area a browser window shows under its
// chrome. The browser chrome prober measures the page's true top; before it
// has run, the chrome is taken as the window's top strip (a tab strip and a
// toolbar, about 90 px on Chromium at 1920).
func pageContentRect(obs *Observation, w x11Window) Rect {
	wr := w.rect().Clamp(obs.W, obs.H)
	if wr.Area() == 0 {
		return Rect{}
	}
	best := Rect{}
	for _, e := range obs.Evidence("web.page") {
		if e.Rect.Empty() || e.Rect.Intersection(wr).Area()*10 < e.Rect.Area()*6 {
			continue
		}
		if best.Empty() || e.Rect.Y0 > best.Y0 {
			best = e.Rect
		}
	}
	if !best.Empty() {
		return best
	}
	top := wr.Y0 + min(90, wr.H()/3)
	if top >= wr.Y1-40 {
		return Rect{}
	}
	return Rect{X0: wr.X0, Y0: top, X1: wr.X1, Y1: wr.Y1}
}

// browserChromeAreas returns the browser chrome on screen: the tab strip and
// the toolbar (the address bar, its buttons and icons) at the top of every
// browser window. The pointer is never parked there — resting on a toolbar
// icon opens the browser's own menus and notices (Chromium's Lens /
// image-search icon turns the page over to a search engine on a hover alone),
// and a park is where the pointer waits between actions, not a place to
// touch.
func browserChromeAreas(obs *Observation, g *Graph) []Rect {
	if obs == nil || g == nil {
		return nil
	}
	var out []Rect
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Minimized || w.OverrideRedirect || w.Width < 200 || w.Height < 120 {
			continue
		}
		name := programNamedBy(g, w)
		if name == "" || !g.IsA(name, "desktop.web-browser") {
			continue
		}
		wr := w.rect().Clamp(obs.W, obs.H)
		if wr.Empty() {
			continue
		}
		top := wr.Y0 + min(110, wr.H()/3)
		if page := pageContentRect(obs, w); !page.Empty() && page.Y0 > wr.Y0 && page.Y0 < wr.Y0+160 {
			top = page.Y0
		}
		if top <= wr.Y0 {
			continue
		}
		out = append(out, Rect{X0: wr.X0, Y0: wr.Y0, X1: wr.X1, Y1: min(top, wr.Y1)})
	}
	return out
}

// pageAreas returns the browser page areas on screen: the page the browser
// chrome prober measured, and the body under the chrome of every browser
// window the window manager lists.
func pageAreas(obs *Observation, g *Graph) []Rect {
	if obs == nil {
		return nil
	}
	// A crash page is read from its labels (the letter reader names the
	// crash page and its Restore button), so on such an observation the page
	// is not skipped.
	if obs.forceLetterPage {
		return nil
	}
	var out []Rect
	for _, e := range obs.Evidence("web.page") {
		if !e.Rect.Empty() {
			out = append(out, e.Rect)
		}
	}
	// The browser windows' bodies are found once per observation: naming a
	// window's program walks the graph, and this is asked on every label.
	obs.pageAreasMu.Lock()
	bodies := obs.pageAreasCache
	done := obs.pageAreasDone
	obs.pageAreasMu.Unlock()
	if !done {
		bodies = nil
		if g != nil {
			for _, w := range x11WindowsOf(obs) {
				if !w.app() || w.Minimized {
					continue
				}
				name := programNamedBy(g, w)
				if name == "" || !g.IsA(name, "desktop.web-browser") {
					continue
				}
				if page := pageContentRect(obs, w); !page.Empty() {
					bodies = append(bodies, page)
				}
			}
		}
		obs.pageAreasMu.Lock()
		obs.pageAreasCache = bodies
		obs.pageAreasDone = true
		obs.pageAreasMu.Unlock()
	}
	return append(out, bodies...)
}

// rectInAreas reports whether at least six tenths of the box lies in one of
// the areas.
func rectInAreas(r Rect, areas []Rect) bool {
	if r.Empty() {
		return false
	}
	for _, a := range areas {
		if !a.Empty() && a.Intersection(r).Area()*10 >= r.Area()*6 {
			return true
		}
	}
	return false
}

// pageContentCovering returns the browser page area a box lies on (at least
// six tenths of the box), or the zero Rect when it is not on a browser page.
// A page's own text and pictures are the page text prober's read; the letter
// reader and the window probers must leave them to it.
func pageContentCovering(obs *Observation, g *Graph, r Rect) Rect {
	if obs == nil || r.Empty() {
		return Rect{}
	}
	for _, a := range pageAreas(obs, g) {
		if a.Intersection(r).Area()*10 >= r.Area()*6 {
			return a
		}
	}
	return Rect{}
}

// pageBodyBox reports whether a pixel-proposed box lies in the body of a
// browser page on screen: the picture or the paragraph of a site is not a
// window, however much it looks like a covered patch. A box that is a window
// the window manager lists stays a window (a dialog shown over the page).
func pageBodyBox(obs *Observation, g *Graph, r Rect) bool {
	if obs == nil || r.Empty() {
		return false
	}
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Minimized {
			continue
		}
		wr := w.rect()
		if wr.Empty() {
			continue
		}
		if abs64(wr.X0-r.X0) <= 8 && abs64(wr.Y0-r.Y0) <= 8 && abs64(wr.X1-r.X1) <= 8 && abs64(wr.Y1-r.Y1) <= 8 {
			return false // the box is a window the manager lists
		}
	}
	return rectInAreas(r, pageAreas(obs, g))
}

// listedWindow reports whether a box is one of the application windows the
// window manager lists (within a few pixels of its bounds).
func listedWindow(obs *Observation, r Rect) bool {
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Minimized {
			continue
		}
		wr := w.rect()
		if wr.Empty() {
			continue
		}
		if abs64(wr.X0-r.X0) <= 8 && abs64(wr.Y0-r.Y0) <= 8 && abs64(wr.X1-r.X1) <= 8 && abs64(wr.Y1-r.Y1) <= 8 {
			return true
		}
	}
	return false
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

// pageRowBudget is how many plain text rows of a page one probe reads: the
// letter reader is costly and the top rows of the page are what is looked at.
const pageRowBudget = 20

// pageTextCharBudget bounds how much plain page text one observation reads:
// the letter reader costs tens of milliseconds per character, and a
// text-heavy page (a search engine's results: 24 rows of ~60 characters)
// took over a minute per look — every later look at a browser showing that
// page paid it again. The top rows are what is looked at; the reading stops
// once this many characters are read (a row that crosses the line is read
// whole, so a row's text is never cut).
const pageTextCharBudget = 800

// pageLinkRowBudget is how many rows of link-coloured ink one probe reads
// beyond the plain text budget: the rows a person acts on are the links, and
// on a search engine's results page they start well below the search box,
// the tabs and the banners — plain rows of text that would otherwise use up
// the whole budget before the first result is reached.
const pageLinkRowBudget = 28

// rowHasLinkInk reports whether a page row is written in the link colour
// (blue or violet), read from its pixels alone — no letter reading: a row
// without a link on it is only read while the top text budget lasts. The
// same colour rule as linkColoured, over the row's ink as a whole (a word of
// blue among dark text is a link inside a paragraph, not a link row).
func rowHasLinkInk(px *Pixels, r Rect, bg rgb) bool {
	r = r.Clamp(px.obs.W, px.obs.H)
	if r.Area() <= 0 || r.Area() > 900*48 {
		return false
	}
	rs, gs, bs, n := 0, 0, 0, 0
	for y := r.Y0; y < r.Y1; y++ {
		for x := r.X0; x < r.X1; x++ {
			c := px.At(x, y)
			if dist(c, bg) <= 60 {
				continue
			}
			rs, gs, bs, n = rs+int(c.R), gs+int(c.G), bs+int(c.B), n+1
		}
	}
	if n < 12 {
		return false
	}
	rAvg, gAvg, bAvg := rs/n, gs/n, bs/n
	// Blue/violet link ink, or the site's own accent colour (freebsd.org's
	// links are a saturated red): a row that carries either holds links.
	if bAvg >= gAvg+10 && (bAvg >= rAvg+14 || (rAvg >= gAvg+12 && bAvg >= rAvg-12)) {
		return true
	}
	return rAvg >= gAvg+14 && rAvg >= bAvg+14
}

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
	bud := &rowBudget{deadline: time.Now().Add(pageTextBudget)}
	for _, band := range bands {
		if ctx.Err() != nil {
			return out, ctx.Err()
		}
		if band.H() < 6 || inBar(band) {
			continue
		}
		if (bud.read >= pageRowBudget && bud.linkRows >= pageLinkRowBudget) || time.Now().After(bud.deadline) {
			break // the page is long: the top rows and the links are what is looked at
		}
		if err := p.readBandRows(ctx, obs, px, page, band, bg, false, vocab, bud, &out); err != nil {
			return out, err
		}
	}
	// The page's hero bands — a large coloured block (a hero banner: a big
	// coloured section with the page's heading, a paragraph and its
	// prominent button inside it, often beside a picture) are read the way
	// the page's own rows are, against the block's fill: the button drawn
	// inside it is a page button named by the words written on it.
	for _, hb := range heroBlocks(px, page, bg) {
		if ctx.Err() != nil {
			return out, ctx.Err()
		}
		p.probeHero(ctx, obs, px, page, hb, vocab, &out)
	}
	return out, nil
}

// rowBudget is how much of a page's rows one pass reads and how many
// elements it has made: the top rows and the links are what is looked at,
// and a long page (a search engine's results, a release list) has hundreds.
type rowBudget struct {
	read, readChars, linkRows, textBlocks int
	linkRowY                              map[int]bool // visual lines of links already counted
	deadline                              time.Time
}

// readBandRows reads one band of a page's rows — a run of rows carrying ink:
// the filled boxes that are its buttons, the words coloured like a link, and
// the row of text as a block. bg is the colour the band is written on: the
// page's paper, or the fill of the coloured block the band lies in (a bar, a
// hero).
func (p pageTextProber) readBandRows(ctx context.Context, obs *Observation, px *Pixels, page Rect, band Rect, bg rgb, onFill bool, vocab map[string]bool, bud *rowBudget, out *[]*Evidence) error {
	rows := pageBandRows(px, band, bg, vocab)
	if onFill {
		rows = pageBandRowsOn(px, band, bg, vocab)
	}
	var graph *Graph
	if obs.space != nil {
		graph = obs.space.graph
	}
	var rowTexts []string
	type wordBox struct {
		rect Rect
		text string
	}
	var wordBoxes []wordBox
	var blockRect Rect
	for _, row := range rows {
		if ctx.Err() != nil {
			return ctx.Err()
		}
		if row.Box {
			// A filled box of the page (a button): its label is written on
			// the box's own fill colour, not on the page's paper, so it is
			// read against that fill and the box is what is clicked.
			if row.Label == "" {
				continue
			}
			if bud.read >= pageRowBudget || bud.readChars >= pageTextCharBudget {
				continue
			}
			bud.read++
			bud.readChars += len([]rune(row.Label))
			cc := nearestColorFamily(row.BG)
			*out = append(*out, &Evidence{ConceptID: "web.page.button", ProberID: p.ID(), Conf: 0.84, Rect: row.Rect, At: time.Now(),
				Details: map[string]any{"text": row.Label, "word": row.Label, "line": row.Label, "row": row.Label,
					"color": cc, "fill": []int{int(row.BG.R), int(row.BG.G), int(row.BG.B)},
					"contentRect": rectDetails(row.Rect), "note": "a button on the page (a filled box with a label)"}})
			rowTexts = append(rowTexts, row.Label)
			blockRect = unionRect(blockRect, row.Rect)
			continue
		}
		// A row without link-coloured ink is read while the top text
		// budget lasts; a row that carries link-coloured ink is read
		// wherever it lies on the page (a search engine's results start
		// below its search box, tabs and banners).
		hasLink := rowHasLinkInk(px, row.Rect, bg)
		if hasLink {
			// One visual line of the page is one row of links: a table row
			// carries many link cells ("[tarball] [pgp] [patch] [view diff]
			// [browse] [changelog]") and the budget counts rows of the page,
			// not cells — the rows are read column by column, so the line's
			// other cells may come later.
			_, cy := row.Rect.Center()
			known := false
			for y := range bud.linkRowY {
				if abs64(y-cy) <= max(6, row.Rect.H()/2) {
					known = true
					break
				}
			}
			if !known {
				if bud.linkRows >= pageLinkRowBudget {
					continue
				}
				bud.linkRows++
				if bud.linkRowY == nil {
					bud.linkRowY = map[int]bool{}
				}
				bud.linkRowY[cy] = true
			}
		} else {
			if bud.read >= pageRowBudget || bud.readChars >= pageTextCharBudget {
				continue
			}
			bud.read++
		}
		rd := readLine(px, row.Rect, vocab)
		if !hasLink {
			bud.readChars += len([]rune(rd.Text))
		}
		txt := strings.TrimSpace(rd.Text)
		if txt == "" {
			continue
		}
		rowTexts = append(rowTexts, txt)
		blockRect = unionRect(blockRect, row.Rect)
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
		return nil
	}
	rowText := strings.Join(rowTexts, " ")
	// The row as a block of page text: where it is and what it says (the
	// top rows of the page are what is looked at: a page has hundreds).
	if rowRect := blockRect.Pad(2); rowRect.Area() > 0 && bud.textBlocks < 8 {
		bud.textBlocks++
		*out = append(*out, &Evidence{ConceptID: "web.page.text-block", ProberID: p.ID(), Conf: 0.62, Rect: rowRect, At: time.Now(),
			Details: map[string]any{"text": rowText, "line": rowText, "words": len(wordBoxes),
				"contentRect": rectDetails(rowRect), "note": "a row of text on the page"}})
	}
	// One visual row of the band: the words on the same line (a table's
	// row, one line of a list) are what a link's neighbours name — not
	// every row the band holds ("6.1.197" names the link on ITS row, not
	// the tarball of the row above).
	rowOf := func(wb wordBox) string {
		_, cy := wb.rect.Center()
		var parts []string
		for _, o := range wordBoxes {
			_, oy := o.rect.Center()
			if abs64(oy-cy) <= max(6, wb.rect.H()/2) {
				parts = append(parts, o.text)
			}
		}
		return strings.Join(parts, " ")
	}
	for _, wb := range wordBoxes {
		word := strings.Trim(wb.text, "()[]{}<>.,;:!?'\"")
		if len([]rune(word)) < 3 {
			continue
		}
		lineText := rowOf(wb)
		if strings.TrimSpace(lineText) == "" {
			lineText = rowText
		}
		// A word written on a filled box of its own colour is a button of
		// the page: the box is what is clicked, and its label names it.
		if box, fill, ok := buttonAround(px, wb.rect, bg, page); ok {
			cc := nearestColorFamily(fill)
			label := readButtonLabel(px, box, fill, vocab)
			if label == "" {
				label = word
			}
			*out = append(*out, &Evidence{ConceptID: "web.page.button", ProberID: p.ID(), Conf: 0.84, Rect: box, At: time.Now(),
				Details: map[string]any{"text": label, "word": label, "line": lineText, "row": lineText,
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
		isfile := wordNamesFile(graph, word)
		conf := 0.82
		if isfile {
			conf = 0.87
		}
		// A heading-sized link is a result title (a search engine's
		// results, a page's headings): the tall ink tells it from the
		// navigation and the small links beside a paragraph (a 12-13 px
		// UI font with its descenders is 13 px of ink at most; a result
		// title's ink is 15 px or more).
		heading := wb.rect.H() >= 14
		*out = append(*out, &Evidence{ConceptID: "web.page.link", ProberID: p.ID(), Conf: conf, Rect: rect, At: time.Now(),
			Details: map[string]any{"text": wb.text, "word": word, "line": lineText, "row": lineText,
				"file": isfile, "heading": heading, "contentRect": rectDetails(wb.rect),
				"note": "a link on the page (a word coloured like a link)"}})
	}
	return nil
}

// heroTextBudget is how long one hero band's text is read for: a hero holds
// a heading, a button and a short paragraph; a picture that passed for one
// is not read whole.
const heroTextBudget = 12 * time.Second

// probeHero reads one hero band of the page: a large coloured block whose
// text is written against the block's own fill. The block is read row by row
// the way the page's own rows are — its pieces (a heading, a paragraph, the
// prominent button drawn inside it) are cut by its columns and rows — so a
// button is a filled box of its own colour with its label read against that
// fill, whatever the block holds beside it (a picture, a logo, a column of
// text).
func (p pageTextProber) probeHero(ctx context.Context, obs *Observation, px *Pixels, page Rect, hb heroBlock, vocab map[string]bool, out *[]*Evidence) {
	if hb.Rect.Empty() || hb.Rect.H() < 6 {
		return
	}
	bud := &rowBudget{deadline: time.Now().Add(heroTextBudget)}
	for _, band := range textBands(px, hb.Rect, hb.Fill) {
		if ctx.Err() != nil || time.Now().After(bud.deadline) {
			return
		}
		if band.H() < 6 {
			continue
		}
		if err := p.readBandRows(ctx, obs, px, page, band, hb.Fill, true, vocab, bud, out); err != nil {
			return
		}
	}
}

// pageTextBudget is how long the page's own rows are read for on one frame;
// the coloured bars are read before it starts.
const pageTextBudget = 20 * time.Second

// pageRow is one piece of a page's row band: a line of text read on its own
// background, or a filled box of the page (a button) with the label written
// on its fill.
type pageRow struct {
	Rect  Rect
	BG    rgb
	Box   bool
	Label string
}

// pageBandRows cuts one band of the page's rows into its pieces. A row of a
// wide window holds several separate things — a row of buttons, the columns
// of a paragraph, the items of a navigation bar — so each is read on its own
// and a label never spans the whole row. The font size is measured from the
// line's own ink (its x-height band) first: the gaps that separate the
// pieces and the width a piece may have follow from it.
func pageBandRows(px *Pixels, band Rect, pageBg rgb, vocab map[string]bool) []pageRow {
	band = band.Clamp(px.obs.W, px.obs.H)
	if band.W() < 4 || band.H() < 4 {
		return nil
	}
	return pageBandRowsOn(px, band, bandBackground(px, band, pageBg), vocab)
}

// pageBandRowsOn cuts one band of rows into its pieces on a known background:
// the page's paper, or the fill of the coloured block the band lies in (a
// hero band). The background is never switched to the band's own dominant
// colour here: a band that is one big button on a hero would otherwise be
// read on the button's own fill and its box lost.
func pageBandRowsOn(px *Pixels, band Rect, bg rgb, vocab map[string]bool) []pageRow {
	band = band.Clamp(px.obs.W, px.obs.H)
	if band.W() < 4 || band.H() < 4 {
		return nil
	}
	sp := px.bandProfile(band, bg, 60)
	segs := px.segments(sp, 0)
	var out []pageRow
	var textSegs []segment
	for _, sg := range segs {
		if box, fill, ok := buttonSegment(px, sg, bg, band); ok {
			out = append(out, pageRow{Rect: box, BG: fill, Box: true, Label: readButtonLabel(px, box, fill, vocab)})
			continue
		}
		textSegs = append(textSegs, sg)
	}
	if len(textSegs) == 0 {
		return out
	}
	lh := pageLineHeight(px, textSegs, bg)
	// Column runs: the pieces that belong together (the words of a heading,
	// a column of a paragraph). A gap wider than two line heights is a gutter
	// between the page's columns, not a word gap.
	split := max(10, 2*lh)
	var runs [][]segment
	for _, sg := range textSegs {
		if n := len(runs); n > 0 && sg.X0-runs[n-1][len(runs[n-1])-1].X1-1 <= split {
			runs[n-1] = append(runs[n-1], sg)
			continue
		}
		runs = append(runs, []segment{sg})
	}
	// The band's vertical rules (a table's border, a frame): ink on almost
	// every row of the band. They are no text and must not make every row
	// look inky (a bordered table read as one tall block).
	rule := bandRuleCols(px, band, bg)
	for _, run := range runs {
		x0, x1 := run[0].X0, run[0].X1
		for _, sg := range run {
			x0, x1 = min(x0, sg.X0), max(x1, sg.X1)
		}
		for _, line := range pageRunLines(px, x0, x1, band.Y0, band.Y1, bg, lh, rule, band.X0) {
			// A line that is a filled box of its own colour with a label
			// written on it is a button of the page — a hero band's
			// prominent button, which stands taller than the text around it
			// and is no segment of its own in a band that holds a whole
			// column of text: its label is read against the box's fill, not
			// against the band (the box is ink to the band).
			if fill, ok := lineFilledBox(px, line, bg); ok {
				out = append(out, pageRow{Rect: line, BG: fill, Box: true, Label: readButtonLabel(px, line, fill, vocab)})
				continue
			}
			out = append(out, pageRow{Rect: line, BG: bg})
		}
	}
	return out
}

// bandRuleCols marks the columns of a band that carry ink on nearly every
// row: the border of a table or a frame around it. A band shorter than two
// lines keeps none (a single line's glyph stems are ink on most of its rows).
func bandRuleCols(px *Pixels, band Rect, bg rgb) []bool {
	w := band.W()
	out := make([]bool, w)
	if w <= 0 || band.H() < 40 {
		return out
	}
	for j := 0; j < w; j++ {
		x := band.X0 + j
		n := 0
		for y := band.Y0; y < band.Y1; y++ {
			if dist(px.At(x, y), bg) > 60 {
				n++
			}
		}
		// The middle row of the band is inside any rule that spans it (the
		// band's edges may be a horizontal rule across the page).
		if n*10 >= band.H()*9 && narrowInk(px, x, band.Y0+band.H()/2, bg, 60) {
			out[j] = true
		}
	}
	return out
}

// bandBackground is the colour a band of the page is written on: the band's
// own dominant colour when the band is a filled strip of its own (a coloured
// navigation bar, a header), else the page's paper.
func bandBackground(px *Pixels, band Rect, pageBg rgb) rgb {
	band = band.Clamp(px.obs.W, px.obs.H)
	if band.W() < 4 || band.H() < 4 {
		return pageBg
	}
	dom := regionColor(px, band)
	if dist(dom, pageBg) <= 30 {
		return pageBg
	}
	// The strip's colour must cover most of the band: a few coloured
	// buttons on the paper do not make the paper the buttons' colour.
	n, hit := 0, 0
	for j := 0; j < 6; j++ {
		y := band.Y0 + (2*j+1)*band.H()/12
		for i := 0; i < 24; i++ {
			x := band.X0 + (2*i+1)*band.W()/48
			n++
			if dist(px.At(x, y), dom) <= 26 {
				hit++
			}
		}
	}
	if n > 0 && hit*100 >= n*60 {
		return dom
	}
	return pageBg
}

// pageLineHeight is the height of one line of the band's text, measured from
// the ink rows of its segments: the commonest run of ink rows is the x-height
// band of the line (the body of its lowercase letters, or the capitals of a
// heading). The icons and pictures beside a line have tall runs and do not
// count.
func pageLineHeight(px *Pixels, segs []segment, bg rgb) int {
	counts := map[int]int{}
	for _, sg := range segs {
		for _, h := range segmentRowRuns(px, sg.X0, sg.X1+1, sg.YMin, sg.YMax+1, bg) {
			if h >= 4 && h <= 40 {
				counts[h]++
			}
		}
	}
	if len(counts) == 0 {
		return 12
	}
	best, bestN := 12, 0
	for h, n := range counts {
		if n > bestN || (n == bestN && h > best) {
			best, bestN = h, n
		}
	}
	return best
}

// segmentRowRuns is the heights of the runs of ink rows inside a box: one per
// line of text the box holds (a glyph cluster is one line; a column of a
// paragraph as many lines as it has).
func segmentRowRuns(px *Pixels, x0, x1, y0, y1 int, bg rgb) []int {
	x0, x1 = max(0, x0), min(px.obs.W, x1)
	y0, y1 = max(0, y0), min(px.obs.H, y1)
	if x1 <= x0 || y1 <= y0 {
		return nil
	}
	var out []int
	start := -1
	for y := y0; y < y1; y++ {
		ink := false
		for x := x0; x < x1; x++ {
			if dist(px.At(x, y), bg) > 60 {
				ink = true
				break
			}
		}
		if ink {
			if start < 0 {
				start = y
			}
			continue
		}
		if start >= 0 {
			out = append(out, y-start)
			start = -1
		}
	}
	if start >= 0 {
		out = append(out, y1-start)
	}
	return out
}

// pageRunLines cuts one column run of a band into the lines of text it holds:
// a line is a run of rows carrying ink, tightened to its own ink; the icons
// and pictures beside a paragraph are tall runs and are not text. A line
// wider than the row's cap is cut into word-sized chunks.
func pageRunLines(px *Pixels, x0, x1, y0, y1 int, bg rgb, lh int, rule []bool, ruleX0 int) []Rect {
	x0, x1 = max(0, x0), min(px.obs.W-1, x1)
	y0, y1 = max(0, y0), min(px.obs.H, y1)
	if x1 < x0 || y1 <= y0 {
		return nil
	}
	isRule := func(x int) bool {
		if len(rule) == 0 {
			return false
		}
		i := x - ruleX0
		return i >= 0 && i < len(rule) && rule[i]
	}
	rowHasInk := func(y int) bool {
		for x := x0; x <= x1; x++ {
			if isRule(x) {
				continue
			}
			if dist(px.At(x, y), bg) > 60 {
				return true
			}
		}
		return false
	}
	var out []Rect
	add := func(ya, yb int) {
		h := yb - ya
		if h < 4 || h > 48 {
			return
		}
		lx0, lx1 := x1, x0
		for y := ya; y < yb; y++ {
			for x := x0; x <= x1; x++ {
				if isRule(x) {
					continue
				}
				if dist(px.At(x, y), bg) > 60 {
					lx0, lx1 = min(lx0, x), max(lx1, x)
				}
			}
		}
		if lx1 <= lx0 {
			return
		}
		line := Rect{X0: lx0, Y0: ya, X1: lx1 + 1, Y1: yb}
		out = append(out, pageLineChunks(px, line, bg, lh, rule, ruleX0)...)
	}
	start := -1
	for y := y0; y < y1; y++ {
		if rowHasInk(y) {
			if start < 0 {
				start = y
			}
			continue
		}
		if start >= 0 {
			add(start, y)
			start = -1
		}
	}
	if start >= 0 {
		add(start, y1)
	}
	return out
}

// pageLineChunks cuts a wide line of the page's text at its word gaps into
// chunks no wider than a small multiple of the line's height: at a wide window
// one line can span the screen, and the letter reader reads a word-sized line
// (a few words) — a screen-wide one it reads poorly.
func pageLineChunks(px *Pixels, line Rect, bg rgb, lh int, rule []bool, ruleX0 int) []Rect {
	line = line.Clamp(px.obs.W, px.obs.H)
	w, h := line.W(), line.H()
	if w <= 0 || h <= 0 {
		return nil
	}
	// The cap is a multiple of the text's own size (the line height measured
	// from its ink rows), not of the band: a tall band around small text must
	// not let a chunk grow with the band.
	if lh <= 0 {
		lh = h
	}
	capW := max(200, 14*lh)
	if w <= capW {
		return []Rect{line}
	}
	isRule := func(x int) bool {
		if len(rule) == 0 {
			return false
		}
		i := x - ruleX0
		return i >= 0 && i < len(rule) && rule[i]
	}
	inked := make([]bool, w)
	for x := 0; x < w; x++ {
		if isRule(line.X0 + x) {
			continue
		}
		for y := line.Y0; y < line.Y1; y++ {
			if dist(px.At(line.X0+x, y), bg) > 60 {
				inked[x] = true
				break
			}
		}
	}
	// Word gaps: blank column runs as wide as a space (not the kerning
	// between two letters).
	gapWord := max(3, h/3)
	type cut struct{ a, b int }
	var cuts []cut
	for x := 0; x < w; {
		if inked[x] {
			x++
			continue
		}
		s := x
		for x < w && !inked[x] {
			x++
		}
		if x-s >= gapWord {
			cuts = append(cuts, cut{s, x})
		}
	}
	var out []Rect
	chunk := func(a, b int) {
		for a < b && !inked[a] {
			a++
		}
		for b > a && !inked[b-1] {
			b--
		}
		if b > a {
			out = append(out, Rect{X0: line.X0 + a, Y0: line.Y0, X1: line.X0 + b, Y1: line.Y1})
		}
	}
	start := 0
	for {
		end := w
		for end > start && !inked[end-1] {
			end--
		}
		if end-start <= capW {
			chunk(start, end)
			break
		}
		// The last word gap that still fits inside the cap: a chunk is cut
		// between words, never inside one.
		cutAt := -1
		for _, c := range cuts {
			if c.a <= start {
				continue
			}
			if c.a-start > capW {
				break
			}
			cutAt = c.a
		}
		if cutAt <= start {
			// A single word (or a run without a word gap) wider than the
			// cap: cut it at the cap, in a blank column when one is near.
			cutAt = start + capW
			for cutAt > start && inked[cutAt-1] {
				cutAt--
			}
			if cutAt <= start {
				cutAt = start + capW
			}
		}
		chunk(start, cutAt)
		start = cutAt
	}
	return out
}

// lineFilledBox reports whether one line of a band is a filled box of its own
// colour — a button drawn on the page's paper or on a coloured block (a
// hero's "Download Python 3.15.3" button): the box's fill covers most of the
// line's rectangle and its corners are the fill too (a rounded corner is a
// blend of the fill and the background, looked at a little inside the box).
// Its label is then read against the box's own fill, not against the band.
func lineFilledBox(px *Pixels, r Rect, bg rgb) (rgb, bool) {
	r = r.Clamp(px.obs.W, px.obs.H)
	if r.W() < 16 || r.H() < 12 || r.H() > 96 || r.W() > 520 {
		return rgb{}, false
	}
	var samples []rgb
	for j := 0; j < 4; j++ {
		y := r.Y0 + (2*j+1)*r.H()/8
		for i := 0; i < 6; i++ {
			x := r.X0 + (2*i+1)*r.W()/12
			if c := px.At(x, y); dist(c, bg) > 30 {
				samples = append(samples, c)
			}
		}
	}
	if len(samples) < 4 {
		return rgb{}, false
	}
	fill := dominantOf(samples, 26).Color
	if dist(fill, bg) <= 30 {
		return rgb{}, false
	}
	if fillShare(px, r, func(c rgb) bool { return dist(c, fill) <= 26 }) < 0.6 {
		return rgb{}, false
	}
	inset := max(3, min(r.W(), r.H())/8)
	ok := 0
	for _, q := range [][2]int{
		{r.X0 + inset, r.Y0 + inset}, {r.X1 - 1 - inset, r.Y0 + inset},
		{r.X0 + inset, r.Y1 - 1 - inset}, {r.X1 - 1 - inset, r.Y1 - 1 - inset},
	} {
		if dist(px.At(q[0], q[1]), fill) <= 60 {
			ok++
		}
	}
	return fill, ok >= 3
}

// buttonSegment reports whether one segment of a band is a filled box of the
// page — a button: a solid rectangle of a colour that is not the band's
// background (the page's paper or a coloured bar), of button size, whose
// corners carry its fill.
func buttonSegment(px *Pixels, sg segment, bg rgb, area Rect) (Rect, rgb, bool) {
	r := Rect{X0: sg.X0, Y0: sg.YMin, X1: sg.X1 + 1, Y1: sg.YMax + 1}.Clamp(px.obs.W, px.obs.H)
	if r.W() < 16 || r.H() < 10 || r.W() > 520 || r.H() > 120 {
		return Rect{}, rgb{}, false
	}
	if area.X0 > r.X0 || area.X1 < r.X1 || area.Y0 > r.Y0 || area.Y1 < r.Y1 {
		return Rect{}, rgb{}, false
	}
	var samples []rgb
	for j := 0; j < 4; j++ {
		y := r.Y0 + (2*j+1)*r.H()/8
		for i := 0; i < 6; i++ {
			x := r.X0 + (2*i+1)*r.W()/12
			if c := px.At(x, y); dist(c, bg) > 30 {
				samples = append(samples, c)
			}
		}
	}
	if len(samples) < 4 {
		return Rect{}, rgb{}, false
	}
	fill := dominantOf(samples, 26).Color
	if dist(fill, bg) <= 30 {
		return Rect{}, rgb{}, false
	}
	same := func(c rgb) bool { return dist(c, fill) <= 26 }
	// The fill covers most of the box with the label's ink on top of it: a
	// bold heading's letters (the "FS" of "ZFS" is dark ink on paper with the
	// paper showing between the letters) are ink, not a filled box — their
	// colour fills only half of their box and the paper the rest.
	if fillShare(px, r, same) < 0.6 {
		return Rect{}, rgb{}, false
	}
	// The corners are looked at a little inside the box (a rounded corner is
	// a blend of the fill and the background) and within a wider tolerance:
	// a square and a rounded filled box both pass, paper between letters does
	// not (the fill share above has already said the box is filled).
	inset := max(2, min(r.W(), r.H())/8)
	ok := 0
	for _, q := range [][2]int{
		{r.X0 + inset, r.Y0 + inset}, {r.X1 - 1 - inset, r.Y0 + inset},
		{r.X0 + inset, r.Y1 - 1 - inset}, {r.X1 - 1 - inset, r.Y1 - 1 - inset},
	} {
		if dist(px.At(q[0], q[1]), fill) <= 60 {
			ok++
		}
	}
	if ok < 3 {
		return Rect{}, rgb{}, false
	}
	return r, fill, true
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
	// The label's own ink box and that box with a margin around it are both
	// read: the margin gives a small label the background around its
	// glyphs, but a box's own edge inside the margin (a rounded corner, a
	// shaded fill) can mislead the reader — the label is the surer reading
	// of the two ("Download Python 3.15.3" on the yellow button of a hero is
	// read right on the ink box and garbled with the margin).
	rd := readLine(px, tbox, vocab)
	if padded := readLine(px, tbox.Pad(3), vocab); padded.Text != "" && (strings.TrimSpace(rd.Text) == "" || padded.Score > rd.Score) {
		rd = padded
	}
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
	if bAvg >= gAvg+10 && (bAvg >= rAvg+14 || (rAvg >= gAvg+12 && bAvg >= rAvg-12)) {
		return true
	}
	// A site may draw its links in an accent colour of its own: freebsd.org's
	// links are #a33, a saturated red. Ink that is clearly coloured — one
	// channel far above the other two, never the page's grey/black body
	// text — is link coloured as well.
	mx := max(rAvg, max(gAvg, bAvg))
	mn := min(rAvg, min(gAvg, bAvg))
	return mx-mn >= 60 && mx <= 235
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
	rawHay := inst.Anchor.DetailString("line") + " " + inst.Anchor.DetailString("text") + " " + inst.Anchor.DetailString("word")
	hay := readerNorm(rawHay)
	if hay == "" {
		return 0
	}
	// A versioned name ("download version 6.1.197") picks the row whose
	// version column reads that version: another version's row — even a
	// row that shares a digit with it — is never taken for it.
	if ver := requestedVersion(sel); ver != "" {
		if vs := rowVersionScore(rawHay, ver); vs > 0 {
			n := len(sel) + 4
			if inst.Anchor.DetailBool("file") {
				n++ // the tarball of that row is the download link
			}
			return n*100 + vs
		}
		if rowHasOtherVersion(rawHay, ver) {
			return 0
		}
	}
	matched := make([]bool, len(sel))
	n, direct := 0, 0
	// The selector's words in order, as one phrase, are the strongest match:
	// "hello-2.12.tar.gz" is not "hello-2.10.tar.gz" just because both carry
	// "hello" and "tar".
	if phrase := readerNorm(strings.Join(sel, " ")); phrase != "" && strings.Contains(hay, phrase) {
		n += len(sel) + 3
	}
	for i, w := range sel {
		w = readerNorm(w)
		if allDigits(w) {
			// A version number is matched as a whole word ("12" is not "2").
			for _, h := range strings.Fields(hay) {
				if h == w {
					matched[i], n = true, n+1
					break
				}
			}
			continue
		}
		if len(w) >= 3 && wordReadAs(w, hay) {
			matched[i], n, direct = true, n+1, direct+1
		}
	}
	// A reliable anchor — a digit the letter reader gets right where it
	// misreads letters ("7" in "Dismiss for 7 days", "sha512" among checksum
	// links, "6.1.197") — finds the row even when the letters around it are
	// read wrong: the anchor word and the words on both sides of it keep the
	// prompt's word lengths.
	for i := range anchoredTokens(sel, strings.Fields(hay)) {
		if !matched[i] {
			matched[i], n = true, n+1
		}
	}
	if n > 0 && inst.Anchor.DetailBool("file") {
		n++
	}
	// A word read as the selector reads ("amd64") beats an anchor-only match
	// ("aarch64" shares the digits 64 with "amd64"): the words the reader got
	// right decide between boxes that tie on the count.
	return n*100 + direct*10
}

// anchorWordsMatched reports whether every digit-bearing selector word (the
// version, "7") is on the candidate: matched as a whole word as the reader
// read it, or by the digit anchor (the selector's digits in order inside a
// word of the same length — "Dismiss for 7 days" with letters misread). A
// candidate whose digits are other digits ("hello-2.10" for "hello-2.12") is
// a different version and is never clicked in the named one's place.
func (r *Runner) anchorWordsMatched(inst *Instance) bool {
	sel := r.selectorWords()
	if inst == nil || inst.Anchor == nil || len(sel) == 0 {
		return false
	}
	hay := readerNorm(inst.Anchor.DetailString("line") + " " + inst.Anchor.DetailString("text") + " " + inst.Anchor.DetailString("word"))
	hw := strings.Fields(hay)
	if len(hw) == 0 {
		return false
	}
	anch := anchoredTokens(sel, hw)
	for i, w := range sel {
		if !hasDigit(w) {
			continue
		}
		if anch[i] {
			continue
		}
		want := readerNorm(w)
		found := false
		for _, h := range hw {
			if h == want {
				found = true
				break
			}
		}
		if !found {
			return false
		}
	}
	return true
}

// phraseMatch reports whether the instance's own text reads the selector's
// words in order as one phrase ("hello-2.12.tar.gz"): the exact item named,
// not merely some of its words.
func (r *Runner) phraseMatch(inst *Instance) bool {
	if inst == nil || inst.Anchor == nil {
		return false
	}
	sel := r.selectorWords()
	if len(sel) == 0 {
		return false
	}
	rawHay := inst.Anchor.DetailString("line") + " " + inst.Anchor.DetailString("text") + " " + inst.Anchor.DetailString("word")
	if ver := requestedVersion(sel); ver != "" && rowVersionScore(rawHay, ver) > 0 {
		return true
	}
	hay := readerNorm(rawHay)
	phrase := readerNorm(strings.Join(sel, " "))
	if phrase != "" && strings.Contains(hay, phrase) {
		return true
	}
	// Leading action words of the selector ("download hello 2 12 tar gz") are
	// the request's verb or label, not text of the link: the rest of the
	// selector in order is the phrase.
	cut := 0
	for cut < len(sel) && actionWords_[strings.ToLower(sel[cut])] {
		cut++
	}
	if cut > 0 && cut < len(sel) {
		rest := readerNorm(strings.Join(sel[cut:], " "))
		if rest != "" && strings.Contains(hay, rest) {
			return true
		}
		// The reader mangles the words of a link drawn over an underline
		// ("which-2.23.tar.gz" read as "wmhich-2-23-t''r-M", the tarball's
		// "tar.gz" coming apart letter by letter) while the version's digits
		// are read right. A link whose own reading carries every digit word
		// of the name, as whole words in order, and one of its words is the
		// selector's word (read right or a letter or two off) is that item:
		// another version carries other digits (which-2.25 is not 2.23).
		own := readerNorm(inst.Anchor.DetailString("text") + " " + inst.Anchor.DetailString("word"))
		if anchoredNameMatch(sel[cut:], own) {
			return true
		}
	}
	return false
}

// anchoredNameMatch reports whether the link's own reading (its words, as
// the letter reader read them) carries the name a versioned selector gives:
// every digit word of the name is a whole word of the reading, in order, and
// at least one of the name's own words (four letters or more) is among the
// reading's words — the same word or one the reader got a letter or two
// wrong ("wmhich" for "which"). Other versions ("which-2.25", "hello-2.12.3")
// carry other digits and never match.
func anchoredNameMatch(selRest []string, own string) bool {
	words := strings.Fields(own)
	if len(words) == 0 {
		return false
	}
	digits, j := 0, 0
	for _, s := range selRest {
		// A version's digits are the raw selector words ("12"): readerNorm
		// folds a 1 into an i ("i2"), and the reading's own words carry the
		// same fold, so the raw word says which tokens are digits and the
		// normalized one is what is compared.
		if !allDigits(strings.TrimSpace(s)) {
			continue
		}
		w := readerNorm(s)
		digits++
		found := false
		for ; j < len(words); j++ {
			if words[j] == w {
				found = true
				j++
				break
			}
		}
		if !found {
			return false
		}
	}
	if digits == 0 {
		return false
	}
	for _, s := range selRest {
		if allDigits(strings.TrimSpace(s)) || actionWords_[strings.ToLower(s)] {
			continue
		}
		w := readerNorm(s)
		if len([]rune(w)) < 4 {
			continue
		}
		for _, h := range words {
			if h == w || wordReadAs(w, h) {
				return true
			}
		}
	}
	return false
}

// scrollPageDown scrolls the page of the browser shown down (the wheel over
// the page area below the toolbar), so a link below the fold can be read. It
// reports whether the scroll was sent.
func (r *Runner) scrollPageDown(ctx context.Context, obs *Observation) bool {
	if r.deps.Actuator == nil || obs == nil {
		return false
	}
	wins := r.browserWindows(obs)
	if len(wins) == 0 {
		return false
	}
	w := wins[0]
	for _, ww := range wins[1:] {
		if ww.Active {
			w = ww
		}
	}
	cx := w.X + w.Width/2
	cy := w.Y + w.Height*3/4 // in the page area, below the toolbar
	// Scroll's amount is positive UP and negative DOWN (the wheel convention
	// the rest of the engine uses: act.scroll sends -3 for "scroll down",
	// the file manager -4 down and +8 back to the top): +6 here scrolled a
	// page already at the top further up — nothing moved — so a link below
	// the fold ("which-2.23.tar.gz" 13 rows down ftp.gnu.org/gnu/which/)
	// was never reached.
	if err := r.deps.Actuator.Scroll(ctx, cx, cy, -6); err != nil {
		return false
	}
	r.event("act", "web.page", "", fmt.Sprintf("scrolled the page of %q down to look for the named link below the fold", w.Title))
	return true
}

// anchoredTokens returns the selector words matched by an anchor: a selector
// word with a digit ("7", "sha512", "6.1.197") read reliably in the page's
// words — the digits the reader got are the selector's digits in order, the
// word has nearly its length — and the selector words on both sides of it
// found beside it on the page by their length (a misread word keeps its
// length). The words are indexes into sel.
func anchoredTokens(sel []string, hw []string) map[int]bool {
	out := map[int]bool{}
	if len(hw) == 0 {
		return out
	}
	nsw := make([]string, len(sel))
	for i, w := range sel {
		nsw[i] = readerNorm(w)
	}
	// A word beside the anchor is looked for within two page words of it:
	// close enough that "tarball" six words further along a row is not the
	// word the prompt wrote beside the digit.
	span := 2
	ver := requestedVersion(sel)
	for ai, raw := range sel {
		sa := anchorDigits(raw)
		if sa == "" {
			continue
		}
		for hi, h := range hw {
			if !anchorWordMatch(raw, h) {
				continue
			}
			// A version's anchor carries its digits whole: the reader may
			// drop one ("197" read as "i97"), never most of it — the "7"
			// left of "(kgL7]" (6.18.71 garbled) is not 197. Other anchors
			// (a checksum's "sha512" read "shmi2") keep the looser match.
			if ver != "" && len(sa)-len(anchorDigits(h)) > 1 {
				continue
			}
			found := map[int]bool{}
			// The anchor's neighbours on each side: a selector word's length
			// beside the anchor on the page, close by (the page may hold a
			// word the prompt's tokens leave out — "for" in "Dismiss for 7
			// days"), each page word used once.
			find := func(j, from, bound, step int) {
				if j < 0 || j >= len(sel) || len([]rune(nsw[j])) < 3 {
					return
				}
				for i := from; i >= 0 && i < len(hw); i += step {
					if (step < 0 && i < bound) || (step > 0 && i > bound) {
						break
					}
					if found[-(i+1)] || i == hi {
						continue
					}
					if len([]rune(nsw[j])) == len([]rune(hw[i])) {
						found[j] = true
						found[-(i + 1)] = true
						return
					}
				}
			}
			for k := 1; ai-k >= 0; k++ {
				find(ai-k, hi-1, max(0, hi-span), -1)
			}
			for k := 1; ai+k < len(sel); k++ {
				find(ai+k, hi+1, min(len(hw)-1, hi+span), 1)
			}
			// A single digit ("7") is a short anchor: it counts only with a
			// word beside it of the prompt's length — a 7 in an unrelated row
			// is not the banner.
			if len(sa) == 1 {
				neighbours := 0
				for j := range found {
					if j >= 0 {
						neighbours++
					}
				}
				if neighbours == 0 {
					continue
				}
			}
			out[ai] = true
			for j := range found {
				if j >= 0 {
					out[j] = true
				}
			}
		}
	}
	return out
}

// anchorWordMatch reports whether a page word (as the letter reader read it)
// is the selector word that carries an anchor: the digits the reader got are
// the selector's digits in order (the reader may drop one or read it wrong),
// the word has nearly its length; a one-digit anchor is that digit exactly.
func anchorWordMatch(selRaw, hayWord string) bool {
	sa := anchorDigits(selRaw)
	if sa == "" {
		return false
	}
	hd := anchorDigits(hayWord)
	if hd == "" {
		return false
	}
	if len(sa) == 1 {
		return hd == sa
	}
	if len([]rune(hayWord)) < 3 || abs64(len([]rune(hayWord))-len([]rune(readerNorm(selRaw)))) > 2 {
		return false
	}
	return isSubsequence(hd, sa)
}

// isSubsequence reports whether every rune of a appears in b in order.
func isSubsequence(a, b string) bool {
	ar, br := []rune(a), []rune(b)
	j := 0
	for _, r := range br {
		if j < len(ar) && r == ar[j] {
			j++
		}
	}
	return j == len(ar)
}

// anchorDigits is the digit run of a word ("sha512" → "512", "6.1.197" → "61197").
func anchorDigits(s string) string {
	var b strings.Builder
	for _, r := range s {
		if r >= '0' && r <= '9' {
			b.WriteRune(r)
		}
	}
	return b.String()
}

// pageClick reports whether the action clicks (or double-clicks) an element
// of the web page the browser shows: a link, a button, a text block of it.
func (r *Runner) pageClick(res *Resolution, inst *Instance) bool {
	if res == nil {
		return false
	}
	if inst != nil && r.s.graph.IsA(inst.ConceptID, "web.page.element") {
		return true
	}
	return r.s.graph.IsA(res.ActOn, "web.page.element") || r.s.graph.IsA(res.ConceptID, "web.page.element") ||
		r.s.graph.IsA(res.ActOn, "web.page") || r.s.graph.IsA(res.ConceptID, "web.page")
}

// isPageDownload reports whether a click on the page is a download: an
// act.download of a page link, or a click on a page element whose label (the
// request's selector or the page's own reading of it) names a download or a
// file. A download does not change the page; the file lands in Downloads.
func (r *Runner) isPageDownload(res *Resolution, inst *Instance) bool {
	if !r.pageClick(res, inst) {
		return false
	}
	if res.ActionID == "act.download" {
		return true
	}
	if res.ActionID != "act.click" && res.ActionID != "act.double-click" {
		return false
	}
	words := append([]string{}, r.selectorWords()...)
	if inst != nil && inst.Anchor != nil {
		words = append(words, inst.Anchor.DetailString("text"), inst.Anchor.DetailString("word"), inst.Anchor.DetailString("line"))
		if inst.Anchor.DetailBool("file") {
			return true
		}
	}
	for _, w := range words {
		for _, f := range Tokenize(strings.ToLower(w)) {
			switch f {
			case "download", "downloads", "downloading", "fetch":
				return true
			}
		}
	}
	return false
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
	// The reader may split a word in two ("Ab'but" → "ab but"): compare the
	// word against the hay with its spaces taken out.
	if hc := strings.ReplaceAll(hay, " ", ""); hc != hay && hc != "" {
		if strings.Contains(hc, w) {
			return true
		}
		if len(w) >= 4 && abs64(len(hc)-len(w)) <= 1 && editDistance(hc, w) <= 1 {
			return true
		}
	}
	for _, h := range strings.Fields(hay) {
		if len(w) >= 5 && abs64(len(h)-len(w)) <= 2 && editDistance(h, w) <= min(2, len(w)/4) {
			return true
		}
		if len(w) >= 4 && len(h) >= 3 && (strings.HasPrefix(h, w) || strings.HasPrefix(w, h)) {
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
		// The browser writes a download under a temporary name (.crdownload
		// in Chromium, .part elsewhere) while it comes: the download has
		// started and its file is landing there — the file the person asked
		// for is the name without that suffix. Chromium names a download it
		// has not settled yet "Unconfirmed NNNN": that is no file name — wait
		// for the real name.
		low := strings.ToLower(e.Name())
		base := e.Name()
		for _, suf := range []string{".crdownload", ".part", ".download"} {
			if strings.HasSuffix(low, suf) && len(base) > len(suf) {
				base = base[:len(base)-len(suf)]
				if strings.HasPrefix(strings.ToLower(base), "unconfirmed") {
					continue
				}
				return filepath.Join(dir, base), true
			}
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
// ignored), tolerating the letter reader's confusions ("exampIe.com"). A
// site named by an IP address or a local host ("127.0.0.1:8001",
// "localhost:8000", "r4a.test:8001") is matched on its own host and port —
// the reader's l→i/1→i rule would turn an IP address into nonsense.
func siteShownMatches(shown, want string) bool {
	sa, sb := siteHostOf(shown), siteHostOf(want)
	if sa != "" && sb != "" && (isIPOrLocalSite(sa) || isIPOrLocalSite(sb)) {
		return sameIPHost(sa, sb)
	}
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
	if sameSiteHost(a, b) {
		return true
	}
	// A subdomain is still the site: the browser shows www.freebsd.org for
	// freebsd.org (and the reader misreads the leading "www." as "warw." and
	// the host as "warw.vikipedia.org"), and a site's download.* host is the
	// same site. The extra part must be the first label only: "notexample.com"
	// is not a subdomain of example.com. The rest of the host is read with the
	// same misread tolerance as a whole host — the reader's misreads do not
	// stop at the first dot.
	if i := strings.IndexByte(a, '.'); i > 0 && i <= 10 {
		if rest := a[i+1:]; rest != "" && sameSiteHost(rest, b) {
			return true
		}
	}
	return false
}

// siteHostOf is the host an address reading names: lower-cased, without
// scheme or path, a leading "www." dropped and no trailing dot. A port stays
// ("127.0.0.1:8001", "r4a.test:8001").
func siteHostOf(s string) string {
	s = strings.ToLower(strings.TrimSpace(s))
	if i := strings.Index(s, "://"); i >= 0 {
		s = s[i+3:]
	}
	if i := strings.IndexAny(s, "/?#"); i >= 0 {
		s = s[:i]
	}
	s = strings.TrimPrefix(s, "www.")
	return strings.Trim(s, ".")
}

// isIPOrLocalSite reports whether a host is an IP address, "localhost", or
// one of those with a port: a site whose name is its host, not a domain
// name a person spells ("127.0.0.1:8001", "192.168.1.10", "localhost:8000").
func isIPOrLocalSite(host string) bool {
	h := host
	if i := strings.LastIndexByte(h, ':'); i >= 0 {
		h = h[:i]
	}
	return isIPv4Host(h) || h == "localhost"
}

// splitHostPort splits "host:port" (the port is "" when none is written).
func splitHostPort(host string) (string, string) {
	if i := strings.LastIndexByte(host, ':'); i >= 0 {
		return host[:i], host[i+1:]
	}
	return host, ""
}

// sameIPHost reports whether two IP/local hosts name the same site: the same
// host and, when both name a port, the same port (the address bar shows
// "127.0.0.1:8001" for http://127.0.0.1:8001/). An IP host is matched as a
// whole — "192.168.1.1" is not "192.168.1.10" — with only the letter
// reader's digit lookalikes forgiven ("l"/"I" for "1", "O" for "0").
func sameIPHost(a, b string) bool {
	if a == b {
		return true
	}
	ha, pa := splitHostPort(a)
	hb, pb := splitHostPort(b)
	if siteDigits(ha) != siteDigits(hb) {
		return false
	}
	// A port is part of the site: a host on another port is another server.
	if pa != "" && pb != "" && siteDigits(pa) != siteDigits(pb) {
		return false
	}
	return true
}

// siteDigits folds the letters the letter reader mistakes for digits at the
// small size of an address bar ("l"/"I" for "1", "O" for "0").
func siteDigits(s string) string {
	return strings.Map(func(r rune) rune {
		switch r {
		case 'o':
			return '0'
		case 'i', 'l':
			return '1'
		case 'z':
			return '2'
		case 's':
			return '5'
		case 'b':
			return '8'
		case 'g':
			return '9'
		}
		return r
	}, strings.ToLower(s))
}

// sameSiteHost reports whether two host names (already lower-cased by
// siteShownMatches) name the same site, allowing for the letter reader's
// misreads: one wrong or missing letter on a short name ("vikipedia.org",
// "exampIe.com"), two on a long one where the reader drops a letter too
// ("fmebsd.org" for "freebsd.org"), and one wrong letter in a TLD nobody uses
// ("fmebsd.ofg"). Another site is never matched: "example.org" is 3 letters
// from "example.com".
func sameSiteHost(a, b string) bool {
	if a == "" || b == "" {
		return false
	}
	if a == b {
		return true
	}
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

// textRows trims a label rectangle to its text rows: against the label's
// dominant colour, the rows whose ink covers a part of the width (glyphs:
// a few percent to most of it) — a solid row (a tab's shaded edge) or an
// empty one is not text. The trimmed rectangle keeps the label's columns.
func textRows(px *Pixels, r Rect) Rect {
	if r.W() < 8 || r.H() < 4 {
		return r
	}
	samples := make([]rgb, 0, 64)
	for y := r.Y0; y < r.Y1; y += max(1, r.H()/8) {
		for x := r.X0; x < r.X1; x += max(1, r.W()/16) {
			samples = append(samples, px.At(x, y))
		}
	}
	bg := regionColor(px, r)
	if cs := dominantOf(samples, 24); cs.Share >= 0.3 {
		bg = cs.Color
	}
	y0, y1 := -1, -1
	for y := r.Y0; y < r.Y1; y++ {
		n := 0
		for x := r.X0; x < r.X1; x++ {
			if dist(px.At(x, y), bg) > 40 {
				n++
			}
		}
		frac := float64(n) / float64(r.W())
		if frac >= 0.02 && frac <= 0.85 {
			if y0 < 0 {
				y0 = y
			}
			y1 = y
		}
	}
	if y0 < 0 || y1 <= y0 {
		return r
	}
	return Rect{X0: r.X0, Y0: max(r.Y0, y0-1), X1: r.X1, Y1: min(r.Y1, y1+2)}
}
