package conceptspace

import (
	"fmt"
	"math"
	"reflect"
	"sort"
	"strings"
	"sync"
)

// Letters are recognized the way everything else in the concept space is:
// as compositions of basic geometric forms — vertical and horizontal
// strokes, diagonals, closed loops — probed at positions relative to the
// letter's bounding box and to the line's x-height. Nothing is matched
// against pixel templates: the x-height is measured first, letters are
// separated by background gaps, and each letter box is scored by which forms
// are found where. The same letter is recognized in any font and at any
// scale; words the concept space knows disambiguate letters whose forms are
// alike at a small size (l / I / 1, rn / m).

// debugLetters logs the segmentation decisions of the letter reader.
var debugLetters = false

// lineMetrics are the vertical metrics of a text line, in pixels.
type lineMetrics struct {
	XTop    int // top of the x-height band (the body of lowercase letters)
	Base    int // baseline (bottom of the body)
	AscTop  int // top of ascenders and capitals
	DescBot int // bottom of descenders
	XH      int // x-height
	thr     int // how far from the background a pixel must be to be ink (forms)
	segThr  int // the same for telling letters apart (anti-aliased edges are not ink)
}

// inkAt reports whether a pixel differs from the background by more than
// the line's ink threshold (is ink).
func inkAt(px *Pixels, x, y int, bg rgb, thr int) bool {
	if x < 0 || y < 0 || x >= px.obs.W || y >= px.obs.H {
		return false
	}
	return dist(px.At(x, y), bg) > thr
}

// lineInk is the tone (distance from the line's background) of every pixel
// of a text line's box, read once through the instrumented Pixels reader.
// The letter reader looks at the same pixels many times (row profile,
// columns, glyph boxes, flood fill, form probes); reading them once and
// looking them up makes the reading cost one read per pixel of the line
// instead of a dozen. Coordinates outside the box read as background.
type lineInk struct {
	X0, Y0, W, H int
	tone         []int
}

// The line box is grown by this much before it is read: expandLine looks
// up to 10 rows above and below for ascenders and descenders, and a glyph
// is cut again a few pixels past its segmentation box.
const (
	lineInkPadX = 6
	lineInkPadY = 14
)

func newLineInk(px *Pixels, r Rect, bg rgb) *lineInk {
	r = r.Clamp(px.obs.W, px.obs.H)
	li := &lineInk{X0: r.X0, Y0: r.Y0, W: r.W(), H: r.H()}
	if li.W <= 0 || li.H <= 0 {
		return li
	}
	li.tone = make([]int, li.W*li.H)
	if len(px.hide) == 0 && !(px.obs.space != nil && px.obs.space.recordPixels.Load()) {
		// No overlay and no pixel recording: read the frame buffer directly
		// (the same tones Pixels.At would give, without a call per pixel).
		sw := px.obs.W
		br, bgc, bb := int(bg.R), int(bg.G), int(bg.B)
		for y := 0; y < li.H; y++ {
			src := px.obs.Pix[(r.Y0+y)*sw+r.X0 : (r.Y0+y)*sw+r.X1]
			dst := li.tone[y*li.W : (y+1)*li.W]
			for x := 0; x < li.W; x++ {
				c := src[x]
				d1 := int(c.R) - br
				if d1 < 0 {
					d1 = -d1
				}
				d2 := int(c.G) - bgc
				if d2 < 0 {
					d2 = -d2
				}
				d3 := int(c.B) - bb
				if d3 < 0 {
					d3 = -d3
				}
				dst[x] = max(d1, max(d2, d3))
			}
		}
		px.reads += li.W * li.H
		return li
	}
	for y := 0; y < li.H; y++ {
		row := y * li.W
		for x := 0; x < li.W; x++ {
			li.tone[row+x] = dist(px.At(r.X0+x, r.Y0+y), bg)
		}
	}
	return li
}

// at is the tone at a screen position (0 outside the read box).
func (li *lineInk) at(x, y int) int {
	if li == nil || len(li.tone) == 0 {
		return 0
	}
	x -= li.X0
	y -= li.Y0
	if x < 0 || y < 0 || x >= li.W || y >= li.H {
		return 0
	}
	return li.tone[y*li.W+x]
}

// ink reports whether the pixel is ink at a threshold.
func (li *lineInk) ink(x, y, thr int) bool { return li.at(x, y) > thr }

// measureLine derives the vertical metrics of a text line from the boxes of
// its glyph columns: the 25th percentile of glyph heights is the body
// (x-height) band, the 75th is the ascender/capital band, and the most
// common bottom row is the baseline. This is robust to wide digit bars and
// to lines where ascenders outnumber body letters.
func measureLine(li *lineInk, line Rect) lineMetrics {
	tone := 0
	for y := line.Y0; y < line.Y1; y++ {
		for x := line.X0; x < line.X1; x++ {
			tone = max(tone, li.at(x, y))
		}
	}
	thr, segThr := 30, max(40, min(110, tone*3/10))
	w := line.W()
	// Columns that carry ink on most rows are a frame/border, not text — but
	// a tight single-glyph label is not wide enough to have a frame: its own
	// vertical stem can span most rows, and treating it as a border would
	// collapse the x-height estimate.
	colBorder := make([]bool, w)
	if w > max(24, line.H()*2) {
		for x := 0; x < w; x++ {
			n := 0
			for y := line.Y0; y < line.Y1; y++ {
				if li.ink(line.X0+x, y, segThr) {
					n++
				}
			}
			// A frame column runs the whole band: it is inked at the first
			// and last row and almost everywhere between. A letter or digit
			// stem stops at the ascender/baseline (a bold display 0's side
			// reaches most rows, not all of them).
			colBorder[x] = n*100 >= line.H()*92 && li.ink(line.X0+x, line.Y0, segThr) && li.ink(line.X0+x, line.Y1-1, segThr)
		}
	}
	// Horizontal runs of ink-bearing columns: each is a glyph or a kerned
	// pair. Their tight vertical extents give the line's height statistics.
	type run struct{ x0, x1, y0, y1 int }
	var runs []run
	for x := 0; x < w; {
		if colBorder[x] {
			x++
			continue
		}
		has := false
		for y := line.Y0; y < line.Y1; y++ {
			if li.ink(line.X0+x, y, segThr) {
				has = true
				break
			}
		}
		if !has {
			x++
			continue
		}
		x0 := x
		for x < w && !colBorder[x] {
			ok := false
			for y := line.Y0; y < line.Y1; y++ {
				if li.ink(line.X0+x, y, segThr) {
					ok = true
					break
				}
			}
			if !ok {
				break
			}
			x++
		}
		x1 := x
		y0, y1 := line.Y1, -1
		for yy := line.Y0; yy < line.Y1; yy++ {
			for xx := x0; xx < x1; xx++ {
				if li.ink(line.X0+xx, yy, thr) {
					y0 = min(y0, yy)
					y1 = max(y1, yy+1)
					break
				}
			}
		}
		if y1 > y0 && !(x1-x0 >= w*4/5 && y1-y0 <= max(3, line.H()/10)) {
			runs = append(runs, run{x0, x1, y0, y1})
		}
	}
	if len(runs) == 0 {
		// Degenerate box: use the whole rect as the x-height band.
		z := lineMetrics{XTop: line.Y0, Base: max(line.Y0, line.Y1-1), AscTop: line.Y0, DescBot: max(line.Y0, line.Y1-1), XH: max(3, line.H()), thr: thr, segThr: segThr}
		return z
	}
	maxHeight := 0
	for _, r := range runs {
		maxHeight = max(maxHeight, r.y1-r.y0)
	}
	heights := make([]int, 0, len(runs))
	bottoms := make([]int, 0, len(runs))
	maxBottom := line.Y0
	for _, r := range runs {
		h := r.y1 - r.y0
		// Punctuation and a minus sign are much shorter than letters/digits;
		// they must not drag the x-height percentile down (a line "-42"
		// would otherwise think its x-height is the dash's 3 px).
		if h >= 1 && h*2 >= maxHeight {
			heights = append(heights, h)
		}
		bottoms = append(bottoms, r.y1-1)
		maxBottom = max(maxBottom, r.y1-1)
	}
	if len(heights) == 0 {
		for _, r := range runs {
			if h := r.y1 - r.y0; h >= 1 {
				heights = append(heights, h)
			}
		}
	}
	sort.Ints(heights)
	pct := func(q float64) int {
		if len(heights) == 0 {
			return 3
		}
		i := int(math.Round(q * float64(len(heights)-1)))
		if i < 0 {
			i = 0
		} else if i >= len(heights) {
			i = len(heights) - 1
		}
		return heights[i]
	}
	xh := pct(0.20)
	ascH := pct(0.75)
	if ascH < xh {
		ascH = xh
	}
	if xh < 3 {
		xh = 3
	}
	if ascH < xh {
		ascH = xh
	}
	// The baseline is the most common bottom row (descenders are a minority).
	counts := map[int]int{}
	for _, b := range bottoms {
		counts[b]++
	}
	base, bestN := line.Y0, 0
	for b, n := range counts {
		if n > bestN || n == bestN && b > base {
			base, bestN = b, n
		}
	}
	if base < line.Y0 {
		base = line.Y1 - 1
	}
	m := lineMetrics{
		XTop:    max(line.Y0, base-xh+1),
		Base:    min(line.Y1-1, base),
		AscTop:  max(line.Y0, base-ascH+1),
		DescBot: min(line.Y1-1, maxBottom),
		XH:      xh,
		thr:     thr,
		segThr:  segThr,
	}
	if m.AscTop > m.XTop {
		m.AscTop = m.XTop
	}
	if m.DescBot < m.Base {
		m.DescBot = m.Base
	}
	return m
}

// glyph is one letter's bounding box within a line, with its ink bitmap and
// the forms measured in it. Vertical positions are relative to the x-height:
// fy 0 = top of the body, 1 = baseline; capitals and ascenders reach up to
// about -0.3, descenders down to about +0.4.
type glyph struct {
	Rect     Rect // the classified box: x extent, and y from the top of the class band to its bottom
	raw      Rect // the segmentation box: the glyph's own ink extent, tight
	m        lineMetrics
	tall     bool  // the main body reaches above the x-height
	desc     bool  // the main body reaches below the baseline
	dotAbove bool  // a dot sits above the body (i, j)
	stems    int   // full-height vertical strokes in the body
	joins    []int // columns carrying only the arch rows (letter joins of a merged box)
	bmp      []bool
	mask     []bool // optional glyph ownership mask (aligned to raw box)
	bw, bh   int
	holes    []hole
	px       *Pixels
	li       *lineInk
	bg       rgb
}

type hole struct{ cx, cy, area float64 }

// ink reports whether a pixel is ink: the line's tone map when there is
// one (the normal case), the counted reader otherwise (a glyph read on its
// own, from ReadDigitsIn).
func (g *glyph) ink(x, y, thr int) bool {
	if g.li != nil {
		return g.li.ink(x, y, thr)
	}
	return inkAt(g.px, x, y, g.bg, thr)
}

// glyphScratch is the reusable working memory of glyph.build and the letter
// segmenter: their flood fills and DFS stacks are allocated millions of times
// on a text-heavy screen (one heavy test allocated 5.5 GB there), so the
// buffers live in a pool keyed by the flat pixel index instead of on the heap.
type glyphScratch struct {
	reached []bool
	stack   []int
	cells   []int
	colA    []int
	colB    []int

	// segmentInk's buffers
	edgeFrame   []bool
	core        []bool
	low         []bool
	compID      []int32
	owner       []int32
	next        []int32
	segStack    []int
	comps       []inkComp
	parent      []int
	groupOfComp []int32
	groupArea   []int
	groupY      []int
	keepGroup   []bool
	boxes       []Rect
	boxSet      []bool
}

func boolBuf(b []bool, n int) []bool {
	if cap(b) < n {
		return make([]bool, n)
	}
	b = b[:n]
	clear(b)
	return b
}

func intBuf(b []int, n int) []int {
	if cap(b) < n {
		return make([]int, n)
	}
	b = b[:n]
	clear(b)
	return b
}

func int32Buf(b []int32, n int) []int32 {
	if cap(b) < n {
		return make([]int32, n)
	}
	b = b[:n]
	clear(b)
	return b
}

var glyphScratchPool = sync.Pool{New: func() any { return new(glyphScratch) }}

// build measures the forms of a glyph in its box.
func (g *glyph) build(px *Pixels, bg rgb) {
	W, H := g.Rect.W(), g.Rect.H()
	g.bw, g.bh = W, H
	g.bmp = make([]bool, W*H)
	for y := 0; y < H; y++ {
		for x := 0; x < W; x++ {
			g.bmp[y*W+x] = g.ink(g.Rect.X0+x, g.Rect.Y0+y, g.m.thr)
		}
	}
	// Enclosed background: flood the background from the border of the box
	// grown by one pixel; background not reached is a closed loop.
	fw, fh := W+2, H+2
	sc := glyphScratchPool.Get().(*glyphScratch)
	n := fw * fh
	reached := sc.reached
	if cap(reached) < n {
		reached = make([]bool, n)
	} else {
		reached = reached[:n]
		clear(reached)
	}
	isbg := func(i int) bool {
		x, y := i%fw, i/fw
		if x <= 0 || y <= 0 || x >= fw-1 || y >= fh-1 {
			return true
		}
		return !g.bmp[(y-1)*W+(x-1)]
	}
	stack := sc.stack[:0]
	push := func(i int) {
		if !reached[i] && isbg(i) {
			reached[i] = true
			stack = append(stack, i)
		}
	}
	for x := 0; x < fw; x++ {
		push(x)
		push((fh-1)*fw + x)
	}
	for y := 1; y < fh-1; y++ {
		push(y * fw)
		push(y*fw + fw - 1)
	}
	for len(stack) > 0 {
		c := stack[len(stack)-1]
		stack = stack[:len(stack)-1]
		cx, cy := c%fw, c/fw
		if cx > 0 {
			push(c - 1)
		}
		if cx < fw-1 {
			push(c + 1)
		}
		if cy > 0 {
			push(c - fw)
		}
		if cy < fh-1 {
			push(c + fw)
		}
	}
	cells := sc.cells[:0]
	for y := 1; y < fh-1; y++ {
		for x := 1; x < fw-1; x++ {
			i := y*fw + x
			if reached[i] || !isbg(i) {
				continue
			}
			// An enclosed component of the background.
			cells = cells[:0]
			stack = append(stack[:0], i)
			reached[i] = true
			for len(stack) > 0 {
				c := stack[len(stack)-1]
				stack = stack[:len(stack)-1]
				cells = append(cells, c)
				cx, cy := c%fw, c/fw
				if cx > 1 {
					push(c - 1)
				}
				if cx < fw-2 {
					push(c + 1)
				}
				if cy > 1 {
					push(c - fw)
				}
				if cy < fh-2 {
					push(c + fw)
				}
			}
			if len(cells) < 2 {
				continue
			}
			h := hole{area: float64(len(cells))}
			for _, c := range cells {
				cx, cy := c%fw, c/fw
				h.cx += (float64(cx-1) + 0.5) / float64(W)
				h.cy += (float64(g.Rect.Y0+cy-1-g.m.XTop) + 0.5) / float64(g.m.XH)
			}
			h.cx /= float64(len(cells))
			h.cy /= float64(len(cells))
			g.holes = append(g.holes, h)
		}
	}
	sc.reached = reached[:0]
	sc.stack = stack[:0]
	sc.cells = cells[:0]
	glyphScratchPool.Put(sc)
	g.px, g.bg = px, bg
}

