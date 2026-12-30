package conceptspace

import (
	"context"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"time"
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
		out = append(out, p.readWindow(ctx, s, obs, px, wr)...)
	}
	return out, nil
}

// browserChromeRows splits the text lines in the top of a browser window into
// the rows a person sees: the window title (a centered line in the title
// bar), the tab strip (the row of tab labels just under it, one per open
// page) and the small marks among them (the new-tab "+", a tab's close "x").
// It returns the bottom of the title bar, the tab labels (left to right) and
// the small marks.
func browserChromeRows(labels, headers []*Evidence, wr Rect) (titleBottom int, tabs, marks []*Evidence) {
	if wr.W() < 200 {
		return wr.Y0 + 30, nil, nil
	}
	// The window title: a line centered in the top of the window (the title
	// bar is about 28 px high; a tab label is left-aligned, not centered).
	titleBottom = 0
	var title Rect
	centerX := wr.X0 + wr.W()/2
	for _, l := range labels {
		r := l.Rect
		cx, _ := r.Center()
		if !wr.ContainsPoint(cx, r.Y0+1) || r.Y0 > wr.Y0+24 || r.H() > 36 || r.W() > wr.W()*2/3 {
			continue
		}
		if abs64(cx-centerX) > wr.W()/5 {
			continue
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
	// The toolbar under the tabs: a wide line (the address bar's row) below
	// the tab band.
	toolbarTop := wr.Y1
	for _, l := range labels {
		r := l.Rect
		cx, cy := r.Center()
		if !wr.ContainsPoint(cx, cy) || cy > wr.Y0+150 {
			continue
		}
		if r.Y0 <= titleBottom+18 {
			continue // the title or the tab strip row itself
		}
		if r.W() >= wr.W()*45/100 && r.H() <= 40 && r.Y0 < toolbarTop {
			toolbarTop = r.Y0
		}
	}
	maxY := titleBottom + 48
	if toolbarTop < maxY {
		maxY = toolbarTop
	}
	var cands []*Evidence
	for _, l := range labels {
		r := l.Rect
		cx, cy := r.Center()
		if !wr.ContainsPoint(cx, cy) || r.Y0 < max(wr.Y0, titleBottom-4) || cy > maxY || r.H() < 6 || r.W() < 8 {
			continue
		}
		if !title.Empty() && (title.ContainsRect(r) || r.IoU(title) >= 0.4) {
			continue
		}
		if toolbarTop < wr.Y1 && r.Y0 >= toolbarTop-2 {
			continue
		}
		cands = append(cands, l)
	}
	// Small marks (a tab's close "x", the new-tab "+") are not tabs.
	var big []*Evidence
	for _, l := range cands {
		r := l.Rect
		if r.W() <= 26 && r.H() <= 26 {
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
		best := a
		for j := i + 1; j < len(kept); j++ {
			if used[j] {
				continue
			}
			b := kept[j]
			if a.Rect.Overlaps(b.Rect) && (a.Rect.IoU(b.Rect) > 0.05 || a.Rect.ContainsRect(b.Rect) || b.Rect.ContainsRect(a.Rect)) {
				used[j] = true
				if b.Rect.W() > best.Rect.W() {
					best = b
				}
			}
		}
		tabs = append(tabs, best)
	}
	sort.SliceStable(tabs, func(i, j int) bool { return tabs[i].Rect.X0 < tabs[j].Rect.X0 })
	return titleBottom, tabs, marks
}

// readWindow reads one browser window's chrome: tabs, new-tab button, address
// bar (and the site it shows) and the page area below them.
func (p browserChromeProber) readWindow(ctx context.Context, s *Space, obs *Observation, px *Pixels, wr Rect) []*Evidence {
	var out []*Evidence
	// The text lines in the top of the window: the title bar's own title,
	// the tab strip under it, then the toolbar (the address bar).
	_ = s.ensureEvidence(ctx, obs, "desktop.window-header", 0)
	_ = s.ensureEvidence(ctx, obs, "desktop.label", 0)
	vocab := s.words()
	titleBottom, tabLabels, marks := browserChromeRows(obs.Evidence("desktop.label"), obs.Evidence("desktop.window-header"), wr)
	var tabRects []Rect
	var newTab *Evidence
	var tabs []*Evidence
	for _, l := range tabLabels {
		r := l.Rect
		tabs = append(tabs, &Evidence{ConceptID: "browser.tab", ProberID: p.ID(), Conf: 0.75, Rect: r, At: time.Now(),
			Details: map[string]any{"contentRect": rectDetails(r), "note": "a tab of the browser's tab strip"}})
		tabRects = append(tabRects, r)
	}
	for _, l := range marks {
		r := l.Rect
		// A small mark among the tabs: the new-tab button (a "+") at the end
		// of the strip, or a tab's close "x".
		rd := readLine(px, r.Pad(2), vocab)
		txt := strings.TrimSpace(rd.Text)
		if strings.Contains(txt, "+") {
			nr := r.Pad(4).Clamp(obs.W, obs.H)
			newTab = &Evidence{ConceptID: "browser.tab-new-button", ProberID: p.ID(), Conf: 0.85, Rect: nr, At: time.Now(),
				Details: map[string]any{"text": "+", "contentRect": rectDetails(r), "note": "the new-tab button at the right end of the tabs"}}
		}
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
		cx, cy := r.Center()
		if !wr.ContainsPoint(cx, cy) || r.Y0 < tabBottom-6 || cy > tabBottom+110 || r.Y1 > titleBottom+170 || r.W() < 20 {
			continue
		}
		rd := readLine(px, r.Pad(2), vocab)
		if txt := strings.TrimSpace(rd.Text); txt != "" {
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
		bar := Rect{X0: wr.X0 + 2, Y0: y0 - 4, X1: wr.X1 - 2, Y1: y1 + 4}.Clamp(obs.W, obs.H)
		out = append(out, &Evidence{ConceptID: "browser.tab-bar", ProberID: p.ID(), Conf: 0.75, Rect: bar, At: time.Now(),
			Details: map[string]any{"shape": "rectangle", "shapeConf": 0.8, "note": "the row of browser tabs under the title bar"}})
		out = append(out, tabs...)
		if newTab != nil {
			out = append(out, newTab)
		}
	}
	// The address bar: the field around the address text.
	var urlBar Rect
	if urlLabel != nil {
		urlBar = addressField(px, *urlLabel, wr)
		if urlBar.Area() == 0 {
			urlBar = urlLabel.Pad(6).Clamp(obs.W, obs.H)
		}
		out = append(out, &Evidence{ConceptID: "browser.url-bar", ProberID: p.ID(), Conf: 0.85, Rect: urlBar, At: time.Now(),
			Details: map[string]any{"shape": "rectangle", "shapeConf": 0.8, "text": address, "url": address, "site": site,
				"contentRect": rectDetails(*urlLabel), "note": "the address bar: the field showing the page's address"}})
		// The site shown is on screen: its address is written in the bar (an
		// empty address bar — a new tab — shows no site yet).
		if site != "" {
			out = append(out, &Evidence{ConceptID: "web.site", ProberID: p.ID(), Conf: 0.85, Rect: urlBar, At: time.Now(),
				Details: map[string]any{"site": site, "domain": site, "url": address, "text": address,
					"contentRect": rectDetails(*urlLabel), "note": "the site shown in the browser's address bar"}})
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
	return "Reads the text of the page a browser shows and finds its links: the coloured words that open or download something."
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
	bands := textBands(px, page, bg)
	if len(bands) == 0 {
		return nil, nil
	}
	vocab := s.words()
	tp := textProber{}
	var out []*Evidence
	read := 0
	for _, band := range bands {
		if ctx.Err() != nil {
			return out, ctx.Err()
		}
		if band.H() < 6 {
			continue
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
		for _, wb := range wordBoxes {
			word := strings.Trim(wb.text, "()[]{}<>.,;:!?'\"")
			if len([]rune(word)) < 3 {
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
// names a file is a download link.
func (r *Runner) instanceTextMatch(inst *Instance) int {
	if inst == nil || inst.Anchor == nil {
		return 0
	}
	sel := r.selectorWords()
	if len(sel) == 0 {
		return 0
	}
	hay := strings.ToLower(inst.Anchor.DetailString("line") + " " + inst.Anchor.DetailString("text") + " " + inst.Anchor.DetailString("word"))
	if hay == "" {
		return 0
	}
	n := 0
	for _, w := range sel {
		w = strings.ToLower(w)
		if len(w) >= 3 && strings.Contains(hay, w) {
			n++
		}
	}
	if n > 0 && inst.Anchor.DetailBool("file") {
		n++
	}
	return n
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
