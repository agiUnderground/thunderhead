package conceptspace

import (
	"context"
)

// titlebarProber finds windows by their title bar alone. Every window manager
// draws a strip at the top of a window with the title at the left and two to
// four small buttons at the right; a window whose body has the desktop's own
// color (a black terminal on a black desktop) is invisible to the cover and
// frame probers, but its title bar is not. The window's bounds follow from the
// bar: the same width, down to the last row that is not the desktop.
type titlebarProber struct{}

func (titlebarProber) ID() string   { return "pixel.titlebar" }
func (titlebarProber) Kind() string { return "pixel" }
func (titlebarProber) Desc() string {
	return "Finds a window by its title bar: a uniform strip with text at the left and small buttons at the right; the window extends below it to the last row that is not the desktop."
}
func (titlebarProber) Needs() []string { return []string{"desktop.label"} }

func (p titlebarProber) Probe(ctx context.Context, obs *Observation, px *Pixels, scope Scope) ([]*Evidence, error) {
	s := scope.Space
	if s == nil || obs.W < 200 {
		return nil, nil
	}
	// Once per frame: the window probers are reached through many concepts.
	for _, e := range obs.evidence[CWindow] {
		if e.ProberID == p.ID() {
			return nil, nil
		}
	}
	desktop := desktopColor(px, scope)
	var out []*Evidence
	var wins []Rect
	// 1. The header is the top band of a window: for every window any prober
	// placed, its top is the first row that is not the desktop (a candidate may
	// start at the panel above it), that band is its header when it differs
	// from the body under it or shows a few glyphs at its right (buttons), and
	// a desktop-colored gap in the band splits neighbors that were merged.
	// Where windows can begin: under the top panel.
	panelBottom := 28
	for _, pn := range obs.Evidence("desktop.panel") {
		if pn.Rect.Y0 <= 8 && pn.Rect.Y1+2 > panelBottom {
			panelBottom = pn.Rect.Y1 + 2
		}
	}
	// The browser pages on screen: a picture or a paragraph of a page is not
	// a window, however much it looks like a covered patch. Taken before the
	// evidence lock below (pageAreas reads evidence).
	areas := pageAreas(obs, s.graph)
	var fixed []Rect
	for _, w := range obs.evidenceAll(CWindow) {
		if w.Rect.H() < 80 || w.Rect.W() < 120 || w.DetailString("from") == "titlebar" && w.Rect.Y0 > 2 {
			continue // already placed from its own title bar
		}
		if w.Rect.W() >= obs.W*19/20 && w.Rect.H() >= obs.H*3/5 {
			continue // the whole screen is not a window candidate
		}
		if w.ProberID != "x11.windows" && rectInAreas(w.Rect, areas) {
			continue // a picture or paragraph of the page a browser shows is not a window
		}
		parts := []Rect{w.Rect}
		if w.Rect.W() > 400 {
			parts = splitAtGaps(px, obs, w.Rect, desktop, panelBottom)
		}
		for _, part := range parts {
			top := firstWindowRow(px, obs, part, desktop, panelBottom)
			if top < 0 || top > part.Y0+part.H()/2 {
				continue
			}
			band := Rect{X0: part.X0 + 2, Y0: top, X1: part.X1 - 2, Y1: top + min(30, (part.Y1-top)/3)}
			body := Rect{X0: band.X0, Y0: band.Y1 + 2, X1: band.X1, Y1: min(part.Y1-2, band.Y1+30)}
			if body.Y1 <= body.Y0 {
				continue
			}
			buttons := Rect{X0: max(band.X0, band.X1-110), Y0: band.Y0, X1: band.X1, Y1: band.Y1}
			gl := 1 - px.RectEstimate(buttons, 24, 40).Share
			if dist(px.RectEstimate(band, 24, 40).Color, px.RectEstimate(body, 24, 40).Color) < 25 && gl < 0.01 {
				continue
			}
			win := Rect{X0: part.X0, Y0: top, X1: part.X1, Y1: part.Y1}
			fixed = append(fixed, win)
			out = append(out, &Evidence{ConceptID: "geo.rectangle", ProberID: p.ID(), Conf: 0.8, Rect: band})
			out = append(out, &Evidence{ConceptID: "desktop.window-header", ProberID: p.ID(), Conf: 0.8, Rect: band, Details: map[string]any{"titleBar": true, "from": "window-top"}})
		}
	}
	// The placed windows take their true tops (and separate where they were
	// merged): the candidates they came from no longer describe them.
	obs.mu.Lock()
	kept := obs.evidence[CWindow][:0]
	for _, e := range obs.evidence[CWindow] {
		// The window manager's own list is the ground truth of what windows
		// exist and how big they are: a maximized window covers the screen
		// and is a window still. Only pixel candidates are cleaned up here.
		if e.ProberID == "x11.windows" {
			kept = append(kept, e)
			continue
		}
		// A window does not start in the panel; a candidate that does is not one.
		if e.ProberID != p.ID() && (e.Rect.Y0 < panelBottom-2 && e.Rect.H() < obs.H-40 || e.Rect.W() >= obs.W*19/20 && e.Rect.H() >= obs.H*3/5 || overlapsAny(e.Rect, fixed) || rectInAreas(e.Rect, areas)) {
			continue // starts in the panel, is the whole screen, was placed anew from its title bar, or lies in a browser page
		}
		kept = append(kept, e)
	}
	obs.evidence[CWindow] = kept
	obs.mu.Unlock()
	if len(fixed) > 0 {
		for _, win := range fixed {
			out = append(out, &Evidence{ConceptID: CWindow, ProberID: p.ID(), Conf: 0.88, Rect: win, Details: map[string]any{"from": "titlebar"}})
		}
	}
	// 2. Without a candidate (a window the other probers could not place), a
	// strip with a title at the left or buttons at the right is a title bar.
	for y := 28; y < obs.H-40; y += 8 { // a title bar is at least 14 rows tall: an 8-row grid meets every one
		if ctx.Err() != nil {
			return out, ctx.Err()
		}
		for x := 0; x < obs.W-160; {
			c := px.At(x, y)
			x2 := x + 16
			for x2 < obs.W && dist(px.At(x2, y), c) <= 30 {
				x2 += 16
			}
			if x2-x < 168 || dist(c, desktop) < 40 {
				x = x2 + 16
				continue
			}
			// Exact ends, then the strip's vertical extent at its left end.
			for x > 0 && dist(px.At(x-1, y), c) <= 30 {
				x--
			}
			for x2 < obs.W && dist(px.At(x2, y), c) <= 30 {
				x2++
			}
			// The strip's height: the widest extent found at a few columns —
			// the title may run far to the right, and the ends hold the icon
			// and the buttons, any of which would cut a single column short.
			y0, y1 := y, y
			for _, f := range []int{2, 7, 4} { // thirds: middle, right of the title, between
				xm := x + (x2-x)*f/10
				a0, a1 := y, y
				for a0 > 2 && dist(px.At(xm, a0-1), c) <= 30 {
					a0--
				}
				for a1 < obs.H-2 && dist(px.At(xm, a1), c) <= 30 {
					a1++
				}
				if a1-a0 > y1-y0 {
					y0, y1 = a0, a1
				}
			}
			// The scan row may run through the title: the strip's top rows are
			// clean, so its true ends are found along them (title and buttons
			// are inside the bar, not before it).
			if y1-y0 >= 10 {
				ey := y0 + 2
				for x > 0 && dist(px.At(x-1, ey), c) <= 30 {
					x--
				}
				for x2 < obs.W && dist(px.At(x2, ey), c) <= 30 {
					x2++
				}
			}
			bar := Rect{X0: x, Y0: y0, X1: x2, Y1: y1}
			x = x2 + 16
			if bar.H() >= 10 {
				y = max(y, bar.Y1-1) // the rest of this strip would only find the same bar
			}
			if bar.H() < 10 || bar.H() > 60 || bar.W() < 160 || bar.Y0 <= 2 {
				continue
			}
			// A panel is a band at the screen's edge, not a title bar.
			isPanel := false
			for _, pn := range obs.Evidence("desktop.panel") {
				if pn.Rect.IoU(bar) > 0.3 {
					isPanel = true
					break
				}
			}
			if isPanel {
				continue
			}
			// Buttons at the right, a title somewhere in the left three fifths
			// (it may be long, or centered: nothing is required to be empty).
			w := bar.W()
			left := Rect{X0: bar.X0 + 2, Y0: bar.Y0 + 2, X1: bar.X0 + w*60/100, Y1: bar.Y1 - 2}
			right := Rect{X0: max(left.X1, bar.X1-110), Y0: bar.Y0 + 2, X1: bar.X1 - 2, Y1: bar.Y1 - 2}
			// Tolerant of a gradient bar; sampled coarsely first and finely only
			// where a title is plausible (the scan is most of this prober's cost).
			gl := func(r Rect, n int) float64 { return 1 - px.RectEstimate(r, n, 50).Share }
			l, rg := gl(left, 40), gl(right, 24)
			if (l < 0.004 || l > 0.4) && (rg < 0.01 || rg > 0.5) {
				continue
			}
			win := Rect{X0: bar.X0, Y0: bar.Y0, X1: bar.X1, Y1: windowBottom(px, obs, bar, desktop)}
			if win.H() < 60 {
				continue
			}
			// A picture or a text block of the browser page is not a window,
			// however much its top band looks like a title bar.
			if pageBodyBox(obs, s.graph, bar) || pageBodyBox(obs, s.graph, win) {
				continue
			}
			// The next strips below belong to this window: don't rescan them.
			y = max(y, win.Y1)
			if func() bool {
				for _, o := range wins {
					if o.IoU(win) > 0.5 {
						return true
					}
				}
				return false
			}() {
				continue
			}
			wins = append(wins, win)
			// A window starts at its title bar: a region that merely overlaps it
			// (from the panel down to its bottom) is not where the window is.
			obs.mu.Lock()
			kept := obs.evidence[CWindow][:0]
			for _, e := range obs.evidence[CWindow] {
				if e.ProberID != p.ID() && e.Rect.IoU(win) > 0.5 && abs64(e.Rect.Y0-win.Y0) > 12 {
					continue
				}
				kept = append(kept, e)
			}
			obs.evidence[CWindow] = kept
			obs.mu.Unlock()
			// The bar is a rectangle (what a header requires) at the top of the window.
			out = append(out, &Evidence{ConceptID: "geo.rectangle", ProberID: p.ID(), Conf: 0.85, Rect: bar})
			out = append(out, &Evidence{ConceptID: "desktop.window-header", ProberID: p.ID(), Conf: 0.85, Rect: bar, Details: map[string]any{"titleBar": true}})
			out = append(out, &Evidence{ConceptID: "geo.rectangle", ProberID: p.ID(), Conf: 0.8, Rect: win})
			out = append(out, &Evidence{ConceptID: CWindow, ProberID: p.ID(), Conf: 0.88, Rect: win, Details: map[string]any{"from": "titlebar"}})
		}
	}
	return out, nil
}