// y is the pixel row of a height relative to the x-height; heights within
// the band never leave it (0.95 of an 8-pixel band is still the baseline).
func (g *glyph) y(fy float64) int {
	y := g.m.XTop + int(math.Round(fy*float64(g.m.XH)))
	if fy >= 0 && fy <= 1 {
		y = max(g.m.XTop, min(g.m.Base, y))
	}
	return y
}

// xtol is the sideways tolerance of a probe: a stroke is a line, not a
// column, and hinting moves it by a pixel — but in a letter four pixels
// wide one pixel is a quarter of the letter, so there is none.
func (g *glyph) xtol() int {
	if g.Rect.W() >= 6 {
		return 1
	}
	return 0
}

// pix reports ink at a position relative to the box (x) and to the x-height
// (y), with the sideways tolerance.
func (g *glyph) pix(fx, fy float64) bool {
	x := g.Rect.X0
	if g.Rect.W() > 1 {
		x += int(math.Round(fx * float64(g.Rect.W()-1)))
	}
	y := g.y(fy)
	for dx := -g.xtol(); dx <= g.xtol(); dx++ {
		xx := x + dx
		if xx >= g.Rect.X0 && xx < g.Rect.X1 && y >= g.Rect.Y0 && y < g.Rect.Y1 {
			if g.bmp[(y-g.Rect.Y0)*g.bw+(xx-g.Rect.X0)] {
				return true
			}
			continue
		}
		if g.ink(xx, y, g.m.thr) {
			return true
		}
	}
	return false
}

// pixV reports ink at a position with the tolerance upward and downward.
func (g *glyph) pixV(fx, fy float64) bool {
	x := g.Rect.X0
	if g.Rect.W() > 1 {
		x += int(math.Round(fx * float64(g.Rect.W()-1)))
	}
	y := g.m.XTop + int(math.Round(fy*float64(g.m.XH)))
	for dy := -1; dy <= 1; dy++ {
		yy := y + dy
		if x >= g.Rect.X0 && x < g.Rect.X1 && yy >= g.Rect.Y0 && yy < g.Rect.Y1 {
			if g.bmp[(yy-g.Rect.Y0)*g.bw+(x-g.Rect.X0)] {
				return true
			}
			continue
		}
		if g.ink(x, yy, g.m.thr) {
			return true
		}
	}
	return false
}

// vfrac is the ink fraction along a vertical line at fx between fy0 and fy1.
func (g *glyph) vfrac(fx, fy0, fy1 float64) float64 {
	x := g.Rect.X0
	if g.Rect.W() > 1 {
		x += int(math.Round(fx * float64(g.Rect.W()-1)))
	}
	y0, y1 := g.y(fy0), g.y(fy1)
	n, hits := 0, 0
	for y := y0; y <= y1; y++ {
		n++
		ink := false
		for dx := -g.xtol(); dx <= g.xtol() && !ink; dx++ {
			xx := x + dx
			if xx >= g.Rect.X0 && xx < g.Rect.X1 && y >= g.Rect.Y0 && y < g.Rect.Y1 {
				ink = g.bmp[(y-g.Rect.Y0)*g.bw+(xx-g.Rect.X0)]
			} else {
				ink = g.ink(xx, y, g.m.thr)
			}
		}
		if ink {
			hits++
		}
	}
	return frac(hits, n)
}

// hfrac is the ink fraction along a horizontal line at fy between fx0 and fx1.
func (g *glyph) hfrac(fy, fx0, fx1 float64) float64 {
	y := g.m.XTop + int(math.Round(fy*float64(g.m.XH)))
	xa := g.Rect.X0 + int(math.Round(fx0*float64(g.Rect.W()-1)))
	xb := g.Rect.X0 + int(math.Round(fx1*float64(g.Rect.W()-1)))
	n, hits := 0, 0
	// A bar on the baseline or the top of the band is exactly there; inside
	// the band a bar may be a pixel higher or lower.
	tol := 1
	if y <= g.m.XTop || y >= g.m.Base {
		tol = 0
	}
	for x := min(xa, xb); x <= max(xa, xb); x++ {
		n++
		ink := false
		for dy := -tol; dy <= tol && !ink; dy++ {
			yy := y + dy
			if x >= g.Rect.X0 && x < g.Rect.X1 && yy >= g.Rect.Y0 && yy < g.Rect.Y1 {
				ink = g.bmp[(yy-g.Rect.Y0)*g.bw+(x-g.Rect.X0)]
			} else {
				ink = g.ink(x, yy, g.m.thr)
			}
		}
		if ink {
			hits++
		}
	}
	return frac(hits, n)
}

// dfrac is the ink fraction along a diagonal segment.
func (g *glyph) dfrac(fx0, fy0, fx1, fy1 float64) float64 {
	steps := max(2, int(math.Round(math.Max(math.Abs(fx1-fx0)*float64(g.Rect.W()), math.Abs(fy1-fy0)*float64(g.m.XH))*2)))
	n, hits := 0, 0
	for i := 0; i <= steps; i++ {
		t := float64(i) / float64(steps)
		n++
		if g.pixV(fx0+t*(fx1-fx0), fy0+t*(fy1-fy0)) {
			hits++
		}
	}
	return frac(hits, n)
}

func (g *glyph) hasHole(fx, fy float64) bool {
	for _, h := range g.holes {
		if math.Abs(h.cx-fx) <= 0.3 && math.Abs(h.cy-fy) <= 0.22 {
			return true
		}
	}
	return false
}

func frac(hits, n int) float64 {
	if n == 0 {
		return 0
	}
	return float64(hits) / float64(n)
}

// probeKind is a geometric form probed in a letter box.
type probeKind int

const (
	pV probeKind = iota // vertical stroke at fx between fy0..fy1: ink fraction ≥ want (want < 0: below |want|)
	pH                  // horizontal stroke at fy between fx0..fx1
	pD                  // diagonal from (fx0,fy0) to (fx1,fy1)
	pP                  // the point (fx,fy) is ink (or not)
	pO                  // a closed loop surrounds (fx,fy)
	pN                  // no closed loop anywhere in the box
	pF                  // share of the box that is ink ≥ want (want < 0: below |want|)
)

type formProbe struct {
	kind     probeKind
	fx, fy   float64
	fx1, fy1 float64
	want     float64
	ink      bool
}

func V(fx, fy0, fy1 float64) formProbe       { return formProbe{pV, fx, fy0, 0, fy1, 0.65, true} }
func H(fy, fx0, fx1 float64) formProbe       { return formProbe{pH, 0, fy, fx1, fx0, 0.65, true} }
func D(fx0, fy0, fx1, fy1 float64) formProbe { return formProbe{pD, fx0, fy0, fx1, fy1, 0.6, true} }
func P(fx, fy float64, ink bool) formProbe   { return formProbe{pP, fx, fy, 0, 0, 0, ink} }
func O(fx, fy float64) formProbe             { return formProbe{pO, fx, fy, 0, 0, 0, true} }
func N() formProbe                           { return formProbe{pN, 0, 0, 0, 0, 0, true} }
func NoV(fx, fy0, fy1 float64) formProbe     { return formProbe{pV, fx, fy0, 0, fy1, -0.4, false} }
func NoH(fy, fx0, fx1 float64) formProbe     { return formProbe{pH, 0, fy, fx1, fx0, -0.4, false} }
func Fill(want float64) formProbe            { return formProbe{pF, 0, 0, 0, 0, want, true} }

func (g *glyph) probe(pr formProbe) bool {
	switch pr.kind {
	case pV:
		v := g.vfrac(pr.fx, pr.fy, pr.fy1)
		return (pr.want >= 0 && v >= pr.want) || (pr.want < 0 && v < -pr.want)
	case pH:
		v := g.hfrac(pr.fy, pr.fx, pr.fx1)
		return (pr.want >= 0 && v >= pr.want) || (pr.want < 0 && v < -pr.want)
	case pD:
		return g.dfrac(pr.fx, pr.fy, pr.fx1, pr.fy1) >= pr.want
	case pP:
		return g.pix(pr.fx, pr.fy) == pr.ink
	case pO:
		return g.hasHole(pr.fx, pr.fy)
	case pN:
		return len(g.holes) == 0
	case pF:
		ink, n := 0, g.bw*g.bh
		for _, b := range g.bmp {
			if b {
				ink++
			}
		}
		v := frac(ink, n)
		return (pr.want >= 0 && v >= pr.want) || (pr.want < 0 && v < -pr.want)
	}
	return false
}

// probeString names a probe for diagnostics.
func probeString(pr formProbe) string {
	switch pr.kind {
	case pV:
		return fmt.Sprintf("V(%.2f,%.2f..%.2f)%s", pr.fx, pr.fy, pr.fy1, wantString(pr.want))
	case pH:
		return fmt.Sprintf("H(%.2f,%.2f..%.2f)%s", pr.fy, pr.fx, pr.fx1, wantString(pr.want))
	case pD:
		return fmt.Sprintf("D(%.2f,%.2f..%.2f,%.2f)", pr.fx, pr.fy, pr.fx1, pr.fy1)
	case pP:
		return fmt.Sprintf("P(%.2f,%.2f)%v", pr.fx, pr.fy, pr.ink)
	case pO:
		return fmt.Sprintf("O(%.2f,%.2f)", pr.fx, pr.fy)
	case pN:
		return "N"
	case pF:
		return fmt.Sprintf("F%s", wantString(pr.want))
	}
	return "?"
}

func wantString(w float64) string {
	if w < 0 {
		return fmt.Sprintf("<%.2f", -w)
	}
	return fmt.Sprintf(">=%.2f", w)
}

// Letter definitions: lowercase bodies (box = the x-height band).
var lowerBody = map[rune][]formProbe{
	'a': {O(0.5, 0.75), V(0.85, 0.1, 1.0), P(0.45, 0.08, true), P(0.4, 0.3, false), P(0.5, 0.5, true), H(0.95, 0.3, 0.8)},
	'c': {N(), P(0.5, 0.1, true), P(0.5, 0.9, true), P(0.15, 0.5, true), P(0.85, 0.5, false), V(0.15, 0.3, 0.7), P(0.75, 0.2, true), P(0.75, 0.8, true)},
	'e': {O(0.5, 0.3), H(0.5, 0.25, 0.8), P(0.15, 0.5, true), P(0.7, 0.75, false), P(0.5, 0.95, true), P(0.5, 0.5, true)},
	'm': {N(), V(0.08, 0.1, 1.0), V(0.9, 0.1, 1.0), V(0.5, 0.1, 0.4), P(0.3, 0.1, true), P(0.7, 0.1, true), P(0.3, 0.7, false), P(0.7, 0.7, false)},
	'n': {N(), V(0.1, 0.1, 1.0), V(0.9, 0.5, 1.0), P(0.5, 0.1, true), P(0.5, 0.6, false), P(0.85, 0.0, false)},
	'o': {O(0.5, 0.5), V(0.1, 0.3, 0.7), V(0.9, 0.3, 0.7), H(0.1, 0.3, 0.7), H(0.9, 0.3, 0.7), P(0.5, 0.5, false)},
	'r': {N(), V(0.1, 0.1, 1.0), H(0.0, 0.2, 0.9), P(0.85, 0.0, true), P(0.5, 0.5, false), NoV(0.85, 0.5, 1.0)},
	's': {N(), P(0.65, 0.1, true), P(0.3, 0.3, true), P(0.5, 0.5, true), P(0.7, 0.7, true), P(0.35, 0.9, true), NoV(0.1, 0.3, 0.7), NoV(0.9, 0.3, 0.7)},
	'u': {N(), V(0.1, 0.1, 0.8), V(0.9, 0.4, 1.0), P(0.5, 0.9, true), P(0.5, 0.45, false), H(0.95, 0.3, 0.8)},
	'v': {N(), D(0.1, 0.1, 0.5, 0.9), D(0.5, 0.9, 0.9, 0.1), P(0.5, 0.2, false), NoV(0.1, 0.1, 0.9), NoV(0.9, 0.1, 0.9)},
	'w': {N(), D(0.08, 0.1, 0.3, 0.9), D(0.3, 0.9, 0.5, 0.4), D(0.5, 0.4, 0.7, 0.9), D(0.7, 0.9, 0.92, 0.1), P(0.5, 0.15, false), NoV(0.1, 0.1, 0.9)},
	'x': {N(), D(0.15, 0.1, 0.85, 0.9), D(0.85, 0.1, 0.15, 0.9), P(0.5, 0.5, true), NoV(0.15, 0.2, 0.8)},
	'z': {N(), H(0.1, 0.2, 0.8), H(0.9, 0.2, 0.8), D(0.8, 0.15, 0.2, 0.85), NoV(0.15, 0.3, 0.7)},
	// a t whose stem barely leaves the band is classified as a body letter
	't': {N(), V(0.4, 0.05, 1.0), H(0.1, 0.1, 0.8), P(0.8, 0.9, true), P(0.85, 0.5, false), P(0.15, 0.5, false)},
	// a broken or heavy-dot i may lose its dot: a narrow stem in the band
	'i': {N(), V(0.5, 0.0, 1.0), P(0.5, -0.3, true)},
	'l': {N(), V(0.5, 0.0, 1.0)},
}

