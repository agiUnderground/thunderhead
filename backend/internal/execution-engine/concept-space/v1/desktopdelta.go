package conceptspace

import (
	"context"
)

// desktopDeltaProber finds windows from what is no longer the desktop. The
// space remembers the bare desktop cell by cell (learnBackground); a cluster
// of cells that differ from it, dense enough and box-shaped, is something
// covering the desktop — most likely a window, whatever its colors and even
// when no header or cover prober could place it. This is the "color delta
// over time" cue, and it needs nothing of the window itself.
type desktopDeltaProber struct{}

func (desktopDeltaProber) ID() string   { return "pixel.desktop-delta" }
func (desktopDeltaProber) Kind() string { return "pixel" }
func (desktopDeltaProber) Desc() string {
	return "Finds windows from the remembered desktop: a dense box-shaped cluster of cells that no longer show the desktop is something covering it."
}
func (desktopDeltaProber) Needs() []string { return nil }

func (p desktopDeltaProber) Probe(ctx context.Context, obs *Observation, px *Pixels, scope Scope) ([]*Evidence, error) {
	s := scope.Space
	if s == nil || s.bgW == 0 || len(s.bgVal) == 0 || !s.AnyBackgroundKnown() || obs.W != s.bgW*bgStride {
		return nil, nil
	}
	gw, gh := s.bgW, (obs.H+bgStride-1)/bgStride
	if len(s.bgVal) < gw*gh {
		return nil, nil
	}
	// Already placed by a prober that saw the window itself: nothing to add.
	var known []Rect
	for _, e := range obs.evidenceAll(CWindow) {
		known = append(known, e.Rect)
	}
	changed := make([]bool, gw*gh)
	knownCells := 0
	// Every other cell (16 px) is enough to see a window-sized cluster.
	for cy := 0; cy < gh; cy += 2 {
		for cx := 0; cx < gw; cx += 2 {
			i := cy*gw + cx
			if !s.bgKnown[i] {
				continue
			}
			knownCells++
			x, y := cx*bgStride+bgStride/2, cy*bgStride+bgStride/2
			if dist(obs.Pix[min(obs.H-1, y)*obs.W+min(obs.W-1, x)], s.bgVal[i]) > bgTolerance+16 {
				changed[i] = true
			}
		}
	}
	if knownCells < gw*gh/4 {
		return nil, nil // the desktop is not remembered well enough yet
	}
	var out []*Evidence
	seen := make([]bool, len(changed))
	for start := range changed {
		if !changed[start] || seen[start] || (start%gw)%2 != 0 || (start/gw)%2 != 0 {
			continue
		}
		if ctx.Err() != nil {
			return out, ctx.Err()
		}
		// Flood the cluster on the cell grid.
		queue := []int{start}
		seen[start] = true
		x0, y0, x1, y1 := gw, gh, -1, -1
		n := 0
		for len(queue) > 0 {
			i := queue[len(queue)-1]
			queue = queue[:len(queue)-1]
			n++
			cx, cy := i%gw, i/gw
			x0, y0, x1, y1 = min(x0, cx), min(y0, cy), max(x1, cx), max(y1, cy)
			for _, d := range [4]int{2, -2, 2 * gw, -2 * gw} {
				j := i + d
				if d == 2 && cx >= gw-2 || d == -2 && cx < 2 || j < 0 || j >= len(changed) || seen[j] || !changed[j] {
					continue
				}
				seen[j] = true
				queue = append(queue, j)
			}
		}
		box := Rect{X0: x0 * bgStride, Y0: y0 * bgStride, X1: min(obs.W, (x1+1)*bgStride), Y1: min(obs.H, (y1+1)*bgStride)}
		if box.W() < 160 || box.H() < 100 || n*10 < (x1-x0+1)/2*((y1-y0+1)/2)*4 { // big enough, and at least 40% dense
			continue
		}
		if p.isPanel(obs, box) {
			continue
		}
		if func() bool {
			for _, k := range known {
				if k.IoU(box) > 0.5 {
					return true
				}
			}
			return false
		}() {
			continue
		}
		known = append(known, box)
		out = append(out, &Evidence{ConceptID: "geo.rectangle", ProberID: p.ID(), Conf: 0.7, Rect: box})
		out = append(out, &Evidence{ConceptID: CWindow, ProberID: p.ID(), Conf: 0.72, Rect: box, Details: map[string]any{"from": "desktop-delta"}})
	}
	return out, nil
}

// isPanel reports whether the box is a panel: a band at the screen's edge
// that the panel prober already placed.
func (desktopDeltaProber) isPanel(obs *Observation, box Rect) bool {
	for _, pn := range obs.Evidence("desktop.panel") {
		if pn.Rect.IoU(box) > 0.3 || (pn.Rect.W() >= obs.W/2 && pn.Rect.H() <= 60 && box.H() <= 60) {
			return true
		}
	}
	return box.H() <= 60 && (box.Y0 <= 2 || box.Y1 >= obs.H-2) && box.W() >= obs.W/3
}