// windowBottom is the last row under the bar that is not the desktop: a body
// of the desktop's color is transparent to this, so the window's own border
// (or the end of a colored body) is what ends it.
func windowBottom(px *Pixels, obs *Observation, bar Rect, desktop rgb) int {
	// The bottom is the last row that is not the desktop, but only while such
	// rows keep coming: a dock or an icon far below the window must not
	// stretch it. A body of the desktop's color is transparent to this, so a
	// black window on a black desktop ends at its own border line: its side
	// borders (found just under the bar) are followed down to the bottom.
	last := bar.Y1
	l, r := frameSides(px, obs, bar, desktop)
	for y := bar.Y1; y < obs.H-28; y += 4 {
		if rowIsWindow(px, bar, y, desktop) || sidesHold(px, l, r, y, desktop) {
			last = y
		} else if y-last > 24 {
			break
		}
	}
	return min(obs.H, last+3)
}

// frameSides finds the window's outer side borders: on a row under the bar,
// the first non-desktop pixel from outside the bar's ends. (-1 when none.)
func frameSides(px *Pixels, obs *Observation, bar Rect, desktop rgb) (int, int) {
	y := min(obs.H-1, bar.Y1+8)
	l, r := -1, -1
	// The bar's ends may overshoot the frame by a few pixels (a shadow read
	// as part of the strip), so the search reaches well inside them too.
	for x := max(0, bar.X0-14); x <= min(obs.W-1, bar.X0+24); x++ {
		if dist(px.At(x, y), desktop) > 36 {
			l = x
			break
		}
	}
	for x := min(obs.W-1, bar.X1+14); x >= max(0, bar.X1-24); x-- {
		if dist(px.At(x, y), desktop) > 36 {
			r = x
			break
		}
	}
	return l, r
}