// Letters whose body reaches above the x-height (capitals, ascenders, t):
// the box runs from about -0.25 (the cap line) to the baseline.
var lowerAsc = map[rune][]formProbe{
	'b': {O(0.5, 0.55), V(0.1, -0.2, 1.0), V(0.85, 0.2, 1.0), P(0.5, -0.1, true)},
	'd': {O(0.5, 0.55), V(0.9, -0.2, 1.0), V(0.1, 0.2, 1.0), P(0.5, -0.1, true)},
	'f': {N(), V(0.45, -0.2, 1.0), H(-0.2, 0.4, 0.9), H(0.3, 0.15, 0.7), P(0.85, 0.3, false)},
	'h': {N(), V(0.1, -0.2, 1.0), V(0.85, 0.5, 1.0), P(0.5, 0.15, true), P(0.5, 0.6, false)},
	'k': {N(), V(0.1, -0.2, 1.0), D(0.2, 0.45, 0.9, -0.15), D(0.25, 0.4, 0.9, 0.95), P(0.85, 0.45, false)},
	'l': {N(), V(0.5, -0.2, 1.0)},
	't': {N(), V(0.4, -0.2, 1.0), H(0.15, 0.1, 0.8), P(0.8, 0.9, true), P(0.85, 0.5, false), P(0.15, 0.5, false)},
	'A': {N(), D(0.12, 0.95, 0.5, -0.15), D(0.5, -0.15, 0.88, 0.95), H(0.6, 0.3, 0.7), P(0.5, -0.1, false), NoV(0.1, 0.2, 0.8)},
	'B': {V(0.15, -0.2, 1.0), O(0.55, 0.1), O(0.55, 0.65)},
	'C': {N(), P(0.5, -0.15, true), P(0.5, 0.95, true), P(0.15, 0.4, true), P(0.85, 0.4, false), V(0.12, 0.15, 0.75), P(0.75, -0.05, true), P(0.75, 0.85, true)},
	'D': {V(0.15, -0.2, 1.0), O(0.5, 0.4)},
	'E': {N(), V(0.15, -0.2, 1.0), H(-0.15, 0.2, 0.85), H(0.4, 0.2, 0.75), H(0.95, 0.2, 0.85), P(0.85, 0.15, false), P(0.85, 0.7, false)},
	'F': {N(), V(0.15, -0.2, 1.0), H(-0.15, 0.2, 0.85), H(0.4, 0.2, 0.75), NoH(0.95, 0.3, 0.8), P(0.6, 0.95, false)},
	'G': {N(), P(0.5, -0.15, true), P(0.5, 0.95, true), P(0.15, 0.4, true), P(0.8, -0.05, true), H(0.6, 0.55, 0.85), V(0.85, 0.4, 0.75), P(0.5, 0.3, false)},
	'H': {N(), V(0.15, -0.2, 1.0), V(0.85, -0.2, 1.0), H(0.4, 0.3, 0.7)},
	'I': {N(), V(0.5, -0.2, 1.0)},
	'J': {N(), V(0.75, -0.2, 0.85), P(0.3, 0.9, true), P(0.15, 0.4, false), H(0.95, 0.3, 0.7)},
	'K': {N(), V(0.15, -0.2, 1.0), D(0.2, 0.45, 0.85, -0.15), D(0.25, 0.4, 0.85, 0.95), P(0.85, 0.45, false), NoH(-0.15, 0.3, 0.8), NoH(0.4, 0.5, 0.9)},
	'L': {N(), V(0.15, -0.2, 1.0), H(0.95, 0.3, 0.8), NoH(-0.1, 0.3, 0.8), P(0.6, 0.0, false)},
	'M': {N(), V(0.1, -0.2, 1.0), V(0.9, -0.2, 1.0), D(0.1, -0.15, 0.5, 0.5), D(0.5, 0.5, 0.9, -0.15), P(0.5, 0.75, false)},
	'N': {N(), V(0.15, -0.2, 1.0), V(0.85, -0.2, 1.0), D(0.15, -0.15, 0.85, 0.95)},
	'O': {O(0.5, 0.4), V(0.1, 0.1, 0.8), V(0.9, 0.1, 0.8), H(-0.1, 0.3, 0.7), H(0.95, 0.3, 0.7)},
	'P': {V(0.15, -0.2, 1.0), O(0.55, 0.1), P(0.6, 0.8, false), NoH(0.9, 0.3, 0.7)},
	'Q': {O(0.5, 0.4), V(0.1, 0.1, 0.8), V(0.9, 0.1, 0.8), P(0.75, 0.85, true)},
	'R': {V(0.15, -0.2, 1.0), O(0.55, 0.1), D(0.5, 0.4, 0.85, 0.95), P(0.3, 0.8, false)},
	'S': {N(), P(0.65, -0.1, true), P(0.3, 0.05, true), P(0.5, 0.4, true), P(0.7, 0.7, true), P(0.35, 0.95, true), NoV(0.15, 0.1, 0.6), NoV(0.85, 0.4, 0.9)},
	'T': {N(), H(-0.15, 0.1, 0.9), V(0.5, -0.15, 1.0), P(0.15, 0.5, false), P(0.85, 0.5, false)},
	'U': {N(), V(0.15, -0.15, 0.7), V(0.85, -0.15, 0.7), P(0.5, 0.95, true), P(0.5, -0.1, false)},
	'V': {N(), D(0.12, -0.15, 0.5, 0.95), D(0.5, 0.95, 0.88, -0.15), P(0.5, 0.0, false), NoV(0.15, 0.3, 0.9)},
	'W': {N(), D(0.05, -0.15, 0.3, 0.95), D(0.3, 0.95, 0.5, 0.3), D(0.5, 0.3, 0.7, 0.95), D(0.7, 0.95, 0.95, -0.15), P(0.5, -0.05, false), NoV(0.1, 0.1, 0.9)},
	'X': {N(), D(0.15, -0.15, 0.85, 0.95), D(0.85, -0.15, 0.15, 0.95), P(0.5, 0.4, true), NoV(0.15, 0.3, 0.9)},
	'Y': {N(), D(0.12, -0.15, 0.5, 0.35), D(0.88, -0.15, 0.5, 0.35), V(0.5, 0.4, 1.0), P(0.5, -0.1, false)},
	'Z': {N(), H(-0.1, 0.2, 0.8), H(0.95, 0.2, 0.8), D(0.8, -0.15, 0.2, 0.9), NoV(0.15, 0.3, 0.7)},
	'0': {O(0.5, 0.4), V(0.15, -0.1, 0.9), V(0.85, -0.1, 0.9)},
	'1': {N(), V(0.5, -0.15, 1.0), P(0.2, -0.05, true)},
	'2': {N(), H(-0.1, 0.2, 0.8), H(0.95, 0.2, 0.8), D(0.8, -0.05, 0.2, 0.85), P(0.15, -0.05, false)},
	'3': {N(), P(0.5, -0.1, true), H(0.4, 0.5, 0.85), H(0.95, 0.3, 0.8), V(0.85, 0.1, 0.9), P(0.15, 0.4, false)},
	'4': {N(), V(0.75, -0.15, 1.0), H(0.65, 0.2, 0.8), D(0.5, -0.15, 0.2, 0.65)},
	'5': {O(0.5, 0.7), H(-0.1, 0.2, 0.85), V(0.15, -0.1, 0.3)},
	'6': {O(0.5, 0.65), P(0.5, -0.1, false), P(0.15, 0.3, true)},
	'7': {N(), H(-0.1, 0.2, 0.85), D(0.75, -0.05, 0.4, 0.95), P(0.3, 0.5, false)},
	'8': {O(0.5, 0.15), O(0.5, 0.65)},
	'9': {O(0.5, 0.35), P(0.85, 0.9, true)},
}

// Letters whose body reaches below the baseline.
var lowerDesc = map[rune][]formProbe{
	'g': {O(0.5, 0.4), V(0.85, 0.1, 1.3), P(0.35, 1.25, true), H(0.95, 0.3, 0.8)},
	'j': {N(), V(0.5, 0.0, 1.3), P(0.5, -0.3, true), P(0.25, 1.25, true)},
	'p': {O(0.5, 0.45), V(0.1, 0.1, 1.3), V(0.9, 0.1, 0.8)},
	'q': {O(0.5, 0.45), V(0.9, 0.1, 1.3), V(0.1, 0.1, 0.8)},
	'y': {N(), D(0.1, 0.1, 0.5, 0.6), V(0.85, 0.1, 1.3), P(0.3, 1.25, true), P(0.15, 0.85, false)},
}

// inkComp is one connected component of a line's ink at the segmentation
// threshold.
type inkComp struct {
	box  Rect
	area int
	topW int // width of the ink in the component's top quarter
	midW int // width of the ink in the middle third (a stem stays narrow)
}

// glyphSeg is one segmented glyph: its box and the mask of pixels that belong
// to it (the mask keeps a kerned neighbour's ink out of the shape model).
type glyphSeg struct {
	rect Rect
	mask []bool
}

// segmentInk splits a box into glyph boxes from its connected ink
// components. Connectivity is measured at the segmentation threshold (so
// anti-aliased bridges do not glue letters together); each component then
// grows a halo of low-threshold anti-aliased pixels before its box is taken.
// A detached dot above a narrow stem (i/j/!) and the stacked pieces of
// '=' / ':' / ';' are merged into one glyph.
func segmentInk(li *lineInk, box Rect, m lineMetrics) []glyphSeg {
	box = box.Clamp(li.X0+li.W, li.Y0+li.H)
	w, h := box.W(), box.H()
	if w <= 0 || h <= 0 {
		return nil
	}
	sc := glyphScratchPool.Get().(*glyphScratch)
	defer func() { glyphScratchPool.Put(sc) }()
	n := w * h
	// Frame columns at the extreme sides of a wide line are not glyphs. A
	// frame line runs the whole band height; a letter stem that happens to
	// stand at the line's edge (the F of "File") stops at the baseline and
	// leaves the band's end rows empty.
	edgeFrame := boolBuf(sc.edgeFrame, w)
	if w > max(24, h*2) {
		for x := 0; x < w; x++ {
			if x > 4 && x < w-5 {
				continue
			}
			n := 0
			for y := 0; y < h; y++ {
				if li.ink(box.X0+x, box.Y0+y, m.segThr) {
					n++
				}
			}
			edgeFrame[x] = n*100 >= h*92 && li.ink(box.X0+x, box.Y0, m.segThr) && li.ink(box.X0+x, box.Y1-1, m.segThr)
		}
	}
	core := boolBuf(sc.core, n)
	low := boolBuf(sc.low, n)
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			if edgeFrame[x] {
				continue
			}
			core[y*w+x] = li.ink(box.X0+x, box.Y0+y, m.segThr)
			low[y*w+x] = li.ink(box.X0+x, box.Y0+y, m.thr)
		}
	}
	// Connected core components (8-connected).
	compID := int32Buf(sc.compID, n) // 1..N
	comps := sc.comps[:0]
	stack := sc.segStack[:0]
	for i := 0; i < len(core); i++ {
		if !core[i] || compID[i] != 0 {
			continue
		}
		id := int32(len(comps) + 1)
		stack = stack[:0]
		stack = append(stack, i)
		compID[i] = id
		b := Rect{X0: w, Y0: h}
		area := 0
		for len(stack) > 0 {
			p := stack[len(stack)-1]
			stack = stack[:len(stack)-1]
			area++
			px, py := p%w, p/w
			b.X0, b.Y0 = min(b.X0, px), min(b.Y0, py)
			b.X1, b.Y1 = max(b.X1, px+1), max(b.Y1, py+1)
			for dy := -1; dy <= 1; dy++ {
				for dx := -1; dx <= 1; dx++ {
					x, y := px+dx, py+dy
					if x < 0 || y < 0 || x >= w || y >= h {
						continue
					}
					q := y*w + x
					if core[q] && compID[q] == 0 {
						compID[q] = id
						stack = append(stack, q)
					}
				}
			}
		}
		// Width of the top quarter: a monospaced i has a narrow stem with
		// wide serifs at the bottom, while a bowl letter is wide throughout.
		topW := 0
		topRows := max(1, (b.H()+3)/4)
		for y := b.Y0; y < min(b.Y1, b.Y0+topRows); y++ {
			x0, x1 := w, 0
			for x := b.X0; x < b.X1; x++ {
				if compID[y*w+x] == id {
					x0, x1 = min(x0, x), max(x1, x+1)
				}
			}
			if x1 > x0 {
				topW = max(topW, x1-x0)
			}
		}
		midW := 0
		midRows := max(1, b.H()/3)
		midY0 := b.Y0 + (b.H()-midRows)/2
		for y := midY0; y < min(b.Y1, midY0+midRows); y++ {
			x0, x1 := w, 0
			for x := b.X0; x < b.X1; x++ {
				if compID[y*w+x] == id {
					x0, x1 = min(x0, x), max(x1, x+1)
				}
			}
			if x1 > x0 {
				midW = max(midW, x1-x0)
			}
		}
		comps = append(comps, inkComp{box: Rect{X0: box.X0 + b.X0, Y0: box.Y0 + b.Y0, X1: box.X0 + b.X1, Y1: box.Y0 + b.Y1}, area: area, topW: topW, midW: midW})
	}
	if len(comps) == 0 {
		sc.edgeFrame, sc.core, sc.low, sc.compID, sc.segStack, sc.comps = edgeFrame[:0], core[:0], low[:0], compID[:0], stack[:0], comps[:0]
		return nil
	}
	// Union components that are pieces of one glyph.
	parent := intBuf(sc.parent, len(comps))
	for i := range parent {
		parent[i] = i
	}
	var find func(int) int
	find = func(x int) int {
		for parent[x] != x {
			parent[x] = parent[parent[x]]
			x = parent[x]
		}
		return x
	}
	union := func(a, b int) {
		ra, rb := find(a), find(b)
		if ra != rb {
			parent[rb] = ra
		}
	}
	for i := 0; i < len(comps); i++ {
		for j := i + 1; j < len(comps); j++ {
			if sameGlyphComponents(comps[i], comps[j], m.XH) {
				union(i, j)
			}
		}
	}
	// Assign each core component a compact group id.
	groupOfComp := int32Buf(sc.groupOfComp, len(comps))
	byRoot := map[int]int32{}
	groupArea := sc.groupArea[:0]
	for i := range comps {
		r := find(i)
		gid, ok := byRoot[r]
		if !ok {
			gid = int32(len(groupArea) + 1)
			byRoot[r] = gid
			groupArea = append(groupArea, 0)
		}
		groupOfComp[i] = gid
		groupArea[gid-1] += comps[i].area
	}
	// Filter isolated single-pixel noise when the box also holds real glyphs
	// (a stray antialiased tip of a neighbouring letter after a cut). A
	// single pixel on the baseline or above the x-height is a mark — a
	// period at 12 px is one strong pixel and its anti-aliased neighbours —
	// and is kept; its halo grows it into the full dot.
	groupY := intBuf(sc.groupY, len(groupArea))
	for i := range groupY {
		groupY[i] = -1
	}
	for i := range comps {
		gid := groupOfComp[i] - 1
		if groupY[gid] < 0 || comps[i].box.Y1-1 > groupY[gid] {
			groupY[gid] = comps[i].box.Y1 - 1
		}
	}
	keepGroup := boolBuf(sc.keepGroup, len(groupArea)+1)
	for gid := 1; gid <= len(groupArea); gid++ {
		keepGroup[gid] = groupArea[gid-1] >= 2
		if groupArea[gid-1] == 1 && (groupY[gid-1] <= m.XTop || groupY[gid-1] >= m.Base-1) {
			keepGroup[gid] = true
		}
	}
	if len(groupArea) == 1 && groupArea[0] > 0 {
		keepGroup[1] = true // a lone dot/period is still a glyph
	}
	// Owner map in the box's coordinate frame: core pixels first, then grow
	// into low-threshold anti-aliased pixels reachable from exactly one group.
	owner := int32Buf(sc.owner, n)
	for i, id := range compID {
		if id != 0 {
			gid := groupOfComp[id-1]
			if keepGroup[gid] {
				owner[i] = gid
			}
		}
	}
	next := sc.next
	for pass := 0; pass < 2; pass++ {
		next = int32BufCopy(next, owner)
		for y := 0; y < h; y++ {
			for x := 0; x < w; x++ {
				i := y*w + x
				if owner[i] != 0 || !low[i] {
					continue
				}
				var one int32
				conflict := false
				for dy := -1; dy <= 1; dy++ {
					for dx := -1; dx <= 1; dx++ {
						xx, yy := x+dx, y+dy
						if xx < 0 || yy < 0 || xx >= w || yy >= h {
							continue
						}
						o := owner[yy*w+xx]
						if o == 0 {
							continue
						}
						if one == 0 {
							one = o
						} else if one != o {
							conflict = true
						}
					}
				}
				if one != 0 && !conflict {
					next[i] = one
				}
			}
		}
		owner, next = next, owner
	}
	// Final boxes from every pixel owned by a group.
	boxes := sc.boxes
	if cap(boxes) < len(groupArea) {
		boxes = make([]Rect, len(groupArea))
	} else {
		boxes = boxes[:len(groupArea)]
		clear(boxes)
	}
	boxSet := boolBuf(sc.boxSet, len(groupArea))
	for i, gid := range owner {
		if gid == 0 {
			continue
		}
		gi := gid - 1
		x, y := i%w, i/w
		b := boxes[gi]
		if !boxSet[gi] {
			b = Rect{X0: x, Y0: y, X1: x + 1, Y1: y + 1}
			boxSet[gi] = true
		} else {
			b.X0, b.Y0 = min(b.X0, x), min(b.Y0, y)
			b.X1, b.Y1 = max(b.X1, x+1), max(b.Y1, y+1)
		}
		boxes[gi] = b
	}
	// Build each group's ownership mask inside its own final box.
	out := make([]glyphSeg, 0, len(groupArea))
	for gi, ok := range boxSet {
		if !ok {
			continue
		}
		b := boxes[gi]
		gid := int32(gi + 1)
		bw := b.W()
		mask := make([]bool, bw*b.H())
		for i, ownerID := range owner {
			if ownerID != gid {
				continue
			}
			x, y := i%w, i/w
			mask[(y-b.Y0)*bw+(x-b.X0)] = true
		}
		out = append(out, glyphSeg{
			rect: Rect{X0: box.X0 + b.X0, Y0: box.Y0 + b.Y0, X1: box.X0 + b.X1, Y1: box.Y0 + b.Y1},
			mask: mask,
		})
	}
	sort.Slice(out, func(i, j int) bool {
		if out[i].rect.X0 != out[j].rect.X0 {
			return out[i].rect.X0 < out[j].rect.X0
		}
		return out[i].rect.Y0 < out[j].rect.Y0
	})
	sc.edgeFrame, sc.core, sc.low, sc.compID, sc.segStack, sc.comps = edgeFrame[:0], core[:0], low[:0], compID[:0], stack[:0], comps[:0]
	sc.parent, sc.groupOfComp, sc.groupArea = parent[:0], groupOfComp[:0], groupArea[:0]
	sc.groupY, sc.keepGroup, sc.boxes, sc.boxSet = groupY[:0], keepGroup[:0], boxes[:0], boxSet[:0]
	sc.owner, sc.next = owner[:0], next[:0]
	return out
}

