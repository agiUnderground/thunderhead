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
	// The desktop's color: the middle of the screen or the open right side.
	desktop := px.At(obs.W/2, obs.H/2)
	if dist(px.At(obs.W-40, 90), desktop) > 40 {
		desktop = px.At(obs.W-40, 90)
	}
	var out []*Evidence
	var wins []Rect
	for y := 28; y < obs.H-40; y += 4 {
		if ctx.Err() != nil {
			return out, ctx.Err()
		}
		for x := 0; x < obs.W-160; {
			c := px.At(x, y)
			if dist(c, desktop) < 40 {
				x += 16
				continue
			}
			x2 := x + 16
			for x2 < obs.W && dist(px.At(x2, y), c) <= 30 {
				x2 += 16
			}
			if x2-x < 168 {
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
			y0, y1 := y, y
			for y0 > 2 && dist(px.At(x+6, y0-1), c) <= 30 {
				y0--
			}
			for y1 < obs.H-2 && dist(px.At(x+6, y1), c) <= 30 {
				y1++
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
			if bar.H() < 14 || bar.H() > 48 || bar.W() < 160 {
				continue
			}
			// Title at the left, nothing in the middle, buttons at the right.
			w := bar.W()
			left := Rect{X0: bar.X0 + 2, Y0: bar.Y0 + 2, X1: bar.X0 + w*45/100, Y1: bar.Y1 - 2}
			mid := Rect{X0: bar.X0 + w*45/100, Y0: bar.Y0 + 2, X1: bar.X0 + w*75/100, Y1: bar.Y1 - 2}
			right := Rect{X0: max(left.X1, bar.X1-110), Y0: bar.Y0 + 2, X1: bar.X1 - 2, Y1: bar.Y1 - 2}
			gl := func(r Rect) float64 { return 1 - px.RectEstimate(r, 120, 70).Share } // tolerant of a gradient bar
			if l, m, rg := gl(left), gl(mid), gl(right); l < 0.01 || l > 0.4 || m > 0.02 || rg < 0.015 || rg > 0.5 {
				continue
			}
			win := Rect{X0: bar.X0, Y0: bar.Y0, X1: bar.X1, Y1: windowBottom(px, obs, bar, desktop)}
			if win.H() < 60 {
				continue
			}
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
			// The bar is a rectangle (what a header requires) at the top of the window.
			out = append(out, &Evidence{ConceptID: "geo.rectangle", ProberID: p.ID(), Conf: 0.85, Rect: bar})
			out = append(out, &Evidence{ConceptID: "desktop.window-header", ProberID: p.ID(), Conf: 0.85, Rect: bar, Details: map[string]any{"titleBar": true}})
			out = append(out, &Evidence{ConceptID: "geo.rectangle", ProberID: p.ID(), Conf: 0.8, Rect: win})
			out = append(out, &Evidence{ConceptID: CWindow, ProberID: p.ID(), Conf: 0.8, Rect: win, Details: map[string]any{"from": "titlebar"}})
		}
	}
	return out, nil
}

// windowBottom is the last row under the bar that is not the desktop: a body
// of the desktop's color is transparent to this, so the window's own border
// (or the end of a colored body) is what ends it.
func windowBottom(px *Pixels, obs *Observation, bar Rect, desktop rgb) int {
	x := min(obs.W-1, bar.X0+4)
	last := bar.Y1
	for y := bar.Y1; y < obs.H-28; y += 2 {
		if dist(px.At(x, y), desktop) > 36 || dist(px.At(min(obs.W-1, bar.X1-5), y), desktop) > 36 {
			last = y
		}
	}
	return min(obs.H, last+3)
}
