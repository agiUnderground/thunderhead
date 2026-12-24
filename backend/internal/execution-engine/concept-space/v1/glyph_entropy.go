package conceptspace

import (
	"sort"
)

// ---- The entropy validator of a letter ----------------------------------------------
//
// A letter's form is read geometrically (strokes, holes, arches); the reading
// is then confirmed by its entropy: the share of ink in each cell of a grid
// over the letter's bitmap — the raw argument list of its glyph concept — is
// compared with the reference grid of each candidate form. When two forms read
// alike (o / c, n / r, i / l at a small size), the one whose ink layout fits
// better wins. The granularity of the grid (cells across × down) can be
// changed; the font size the boxes imply is what it would be tuned with.

const (
	validatorCols, validatorRows = 4, 3 // the grid of the entropy validator
	validatorSwapScore           = 0.25 // candidates within this of the best form compete
	validatorSwapMargin          = 0.08 // …and win by at least this much grid distance
)

// inkGrid is the share of ink in each cell of a cols × rows grid over the
// glyph's bitmap, row by row (the validator's raw arguments).
func (g *glyph) inkGrid(cols, rows int) []float64 {
	if len(g.bmp) == 0 || g.bw == 0 || g.bh == 0 || cols <= 0 || rows <= 0 {
		return nil
	}
	out := make([]float64, 0, cols*rows)
	for cy := 0; cy < rows; cy++ {
		for cx := 0; cx < cols; cx++ {
			x0, x1 := cx*g.bw/cols, max(cx*g.bw/cols+1, (cx+1)*g.bw/cols)
			y0, y1 := cy*g.bh/rows, max(cy*g.bh/rows+1, (cy+1)*g.bh/rows)
			ink, n := 0, 0
			for y := y0; y < y1 && y < g.bh; y++ {
				for x := x0; x < x1 && x < g.bw; x++ {
					n++
					if g.bmp[y*g.bw+x] {
						ink++
					}
				}
			}
			if n == 0 {
				out = append(out, 0)
			} else {
				out = append(out, round(float64(ink)/float64(n), 3))
			}
		}
	}
	return out
}

// fontPx is the font size a line's letters imply: the ascender band of a
// Latin font is about 0.72 of its em.
func (m lineMetrics) fontPx() int {
	if m.Base <= m.AscTop {
		return 0
	}
	return max(6, int(float64(m.Base-m.AscTop)/0.72+0.5))
}

// referenceGrid is the reference ink grid of a glyph, taken at the reference
// font size nearest to the one the reading implies.
func referenceGrid(r rune, fontPx int) ([]float64, bool) {
	t, err := GlyphReferenceAt(fontPx)
	if err != nil {
		return nil, false
	}
	for _, g := range t.Glyphs {
		if g.Rune == r {
			return g.Grid, true
		}
	}
	return nil, false
}

// validateByEntropy confirms or corrects a letter's reading with the entropy
// validator: its ink grid against the reference grids of its best candidate
// forms. The confidence becomes the form's and the grid's: a reading whose
// layout fits its reference well is confirmed, one that fits another
// candidate better is corrected to it.
func (g *glyph) validateByEntropy(s glyphScores) glyphScores {
	if len(g.bmp) == 0 || len(s.s) == 0 {
		return s
	}
	grid := g.inkGrid(validatorCols, validatorRows)
	type cand struct {
		r    rune
		form float64
		dist float64
	}
	var cands []cand
	fontPx := g.m.fontPx()
	for r, sc := range s.s {
		ref, ok := referenceGrid(r, fontPx)
		if !ok || len(ref) != len(grid) {
			continue
		}
		cands = append(cands, cand{r: r, form: sc, dist: GridDistance(grid, ref)})
	}
	if len(cands) == 0 {
		return s
	}
	sort.SliceStable(cands, func(i, j int) bool { return cands[i].form > cands[j].form })
	if len(cands) > 4 {
		cands = cands[:4]
	}
	best := cands[0]
	for _, c := range cands[1:] {
		if c.form >= best.form-validatorSwapScore && c.dist+validatorSwapMargin <= best.dist {
			best = c
		}
	}
	s.best = best.r
	// The form counts for seven parts, the entropy for three: a grid that fits
	// its reference (distance → 0) confirms, one that does not lowers.
	s.conf = round(clamp(best.form*0.7+(1-min(1, best.dist*2))*0.3, 0, 1), 3)
	s.grid, s.dist, s.validated = grid, best.dist, true
	if best.r != cands[0].r {
		s.corrected = true
	}
	return s
}