// int32BufCopy returns a cleared copy of src in a buffer the pool can reuse.
func int32BufCopy(b, src []int32) []int32 {
	if cap(b) < len(src) {
		b = make([]int32, len(src))
	} else {
		b = b[:len(src)]
		clear(b)
	}
	copy(b, src)
	return b
}

// sameGlyphComponents reports whether two ink components are parts of one
// glyph (a dot above i/j, the two bars of '=', the dots of ':' or a quote).
// Side-by-side kerned letters are not merged: their boxes overlap in x but
// their vertical extents overlap as well.
func sameGlyphComponents(a, b inkComp, xh int) bool {
	ra, rb := a.box, b.box
	if ra.Empty() || rb.Empty() {
		return false
	}
	// A component almost wholly inside another's bounding box is part of
	// that glyph: the dot/slash inside a monospaced zero, an inner mark.
	if inter := ra.Intersection(rb); !inter.Empty() {
		minArea := min(ra.Area(), rb.Area())
		if minArea > 0 && inter.Area()*10 >= minArea*8 {
			return true
		}
	}
	xov := min(ra.X1, rb.X1) - max(ra.X0, rb.X0)
	yov := min(ra.Y1, rb.Y1) - max(ra.Y0, rb.Y0)
	// Two small dots side by side: a double quote.
	if xov <= 0 && yov > 0 {
		gap := max(ra.X0, rb.X0) - min(ra.X1, rb.X1)
		if gap >= 0 && gap <= max(1, xh/3) &&
			ra.W() <= max(3, xh/2) && rb.W() <= max(3, xh/2) &&
			ra.H() <= max(3, xh/2) && rb.H() <= max(3, xh/2) &&
			abs64(ra.Y0-rb.Y0) <= 2 && abs64(ra.Y1-rb.Y1) <= 2 &&
			ra.W()+rb.W()+gap <= max(3, xh*4/5) {
			return true
		}
		// A tiny detached arm/serif beside the top of a larger glyph (an r's
		// terminal split off by the threshold) belongs to that glyph. A
		// baseline comma/period sits low and is not merged.
		small, big := ra, rb
		if rb.Area() > ra.Area() {
			small, big = rb, ra
		}
		if gap >= 0 && gap <= 1 && small.W() <= max(2, xh/2) && small.H() <= max(3, xh/2) &&
			small.Y0 >= big.Y0-1 && small.Y1 <= big.Y1+1 &&
			(small.Y0+small.Y1)/2 <= big.Y0+big.H()/2+1 &&
			big.W() >= small.W() && big.H() >= small.H()*2 {
			return true
		}
		return false
	}
	if xov <= 0 {
		return false
	}
	// Vertically stacked pieces only (dot + stem, equals bars, colon dots).
	if yov > 1 || -yov > max(3, xh/2) {
		return false
	}
	minW, maxW := min(ra.W(), rb.W()), max(ra.W(), rb.W())
	if xov*10 < minW*6 {
		return false
	}
	main, other := a, b
	if b.box.Area() > a.box.Area() {
		main, other = b, a
	}
	// A narrow main glyph (i/l/!/?/j) may carry a detached dot; or two
	// pieces of similar width stacked closely (equals, colon, semicolon).
	similarWidth := minW*10 >= maxW*6
	narrowMain := main.box.W()*5 <= main.box.H()*3
	stemLike := main.topW <= max(2, main.box.H()/2) && main.midW <= max(2, main.box.H()/3)
	if narrowMain || stemLike {
		return true
	}
	if similarWidth && main.box.H() <= max(3, xh*4/5) && other.box.H() <= max(3, xh*4/5) {
		return true
	}
	return false
}

// segmentGlyphs splits a text line into letter boxes from its connected ink
// components and their anti-aliased halos.
func segmentGlyphs(li *lineInk, line Rect, m lineMetrics) []Rect {
	segs := segmentInk(li, line, m)
	out := make([]Rect, 0, len(segs))
	for _, s := range segs {
		out = append(out, s.rect)
	}
	return out
}

// refineBox re-segments a sub-box into its own glyph components. It is used
// after a cut inside a touching pair: pixels of the other letter that sit in
// the same rectangle are rejected instead of polluting this glyph's shape.
func (lr *lineReader) refineBox(box Rect) []Rect {
	segs := segmentInk(lr.li, box, lr.m)
	out := make([]Rect, 0, len(segs))
	for _, s := range segs {
		if len(segs) > 1 && (s.rect.X0 <= box.X0 || s.rect.X1 >= box.X1) {
			// A one-pixel piece on the sub-box's edge is the tip of the
			// neighbouring glyph that the cut left behind, not part of
			// this glyph.
			area := 0
			for _, b := range s.mask {
				if b {
					area++
				}
			}
			if area <= 2 {
				continue
			}
		}
		lr.setMask(s.rect, s.mask)
		out = append(out, s.rect)
	}
	return out
}

// classify decides the letter's class (body, tall, descending, dotted) from
// its ink, sets the box to the class band and measures the forms in it.
func (g *glyph) classify(px *Pixels, li *lineInk, bg rgb) {
	g.li = li
	m := g.m
	W := g.Rect.W()
	rawX0, rawY0 := g.Rect.X0, g.Rect.Y0
	// Column extents: where each column's ink starts and ends.
	sc := glyphScratchPool.Get().(*glyphScratch)
	colTop := intBuf(sc.colA, W)
	colBot := intBuf(sc.colB, W)
	defer func() {
		sc.colA, sc.colB = colTop[:0], colBot[:0]
		glyphScratchPool.Put(sc)
	}()
	for x := 0; x < W; x++ {
		colTop[x], colBot[x] = -1, -1
		for y := g.Rect.Y0; y < g.Rect.Y1; y++ {
			if g.ink(g.Rect.X0+x, y, m.thr) {
				if colTop[x] < 0 {
					colTop[x] = y
				}
				colBot[x] = y
			}
		}
	}
	inkCols, above, below := 0, 0, 0
	for x := 0; x < W; x++ {
		if colTop[x] < 0 {
			continue
		}
		inkCols++
		// A stroke rises above the band when its ink is continuous from
		// above the band down into it (the end of a neighbour's bar is not
		// continuous: a gap of background separates it from the letter).
		n, continuous := 0, true
		for y := colTop[x]; y <= m.XTop+1; y++ {
			if g.ink(g.Rect.X0+x, y, m.thr) {
				if y < m.XTop {
					n++
				}
			} else if y >= colTop[x] && y <= m.XTop+1 {
				continuous = false
				break
			}
		}
		if n >= 2 && continuous {
			above++
		}
		n, continuous = 0, true
		for y := colBot[x]; y >= m.Base-1; y-- {
			if g.ink(g.Rect.X0+x, y, m.thr) {
				if y > m.Base {
					n++
				}
			} else {
				continuous = false
				break
			}
		}
		if n >= 2 && continuous {
			below++
		}
	}
	if inkCols == 0 {
		return
	}
	g.tall = float64(above) >= 0.25*float64(inkCols)
	g.desc = float64(below) >= 0.25*float64(inkCols)
	// A dot above a narrow stem (i, j): below the top of the box a row is
	// narrower than the top row and than the stem in the band.
	if g.Rect.Y0 < m.XTop-1 && W <= int(0.5*float64(m.XH))+1 {
		width := func(y int) int {
			n := 0
			for x := 0; x < W; x++ {
				if g.ink(g.Rect.X0+x, y, m.thr) {
					n++
				}
			}
			return n
		}
		top, body := width(g.Rect.Y0), 0
		for y := m.XTop; y <= m.Base; y++ {
			body = max(body, width(y))
		}
		for y := g.Rect.Y0 + 1; y <= m.XTop; y++ {
			if top >= 1 && width(y) < top && width(y) < body {
				g.dotAbove = true
				g.tall = false
				break
			}
		}
	}
	switch {
	case g.tall:
		g.Rect.Y0 = min(g.Rect.Y0, m.XTop-int(math.Round(0.25*float64(m.XH))))
	case g.dotAbove:
		g.Rect.Y0 = m.XTop
	default:
		g.Rect.Y0 = m.XTop
	}
	if g.desc {
		g.Rect.Y1 = max(g.Rect.Y1, m.Base+1+int(math.Round(0.25*float64(m.XH))))
	} else {
		g.Rect.Y1 = m.Base + 1
	}
	// Full-height stems: columns whose body rows (below the arch row) are
	// ink; adjacent columns are one stroke. Joins: columns carrying only
	// the arch rows above the body — where touching letters are bound.
	stems := 0
	var joins []int
	prev := false
	for x := 0; x < W; x++ {
		body := 0
		for y := m.XTop + 1; y <= m.Base; y++ {
			if g.ink(rawX0+x, y, m.thr) {
				body++
			}
		}
		belowArch := 0
		for y := m.XTop + 2; y <= m.Base; y++ {
			if g.ink(rawX0+x, y, m.thr) {
				belowArch++
			}
		}
		full := float64(body) >= 0.7*float64(m.Base-m.XTop)
		arch := 0
		for y := rawY0; y <= m.XTop+1; y++ {
			if g.ink(rawX0+x, y, m.thr) {
				arch++
			}
		}
		archOnly := belowArch == 0 && arch > 0
		if full {
			if !prev {
				stems++
			}
			prev = true
		} else {
			prev = false
			if archOnly {
				joins = append(joins, x)
			}
		}
	}
	g.stems, g.joins = stems, joins
	g.build(px, bg)
}

// glyphScores is what one letter box tells about each letter.
type glyphScores struct {
	best      rune
	conf      float64
	s         map[rune]float64
	grid      []float64 // the entropy validator's raw arguments: ink per grid cell
	dist      float64   // distance of the grid from the chosen form's reference grid
	validated bool      // the entropy validator confirmed the reading
	corrected bool      // …and changed it
	byMask    bool      // the masks of the rendered digits decided (a small glyph)
}

