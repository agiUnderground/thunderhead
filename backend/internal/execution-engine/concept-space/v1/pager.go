package conceptspace

import (
	"context"
	"fmt"
	"image"
	"sort"
	"time"
)

// pagerProber finds the workspace switcher (the pager) in a panel: a row of
// equal adjacent cells, one per virtual desktop, the current one darker. Each
// cell is a workspace; the row is the switcher. Read from the pixels alone —
// the column profile along the panel's middle rows: a cell is a span of
// uniform columns unlike the panel, the cells are cut apart by darker border
// lines or by a change of fill.
type pagerProber struct{}

func (pagerProber) ID() string      { return "pixel.pager" }
func (pagerProber) Kind() string    { return "pixel" }
func (pagerProber) Needs() []string { return []string{"desktop.panel"} }
func (pagerProber) Desc() string {
	return "Finds the workspace switcher in a panel: a row of equal adjacent cells (one per virtual desktop), the current one darker."
}

func (p pagerProber) Probe(ctx context.Context, obs *Observation, px *Pixels, scope Scope) ([]*Evidence, error) {
	var out []*Evidence
	// Whole panel strips: the panel prober also reports partial strips (a
	// panel's ends, its items' spans); the cells are read along a whole strip.
	var panels []Rect
	for _, pn := range obs.Evidence("desktop.panel") {
		if pn.Conf < 0.5 {
			continue
		}
		panels = append(panels, pn.Rect.Clamp(obs.W, obs.H))
	}
	// Pieces of one strip (the same rows, touching or within a gap of 40 px)
	// are one strip.
	var merged []Rect
	for _, pr := range panels {
		absorbed := false
		for i, m := range merged {
			if abs64(m.Y0-pr.Y0) <= 6 && abs64(m.Y1-pr.Y1) <= 14 { // the same rows: one strip, whatever lies between the pieces
				merged[i] = Rect{X0: min(m.X0, pr.X0), Y0: min(m.Y0, pr.Y0), X1: max(m.X1, pr.X1), Y1: max(m.Y1, pr.Y1)}
				absorbed = true
				break
			}
		}
		if !absorbed {
			merged = append(merged, pr)
		}
	}
	for _, pr := range merged {
		if pr.H() < 12 || pr.W() < 60 || pr.W() > obs.W*9/10 && pr.H() < 20 {
			// the full-width strips of the screen edge are panels too; fine —
			// only their height must be enough to hold the cells
			if pr.H() < 12 {
				continue
			}
		}
		bg := dominantColor(obs, pr, 6)
		y0, y1 := pr.Y0+4, pr.Y1-4
		if y1-y0 < 4 {
			continue
		}
		// Per column: the mean color and how uniform the column is.
		n := pr.X1 - pr.X0
		if n < 40 {
			continue
		}
		col := make([]rgb, n)
		uniform := make([]float64, n)
		for i := 0; i < n; i++ {
			x := pr.X0 + i
			var sr, sg, sb int
			var cnt, same int
			for y := y0; y < y1; y += 2 {
				c := px.At(x, y)
				sr += int(c.R)
				sg += int(c.G)
				sb += int(c.B)
				cnt++
			}
			if cnt == 0 {
				continue
			}
			m := rgb{uint8(sr / cnt), uint8(sg / cnt), uint8(sb / cnt)}
			col[i] = m
			for y := y0; y < y1; y += 2 {
				if dist(px.At(x, y), m) <= 18 {
					same++
				}
			}
			uniform[i] = float64(same) / float64(cnt)
		}
		cell := make([]bool, n)
		for i := 0; i < n; i++ {
			cell[i] = uniform[i] >= 0.75 && dist(col[i], bg) > 16
		}
		// Runs of cell columns (a border line between cells is not a cell
		// column: up to 3 such columns are bridged).
		start := -1
		gap := 0
		cellsN := 0
		for i := range cell {
			if cell[i] {
				cellsN++
			}
		}
		pagerTrace("panel %v bg %v cell columns %d of %d", pr, bg, cellsN, n)
		flush := func(a, b int) {
			pagerTrace("run %d..%d (x %d..%d) width %d", a, b, pr.X0+a, pr.X0+b, b-a)
			if b-a < 28 {
				return
			}
			evs := p.splitRun(col, a, b, pr.X0, y0, y1, bg)
			pagerTrace("run %d..%d: %d evidence", a, b, len(evs))
			out = append(out, evs...)
		}
		for i := 0; i < n; i++ {
			if cell[i] {
				if start < 0 {
					start = i
				}
				gap = 0
			} else if start >= 0 {
				gap++
				if gap > 30 {
					flush(start, i-gap+1)
					start = -1
				}
			}
		}
		if start >= 0 {
			flush(start, n)
		}
	}
	// The best switcher only: the longest row of cells.
	if len(out) > 1 {
		var rows []*Evidence
		for _, e := range out {
			if e.ConceptID == "de.workspace-switcher" {
				rows = append(rows, e)
			}
		}
		if len(rows) > 1 {
			sort.SliceStable(rows, func(i, j int) bool { return rows[i].Rect.W() > rows[j].Rect.W() })
			keep := rows[0]
			var filtered []*Evidence
			for _, e := range out {
				if e.ConceptID == "de.workspace-switcher" && e != keep {
					continue
				}
				if e.ConceptID == "workspace" && !keep.Rect.Pad(2).ContainsRect(e.Rect) {
					continue
				}
				filtered = append(filtered, e)
			}
			out = filtered
		}
	}
	return out, nil
}

