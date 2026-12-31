package conceptspace

import (
	"context"
	"sort"
	"strings"
	"time"
)

// The calculator's own parts: its display — the upper part of its window,
// above the number pad — is where its state shows. The concept space says
// where it is (desktop.calculator has-part calc.display, rel.top, the upper
// share of the window, above the number pad); this prober proposes it there
// on every calculator the window manager names.
type calculatorPartsProber struct{}

func (calculatorPartsProber) ID() string      { return "pixel.calculator-parts" }
func (calculatorPartsProber) Kind() string    { return "pixel" }
func (calculatorPartsProber) Needs() []string { return []string{"desktop.calculator"} }
func (calculatorPartsProber) Desc() string {
	return "Proposes the calculator's display where the concept space puts it: the upper part of a calculator's window, above its number pad."
}

func (p calculatorPartsProber) Probe(ctx context.Context, obs *Observation, px *Pixels, scope Scope) ([]*Evidence, error) {
	if scope.Space == nil {
		return nil, nil
	}
	// What the concept space says of the display: which share of the
	// calculator it is (when the pad is not made out yet).
	share := 0.45
	for _, e := range scope.Space.Graph().Out("desktop.calculator", RelHasPart) {
		if e.To == "calc.display" {
			if v := e.MetaFloat("share"); v > 0.1 && v < 0.9 {
				share = v
			}
		}
	}
	var out []*Evidence
	seen := map[Rect]bool{}
	for _, c := range obs.Evidence("desktop.calculator") {
		if c.Conf < 0.5 || c.Rect.Area() < 200*150 || seen[c.Rect] {
			continue
		}
		win := c.Rect
		// The window as the window manager bounds it, when it lists one here.
		for _, w := range x11WindowsOf(obs) {
			if w.app() && w.rect().IoU(win) > 0.6 {
				win = w.rect()
				break
			}
		}
		header := 34
		pad, n := Rect{}, 0
		for d := 0; d <= 9; d++ {
			for _, b := range obs.Evidence("desktop.button-digit-" + itoa(d)) {
				if win.ContainsRect(b.Rect) {
					if n == 0 {
						pad = b.Rect
					} else {
						pad = Rect{X0: min(pad.X0, b.Rect.X0), Y0: min(pad.Y0, b.Rect.Y0), X1: max(pad.X1, b.Rect.X1), Y1: max(pad.Y1, b.Rect.Y1)}
					}
					n++
				}
			}
		}
		// The menu bar (File, Edit, View…) is a row of small labels just under
		// the header: it is the window's menu bar, and the display is below it.
		// The reader reads the row either as one label ("File Edit View
		// Calculator Help") or as one per menu: a row is the menu bar when it
		// holds several labels or one wide one. Only the row right under the
		// header counts: in a tall (resized) window the memory row's MS, MR,
		// M+ lie within the window's upper quarter too, and they are keys.
		top := win.Y0 + header
		var menuLabels []Rect
		menuWords := 0
		for _, l := range obs.Evidence("desktop.label") {
			// The row of menu names is taken inside the window: a label the
			// reader merged across a neighboring window's menu row (two
			// windows side by side) still marks this window's menu bar.
			lr := l.Rect.Intersection(win)
			if l.Rect.H() > 16 || lr.Empty() || lr.H() > 16 || lr.W() < 10 {
				continue
			}
			if l.Rect.Y0 >= win.Y0+header-4 && l.Rect.Y1 <= win.Y0+header+40 {
				menuLabels = append(menuLabels, lr)
				menuWords += countMenuWords(l.DetailString("text"))
			}
		}
		now := time.Now()
		if len(menuLabels) > 0 {
			mb := menuLabels[0]
			for _, lr := range menuLabels[1:] {
				mb = Rect{X0: min(mb.X0, lr.X0), Y0: min(mb.Y0, lr.Y0), X1: max(mb.X1, lr.X1), Y1: max(mb.Y1, lr.Y1)}
			}
			// A row is the menu bar when it holds several labels or one wide
			// one (a row read as one label, or as one per menu), or when its
			// words are menu names ("File Edit View Calculator Help" on a
			// window so wide that the row is under 40% of it).
			if len(menuLabels) >= 3 || mb.W() >= win.W()*40/100 || menuWords >= 2 {
				bar := Rect{X0: win.X0 + 2, Y0: mb.Y0 - 5, X1: win.X1 - 2, Y1: mb.Y1 + 5}.Clamp(obs.W, obs.H)
				out = append(out, &Evidence{ConceptID: "ui.menu-bar", ProberID: p.ID(), Conf: 0.85, Rect: bar, At: now,
					Details: map[string]any{"static": true, "shape": "rectangle", "shapeConf": 0.7, "contentRect": rectDetails(mb), "note": "a row of menu names under the window's header", "via": "desktop.window"}})
				top = max(top, mb.Y1+4)
			}
		}
		bottom := win.Y0 + header + int(float64(win.H())*share)
		if bottom <= top+20 {
			bottom = min(win.Y1, top+int(float64(win.H())*share))
		}
		conf := 0.7
		note := "the calculator's upper part under its menu bar (the share the concept space gives it)"
		if n >= 3 && pad.Y0-6 > top+20 {
			bottom = pad.Y0 - 6
			conf = 0.9
			note = "under the menu bar, above the number pad, as the concept space places it"
		}
		// The display is the light box under the menu bar: its rows are light
		// (the digits on it are ink), down to the box's border line or to the
		// first label of the toolbar below it.
		box := Rect{X0: win.X0 + 6, Y0: top, X1: win.X1 - 6, Y1: min(win.Y1, bottom)}.Clamp(obs.W, obs.H)
		// A display is lighter than the window's body (galculator's white
		// display on its light-grey body). The first band of rows under the
		// header that is mostly lighter than the body is the display box —
		// also when the menu row above it was not read as a label (small grey
		// menu words on a wide window), where the body's own colour reads as
		// "light" as the display does. The band stops at the box's border or
		// at the first key below it.
		found := false
		bodyR := Rect{X0: win.X0 + win.W()/4, Y0: win.Y0 + win.H()/2, X1: win.X1 - win.W()/4, Y1: win.Y1 - win.H()/16}.Clamp(obs.W, obs.H)
		if body := px.RectEstimate(bodyR, 48, 16).Color; int(body.R)+int(body.G)+int(body.B) >= 450 {
			bodySum := int(body.R) + int(body.G) + int(body.B)
			lighter := func(x, y int) bool {
				c := px.At(x, y)
				return int(c.R)+int(c.G)+int(c.B) >= bodySum+12
			}
			lightRow := func(y int) bool {
				n, ok := 0, 0
				for x := win.X0 + 8; x < win.X1-8; x += 6 {
					n++
					if lighter(x, y) {
						ok++
					}
				}
				return ok*10 >= n*6
			}
			y0 := -1
			for y := max(win.Y0+header-8, win.Y0); y < min(win.Y1-20, box.Y1); y++ {
				if lightRow(y) {
					y0 = y
					break
				}
			}
			if y0 >= 0 {
				y1 := y0
				for y := y0; y < win.Y1-4 && lightRow(y); y++ {
					y1 = y + 1
				}
				if y1-y0 >= 20 {
					// The box's sides on a row just inside it, above the
					// digits (which sit lower in the box).
					yy := y0 + min(3, (y1-y0)/5)
					x0, x1 := win.X1, win.X0
					for x := win.X0 + 2; x < win.X1-2; x++ {
						if lighter(x, yy) {
							x0 = min(x0, x)
							x1 = max(x1, x+1)
						}
					}
					if x1-x0 >= 60 {
						box = Rect{X0: x0, Y0: y0, X1: x1, Y1: y1}.Clamp(obs.W, obs.H)
						found = true
						conf = max(conf, 0.85)
						note = "the light display box under the header (lighter than the window's body)"
					}
				}
			}
		}
		if !found {
			bg := px.RectEstimate(Rect{X0: box.X0 + 8, Y0: box.Y0 + 2, X1: box.X1 - 8, Y1: min(box.Y1, box.Y0+40)}, 32, 32).Color
			rowLight := func(y int) bool {
				n, ok := 0, 0
				for x := box.X0 + 4; x < box.X1-4; x += 2 {
					n++
					if dist(px.At(x, y), bg) <= 22 {
						ok++
					}
				}
				return ok*100 >= n*55
			}
			end := box.Y0
			for y := box.Y0; y < box.Y1; y++ {
				if rowLight(y) {
					end = y + 1
					continue
				}
				if end-box.Y0 >= 20 {
					break // a border line or the toolbar under the display
				}
				end = y + 1
			}
			for _, l := range obs.Evidence("desktop.label") {
				if l.Rect.Y0 > box.Y0+20 && l.Rect.Y0 < end && win.ContainsRect(l.Rect) && l.Rect.H() <= 13 {
					end = min(end, l.Rect.Y0-3) // the toolbar's first label
				}
			}
			if end-box.Y0 >= 24 {
				box.Y1 = end
			}
			if inner := lightBoxWithin(px, Rect{X0: box.X0, Y0: box.Y0, X1: box.X1, Y1: min(box.Y1, box.Y0+16)}); inner.W() >= 60 {
				box.X0, box.X1 = inner.X0, inner.X1
			}
		}
		if box.W() < 60 || box.H() < 24 || seen[box] {
			continue
		}
		seen[box], seen[c.Rect] = true, true
		// The display is the light box the digits sit in, inside that part.
		if !found {
			if inner := lightBoxWithin(px, box); inner.W() >= 60 && inner.H() >= 20 {
				box = inner
			}
		}
		// The number pad is the rest of the window below the display: where
		// digits are what the keys show (above it, the menu and the toolbar
		// show letters).
		padBox := Rect{X0: win.X0 + 6, Y0: min(win.Y1-20, box.Y1+4), X1: win.X1 - 6, Y1: win.Y1 - 6}.Clamp(obs.W, obs.H)
		if padBox.H() >= 24 {
			out = append(out, &Evidence{ConceptID: "desktop.number-pad", ProberID: p.ID(), Conf: 0.8, Rect: padBox, At: now,
				Details: map[string]any{"static": true, "shape": "rectangle", "shapeConf": 0.7, "contentRect": rectDetails(padBox), "note": "the calculator's part below its display: the keys"}})
		}
		out = append(out, &Evidence{ConceptID: "calc.display", ProberID: p.ID(), Conf: conf, Rect: box, At: now,
			Details: map[string]any{"static": true, "shape": "rectangle", "shapeConf": 0.8, "contentRect": rectDetails(box), "note": note, "via": "desktop.calculator"}})
	}
	sort.SliceStable(out, func(i, j int) bool { return out[i].Conf > out[j].Conf })
	return out, nil
}