func (g *glyph) score() glyphScores {
	xh := float64(g.m.XH)
	w := float64(g.Rect.W())
	narrow := w <= 0.45*xh
	wide := w >= 1.2*xh
	gs := glyphScores{best: '?', s: map[rune]float64{}}
	score := func(table map[rune][]formProbe, filter func(rune) bool) {
		for ch, probes := range table {
			if filter != nil && !filter(ch) {
				continue
			}
			ok := 0
			for _, pr := range probes {
				if g.probe(pr) {
					ok++
				}
			}
			v := float64(ok) / float64(max(1, len(probes)))
			gs.s[ch] = v
			if v > gs.conf {
				gs.best, gs.conf = ch, v
			}
		}
	}
	isWide := func(ch rune) bool { return ch == 'm' || ch == 'w' || ch == 'M' || ch == 'W' }
	isNarrow := func(ch rune) bool {
		return ch == 'i' || ch == 'l' || ch == 'I' || ch == 'j' || ch == '1'
	}
	if g.desc {
		score(lowerDesc, nil)
		if narrow {
			score(lowerAsc, isNarrow)
		}
	} else if g.tall {
		score(lowerAsc, func(ch rune) bool {
			if wide {
				return isWide(ch)
			}
			if narrow {
				return isNarrow(ch)
			}
			return !isWide(ch) && !isNarrow(ch)
		})
		if !narrow {
			score(lowerBody, func(ch rune) bool { return !isWide(ch) && !isNarrow(ch) })
		}
	} else {
		score(lowerBody, func(ch rune) bool {
			if wide {
				return isWide(ch)
			}
			if narrow {
				return isNarrow(ch)
			}
			return !isWide(ch) && !isNarrow(ch)
		})
	}
	if g.dotAbove {
		// Only i and j carry a dot above the body.
		for ch := range gs.s {
			if ch != 'i' && ch != 'j' {
				gs.s[ch] *= 0.5
			}
		}
		gs.best, gs.conf = '?', 0
		for _, ch := range letterAlphabet {
			if v := gs.s[ch]; v > gs.conf {
				gs.best, gs.conf = ch, v
			}
		}
	}
	return gs
}

// glyphItem is one segmented letter box with its letter scores.
type glyphItem struct {
	g         glyph
	s         glyphScores
	gapBefore int // background columns before it
	raw       Rect
}

// alternatives lists the ways a line can be cut into letters. A box that
// holds two touching letters (wider than a letter, several stems, or a join
// column) is split at the valley where the glyph model gains the most; the
// halves are refined into their own ink components and recursively split if
// they still hold more than one letter. The unsplit line is kept as a
// fallback for the line-level likelihood to choose.
func (lr *lineReader) alternatives(boxes []Rect) [][]Rect {
	if len(boxes) == 0 {
		return [][]Rect{boxes}
	}
	var refined []Rect
	for _, b := range boxes {
		refined = append(refined, lr.refineGlyphBox(b, 5)...)
	}
	out := [][]Rect{refined}
	if len(refined) != len(boxes) {
		out = append(out, append([]Rect(nil), boxes...))
	}
	return out
}

// refineGlyphBox splits one box into glyphs. A box that is wider than a
// letter, has several stems/joins or is unreadable is partitioned by dynamic
// programming over candidate column valleys: the best sequence of
// single-glyph segments wins, not the best one-cut-at-a-time guess. This is
// what separates three or four touching small letters (or a whole narrow
// monospaced word merged by anti-aliasing).
func (lr *lineReader) refineGlyphBox(b Rect, depth int) []Rect {
	if depth <= 0 || !lr.maySplit(b) {
		return []Rect{b}
	}
	if key, ok := lr.refineKeyFor(b, depth); ok {
		refineMemo.Lock()
		cached, hit := refineMemo.m[key]
		refineMemo.Unlock()
		if hit {
			out := make([]Rect, len(cached.boxes))
			for i, rb := range cached.boxes {
				r := Rect{X0: b.X0 + rb.X0, Y0: b.Y0 + rb.Y0, X1: b.X0 + rb.X1, Y1: b.Y0 + rb.Y1}
				out[i] = r
				if cached.masks[i] != nil {
					lr.setMask(r, cached.masks[i])
				}
			}
			return out
		}
		var out []Rect
		out = lr.refineGlyphBoxUncached(b, depth)
		lr.rememberRefine(key, b, out)
		return out
	}
	return lr.refineGlyphBoxUncached(b, depth)
}

// refineMemoCtl bounds the refine memo: a glyph box is split the same way
// when its ink, the line's scale and the reader's settings are the same, no
// matter where on the screen (or in which frame) it was read.
type refineKey struct {
	m        lineMetrics
	w, h     int32
	depth    int8
	digits   bool
	content  uint64
	content2 uint64
	mask     uint64
	pitch    uint8 // the line's glyph pitch (px), which bounds a segment's width
	numeric  uint8 // 1 when the line's lone glyphs are digits and signs only
}

type refineVal struct {
	boxes []Rect   // relative to the box origin
	masks [][]bool // pixel-ownership mask per box (nil when none)
}

var refineMemo = struct {
	sync.Mutex
	m map[refineKey]refineVal
}{}

const refineMemoLimit = 4096

// refineKeyFor hashes everything the split of box b reads: the tone values
// inside the box (as lineInk holds them, 0 outside the line box), the line
// metrics, the box's ownership mask and the reader's digit setting.
func (lr *lineReader) refineKeyFor(b Rect, depth int) (refineKey, bool) {
	if lr.li == nil || lr.li.W <= 0 || lr.li.H <= 0 || b.W() <= 0 || b.H() <= 0 || b.W()*b.H() > 4096 {
		return refineKey{}, false
	}
	const fnvOff, fnvPrime = uint64(1469598103934665603), uint64(1099511628211)
	a, c := fnvOff, uint64(0x9e3779b97f4a7c15)
	liW, liH, liX0, liY0 := lr.li.W, lr.li.H, lr.li.X0, lr.li.Y0
	for y := b.Y0; y < b.Y1; y++ {
		ly := y - liY0
		for x := b.X0; x < b.X1; x++ {
			lx := x - liX0
			v := 0
			if lx >= 0 && lx < liW && ly >= 0 && ly < liH {
				v = lr.li.tone[ly*liW+lx]
			}
			a = (a ^ uint64(v)) * fnvPrime
			c += (uint64(v) + 1) * 0x9e3779b97f4a7c15
			c = (c << 13) | (c >> 51)
		}
	}
	mh := uint64(fnvOff)
	if mask := lr.maskFor(b); mask != nil && len(mask) == b.W()*b.H() {
		for _, t := range mask {
			if t {
				mh = (mh ^ 1) * fnvPrime
			} else {
				mh = mh * fnvPrime
			}
		}
	}
	return refineKey{m: lr.m, w: int32(b.W()), h: int32(b.H()), depth: int8(depth), digits: lr.digits,
		content: a, content2: c, mask: mh, pitch: uint8(min(255, lr.pitch)), numeric: boolByte(lr.numeric)}, true
}

func (lr *lineReader) rememberRefine(key refineKey, b Rect, out []Rect) {
	val := refineVal{boxes: make([]Rect, len(out)), masks: make([][]bool, len(out))}
	for i, r := range out {
		val.boxes[i] = Rect{X0: r.X0 - b.X0, Y0: r.Y0 - b.Y0, X1: r.X1 - b.X0, Y1: r.Y1 - b.Y0}
		val.masks[i] = lr.maskFor(r)
	}
	refineMemo.Lock()
	if refineMemo.m == nil || len(refineMemo.m) >= refineMemoLimit {
		refineMemo.m = make(map[refineKey]refineVal, 256)
	}
	refineMemo.m[key] = val
	refineMemo.Unlock()
}

func (lr *lineReader) refineGlyphBoxUncached(b Rect, depth int) []Rect {
	out, ok := lr.partition(b, false)
	if !ok {
		// A run of glyphs bridged by anti-aliased fringes (bold digits at
		// 13 px) has no cut that leaves one component on each side: a cut
		// through the bridge leaves a fragment of the neighbour behind.
		// Such a blob is partitioned again, reading each cut segment as the
		// whole sub-box and offering every even split as a cut.
		out, ok = lr.partition(b, true)
	}
	if !ok {
		return []Rect{b}
	}
	unsplitScore := lr.boxesLogScore([]Rect{b})
	force := float64(b.W()) > 1.35*float64(lr.m.XH)
	if !force && lr.boxesLogScore(out) <= unsplitScore {
		return []Rect{b}
	}
	if len(out) == 1 {
		return []Rect{b}
	}
	// If a chosen segment is still wide (the boundary list missed a cut),
	// refine it recursively.
	var final []Rect
	for _, r := range out {
		if float64(r.W()) > 1.35*float64(lr.m.XH) && depth > 1 {
			final = append(final, lr.refineGlyphBox(r, depth-1)...)
		} else {
			final = append(final, r)
		}
	}
	return final
}

// partition tiles a box with glyph segments by dynamic programming over
// candidate cut columns: the best sequence of single-glyph segments wins,
// not the best one-cut-at-a-time guess. A segment is one glyph when the
// ink of its sub-box forms one component; with bridged set, a sub-box
// that still holds fragments of its neighbours counts as one glyph too
// (at a small cost, so a clean cut is preferred) and every even split of
// the box is offered as a cut. It reports false when the box cannot be
// tiled at all (not even as one segment).
func (lr *lineReader) partition(b Rect, bridged bool) ([]Rect, bool) {
	bounds := lr.boundaries(b, bridged)
	n := len(bounds)
	if n < 3 {
		return nil, false
	}
	type dpState struct {
		score float64
		prev  int
		boxes []Rect
		ok    bool
	}
	dp := make([]dpState, n)
	dp[0] = dpState{score: 0, prev: -1, ok: true}
	maxW := 1.35 * float64(lr.m.XH)
	if lr.pitch > 0 && float64(lr.pitch) < 0.80*float64(lr.m.XH) {
		// A line of digits and capitals (a version column, a date) has no
		// lowercase letter: the band it measures is the digit height, not
		// the x-height, and 1.35 of it would let two touching digits pass
		// as one wide glyph ("19" read as a vague "W"). The line's own
		// glyphs say how wide a letter is.
		maxW = 1.70 * float64(lr.pitch)
	} else if lr.numeric && lr.pitch == 0 {
		// A version or date cell read on its own has no lone letter to
		// measure: its digits are at most about their own height wide.
		maxW = 0.95 * float64(lr.m.XH)
	}
	// A one-pixel sliver can never be a letter: a cut that leaves one is a
	// cut through a glyph (the V of "View" loses its left edge as a
	// quotation mark).
	minW := max(2, int(0.20*float64(lr.m.XH)))
	for j := 1; j < n; j++ {
		dp[j].score = math.Inf(-1)
		for i := j - 1; i >= 0; i-- {
			if !dp[i].ok {
				continue
			}
			w := bounds[j] - bounds[i]
			if w < minW || float64(w) > maxW {
				continue
			}
			sub := Rect{X0: b.X0 + bounds[i], Y0: b.Y0, X1: b.X0 + bounds[j], Y1: b.Y1}
			rb := lr.refineBox(sub)
			if len(rb) == 0 {
				continue // no ink here
			}
			sc, boxes := 0.0, rb
			if len(rb) == 1 {
				sc = lr.boxesLogScore(rb)
			} else if bridged {
				// The cut went through a bridge: the segment is a glyph
				// with a fragment of its neighbour at its edge, read as
				// the whole sub-box.
				boxes = []Rect{sub}
				sc = lr.boxesLogScore(boxes) - 0.15
			} else {
				continue // this segment still holds more than one component
			}
			cand := dp[i].score + sc
			if cand > dp[j].score {
				dp[j] = dpState{score: cand, prev: i, boxes: boxes, ok: true}
			}
		}
	}
	if !dp[n-1].ok {
		return nil, false
	}
	var out []Rect
	for j := n - 1; j > 0; j = dp[j].prev {
		out = append(out, dp[j].boxes...)
	}
	for i, j := 0, len(out)-1; i < j; i, j = i+1, j-1 {
		out[i], out[j] = out[j], out[i]
	}
	if len(out) < 2 {
		return []Rect{b}, true // only the whole box tiles: one glyph
	}
	return out, true
}

// linePitch estimates the width of a typical glyph of the line: the
// median width of its lone letter boxes (dots, stems and anything wider
// than a letter excluded), or 0 when the line has too few of them.
func linePitch(boxes []Rect, m lineMetrics) int {
	var widths []int
	for _, b := range boxes {
		if float64(b.W()) >= 0.60*float64(m.XH) && float64(b.W()) <= 1.30*float64(m.XH) {
			widths = append(widths, b.W())
		}
	}
	if len(widths) < 3 {
		return 0
	}
	sort.Ints(widths)
	return widths[len(widths)/2]
}

func boolByte(b bool) uint8 {
	if b {
		return 1
	}
	return 0
}

// numericLine reports whether the line's lone glyphs are digits and signs
// only, read with confidence: a version or date column ("6.1.197") holds no
// wide letter, so two touching digits are never one glyph.
func (lr *lineReader) numericLine(boxes []Rect, m lineMetrics) bool {
	digits, letters := 0, 0
	for _, it := range lr.items(boxes) {
		if it.g.Rect.W() <= 0 || it.s.conf < 0.70 || float64(it.raw.W()) >= 1.35*float64(m.XH) {
			continue
		}
		switch {
		case isASCIIDigit(it.s.best) || strings.ContainsRune(".:-/()[]", it.s.best):
			digits++
		case isASCIICaseLower(it.s.best):
			letters++
		}
	}
	return digits > 0 && letters == 0
}

// maySplit reports whether a box is a candidate for partitioning.
func (lr *lineReader) maySplit(b Rect) bool {
	items := lr.items([]Rect{b})
	if len(items) == 0 || items[0].g.Rect.W() <= 0 {
		return false
	}
	it := items[0]
	g := it.g
	xh := float64(lr.m.XH)
	force := float64(b.W()) > 1.35*xh
	wideLetter := (it.s.best == 'm' || it.s.best == 'w' || it.s.best == 'M' || it.s.best == 'W') && it.s.conf >= 0.80
	if strings.ContainsRune("=+-×÷*/%_~^", it.s.best) && it.s.conf >= 0.70 && float64(b.H()) <= 0.65*xh {
		return false // a short wide operator is one glyph, not several letters
	}
	// A wide letter (m, w) is about 1.2–1.5 x-heights wide: a box much
	// wider than that holds several letters that merged, whatever the
	// single-glyph reading says (a 2.5 x-height box still reads as a
	// confident "m" once the map is squashed into the reference grid).
	if force && wideLetter && float64(b.W()) > 1.6*xh {
		wideLetter = false
	}
	if force && wideLetter && it.s.conf >= 0.90 {
		force = false
	}
	if !force && wideLetter {
		return false
	}
	if !force && float64(b.W()) < 0.65*xh {
		return false // no two glyphs fit in a sliver narrower than a letter
	}
	if !force && float64(b.W()) < 0.70*xh && len(g.joins) == 0 && g.stems < 4 {
		return false
	}
	if !force && len(g.joins) == 0 && g.stems < 4 && float64(b.W()) < 1.15*xh {
		if it.s.conf >= 0.35 && float64(b.W()) < 0.85*xh {
			return false
		}
		if it.s.conf >= 0.45 {
			// A box that already reads as one glyph at its own width is
			// not split on a thin column alone: an o's top and bottom are
			// thin, and cutting there gives a confident C + ).
			return false
		}
	}
	return true
}