// splitRun cuts a run of cell columns into cells (by darker border lines or
// a change of fill) and emits the switcher and its cells when they look like
// a pager: at least two cells of about the same width. xBase is the screen x
// of column a.
func (p pagerProber) splitRun(col []rgb, a, b, xBase, y0, y1 int, bg rgb) []*Evidence {
	bright := func(i int) int { return int(col[i].R) + int(col[i].G) + int(col[i].B) }
	// Cells: spans of columns unlike the panel (the pager draws its cells a
	// couple of pixels apart, so the panel's color shows between them).
	var cells [][2]int
	for x := a; x < b; {
		if dist(col[x], bg) <= 16 {
			x++
			continue
		}
		s := x
		for x < b && dist(col[x], bg) > 16 {
			x++
		}
		cells = append(cells, [2]int{s, x})
	}
	// A span holding two fills (the current cell drawn against another with
	// no gap between them) is two cells.
	var split [][2]int
	for _, c := range cells {
		last := c[0]
		for x := c[0] + 4; x+3 < c[1]; x++ {
			if dist(col[x-1], col[x+1]) > 24 && dist(col[x-1], col[x]) <= 24 && dist(col[x+1], col[x]) <= 24 {
				continue // a border line, not a fill change
			}
			if dist(col[x-2], col[x+1]) > 36 && dist(col[x-4], col[x-2]) <= 16 && dist(col[x+1], col[x+3]) <= 16 {
				split = append(split, [2]int{last, x})
				last = x
			}
		}
		split = append(split, [2]int{last, c[1]})
	}
	cells = split
	// Thin spans are borders, not cells.
	kept := cells[:0]
	for _, c := range cells {
		if c[1]-c[0] >= 14 {
			kept = append(kept, c)
		}
	}
	cells = kept
	pagerTrace("cells %v", cells)
	if len(cells) < 2 {
		return nil
	}
	// Equal widths (a pager draws its cells alike): each within a third of
	// the median — the current cell may be drawn narrower (a pressed button).
	widths := make([]int, len(cells))
	for i, c := range cells {
		widths[i] = c[1] - c[0]
	}
	sort.Ints(widths)
	med := widths[len(widths)/2]
	for _, cw := range widths {
		if cw*2 < med || cw > med*4/3 || cw > 160 {
			return nil
		}
	}
	// Which cell is current: the darkest fill (the pager shades the current one).
	current, darkB := 0, 1<<30
	for k, c := range cells {
		mid := (c[0] + c[1]) / 2
		if br := bright(mid); br < darkB {
			current, darkB = k, br
		}
	}
	now := time.Now()
	row := Rect{X0: xBase + cells[0][0], Y0: y0 - 4, X1: xBase + cells[len(cells)-1][1], Y1: y1 + 4}
	var out []*Evidence
	out = append(out, &Evidence{ConceptID: "de.workspace-switcher", ProberID: p.ID(), Conf: round(0.6+0.08*float64(len(cells)), 2), Rect: row, At: now,
		Details: map[string]any{"shape": "rectangle", "shapeConf": 0.7, "count": len(cells), "current": current, "static": true}})
	for k, c := range cells {
		r := Rect{X0: xBase + c[0], Y0: y0 - 4, X1: xBase + c[1], Y1: y1 + 4}
		// A cell of a row of equal cells in a panel is a workspace with little
		// doubt; the shaded one (the current workspace) with less.
		conf := 0.84
		det := map[string]any{"shape": "rectangle", "shapeConf": 0.8, "index": k, "count": len(cells), "static": true}
		if k == current {
			conf = 0.92
			det["current"] = true
		}
		out = append(out, &Evidence{ConceptID: "workspace", ProberID: p.ID(), Conf: conf, Rect: r, At: now, Details: det})
		out = append(out, &Evidence{ConceptID: "geo.rectangle", ProberID: p.ID(), Conf: 0.85, Rect: r, At: now,
			Details: map[string]any{"shape": "rectangle", "shapeConf": 0.85, "static": true}})
	}
	return out
}