// countMenuWords counts the menu names a label's text holds (the usual
// menu bar words of a program's window).
func countMenuWords(text string) int {
	n := 0
	low := strings.ToLower(text)
	for _, w := range []string{"file", "edit", "view", "help", "calculator", "options", "settings", "window", "go", "bookmarks", "tools", "format", "insert", "history", "bookmarks"} {
		if strings.Contains(low, w) {
			n++
		}
	}
	return n
}

// lightBoxWithin is the largest light rectangle inside r: a display is a
// light box; the rows and columns of r that are mostly its own color.
func lightBoxWithin(px *Pixels, r Rect) Rect {
	bg := px.RectEstimate(r, 32, 32).Color
	if int(bg.R)+int(bg.G)+int(bg.B) < 450 {
		return Rect{} // not a light area: leave the part as it is
	}
	same := func(x, y int) bool { return dist(px.At(x, y), bg) <= 18 }
	rowOK := func(y int) bool {
		n, ok := 0, 0
		for x := r.X0; x < r.X1; x += 4 {
			n++
			if same(x, y) {
				ok++
			}
		}
		return ok*10 >= n*8
	}
	colOK := func(x int) bool {
		n, ok := 0, 0
		for y := r.Y0; y < r.Y1; y += 4 {
			n++
			if same(x, y) {
				ok++
			}
		}
		return ok*10 >= n*6
	}
	y0, y1 := r.Y0, r.Y1
	for y0 < y1 && !rowOK(y0) {
		y0++
	}
	for y1 > y0 && !rowOK(y1-1) {
		y1--
	}
	x0, x1 := r.X0, r.X1
	for x0 < x1 && !colOK(x0) {
		x0++
	}
	for x1 > x0 && !colOK(x1-1) {
		x1--
	}
	return Rect{X0: x0, Y0: y0, X1: x1, Y1: y1}
}