// bestSplit is kept as a small helper for the debugging tools.
func (lr *lineReader) bestSplit(b Rect) ([]Rect, bool) {
	out := lr.refineGlyphBox(b, 5)
	if len(out) > 1 {
		return out, true
	}
	return nil, false
}

// boundaries returns sorted candidate cut positions (relative to b.X0),
// including both ends. With even, every even split of the box into 2..6
// parts (and the columns next to it) is offered too: a bridged run of
// glyphs has no ink valley where its letters touch.
func (lr *lineReader) boundaries(b Rect, even bool) []int {
	it := lr.items([]Rect{b})
	if len(it) == 0 {
		return nil
	}
	seen := map[int]bool{0: true, b.W(): true}
	var out []int
	add := func(x int) {
		if x > 0 && x < b.W() && !seen[x] {
			seen[x] = true
			out = append(out, x)
		}
	}
	for _, c := range lr.cutCandidates(b, it[0].g) {
		add(c)
	}
	if float64(b.W()) > 1.20*float64(lr.m.XH) {
		add(b.W() / 4)
		add(b.W() / 3)
		add(b.W() / 2)
		add(2 * b.W() / 3)
		add(3 * b.W() / 4)
	}
	if even {
		for parts := 2; parts <= 6; parts++ {
			for k := 1; k < parts; k++ {
				p := b.W() * k / parts
				add(p - 1)
				add(p)
				add(p + 1)
			}
		}
	}
	sort.Ints(out)
	all := append([]int{0}, out...)
	all = append(all, b.W())
	return all
}

// cutCandidates finds the plausible cuts of a possibly-merged letter box:
// the valleys of its full-height ink column profile, its join columns and
// thin columns. Candidates are ranked by the ink at the cut boundary.
func (lr *lineReader) cutCandidates(b Rect, g glyph) []int {
	w := b.W()
	if w < 4 {
		return nil
	}
	counts := make([]int, w)
	for x := 0; x < w; x++ {
		for y := b.Y0; y < b.Y1; y++ {
			if lr.li.ink(b.X0+x, y, lr.m.thr) {
				counts[x]++
			}
		}
	}
	seen := map[int]bool{}
	var cands []int
	add := func(c int) {
		if c >= 1 && c < w && !seen[c] {
			seen[c] = true
			cands = append(cands, c)
		}
	}
	for i := 0; i < len(g.joins); i++ {
		j := i
		for j+1 < len(g.joins) && g.joins[j+1] == g.joins[j]+1 {
			j++
		}
		add(g.joins[j] + 1)
		i = j
	}
	for x := 1; x < w-1; x++ {
		if counts[x] <= counts[x-1] && counts[x] <= counts[x+1] && (counts[x] < counts[x-1] || counts[x] < counts[x+1]) {
			add(x)
			add(x + 1)
		}
	}
	thin := max(1, lr.m.XH/4)
	for x := 1; x < w-1; x++ {
		if counts[x] <= thin {
			add(x)
			add(x + 1)
		}
	}
	// A box far wider than any single glyph holds several letters: include
	// evenly spaced cuts so a run of touching small letters is not stuck.
	if w > lr.m.XH*3/2 {
		add(w / 4)
		add(w / 2)
		add(3 * w / 4)
	}
	sort.SliceStable(cands, func(i, j int) bool {
		ci := counts[cands[i]-1] + counts[cands[i]]
		cj := counts[cands[j]-1] + counts[cands[j]]
		if ci != cj {
			return ci < cj
		}
		return abs64(cands[i]*2-w) < abs64(cands[j]*2-w)
	})
	if len(cands) > 10 {
		cands = cands[:10]
	}
	return cands
}

// boxesLogScore is the joint log-likelihood of reading given boxes as
// glyphs (with a small cost per glyph, so a needless split does not win by
// inventing an extra low-probability glyph). It is the local objective used
// while choosing cuts.
func (lr *lineReader) boxesLogScore(boxes []Rect) float64 {
	items := lr.items(boxes)
	if len(items) == 0 {
		return -1e9
	}
	score := 0.0
	for _, it := range items {
		if it.g.Rect.W() <= 0 {
			continue
		}
		p := clamp(it.s.conf, 1e-4, 1)
		if !it.s.byMask {
			p *= 0.3
		}
		score += math.Log(p) - 0.12
		if float64(it.raw.W()) > 1.45*float64(lr.m.XH) && !wideShortSign(it) {
			score -= 12 // a single glyph is never this wide; force a split
		}
	}
	return score
}

// wideShortSign reports a glyph read as a wide, short sign (=, ×, ÷): an
// equals key is wider than its own tiny height (3 × its height), which is no
// sign that it holds several letters.
func wideShortSign(it glyphItem) bool {
	if it.s.conf < 0.5 || !strings.ContainsRune("=+-×÷*/%_~^", it.s.best) {
		return false
	}
	h := float64(max(1, it.raw.H()))
	return float64(it.raw.W()) <= 2.4*h
}

// lineReader scores the letter boxes of one line, remembering each box.
type lineReader struct {
	px      *Pixels
	li      *lineInk
	m       lineMetrics
	bg      rgb
	digits  bool               // where digits are expected (a number pad): small glyphs are read by their masks
	cache   map[Rect]glyphItem // by raw box
	masks   map[Rect][]bool    // glyph ownership masks by box
	pitch   int                // width of a typical glyph of the line (0 when the line has no lone glyphs)
	numeric bool               // the line's lone glyphs are digits and signs only (a version, a date, a key label)
}

// setMask stores the pixel-ownership mask for a segmented glyph.
func (lr *lineReader) setMask(r Rect, mask []bool) {
	if lr.masks == nil {
		lr.masks = map[Rect][]bool{}
	}
	lr.masks[r] = mask
	if lr.cache != nil {
		delete(lr.cache, r)
	}
}

func (lr *lineReader) maskFor(r Rect) []bool {
	if lr.masks == nil {
		return nil
	}
	return lr.masks[r]
}

// items scores the letter boxes, remembering each box; the items keep the
// raw box as their key and the classified box as their extent.
func (lr *lineReader) items(boxes []Rect) []glyphItem {
	var items []glyphItem
	prevX1 := -1
	for _, b := range boxes {
		it, ok := lr.cache[b]
		if !ok {
			g := glyph{Rect: b, raw: b, m: lr.m, mask: lr.maskFor(b)}
			g.classify(lr.px, lr.li, lr.bg)
			// Tiny marks (a decimal point, a comma) are glyphs too: a
			// 12 px period is two pixels tall. Only a zero-size box is
			// dropped.
			if g.Rect.H() < 1 || g.Rect.W() < 1 || g.Rect.Y1 <= g.Rect.Y0 {
				it = glyphItem{g: g, s: glyphScores{best: ' ', s: map[rune]float64{}}, raw: b}
				it.g.Rect = Rect{} // skipped
			} else {
				it = glyphItem{g: g, s: g.validateByMask(g.validateByEntropy(g.score()), lr.digits), raw: b}
			}
			lr.cache[b] = it
		}
		if it.g.Rect.W() <= 0 {
			continue
		}
		gap := 0
		if prevX1 >= 0 {
			gap = it.g.Rect.X0 - prevX1
		}
		prevX1 = it.g.Rect.X1
		it.gapBefore = gap
		items = append(items, it)
	}
	return items
}

// readWords assembles the words of a line from letter boxes: letters closer
// than a fraction of the x-height belong to one word; glyph posteriors decide
// numeric vs letter context; a word the concept space knows is preferred when
// its letters explain the boxes nearly as well as the raw reading.
func readWords(items []glyphItem, m lineMetrics, vocab map[string]bool) (string, float64) {
	words := groupWords(items, m)
	// Is the line title-cased (menu entries: "File Edit View Calculator")?
	// The first glyph of each word tells: when most words start with a
	// capital reading that outweighs the lowercase one, an ambiguous first
	// glyph (the C/c of "Calculator" at 11 px) takes its capital reading.
	capStart, lowerStart := 0, 0
	for _, w := range words {
		if len(w) == 0 {
			continue
		}
		pUp, pLo := 0.0, 0.0
		for r, p := range w[0].s.s {
			if isASCIICaseUpper(r) {
				pUp = max(pUp, p)
			} else if isASCIICaseLower(r) {
				pLo = max(pLo, p)
			}
		}
		if pUp >= 0.25 && pUp > pLo {
			capStart++
		} else if pLo > 0 {
			lowerStart++
		}
	}
	titleHint := capStart >= 2 && capStart >= lowerStart*2
	var out []string
	total, weight, known := 0.0, 0, 0
	for _, w := range words {
		text, conf, isKnown := decodeWordIn(w, vocab, titleHint)
		out = append(out, text)
		total += conf * float64(max(1, len(w)))
		weight += max(1, len(w))
		if isKnown {
			known++
		}
	}
	if weight == 0 {
		return "", 0
	}
	return strings.Join(out, " "), total/float64(weight) + 0.05*float64(known)
}

// glyphProb returns a glyph's posterior for a rune, falling back to the
// single best reading when the map is absent.
func glyphProb(it glyphItem, r rune) float64 {
	if it.s.s != nil {
		if p := it.s.s[r]; p > 0 {
			return p
		}
	}
	if it.s.best == r {
		return it.s.conf
	}
	return 0
}

func isASCIIDigit(r rune) bool { return r >= '0' && r <= '9' }
func isASCIILetter(r rune) bool {
	return r >= 'A' && r <= 'Z' || r >= 'a' && r <= 'z'
}
func isASCIICaseUpper(r rune) bool { return r >= 'A' && r <= 'Z' }
func isASCIICaseLower(r rune) bool { return r >= 'a' && r <= 'z' }

const numericRunes = "0123456789.,:+-/%()*×÷−="
const wordPunct = ".,;:!?'\""

// decodeWord turns one word's glyph boxes into text. It first decides whether
// the token is numeric (a number, time or calculation) or a word, then lets
// case context resolve the classic shape ties (I/l/1, O/0, S/5, B/8) before
// consulting the vocabulary.
func decodeWord(w []glyphItem, vocab map[string]bool) (string, float64, bool) {
	return decodeWordIn(w, vocab, false)
}