// PagerDebug, when set, receives the detector's reasoning (the debugging tool).
var PagerDebug func(string)

func pagerTrace(format string, args ...any) {
	if PagerDebug != nil {
		PagerDebug(fmt.Sprintf(format, args...))
	}
}

// PagerProber is the workspace switcher detector (for the debugging tools).
type PagerProber = pagerProber

// AddEvidenceForDebug puts evidence on an observation (for the debugging tools).
func (o *Observation) AddEvidenceForDebug(e *Evidence) { o.Add(e) }

// NewObsForDebug wraps an image as a plain observation (for the debugging tools).
func NewObsForDebug(img image.Image) *Observation { return NewObservation(0, img, nil) }

// PixelsForDebug wraps an observation for pixel reads (for the debugging tools).
func PixelsForDebug(obs *Observation) *Pixels { return &Pixels{obs: obs, prober: "debug"} }

// PagerCells lists the workspace switcher's cells on a frame from left to
// right, and which of them is the current workspace (-1 when unknown).
func PagerCells(obs *Observation) (cells []Rect, current int) {
	current = -1
	if obs == nil {
		return nil, -1
	}
	for _, e := range obs.Evidence("workspace") {
		if e.ProberID != (pagerProber{}).ID() {
			continue
		}
		cells = append(cells, e.Rect)
		if cur, _ := e.Details["current"].(bool); cur {
			current = len(cells) - 1
		}
	}
	sort.Slice(cells, func(i, j int) bool { return cells[i].X0 < cells[j].X0 })
	return cells, current
}

// InstancesForDebug evaluates a concept on the latest frame (for the debugging tools).
func (r *Runner) InstancesForDebug(conceptID string) []*Instance {
	obs := r.s.LatestFrame()
	if obs == nil {
		return nil
	}
	return r.s.NewEvaluator(obs).Evaluate(context.Background(), conceptID, 24)
}

// LabelsForDebug lists the label evidence of the latest frame (for the debugging tools).
func (r *Runner) LabelsForDebug() []*Evidence {
	obs := r.s.LatestFrame()
	if obs == nil {
		return nil
	}
	return obs.Evidence("desktop.label")
}

// ChainForDebug is an instance's chain (for the debugging tools).
func (i *Instance) ChainForDebug() []*ChainItem { return i.Chain }

// DisplayRectsForDebug lists the calculator display evidence of the latest frame.
func (r *Runner) DisplayRectsForDebug() []Rect {
	obs := r.s.LatestFrame()
	if obs == nil {
		return nil
	}
	var out []Rect
	for _, e := range obs.Evidence("calc.display") {
		out = append(out, e.Rect)
	}
	return out
}

// FrameForDebug is the latest observation.
func (r *Runner) FrameForDebug() *Observation { return r.s.LatestFrame() }

// LatestProbedFrame is the most recent frame on which the probers ran (the
// sentinel's light frames carry no evidence; the engine view's evidence and
// the debugging endpoints show the last full look).
func (s *Space) LatestProbedFrame() *Observation {
	s.mu.RLock()
	defer s.mu.RUnlock()
	for i := len(s.frames) - 1; i >= 0; i-- {
		if f := s.frames[i]; f != nil && f.ReadText && f.EvidenceCount() > 0 {
			return f
		}
	}
	if len(s.frames) > 0 {
		// LatestFrame would take the read lock again: a recursive read lock
		// deadlocks as soon as a writer is waiting.
		return s.frames[len(s.frames)-1]
	}
	return nil
}

// EvidenceForDebug lists a concept's evidence on the latest frame (for the debugging tools).
func (r *Runner) EvidenceForDebug(conceptID string) []*Evidence {
	obs := r.s.LatestFrame()
	if obs == nil {
		return nil
	}
	return obs.Evidence(conceptID)
}

// MatchesForDebug names the concepts a text names (for the debugging tools).
func MatchesForDebug(g *Graph, text string) []string {
	items := []glyphItem{}
	for _, c := range text {
		items = append(items, glyphItem{s: glyphScores{best: c, conf: 0.7, s: map[rune]float64{c: 0.7}}})
	}
	var out []string
	for _, m := range matchNames([][]glyphItem{items}, g) {
		out = append(out, m.ConceptID+" via "+m.Alias)
	}
	return out
}

// AllEvidenceForDebug lists all evidence of the latest frame (for the debugging tools).
func (r *Runner) AllEvidenceForDebug() []*Evidence {
	obs := r.s.LatestFrame()
	if obs == nil {
		return nil
	}
	return obs.AllEvidence()
}
