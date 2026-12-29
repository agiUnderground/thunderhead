package conceptspace

import (
	"fmt"
	"math"
	"sort"
	"strings"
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

// measureLine derives the metrics of a text line from its row ink profile:
// the x-height band is the longest run of rows carrying most of the ink.
func measureLine(li *lineInk, line Rect) lineMetrics {
	// The ink threshold is relative to the tone of the text: the darkest
	// (or lightest) color in the line is its ink; anti-aliased edges are not.
	tone := 0
	for y := line.Y0; y < line.Y1; y++ {
		for x := line.X0; x < line.X1; x++ {
			tone = max(tone, li.at(x, y))
		}
	}
	thr, segThr := 30, max(40, min(110, tone*3/10))
	rows := make([]int, line.H())
	for y := line.Y0; y < line.Y1; y++ {
		for x := line.X0 + line.W()/4; x < line.X1; x++ {
			if li.ink(x, y, thr) {
				rows[y-line.Y0]++
			}
		}
	}
	peak := 0
	for i, v := range rows {
		if v >= line.W()*6/10 { // a separator line spans the band
			rows[i] = 0
			continue
		}
		peak = max(peak, v)
	}
	lo, hi, run := 0, 0, -1
	for i, v := range rows {
		if float64(v) >= float64(peak)*0.35 {
			if run < 0 {
				run = i
			}
		} else if run >= 0 {
			if i-run > hi-lo {
				lo, hi = run, i
			}
			run = -1
		}
	}
	if run >= 0 && len(rows)-run > hi-lo {
		lo, hi = run, len(rows)
	}
	if hi <= lo {
		lo, hi = 0, max(1, len(rows))
	}
	m := lineMetrics{XTop: line.Y0 + lo, Base: line.Y0 + hi - 1}
	m.AscTop, m.DescBot = m.XTop, m.Base
	for i := lo - 1; i >= 0; i-- {
		if rows[i] > 0 {
			m.AscTop = line.Y0 + i
		}
	}
	for i := hi; i < len(rows); i++ {
		if rows[i] > 0 {
			m.DescBot = line.Y0 + i
		}
	}
	m.XH = max(3, m.Base-m.XTop+1)
	m.thr, m.segThr = thr, segThr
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
	isbg := func(x, y int) bool {
		if x <= 0 || y <= 0 || x >= fw-1 || y >= fh-1 {
			return true
		}
		return !g.bmp[(y-1)*W+(x-1)]
	}
	reached := make([]bool, fw*fh)
	var stack [][2]int
	for x := 0; x < fw; x++ {
		stack = append(stack, [2]int{x, 0}, [2]int{x, fh - 1})
	}
	for y := 0; y < fh; y++ {
		stack = append(stack, [2]int{0, y}, [2]int{fw - 1, y})
	}
	for len(stack) > 0 {
		c := stack[len(stack)-1]
		stack = stack[:len(stack)-1]
		if c[0] < 0 || c[1] < 0 || c[0] >= fw || c[1] >= fh || reached[c[1]*fw+c[0]] || !isbg(c[0], c[1]) {
			continue
		}
		reached[c[1]*fw+c[0]] = true
		stack = append(stack, [2]int{c[0] + 1, c[1]}, [2]int{c[0] - 1, c[1]}, [2]int{c[0], c[1] + 1}, [2]int{c[0], c[1] - 1})
	}
	for y := 1; y < fh-1; y++ {
		for x := 1; x < fw-1; x++ {
			if reached[y*fw+x] || !isbg(x, y) {
				continue
			}
			// An enclosed component of the background.
			var cells [][2]int
			stack = [][2]int{{x, y}}
			reached[y*fw+x] = true
			for len(stack) > 0 {
				c := stack[len(stack)-1]
				stack = stack[:len(stack)-1]
				cells = append(cells, c)
				for _, d := range [][2]int{{1, 0}, {-1, 0}, {0, 1}, {0, -1}} {
					nx, ny := c[0]+d[0], c[1]+d[1]
					if nx <= 0 || ny <= 0 || nx >= fw-1 || ny >= fh-1 || reached[ny*fw+nx] || !isbg(nx, ny) {
						continue
					}
					reached[ny*fw+nx] = true
					stack = append(stack, [2]int{nx, ny})
				}
			}
			if len(cells) < 2 {
				continue
			}
			h := hole{area: float64(len(cells))}
			for _, c := range cells {
				h.cx += (float64(c[0]-1) + 0.5) / float64(W)
				h.cy += (float64(g.Rect.Y0+c[1]-1-g.m.XTop) + 0.5) / float64(g.m.XH)
			}
			h.cx /= float64(len(cells))
			h.cy /= float64(len(cells))
			g.holes = append(g.holes, h)
		}
	}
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

// segmentGlyphs splits a text line into letter boxes: columns without ink
// separate letters; a dot above a narrow stem belongs to the letter below
// it; an icon at the left of the line is not a letter; a box that holds
// two touching letters is split only at an (almost) empty column.
func segmentGlyphs(li *lineInk, line Rect, m lineMetrics) []Rect {
	col := make([]int, line.W())
	for i := range col {
		for y := m.AscTop; y <= m.DescBot; y++ {
			if li.ink(line.X0+i, y, m.segThr) {
				col[i]++
			}
		}
	}
	var boxes []Rect
	start := -1
	flush := func(x0, x1 int) {
		if x0 < 0 || x1-x0+1 < 1 {
			return
		}
		y0, y1 := m.DescBot+1, m.AscTop-1
		for y := m.AscTop - 1; y <= m.DescBot+1; y++ {
			for x := x0; x <= x1; x++ {
				if li.ink(x, y, m.thr) {
					y0 = min(y0, y)
					y1 = max(y1, y)
					break
				}
			}
		}
		if y1 < y0 {
			return
		}
		boxes = append(boxes, Rect{X0: x0, Y0: y0, X1: x1 + 1, Y1: y1 + 1})
	}
	for i, c := range col {
		if c > 0 {
			if start < 0 {
				start = i
			}
		} else if start >= 0 {
			flush(line.X0+start, line.X0+i-1)
			start = -1
		}
	}
	if start >= 0 {
		flush(line.X0+start, line.X0+len(col)-1)
	}
	// A dot above a stem (i, j): a small box entirely above the band, with
	// the stem box right below it, is one letter.
	var merged []Rect
	for i := 0; i < len(boxes); i++ {
		b := boxes[i]
		if i+1 < len(boxes) {
			n := boxes[i+1]
			smallHigh := b.H() <= max(2, m.XH/3) && b.Y1 <= m.XTop && n.Y0 >= m.XTop-1 && min(b.X1, n.X1)-max(b.X0, n.X0) >= 1
			if smallHigh {
				merged = append(merged, Rect{X0: min(b.X0, n.X0), Y0: b.Y0, X1: max(b.X1, n.X1), Y1: n.Y1})
				i++
				continue
			}
		}
		merged = append(merged, b)
	}
	boxes = merged
	// An icon at the left of the line (taller than the text, apart from it)
	// is not a letter; neither is a narrow mark at the far right (an arrow).
	if len(boxes) > 1 && boxes[0].X0 <= line.X0+line.W()*15/100 && boxes[0].H() >= int(1.3*float64(m.XH)) && boxes[1].X0-boxes[0].X1 >= int(0.4*float64(m.XH)) {
		boxes = boxes[1:]
	}
	if len(boxes) > 1 && boxes[len(boxes)-1].X1 >= line.X1-1 && boxes[len(boxes)-1].W() <= int(0.6*float64(m.XH)) {
		boxes = boxes[:len(boxes)-1]
	}
	return boxes
}

// classify decides the letter's class (body, tall, descending, dotted) from
// its ink, sets the box to the class band and measures the forms in it.
func (g *glyph) classify(px *Pixels, li *lineInk, bg rgb) {
	g.li = li
	m := g.m
	W := g.Rect.W()
	rawX0, rawY0 := g.Rect.X0, g.Rect.Y0
	// Column extents: where each column's ink starts and ends.
	colTop := make([]int, W)
	colBot := make([]int, W)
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
		for ch, v := range gs.s {
			if v > gs.conf {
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

// alternatives lists the ways a line can be cut into letters. A box with
// four or more full-height strokes holds two letters that touch (an m has
// three); it may be cut at one of its joins or thin columns, and the
// reading decides.
func (lr *lineReader) alternatives(boxes []Rect) [][]Rect {
	alts := [][]Rect{boxes}
	amb := 0
	for _, it := range lr.items(boxes) {
		b := it.raw
		g := it.g
		// A box wider than a letter of its x-height may hold two letters that
		// touch (a proportional font sets "Fa" with no blank column between
		// them): it is tried for a cut at its thin columns, and the reading
		// decides. A box of letter width with no joins is one letter.
		if (g.stems < 4 && float64(b.W()) < 1.4*float64(lr.m.XH)) || (len(g.joins) == 0 && g.stems < 3 && float64(b.W()) < 1.4*float64(lr.m.XH)) {
			continue
		}
		if amb++; amb > 3 {
			break
		}
		m := lr.m
		var cands []int
		seen := map[int]bool{}
		add := func(c int) {
			if c >= 2 && b.W()-c >= 3 && !seen[c] && len(cands) < 4 {
				seen[c] = true
				cands = append(cands, c)
			}
		}
		// Each run of join columns is one place where two letters touch; the
		// cut goes where the run ends and the next stroke begins.
		for i := 0; i < len(g.joins); i++ {
			j := i
			for j+1 < len(g.joins) && g.joins[j+1] == g.joins[j]+1 {
				j++
			}
			add(g.joins[j] + 1)
			i = j
		}
		counts := make([]int, b.W())
		for x := range counts {
			for y := m.XTop + 1; y <= m.Base; y++ {
				if lr.li.ink(b.X0+x, y, m.thr) {
					counts[x]++
				}
			}
		}
		// Thin columns of the body (a tail touching a neighbour)…
		for x := b.W() / 5; x < b.W()*4/5; x++ {
			if counts[x] <= 2 && counts[x] > 0 {
				add(x)
			}
		}
		// …and, for letters joined at the baseline or the shoulder (no thin
		// column at all), the local minima of the column profile.
		if len(cands) == 0 {
			maxc := 0
			for _, c := range counts {
				maxc = max(maxc, c)
			}
			var mins []int
			for x := b.W() / 5; x < b.W()*4/5; x++ {
				if counts[x] <= counts[x-1] && counts[x] <= counts[x+1] && counts[x] <= maxc*3/4 && (counts[x] < counts[x-1] || counts[x] < counts[x+1]) {
					mins = append(mins, x)
				}
			}
			sort.SliceStable(mins, func(i, j int) bool { return abs64(mins[i]-b.W()/2) < abs64(mins[j]-b.W()/2) })
			for _, x := range mins {
				add(x)
			}
		}
		if debugLetters {
			logf("alt box %d..%d stems=%d joins=%v cands=%v", b.X0, b.X1, g.stems, g.joins, cands)
		}
		var next [][]Rect
		for _, alt := range alts {
			next = append(next, alt)
			for i, x := range alt {
				if x != b {
					continue
				}
				for _, c := range cands {
					cut := x.X0 + c
					left := Rect{X0: x.X0, Y0: x.Y0, X1: cut, Y1: x.Y1}
					right := Rect{X0: cut, Y0: x.Y0, X1: x.X1, Y1: x.Y1}
					out := append([]Rect{}, alt[:i]...)
					out = append(out, left, right)
					out = append(out, alt[i+1:]...)
					next = append(next, out)
				}
			}
		}
		alts = next
	}
	return alts
}

// lineReader scores the letter boxes of one line, remembering each box.
type lineReader struct {
	px     *Pixels
	li     *lineInk
	m      lineMetrics
	bg     rgb
	digits bool               // where digits are expected (a number pad): small glyphs are read by their masks
	cache  map[Rect]glyphItem // by raw box
}

// items scores the letter boxes, remembering each box; the items keep the
// raw box as their key and the classified box as their extent.
func (lr *lineReader) items(boxes []Rect) []glyphItem {
	var items []glyphItem
	prevX1 := -1
	for _, b := range boxes {
		it, ok := lr.cache[b]
		if !ok {
			g := glyph{Rect: b, raw: b, m: lr.m}
			g.classify(lr.px, lr.li, lr.bg)
			if g.Rect.H() < int(0.5*float64(lr.m.XH)) || g.Rect.W() < 1 || g.Rect.Y1 <= g.Rect.Y0 {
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
// than a third of the x-height belong to one word; a word the concept space
// knows is preferred when its letters explain the boxes as well as the
// best letters do (l / I / 1, rn / m are alike at a small size).
func readWords(items []glyphItem, m lineMetrics, vocab map[string]bool) (string, float64) {
	words := groupWords(items, m)
	var out []string
	total, weight, known := 0.0, 0, 0
	for _, w := range words {
		raw := []rune{}
		sum := 0.0
		lower := 0
		for _, it := range w {
			raw = append(raw, it.s.best)
			sum += it.s.conf
			if it.s.best >= 'a' && it.s.best <= 'z' {
				lower++
			}
		}
		// In a lowercase word a bare stroke is an l, not an I or a 1.
		if lower >= 2 {
			for i := range raw {
				it := w[i]
				if (raw[i] == 'I' || raw[i] == '1') && it.s.s['l'] >= it.s.conf-0.2 {
					raw[i] = 'l'
				}
			}
		}
		rawConf := sum / float64(len(w))
		text, score := string(raw), rawConf
		if len(vocab) > 0 && !vocab[strings.ToLower(text)] {
			// A word the concept space knows is preferred when its letters
			// explain the boxes nearly as well as the raw reading does: the
			// raw confidence says how well each glyph fits its own best
			// letter, and two letters alike at a small size (l/I, c/e) fit
			// almost equally — the word decides.
			best, bestScore := "", rawConf-0.12
			for word := range vocab {
				runes := []rune(word)
				if len(runes) == 0 || strings.ContainsAny(word, " ") || abs64(len(runes)-len(w)) > 1 {
					continue
				}
				sc := alignScore(w, runes)
				// Equal scores (two words of the same letters, "child" and
				// "Child"): the first by word order, never the map's.
				if sc > bestScore && sc >= 0.5 || sc == bestScore && sc >= 0.5 && word < best {
					best, bestScore = word, sc
				}
			}
			if best != "" {
				text, score = best, bestScore+0.05
			}
		} else if len(vocab) > 0 && vocab[strings.ToLower(text)] {
			score += 0.05
		}
		out = append(out, text)
		// A word counts by its letters; a word the concept space knows is
		// what the reader is after.
		total += score * float64(len(w))
		weight += len(w)
		if vocab[strings.ToLower(text)] {
			known++
		}
	}
	if weight == 0 {
		return "", 0
	}
	return strings.Join(out, " "), total/float64(weight) + 0.05*float64(known)
}

// letterScore is a glyph's score for a letter either way round: a label's
// "Failed" and the vocabulary's "failed" are one word.
func letterScore(sc map[rune]float64, r rune) float64 {
	if v, ok := sc[r]; ok && v > 0 {
		return v
	}
	alt := r
	switch {
	case r >= 'a' && r <= 'z':
		alt = r - ('a' - 'A')
	case r >= 'A' && r <= 'Z':
		alt = r + ('a' - 'A')
	}
	if alt != r {
		if v, ok := sc[alt]; ok && v > 0 {
			return v
		}
	}
	return 0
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

// readLine reads a text line: metrics, segmentation into letters (the
// cut that reads best), geometric scoring of each letter.
func readLine(px *Pixels, line Rect, vocab map[string]bool) reading {
	line = line.Clamp(px.obs.W, px.obs.H)
	bg := lineBackground(px, line)
	// The line's tone map is read once (the box grown by the most the
	// reader looks past the line); every pass below is a lookup.
	grown := Rect{X0: line.X0 - lineInkPadX, Y0: line.Y0 - lineInkPadY, X1: line.X1 + lineInkPadX, Y1: line.Y1 + lineInkPadY}
	li := newLineInk(px, grown, bg)
	line = expandLine(li, line)
	m := measureLine(li, line)
	lr := &lineReader{px: px, li: li, m: m, bg: bg, digits: px.digits, cache: map[Rect]glyphItem{}}
	best := reading{Score: -1}
	for _, boxes := range lr.alternatives(segmentGlyphs(li, line, m)) {
		items := lr.items(boxes)
		text, score := readWords(items, m, vocab)
		if px.digits {
			// No word correction where digits are expected: a key's label is
			// its glyphs as read (the vocabulary would turn an "8" into a word).
			raw := make([]rune, 0, len(items))
			for _, it := range items {
				if it.g.Rect.W() > 0 && it.s.best != 0 {
					raw = append(raw, it.s.best)
				}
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
						c *= 0.3 // a glyph the masks could not read is a poor cut, whatever the forms say
					}
					sum += c
					n++
				}
			}
			if n > 0 {
				score = sum / float64(n)
			}
		}
		if score > best.Score {
			best = reading{Text: text, Score: score, Words: groupWords(items, m)}
		}
	}
	best.Score = max(0, best.Score)
	return best
}

// groupWords groups letter boxes into words by the gaps between them.
func groupWords(items []glyphItem, m lineMetrics) [][]glyphItem {
	var words [][]glyphItem
	for _, it := range items {
		if len(words) > 0 && it.gapBefore < int(0.45*float64(m.XH)) {
			words[len(words)-1] = append(words[len(words)-1], it)
		} else {
			words = append(words, []glyphItem{it})
		}
	}
	return words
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
	border := func(x int) bool { return colInk[x-line.X0]*100 >= max(1, line.H())*80 }
	ink := func(y int) int {
		n := 0
		for x := line.X0 + line.W()/4; x < line.X1; x += 1 {
			if !border(x) && li.ink(x, y, 30) {
				n++
			}
		}
		return n
	}
	y0, y1 := line.Y0, line.Y1
	for k := 1; k <= 10 && y0-k >= 0; k++ {
		if ink(y0-k) >= 2 {
			y0 -= k
			k = 0
		} else {
			break
		}
	}
	for k := 1; k <= 10; k++ {
		if ink(y1+k-1) >= 2 {
			y1 += k
			k = 0
		} else {
			break
		}
	}
	return Rect{X0: line.X0, Y0: y0, X1: line.X1, Y1: y1}
}

// lineBackground is the color the text is written on: the dominant color
// of the line's right part (the left may hold an icon or a border), sampled
// on a fixed grid — the same line always reads the same background (a
// random sample made the same glyph read differently from run to run).
func lineBackground(px *Pixels, line Rect) rgb {
	r := Rect{X0: line.X0 + line.W()/4, Y0: line.Y0, X1: line.X1, Y1: line.Y1}.Clamp(px.obs.W, px.obs.H)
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
	return dominantOf(samples, 24).Color
}

// readText reads the words of a text line from pixels.
func readText(px *Pixels, line Rect, vocab map[string]bool) (string, float64) {
	rd := readLine(px, line, vocab)
	return rd.Text, rd.Score
}