// decodeWordIn is decodeWord with the line's case context: titleHint says
// the line capitalizes its words.
func decodeWordIn(w []glyphItem, vocab map[string]bool, titleHint bool) (string, float64, bool) {
	_ = vocab
	digitVal, letVal := 0.0, 0.0
	for _, it := range w {
		numMax, letMax := 0.0, 0.0
		for r, p := range it.s.s {
			if strings.ContainsRune(numericRunes, r) {
				numMax = math.Max(numMax, p)
			}
			if isASCIILetter(r) {
				letMax = math.Max(letMax, p)
			}
		}
		if it.s.s == nil {
			if strings.ContainsRune(numericRunes, it.s.best) {
				numMax = it.s.conf
			}
			if isASCIILetter(it.s.best) {
				letMax = it.s.conf
			}
		}
		digitVal += numMax
		letVal += letMax
	}
	// A single glyph that reads as a digit is a number in a numeric line; a
	// token whose digit posteriors dominate is a numeric token. Punctuation
	// such as '-' and ':' counts on the numeric side.
	numeric := digitVal > letVal*1.15 && digitVal > 0.45*float64(len(w))
	if len(w) == 1 && isASCIIDigit(w[0].s.best) && w[0].s.conf >= 0.5 {
		numeric = true
	}
	raw := make([]rune, 0, len(w))
	confSum := 0.0
	wordLen := len(w)
	maxH := 1
	for _, it := range w {
		r := it.raw
		if r.Empty() {
			r = it.g.Rect
		}
		maxH = max(maxH, r.H())
	}
	for _, it := range w {
		confSum += it.s.conf
		if numeric {
			// Full-height glyphs inside a number are digits or operators; a
			// period/comma is always a short mark, and a colon is a narrow
			// stack of dots, not a wide digit.
			box := it.raw
			if box.Empty() {
				box = it.g.Rect
			}
			h, w := box.H(), max(1, box.W())
			// A glyph is "tall" only inside a multi-glyph number and
			// relative to the line's x-height; a lone decimal point is the
			// whole word and is never tall just because it is the maxH.
			_ = maxH
			tall := wordLen > 1 && h*100 >= max(1, it.g.m.XH)*70
			narrow := w*100 <= h*45
			bestR, bestP := rune(0), -1.0
			for _, r := range numericRunes {
				p := glyphProb(it, r)
				if p <= 0 {
					continue
				}
				if tall && (r == '.' || r == ',') {
					continue
				}
				if r == ':' && tall && !narrow {
					continue
				}
				if p > bestP {
					bestR, bestP = r, p
				}
			}
			if bestR == 0 {
				bestR = it.s.best
			}
			raw = append(raw, bestR)
			continue
		}
		// Letter context: when the glyph's top reading is a digit or sign
		// but a letter explains it nearly as well, prefer the letter; the
		// same applies to case-ambiguous bars (I / l / 1).
		bestR, bestP := it.s.best, it.s.conf
		if bestR == 0 && it.s.s != nil {
			for _, r := range letterAlphabet {
				if p := glyphProb(it, r); p > bestP {
					bestR, bestP = r, p
				}
			}
		}
		if !numeric && letVal > digitVal*1.1 && !isASCIILetter(bestR) && !isASCIICasePunct(bestR) {
			br, bp := bestR, bestP
			for _, r := range letterAlphabet {
				if !isASCIILetter(r) {
					continue
				}
				p := glyphProb(it, r)
				if p > bp*0.28 && p > 0 && (br == bestR || p > glyphProb(it, br)) {
					br, bp = r, p
				}
			}
			if isASCIILetter(br) {
				bestR = br
			}
		}
		raw = append(raw, bestR)
	}
	if titleHint && len(raw) > 0 && len(w) > 0 {
		// A title-cased line capitalizes its words: an ambiguous first glyph
		// (the C/c of "Calculator" at 11 px) takes its capital reading when
		// the capital shape is a real candidate of the same glyph.
		if lr := raw[0]; isASCIICaseLower(lr) {
			up := lr - ('a' - 'A')
			if p := glyphProb(w[0], up); p > 0 && p >= 0.25 && p >= 0.30*w[0].s.conf {
				raw[0] = up
			}
		}
	}
	// Word case context: the letters after the first vote for the word's
	// case with their posteriors. In a lowercase word an ambiguous bar or
	// ring that reads as a capital (l/I/1, o/O/0, s/S/5) is its lowercase
	// form; in an all-caps word the reverse. The first letter is left to
	// the title-case hint: "File" and "System" start with a capital.
	loScore, upScore := 0.0, 0.0
	for i, it := range w {
		if i == 0 {
			continue
		}
		pLo, pUp := 0.0, 0.0
		for r, p := range it.s.s {
			if isASCIICaseLower(r) {
				pLo = max(pLo, p)
			} else if isASCIICaseUpper(r) {
				pUp = max(pUp, p)
			}
		}
		loScore += pLo
		upScore += pUp
	}
	for i, it := range w {
		if numeric || i >= len(raw) {
			continue
		}
		br := raw[i]
		if loScore >= 1.5*upScore+0.5 {
			if i == 0 && (br == 'I' || br == '1') {
				// A lowercase word starting with an unadorned bar is an l,
				// not the pronoun I (the bar's shape is l's in a lowercase
				// word: "lazy" at 14 px reads I/l as the same bar).
				if p := glyphProb(it, 'l'); p > 0 && p >= 0.10*it.s.conf {
					raw[i] = 'l'
					br = 'l'
				}
			}
			if isASCIICaseUpper(br) && i > 0 {
				lo := br + ('a' - 'A')
				bestLo, bestP := lo, glyphProb(it, lo)
				if br == 'I' {
					if p := glyphProb(it, 'l'); p > bestP {
						bestLo, bestP = 'l', p
					}
				}
				if bestP >= 0.10*it.s.conf {
					raw[i] = bestLo
					br = bestLo
				}
			}
			if br == '1' {
				if p := glyphProb(it, 'l'); p > 0 && p >= 0.10*it.s.conf {
					raw[i] = 'l'
					br = 'l'
				}
			}
			for _, pair := range [][2]rune{{'0', 'o'}, {'O', 'o'}, {'5', 's'}, {'8', 'b'}, {'2', 'z'}, {'6', 'g'}} {
				if br == pair[0] {
					if p := glyphProb(it, pair[1]); p >= 0.28*it.s.conf {
						raw[i] = pair[1]
					}
				}
			}
		} else if upScore >= 4*loScore && upScore >= 1.0 {
			if isASCIICaseLower(br) && i > 0 {
				up := br - ('a' - 'A')
				bestUp, bestP := up, glyphProb(it, up)
				if br == 'l' {
					if p := glyphProb(it, 'I'); p > bestP {
						bestUp, bestP = 'I', p
					}
				}
				if bestP >= 0.28*it.s.conf {
					raw[i] = bestUp
					br = bestUp
				}
			}
			if br == '1' {
				if p := glyphProb(it, 'I'); p >= 0.28*it.s.conf {
					raw[i] = 'I'
					br = 'I'
				}
			}
			for _, pair := range [][2]rune{{'0', 'O'}, {'o', 'O'}, {'5', 'S'}, {'8', 'B'}, {'2', 'Z'}, {'6', 'G'}} {
				if br == pair[0] {
					if p := glyphProb(it, pair[1]); p >= 0.28*it.s.conf {
						raw[i] = pair[1]
					}
				}
			}
		}
	}
	rawText := string(raw)
	rawConf := confSum / float64(len(w))
	// Keep trailing/leading sentence punctuation out of the vocabulary word
	// so a known word can still be matched without losing the punctuation.
	core, prefix, suffix := splitWordPunct(rawText)
	if numeric {
		return rawText, rawConf, false
	}
	if len(vocab) > 0 {
		lowerCore := strings.ToLower(core)
		if vocab[lowerCore] {
			// The word is known: normalize a misread internal capital (a
			// title like "galCulator" → "galculator"), preserving deliberate
			// all-caps or title case.
			return matchWordCase(lowerCore, core), rawConf + 0.05, true
		}
		// Try a vocabulary word of the same or nearly the same length. The
		// word may explain an ambiguous casing/shape (l/I, rn/m) but must not
		// overwrite a confident unknown reading. Trailing/leading punctuation
		// boxes (a colon, comma, bracket) are not letters: they are left out
		// of the alignment, so "stable:" can still be the word "stable".
		coreItems := w
		if n := len([]rune(prefix)); n > 0 && len(coreItems) > n {
			coreItems = coreItems[n:]
		}
		if n := len([]rune(suffix)); n > 0 && len(coreItems) > n {
			coreItems = coreItems[:len(coreItems)-n]
		}
		best, bestScore := "", rawConf-0.16
		for word := range vocab {
			runes := []rune(word)
			if len(runes) == 0 || strings.ContainsAny(word, " ") || abs64(len(runes)-len(coreItems)) > 1 {
				continue
			}
			sc := alignScore(coreItems, runes)
			if sc >= bestScore && sc >= 0.45 {
				if sc > bestScore || best == "" || word < best {
					best, bestScore = word, sc
				}
			}
		}
		if best != "" {
			out := matchWordCase(best, core)
			return prefix + out + suffix, bestScore + 0.05, true
		}
	}
	return rawText, rawConf, false
}

// isASCIICasePunct reports whether a rune is punctuation that can sit in a
// word without making it numeric.
func isASCIICasePunct(r rune) bool {
	return strings.ContainsRune(wordPunct, r) || r == '-' || r == '/'
}

// splitWordPunct separates leading/trailing sentence punctuation from the
// letters of a word.
func splitWordPunct(s string) (core, prefix, suffix string) {
	rs := []rune(s)
	i, j := 0, len(rs)
	for i < j && strings.ContainsRune("\"'([", rs[i]) {
		i++
	}
	for j > i && strings.ContainsRune(".,;:!?'\")]", rs[j-1]) {
		j--
	}
	return string(rs[i:j]), string(rs[:i]), string(rs[j:])
}

// matchWordCase copies the case pattern of the raw word onto a vocabulary
// word (title case for "File", upper case for "FILE", lower otherwise).
func matchWordCase(word, raw string) string {
	rs := []rune(raw)
	upper, lower := 0, 0
	firstUpper, seenLetter := false, false
	for _, r := range rs {
		if r >= 'A' && r <= 'Z' {
			if !seenLetter {
				firstUpper = true
				seenLetter = true
			}
			upper++
		} else if r >= 'a' && r <= 'z' {
			seenLetter = true
			lower++
		}
	}
	wr := []rune(word)
	if upper >= 2 && lower == 0 {
		for i := range wr {
			if wr[i] >= 'a' && wr[i] <= 'z' {
				wr[i] -= 'a' - 'A'
			}
		}
	} else if firstUpper && lower > 0 && len(wr) > 0 {
		if wr[0] >= 'a' && wr[0] <= 'z' {
			wr[0] -= 'a' - 'A'
		}
		for i := 1; i < len(wr); i++ {
			if wr[i] >= 'A' && wr[i] <= 'Z' {
				wr[i] += 'a' - 'A'
			}
		}
	}
	return string(wr)
}

// letterScore is a glyph's score for a letter either way round: a label's
// "Failed" and the vocabulary's "failed" are one word.
func letterScore(sc map[rune]float64, r rune) float64 {
	// A vocabulary token is lowercase ("File" is the word "file"): compare
	// the glyph against either case and take the better reading. Both cases
	// usually carry some probability, so returning the first one found would
	// hide a confident capital ("C" scored by its small lowercase share).
	best := 0.0
	if v, ok := sc[r]; ok && v > best {
		best = v
	}
	alt := r
	switch {
	case r >= 'a' && r <= 'z':
		alt = r - ('a' - 'A')
	case r >= 'A' && r <= 'Z':
		alt = r + ('a' - 'A')
	}
	if alt != r {
		if v, ok := sc[alt]; ok && v > best {
			best = v
		}
	}
	return best
}

// alignScore is the normalized score of reading the letter boxes as the
// given word, allowing one box to be extra (an icon's remnant, a split
// letter) or one letter to be missing.
func alignScore(items []glyphItem, word []rune) float64 {
	const gap = -0.35
	n, L := len(items), len(word)
	dp := make([][]float64, n+1)
	for i := range dp {
		dp[i] = make([]float64, L+1)
	}
	for i := 1; i <= n; i++ {
		dp[i][0] = dp[i-1][0] + gap
	}
	for j := 1; j <= L; j++ {
		dp[0][j] = dp[0][j-1] + gap
	}
	for i := 1; i <= n; i++ {
		for j := 1; j <= L; j++ {
			best := dp[i-1][j-1] + letterScore(items[i-1].s.s, word[j-1])
			if v := dp[i-1][j] + gap; v > best {
				best = v
			}
			if v := dp[i][j-1] + gap; v > best {
				best = v
			}
			dp[i][j] = best
		}
	}
	return dp[n][L] / float64(max(n, L))
}

// reading is what a text line turned out to be: its words, and the letter
// boxes of each word with their letter scores.
type reading struct {
	Text  string
	Score float64
	Words [][]glyphItem
}

// lookalikeDigit is the digit a letter's shape stands in for on a key: the
// oval of an o/O is a 0, the bar of an l/I is a 1, the round S a 5.
func lookalikeDigit(r rune) rune {
	switch r {
	case 'O', 'o':
		return '0'
	case 'l', 'I', '|', '!':
		return '1'
	case 'Z', 'z':
		return '2'
	case 'S', 's':
		return '5'
	case 'G', 'g', 'b', 'B':
		return '8'
	case 'q':
		return '9'
	}
	return 0
}

// readLine reads a text line: metrics, segmentation into letters (the
// cut that reads best), glyph posteriors and word decoding. The reading is a
// pure function of the pixels it looks at, the line box, the digit settings
// and the vocabulary, so it is memoized: the engine reads the same lines on
// every observation of an unchanged screen (a dialog's words while verifying
// the close), and the second read is answered from the memo.
func readLine(px *Pixels, line Rect, vocab map[string]bool) reading {
	if k, ok := readLineKeyFor(px, line, vocab); ok {
		readLineMemo.Lock()
		rd, hit := readLineMemo.m[k]
		readLineMemo.Unlock()
		if hit {
			return rd
		}
		rd = readLineUncached(px, line, vocab)
		readLineMemo.Lock()
		if readLineMemo.m == nil {
			readLineMemo.m = map[readLineKey]reading{}
		}
		if _, exists := readLineMemo.m[k]; !exists {
			if len(readLineMemo.order) >= readLineMemoLimit {
				drop := readLineMemoLimit / 4
				for _, old := range readLineMemo.order[:drop] {
					delete(readLineMemo.m, old)
				}
				readLineMemo.order = append(readLineMemo.order[:0], readLineMemo.order[drop:]...)
			}
			readLineMemo.order = append(readLineMemo.order, k)
		}
		readLineMemo.m[k] = rd
		readLineMemo.Unlock()
		return rd
	}
	return readLineUncached(px, line, vocab)
}

// readLineKey identifies one readLine call by what it reads: the line box,
// the reader's digit settings, the vocabulary map and a hash of every pixel
// in the box the reader looks at (with any window-cover overlay applied).
type readLineKey struct {
	rect               Rect
	digits, digitsOnly bool
	vocab              uint64 // content hash of the vocabulary map
	pixels             uint64
}

// vocabHashCache remembers the content hash of each vocabulary map by its
// pointer while pinning the map, so a new map at a recycled address can never
// read another vocabulary's hash. The vocabularies are built once and never
// mutated afterwards, so hashing a map once is enough.
var vocabHashCache struct {
	sync.Mutex
	entries []vocabHashEntry
}

type vocabHashEntry struct {
	vocab map[string]bool
	hash  uint64
}

// vocabHash is an order-independent hash of the words of a vocabulary: two
// spaces with the same words (the usual case across tests and observations)
// share every readLine memo entry.
func vocabHash(vocab map[string]bool) uint64 {
	if len(vocab) == 0 {
		return 0
	}
	ptr := reflect.ValueOf(vocab).Pointer()
	vocabHashCache.Lock()
	for i := range vocabHashCache.entries {
		if reflect.ValueOf(vocabHashCache.entries[i].vocab).Pointer() == ptr {
			h := vocabHashCache.entries[i].hash
			vocabHashCache.Unlock()
			return h
		}
	}
	vocabHashCache.Unlock()
	var a, b uint64 = 1469598103934665603, 1099511628211
	for w := range vocab {
		h := uint64(1469598103934665603)
		for i := 0; i < len(w); i++ {
			h = (h ^ uint64(w[i])) * 1099511628211
		}
		a += h
		b ^= (h * 0x9e3779b97f4a7c15) ^ (h >> 29)
	}
	hash := a*1099511628211 ^ b
	if hash == 0 {
		hash = 1
	}
	vocabHashCache.Lock()
	if len(vocabHashCache.entries) >= 64 {
		vocabHashCache.entries = vocabHashCache.entries[1:]
	}
	vocabHashCache.entries = append(vocabHashCache.entries, vocabHashEntry{vocab: vocab, hash: hash})
	vocabHashCache.Unlock()
	return hash
}

// readLineMemoLimit bounds the reading memo. A reading keeps its glyphs (the
// boxes, scores and entropy grids — tens of kilobytes per line), so the memo
// holds the most recent lines only: a long session that reads thousands of
// different lines must not accumulate them, while the lines read again and
// again (the labels of an unchanged screen) stay. The oldest entries are
// evicted first.
const readLineMemoLimit = 512

var readLineMemo struct {
	sync.Mutex
	m     map[readLineKey]reading
	order []readLineKey // keys in insertion order (oldest first)
}