// sidesHold reports whether both side borders are still present on a row.
func sidesHold(px *Pixels, l, r, y int, desktop rgb) bool {
	if l < 0 || r < 0 {
		return false
	}
	hold := func(x int) bool {
		for d := -1; d <= 1; d++ {
			if dist(px.At(x+d, y), desktop) > 36 {
				return true
			}
		}
		return false
	}
	return hold(l) && hold(r)
}

// rowIsWindow reports whether most of a row across the bar's width is not the
// desktop color (a body row, or the window's border line).
func rowIsWindow(px *Pixels, bar Rect, y int, desktop rgb) bool {
	n, hits := 0, 0
	for x := bar.X0 + 2; x < bar.X1-2 && n < 24; x += max(1, bar.W()/24) {
		n++
		if dist(px.At(x, y), desktop) > 36 {
			hits++
		}
	}
	return n > 0 && hits*2 >= n
}

// firstWindowRow is the first row of a candidate where most of the width is
// not the desktop: where the window (its header) really starts.
func firstWindowRow(px *Pixels, obs *Observation, r Rect, desktop rgb, from int) int {
	for y := max(r.Y0, from); y < r.Y1-40; y += 4 {
		n, hits := 0, 0
		for x := r.X0 + 2; x < r.X1-2 && n < 24; x += max(1, r.W()/24) {
			n++
			if dist(px.At(x, y), desktop) > bgTolerance {
				hits++
			}
		}
		if n > 0 && hits*2 >= n {
			return y
		}
	}
	return -1
}

// splitAtGaps splits a candidate at columns that show nothing but the desktop
// from top to bottom (two windows side by side taken as one).
func splitAtGaps(px *Pixels, obs *Observation, r Rect, desktop rgb, from int) []Rect {
	col := func(x int) bool { // does this column hold anything that is not the desktop (panels and docks excluded)?
		for y := max(r.Y0, from); y < min(r.Y1, obs.H-60); y += 32 {
			if dist(px.At(x, y), desktop) > bgTolerance {
				return true
			}
		}
		return false
	}
	var parts []Rect
	start, gap := r.X0, 0
	for x := r.X0; x < r.X1; x += 16 {
		if !col(x) {
			gap += 16
			continue
		}
		if gap >= 16 && x-gap-start >= 120 {
			parts = append(parts, Rect{X0: start, Y0: r.Y0, X1: x - gap + 4, Y1: r.Y1})
			start = x
		}
		gap = 0
	}
	if r.X1-start >= 120 {
		parts = append(parts, Rect{X0: start, Y0: r.Y0, X1: r.X1, Y1: r.Y1})
	}
	return parts
}

func overlapsAny(r Rect, list []Rect) bool {
	for _, o := range list {
		if r.IoU(o) > 0.3 {
			return true
		}
	}
	return false
}