func readLineKeyFor(px *Pixels, line Rect, vocab map[string]bool) (readLineKey, bool) {
	w, h := px.obs.W, px.obs.H
	if w <= 0 || h <= 0 {
		return readLineKey{}, false
	}
	cl := line.Clamp(w, h)
	k := readLineKey{rect: cl, digits: px.digits, digitsOnly: px.digitsOnly, vocab: vocabHash(vocab)}
	const off = uint64(1469598103934665603)
	const prime = uint64(1099511628211)
	hsh := off
	mix := func(v uint8) { hsh = (hsh ^ uint64(v)) * prime }
	for _, hr := range px.hide {
		hsh = (hsh ^ uint64(hr.X0)) * prime
		hsh = (hsh ^ uint64(hr.Y0)) * prime
		hsh = (hsh ^ uint64(hr.X1)) * prime
		hsh = (hsh ^ uint64(hr.Y1)) * prime
	}
	mix(px.hideRGB.R)
	mix(px.hideRGB.G)
	mix(px.hideRGB.B)
	grown := Rect{X0: cl.X0 - lineInkPadX, Y0: cl.Y0 - lineInkPadY, X1: cl.X1 + lineInkPadX, Y1: cl.Y1 + lineInkPadY}.Clamp(w, h)
	for y := grown.Y0; y < grown.Y1; y++ {
		row := y * w
		for x := grown.X0; x < grown.X1; x++ {
			c := px.obs.Pix[row+x]
			if len(px.hide) > 0 {
				for _, hr := range px.hide {
					if x >= hr.X0 && x < hr.X1 && y >= hr.Y0 && y < hr.Y1 {
						c = px.hideRGB
						break
					}
				}
			}
			mix(c.R)
			mix(c.G)
			mix(c.B)
		}
	}
	k.pixels = hsh
	return k, true
}

func readLineUncached(px *Pixels, line Rect, vocab map[string]bool) reading {
	line = line.Clamp(px.obs.W, px.obs.H)
	bg := lineBackground(px, line)
	// The line's tone map is read once (the box grown by the most the
	// reader looks past the line); every pass below is a lookup.
	grown := Rect{X0: line.X0 - lineInkPadX, Y0: line.Y0 - lineInkPadY, X1: line.X1 + lineInkPadX, Y1: line.Y1 + lineInkPadY}
	li := newLineInk(px, grown, bg)
	line = expandLine(li, line)
	m := measureLine(li, line)
	lr := &lineReader{px: px, li: li, m: m, bg: bg, digits: px.digits, cache: map[Rect]glyphItem{}, masks: map[Rect][]bool{}}
	segs := segmentInk(li, line, m)
	segsBoxes := make([]Rect, 0, len(segs))
	for _, sg := range segs {
		lr.setMask(sg.rect, sg.mask)
		segsBoxes = append(segsBoxes, sg.rect)
	}
	lr.pitch = linePitch(segsBoxes, m)
	lr.numeric = lr.numericLine(segsBoxes, m)
	best := reading{Score: -1}
	bestLL := math.Inf(-1)
	for _, boxes := range lr.alternatives(segsBoxes) {
		items := lr.items(boxes)
		text, score := readWords(items, m, vocab)
		if px.digits {
			// No word correction where digits are expected: a key's label is
			// its glyphs as read (the vocabulary would turn an "8" into a word).
			raw := make([]rune, 0, len(items))
			for _, it := range items {
				if it.g.Rect.W() <= 0 || it.s.best == 0 {
					continue
				}
				br := it.s.best
				if px.digitsOnly {
					// A numeric display contains no letters: choose the best
					// digit/sign candidate however long the number is.
					bestR, bestP := rune(0), 0.0
					for _, rr := range digitAlphabet {
						if p := glyphProb(it, rr); p > bestP {
							bestR, bestP = rr, p
						}
					}
					if bestR != 0 && bestP >= 0.03 {
						br = bestR
					}
				} else if len(items) == 1 {
					// A lone key glyph has no word context: in a calculator
					// the oval of a '0' or the bar of a '1' is that digit,
					// not its lookalike letter. Only lookalike shapes take
					// the digit: a "C" key is a C, not a bracket or a plus,
					// however plausible a sign scores on its pixels.
					if d := lookalikeDigit(br); d != 0 {
						if p := glyphProb(it, d); p > 0 && p*12 >= it.s.conf {
							br = d
						}
					}
				}
				raw = append(raw, br)
			}
			text = string(raw)
			// Where digits are expected, a label is one glyph or a few: the
			// reading whose glyphs are read with the most confidence wins, not
			// the one that spells the likeliest word (a clipped "4" spells a
			// confident "1").
			sum, n := 0.0, 0
			for _, it := range items {
				if it.g.Rect.W() > 0 {
					c := it.s.conf
					if !it.s.byMask {
						c *= 0.3
					}
					sum += c
					n++
				}
			}
			if n > 0 {
				score = sum / float64(n)
			}
		}
		ll := lr.boxesLogScore(boxes)
		// Score the actual classified items (boxesLogScore uses the same
		// cache, but this also catches an item the model dropped).
		if len(items) > 0 {
			ll = 0
			for _, it := range items {
				if it.g.Rect.W() <= 0 {
					continue
				}
				p := clamp(it.s.conf, 1e-4, 1)
				if !it.s.byMask {
					p *= 0.3
				}
				ll += math.Log(p) - 0.12
				if float64(it.raw.W()) > 1.45*float64(m.XH) && !wideShortSign(it) {
					ll -= 12
				}
			}
		}
		if ll > bestLL || bestLL == math.Inf(-1) {
			bestLL = ll
			best = reading{Text: text, Score: score, Words: groupWords(items, m)}
		}
	}
	best.Score = max(0, best.Score)
	// The reading is memoized (readLineMemo) and kept after the frame it was
	// read from is gone: the glyphs must not keep the pixel reader (and
	// through it the whole observation: its RGBA image and RGB buffer) nor
	// the line's tone map (the big per-pixel tone array) alive. Nothing past
	// readLine looks at them; the posteriors (s.s), which name matching
	// (alignScore) does read after the line is returned, are kept.
	for _, word := range best.Words {
		for i := range word {
			word[i].g.px = nil
			word[i].g.li = nil
			word[i].g.bmp = nil
			word[i].g.mask = nil
		}
	}
	return best
}

// groupWords groups letter boxes into words by the gaps between them.
// monospacedItems reports whether glyph centres fall on a regular cell grid
// (a monospaced font): the median centre-to-centre distance is at least the
// x-height and its absolute deviation is at most one pixel, with most gaps
// at the cell pitch or twice it (a space cell).
func monospacedItems(items []glyphItem, xh int) bool {
	if len(items) < 8 || xh <= 0 {
		return false
	}
	ds := make([]float64, 0, len(items)-1)
	for i := 1; i < len(items); i++ {
		c0 := float64(items[i-1].raw.X0+items[i-1].raw.X1) / 2
		c1 := float64(items[i].raw.X0+items[i].raw.X1) / 2
		if c1 > c0 {
			ds = append(ds, c1-c0)
		}
	}
	if len(ds) < 7 {
		return false
	}
	sorted := append([]float64(nil), ds...)
	sort.Float64s(sorted)
	med := sorted[len(sorted)/2]
	// Digits are tabular (one cell each) even in proportional fonts, so a
	// line of digits has a cell grid too: the x-height check is skipped —
	// the grid itself is the evidence.
	if med < 3 {
		return false
	}
	// A cell grid: the centre-to-centre step is one cell (or two, across a
	// space) and stays within a pixel of it. A proportional line's steps
	// scatter with the letters' own widths.
	// In a monospaced font every glyph's ink fits inside the cell; a
	// proportional font's wide letters (m, w) outgrow the median advance.
	maxW := 0.0
	for _, it := range items {
		maxW = math.Max(maxW, float64(it.raw.W()))
	}
	if maxW > med+2 {
		return false
	}
	tol := math.Max(1.5, med*0.16)
	devs := make([]float64, len(ds))
	regular := 0
	for i, d := range ds {
		dev := math.Abs(d - med)
		if alt := math.Abs(d - 2*med); alt < dev {
			dev = alt
		}
		devs[i] = dev
		if dev <= tol {
			regular++
		}
	}
	if regular*100 < len(ds)*85 {
		return false
	}
	sort.Float64s(devs)
	if devs[len(devs)/2] > math.Max(0.75, med/12) {
		return false
	}
	return true
}

// groupWords groups letter boxes into words by the gaps between them.
func groupWords(items []glyphItem, m lineMetrics) [][]glyphItem {
	var words [][]glyphItem
	prevBest := rune(0)
	xh := float64(m.XH)
	base := wordGapThreshold(items, m)
	for _, it := range items {
		thresh := base
		if len(words) > 0 {
			// A narrow descender (j) curves left into the space before it:
			// its ink starts at its advance origin, so the gap before it is
			// a couple of pixels narrower than a space between round letters.
			if it.g.desc && float64(it.g.Rect.W()) <= 0.55*float64(m.XH) {
				thresh = math.Max(1, thresh-2)
			}
			if strings.ContainsRune(".,;:!?'\"", it.s.best) {
				// Punctuation's sidebearing can be wider than a letter gap;
				// a mark still belongs to the word it follows.
				thresh = max(thresh, 0.65*xh)
			}
			// Digits have narrow ink inside a wider advance: keep adjacent
			// digits and digits after a decimal/thousands mark in one token.
			if isASCIIDigit(it.s.best) && (isASCIIDigit(prevBest) || strings.ContainsRune(".,-:/", prevBest)) {
				thresh = max(thresh, 0.65*xh)
			}
			// A decimal point, comma, hyphen or colon after a digit belongs
			// to the number.
			if isASCIIDigit(prevBest) && strings.ContainsRune(".,-:/", it.s.best) {
				thresh = max(thresh, 0.65*xh)
			}
		}
		if len(words) > 0 && float64(it.gapBefore) < thresh {
			words[len(words)-1] = append(words[len(words)-1], it)
		} else {
			words = append(words, []glyphItem{it})
		}
		prevBest = it.s.best
	}
	return words
}

// wordGapThreshold is the gap that separates letters from words in one line.
// Gaps come in two populations — letter gaps set by the sidebearings and
// word gaps set by a space — so the split is found in the line's own gaps
// rather than assumed from the x-height: a 12 px font's space is 3 px and a
// 24 px font's 8, and a narrow letter like j has almost no left sidebearing.
func wordGapThreshold(items []glyphItem, m lineMetrics) float64 {
	xh := float64(m.XH)
	if monospacedItems(items, m.XH) {
		// Monospaced glyphs sit in wider cells with larger sidebearings (an
		// i or j can stand 6 px from its neighbour at 24 px); a space is a
		// whole cell wider still.
		return 0.58 * xh
	}
	// In a line of digits, capitals and operators (a calculator expression,
	// a number) the measured band is the cap-height, not the x-height, so
	// the space is a smaller share of it.
	lower := 0
	for _, it := range items {
		if isASCIICaseLower(it.s.best) {
			lower++
		}
	}
	if lower*4 <= len(items) {
		xh *= 0.72
	}
	return 0.35 * xh
}

// expandLine grows a text line's rect vertically to the text's full
// extent (the row bands found on the screen may cut ascenders and
// descenders): rows just above and below that carry ink belong to it.
func expandLine(li *lineInk, line Rect) Rect {
	// Columns that carry ink on nearly every row of the line are its frame
	// (a dialog's border, a separator): they do not make a row part of the
	// text and must not hold the line open into the next one.
	W := max(1, line.W())
	colInk := make([]int, W)
	for x := 0; x < W; x++ {
		n := 0
		for y := line.Y0; y < line.Y1; y++ {
			if li.ink(line.X0+x, y, 30) {
				n++
			}
		}
		colInk[x] = n
	}
	findBorder := line.W() > max(24, line.H()*2)
	border := func(x int) bool {
		return findBorder && colInk[x-line.X0]*100 >= max(1, line.H())*80 &&
			li.ink(x, line.Y0, 30) && li.ink(x, line.Y1-1, 30)
	}
	ink := func(y int) int {
		n := 0
		for x := line.X0; x < line.X1; x++ {
			if !border(x) && li.ink(x, y, 30) {
				n++
			}
		}
		return n
	}
	y0, y1 := line.Y0, line.Y1
	for k := 1; k <= 10 && y0-k >= 0; k++ {
		if ink(y0-k) >= 1 {
			y0 -= k
			k = 0
		} else {
			break
		}
	}
	for k := 1; k <= 10; k++ {
		if ink(y1+k-1) >= 1 {
			y1 += k
			k = 0
		} else {
			break
		}
	}
	return Rect{X0: line.X0, Y0: y0, X1: line.X1, Y1: y1}
}

// lineBackground is the color the text is written on: the dominant color
// around the line, sampled on a fixed grid. The box is padded a little so a
// tight one-glyph label (a decimal point, an equals sign) still has real
// background samples instead of picking its own ink as the background.
func lineBackground(px *Pixels, line Rect) rgb {
	pad := max(2, min(6, line.H()/3))
	r := line.Pad(pad).Clamp(px.obs.W, px.obs.H)
	if r.Area() == 0 {
		r = line.Clamp(px.obs.W, px.obs.H)
	}
	if r.W() <= 0 || r.H() <= 0 {
		return rgb{}
	}
	samples := make([]rgb, 0, 48)
	for j := 0; j < 4; j++ {
		y := r.Y0 + (2*j+1)*r.H()/8
		for i := 0; i < 12; i++ {
			x := r.X0 + (2*i+1)*r.W()/24
			samples = append(samples, px.At(x, y))
		}
	}
	// The background is the cluster of samples that agree with each other
	// within 12 tones, and its mean is the paper. A looser tolerance lets a
	// grey halfway between paper and antialiased ink (a 220 between a 242
	// button and its 194 shadows) match every light sample and win; and
	// returning one sample of the cluster makes the estimate follow whichever
	// end of a button's gradient came first.
	bestN, sr, sg, sb := 0, 0, 0, 0
	for _, c := range samples {
		n, r0, g0, b0 := 0, 0, 0, 0
		for _, o := range samples {
			if abs64(int(c.R)-int(o.R)) <= 12 && abs64(int(c.G)-int(o.G)) <= 12 && abs64(int(c.B)-int(o.B)) <= 12 {
				n++
				r0 += int(o.R)
				g0 += int(o.G)
				b0 += int(o.B)
			}
		}
		if n > bestN {
			bestN, sr, sg, sb = n, r0, g0, b0
		}
	}
	if bestN == 0 {
		return rgb{}
	}
	return rgb{uint8(sr / bestN), uint8(sg / bestN), uint8(sb / bestN)}
}

// readText reads the words of a text line from pixels.
func readText(px *Pixels, line Rect, vocab map[string]bool) (string, float64) {
	rd := readLine(px, line, vocab)
	return rd.Text, rd.Score
}
