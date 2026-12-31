package conceptspace

import (
	"fmt"
	"math"
	"os"
	"sort"
	"strconv"
	"strings"
)

// Digits are read the way the concept space reads everything: a glyph is cut
// to its bounding box with a border of its own background around it, and the
// ink inside is measured in square masks of several sizes — the share of
// each square, placed from the glyph's bottom-left corner. Those shares are
// the concept's approximate entropy numbers: every digit and operator holds
// the masks of its rendered form (in the fonts a desktop uses), and a glyph
// on screen is the concept whose masks lie closest — the nearest neighbour
// with a margin over the second, or nothing.
//
// The geometric letter reader (strokes, arcs, holes at a letter's size) is
// unreliable below about 12 px, where a calculator's digits live; there the
// masks decide.

// debugDigits logs why a glyph got no mask reading (the debugging tools).
var debugDigits = false

// GlyphMask is the ink share of each square of a k×k grid over a glyph's
// box, row by row from the top.
type GlyphMask struct {
	K    int
	Vals []float64 // ink share of each square in the glyph's box
	Rel  []float64 // the same as shares of the glyph's ink (shape only)
}

// classifyByMask reads a glyph as the digit or operator whose rendered ink
// distribution lies closest; conf is the posterior of the best reading.
func classifyByMask(g *glyph) (r rune, conf float64, second rune) {
	r, conf, second, _, _ = classifyByMaskFull(g, false)
	return
}

// classifyByMaskIn reads the glyph by its ink masks; where digits and signs
// are expected (a calculator's pad) a sign is also checked by its strokes.
func classifyByMaskIn(g *glyph, signsExpected bool) (r rune, conf float64, second rune) {
	r, conf, second, _, _ = classifyByMaskFull(g, signsExpected)
	return
}

// classifyByMaskFull is classifyByMask with the full posterior map and best
// distance (the shape concept's evidence).
func classifyByMaskFull(g *glyph, signsExpected bool) (r rune, conf float64, second rune, dist float64, probs map[rune]float64) {
	maskOnce.Do(buildMaskRefs)
	if maskErr != nil || g == nil || len(g.bmp) == 0 {
		return 0, 0, 0, 0, nil
	}
	r, conf, second, dist, _, probs, ok := classifyRefSet(g, maskRefs, maskRefsByH, false, 1)
	if !ok {
		// Signs like a 2 px dash or a dot have no matching reference at every
		// size; their strokes still describe them.
		if signsExpected {
			bmp, w, h := recutInk(g)
			if sr, sc := readSignByShape(bmp, w, h); sr != 0 {
				if probs == nil {
					probs = map[rune]float64{}
				}
				probs[sr] = sc
				return sr, sc, 0, 0, probs
			}
		}
		return 0, 0, 0, 0, nil
	}
	// A sign is read by its strokes too (the concept space's description of
	// it): a few pixels tall, × and + are one blob apart for the masks, and
	// a − or a . may have no mask reading. The strokes' reading stands when
	// the masks are unsure or read a sign; a digit the masks read with
	// confidence is never turned into a sign by it.
	if signsExpected {
		bmp, w, h := recutInk(g)
		if sr, sc := readSignByShape(bmp, w, h); sr != 0 {
			digit := strings.ContainsRune("0123456789", r)
			switch {
			case sr == r:
				conf = max(conf, sc)
				if probs != nil {
					if _, ok := probs[sr]; !ok {
						probs[sr] = sc
					}
				}
			case !digit || conf < 0.35:
				r, conf, second = sr, sc, 0
				if probs == nil {
					probs = map[rune]float64{}
				}
				probs[sr] = sc
			}
		}
	}
	return r, conf, second, dist, probs
}

// glyphMaskBitmap is a glyph's binary ink cut at 40% of its tone, in its own
// box (used by punctuation/sign geometry).
func glyphMaskBitmap(g *glyph, box Rect) ([]bool, int, int) {
	W, H := box.W(), box.H()
	if W <= 0 || H <= 0 {
		return nil, 0, 0
	}
	tone := 0
	for y := 0; y < H; y++ {
		for x := 0; x < W; x++ {
			if g.li != nil {
				tone = max(tone, g.li.at(box.X0+x, box.Y0+y))
			} else if g.px != nil {
				tone = max(tone, dist(g.px.At(box.X0+x, box.Y0+y), g.bg))
			} else if g.bmp[y*W+x] {
				tone = max(tone, 128)
			}
		}
	}
	if tone < 30 {
		return nil, 0, 0
	}
	thr := max(35, tone*40/100)
	bmp := make([]bool, W*H)
	for y := 0; y < H; y++ {
		for x := 0; x < W; x++ {
			if g.li != nil || g.px != nil {
				bmp[y*W+x] = g.ink(box.X0+x, box.Y0+y, thr)
			} else {
				bmp[y*W+x] = g.bmp[y*W+x]
			}
		}
	}
	return bmp, W, H
}

// classifyByLetters reads a glyph as the letter, digit or punctuation whose
// rendered ink distribution lies closest. The returned scores are calibrated
// posteriors (summing to one): close forms keep a share that the word context
// can settle, while a clear shape is nearly certain.
func classifyByLetters(g *glyph) (r rune, conf float64, second rune, dist float64, scores map[rune]float64) {
	maskOnce.Do(buildMaskRefs)
	if maskErr != nil || g == nil || len(g.bmp) == 0 {
		return 0, 0, 0, 0, nil
	}
	// Small marks and wide short signs (a decimal point, an equals sign)
	// have no meaningful x-height/cap-height of their own; match them by
	// shape without the line-scale filter.
	useSize := true
	raw := g.raw
	if raw.Empty() {
		raw = g.Rect
	}
	if raw.H() <= 3 || (raw.H() <= 5 && raw.W() >= raw.H()) {
		useSize = false
	}
	r, conf, second, dist, tight, probs, ok := classifyRefSet(g, letterRefs, letterRefsByH, useSize, 2)
	if !ok {
		return 0, 0, 0, 0, nil
	}
	if applyMarkPrior(g, tight, probs) {
		r, conf, second = normalizeProbs(probs)
	}
	// Signs that the dense shape model already considers plausible can be
	// confirmed by their strokes (+, ×, =, ÷ are tiny blobs at small sizes).
	if bmp, bw, bh := glyphMaskBitmap(g, tight); bmp != nil && bw > 0 && bh > 0 {
		if sr, sc := readSignByShape(bmp, bw, bh); sr != 0 && sc >= 0.55 {
			if p, ok := probs[sr]; ok && p >= 0.08 {
				probs[sr] = p * (1 + 4*sc)
				r, conf, second = normalizeProbs(probs)
			}
		}
	}
	return r, conf, second, dist, probs
}

// classifyKeyGlyph reads a calculator key label: the whole label alphabet
// (letters, digits, signs), so "sqrt" and "C" stay words while digits and
// operators are read as themselves. The tiny marks use line position too.
func classifyKeyGlyph(g *glyph) (r rune, conf float64, second rune, dist float64, probs map[rune]float64) {
	maskOnce.Do(buildMaskRefs)
	if maskErr != nil || g == nil || len(g.bmp) == 0 {
		return 0, 0, 0, 0, nil
	}
	useSize := true
	raw := g.raw
	if raw.Empty() {
		raw = g.Rect
	}
	if raw.H() <= 3 || (raw.H() <= 5 && raw.W() >= raw.H()) {
		useSize = false
	}
	r, conf, second, dist, tight, probs, ok := classifyRefSet(g, keyRefs, keyRefsByH, useSize, 3)
	if !ok {
		return 0, 0, 0, 0, nil
	}
	if applyMarkPrior(g, tight, probs) {
		r, conf, second = normalizeProbs(probs)
	}
	if bmp, bw, bh := glyphMaskBitmap(g, tight); bmp != nil && bw > 0 && bh > 0 {
		if sr, sc := readSignByShape(bmp, bw, bh); sr != 0 && sc >= 0.55 {
			if p, ok := probs[sr]; ok && p >= 0.08 {
				probs[sr] = p * (1 + 4*sc)
				r, conf, second = normalizeProbs(probs)
			}
		}
	}
	return r, conf, second, dist, probs
}

// validateByMask lets the glyph's rendered ink distribution decide its
// reading. The geometric forms still supply the entropy/grid evidence and
// are kept for validation, but below about 13 px they are too coarse to
// separate small digits and letters.
func (g *glyph) validateByMask(s glyphScores, digitsExpected bool) glyphScores {
	if g.bw == 0 {
		return s
	}
	var r rune
	var conf float64
	var probs map[rune]float64
	if digitsExpected {
		r, conf, _, _, probs = classifyKeyGlyph(g)
	} else {
		r, conf, _, _, probs = classifyByLetters(g)
	}
	if r == 0 {
		return s
	}
	if r != s.best {
		s.corrected = true
	}
	s.best = r
	s.conf = conf
	s.s = probs
	s.validated, s.byMask = true, true
	return s
}

// DebugGlyph is how a glyph of a line was read (the debugging tools).
type DebugGlyph struct {
	Rect     Rect    `json:"rect"`
	W        int     `json:"w"`
	H        int     `json:"h"`
	Form     rune    `json:"form"`
	FormConf float64 `json:"formConf"`
	Mask     rune    `json:"mask"`
	MaskConf float64 `json:"maskConf"`
	MaskNext rune    `json:"maskNext"`
	MaskRefs int     `json:"maskRefs"`
	Font     string  `json:"font,omitempty"`
	Sign     string  `json:"sign,omitempty"`
}

// DebugReadDigits reads a line's glyphs with both readers (forms and masks).
func DebugReadDigits(obs *Observation, line Rect) []DebugGlyph {
	px := &Pixels{obs: obs, prober: "debug", digits: true}
	line = line.Clamp(px.obs.W, px.obs.H)
	bg := lineBackground(px, line)
	li := newLineInk(px, Rect{X0: line.X0 - lineInkPadX, Y0: line.Y0 - lineInkPadY, X1: line.X1 + lineInkPadX, Y1: line.Y1 + lineInkPadY}, bg)
	line = expandLine(li, line)
	m := measureLine(li, line)
	maskOnce.Do(buildMaskRefs)
	var out []DebugGlyph
	for _, b := range segmentGlyphs(li, line, m) {
		g := glyph{Rect: b, m: m}
		g.classify(px, li, bg)
		fs := g.score()
		r, conf, second := classifyByMaskIn(&g, true)
		font := ""
		for _, ref := range maskRefs {
			if ref.r == r && ref.f.h == g.bh {
				font = ref.font
				break
			}
		}
		bmpS, wS, hS := recutInk(&g)
		fS := measureSign(bmpS, wS, hS)
		out = append(out, DebugGlyph{Rect: b, W: g.bw, H: g.bh, Form: fs.best, FormConf: fs.conf, Mask: r, MaskConf: conf, MaskNext: second, MaskRefs: len(maskRefs), Font: font,
			Sign: fmt.Sprintf("h%d v%d holes%d dots%d bare%d d%.2f/%.2f c%v", fS.hBands, fS.vBands, fS.holes, fS.dots, fS.bare, fS.diag0, fS.diag1, fS.centred)})
	}
	return out
}

// recutInk is the ink of the glyph's box grown by two pixels, cut to the
// ink's own extent (a glyph box with a border of background around it).
func recutInk(g *glyph) ([]bool, int, int) {
	if g.px == nil {
		return g.bmp, g.bw, g.bh
	}
	// The search grows well past the classified box (a cut may have lost a
	// row or two of the glyph), but not into the neighbouring glyph: half a
	// glyph's width sideways, a glyph's height up and down within the line.
	r := Rect{X0: g.Rect.X0 - 4, Y0: g.Rect.Y0 - 6, X1: g.Rect.X1 + 4, Y1: g.Rect.Y1 + 6}
	if g.m.XH > 3 {
		r.Y0, r.Y1 = max(r.Y0, g.m.AscTop-2), min(r.Y1, g.m.DescBot+2)
	}
	r = r.Clamp(g.px.obs.W, g.px.obs.H)
	if r.Empty() {
		return g.bmp, g.bw, g.bh
	}
	// Ink is the glyph's own tone: half of the darkest pixel's distance from
	// the background, so faint anti-aliased edges are not strokes (the
	// rendered references are cut the same way).
	tone := 0
	for y := r.Y0; y < r.Y1; y++ {
		for x := r.X0; x < r.X1; x++ {
			if g.li != nil {
				tone = max(tone, g.li.at(x, y))
			} else {
				tone = max(tone, dist(g.px.At(x, y), g.bg))
			}
		}
	}
	// Ink well past the anti-aliased edge; a grey unfocused label (a low
	// tone) spreads its darkness over more pixels, so its edge is nearer.
	// (Two fifths of the tone was tried for galculator's grey key labels:
	// it thickened a 7 px glyph's strokes until 6 and 9 lost their loops
	// and read as 5 and 1.) TH_INK_PCT overrides the share for experiments.
	pct := 62
	if tone < 170 {
		pct = 48
	}
	if v := os.Getenv("TH_INK_PCT"); v != "" {
		if n, err := strconv.Atoi(v); err == nil && n >= 10 && n <= 90 {
			pct = n
		}
	}
	thr := max(40, tone*pct/100)
	if tone < 170 {
		thr = max(35, tone*pct/100)
	}
	ink := func(x, y int) bool {
		if g.li != nil {
			return g.li.ink(x, y, thr)
		}
		return inkAt(g.px, x, y, g.bg, thr)
	}
	box := Rect{X0: r.X1, Y0: r.Y1}
	for y := r.Y0; y < r.Y1; y++ {
		for x := r.X0; x < r.X1; x++ {
			if ink(x, y) {
				box.X0, box.Y0 = min(box.X0, x), min(box.Y0, y)
				box.X1, box.Y1 = max(box.X1, x+1), max(box.Y1, y+1)
			}
		}
	}
	if box.Empty() || box.W() > 60 || box.H() > 48 {
		return g.bmp, g.bw, g.bh
	}
	w, h := box.W(), box.H()
	bmp := make([]bool, w*h)
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			bmp[y*w+x] = ink(box.X0+x, box.Y0+y)
		}
	}
	return bmp, w, h
}

// DebugGlyphBitmap is a glyph's ink as text rows (the debugging tools).
func DebugGlyphBitmap(obs *Observation, r Rect) []string {
	px := &Pixels{obs: obs, prober: "debug"}
	bg := lineBackground(px, r.Pad(6))
	var out []string
	for y := r.Y0; y < r.Y1; y++ {
		row := make([]byte, 0, r.W())
		for x := r.X0; x < r.X1; x++ {
			d := dist(px.At(x, y), bg)
			switch {
			case d > 90:
				row = append(row, '#')
			case d > 45:
				row = append(row, '+')
			case d > 20:
				row = append(row, '.')
			default:
				row = append(row, ' ')
			}
		}
		out = append(out, string(row))
	}
	return out
}

// ReadDigitsIn reads the number written in a display rect (a calculator's
// display): the glyphs are segmented and read by the same ink-distribution
// model as every other line, restricted to the digit/operator alphabet.
func ReadDigitsIn(obs *Observation, r Rect) string {
	maskOnce.Do(buildMaskRefs)
	if maskErr != nil || obs == nil {
		return ""
	}
	r = r.Clamp(obs.W, obs.H)
	if r.W() < 6 || r.H() < 6 {
		return ""
	}
	px := &Pixels{obs: obs, prober: "verify", digits: true, digitsOnly: true}
	bg := lineBackground(px, r)
	// A display rect is often the whole display box (its frame lines, empty
	// field and digits): find the rows of ink the lines are on, ignoring the
	// frame's columns and rules, and read them. A display box may hold more
	// than the number: xcalc puts its digits on the top line and its mode
	// labels (DEG DEC, RAD/GRAD, HEX/OCT/BIN) at the bottom of the same box.
	// The first line that reads as a number wins; a line that reads as
	// letters (the mode labels) is never taken for the number.
	bands := digitRowBands(px, r, bg)
	if len(bands) == 0 {
		bands = []Rect{r}
	}
	first := ""
	for _, band := range bands {
		text := strings.ReplaceAll(readLine(px, band, nil).Text, " ", "")
		if text == "" {
			continue
		}
		if isNumericReading(text) {
			return text
		}
		// The window's menu bar row ("File Edit View Calculator Help") sits
		// right under the header, and a display box that reaches up over it
		// reads the menu names: they are never the display's value. A menu-row
		// reading never overrides the number the display shows.
		if menuRowReading(text) || bandInMenuBar(obs, band) {
			continue
		}
		if first == "" {
			first = text
		}
	}
	return first
}

// menuRowReading reports whether a line read off a display box is a window's
// menu bar ("File Edit View Calculator Help") rather than a value: several
// menu names and no digit at all.
func menuRowReading(text string) bool {
	if text == "" || isNumericReading(text) {
		return false
	}
	for _, r := range text {
		if r >= '0' && r <= '9' {
			return false
		}
	}
	return countMenuWords(text) >= 2
}

// bandInMenuBar reports whether a row band lies in a menu bar the frame knows
// (the calculator parts prober marks the window's menu bar row, right under
// the header).
func bandInMenuBar(obs *Observation, band Rect) bool {
	if obs == nil || band.Empty() {
		return false
	}
	for _, e := range obs.Evidence("ui.menu-bar") {
		if e == nil || e.Rect.Empty() {
			continue
		}
		if band.Intersection(e.Rect).Area()*2 >= band.Area() && band.H() <= e.Rect.H()+10 {
			return true
		}
	}
	return false
}

// isNumericReading reports whether a display reading is a number with the
// signs a calculator shows ("25", "-3.5", "1,234", "5×3"): at least one digit
// and nothing but digits, signs and separators.
func isNumericReading(s string) bool {
	digits := 0
	for _, r := range s {
		switch {
		case r >= '0' && r <= '9':
			digits++
		case strings.ContainsRune(".,+-*/%=()×÷−", r):
		default:
			return false
		}
	}
	return digits > 0
}

// digitRowBands returns the row bands of ink a display rect holds, top to
// bottom, tallest first (a stable order for equal heights): frame columns
// (ink over the whole height) and horizontal rules (ink across the whole
// width) are left out, and a band's x extent is the ink's own.
func digitRowBands(px *Pixels, r Rect, bg rgb) []Rect {
	W, H := r.W(), r.H()
	if W < 2 || H < 2 {
		return nil
	}
	ink := make([]bool, W*H)
	for y := 0; y < H; y++ {
		for x := 0; x < W; x++ {
			ink[y*W+x] = dist(px.At(r.X0+x, r.Y0+y), bg) > 36
		}
	}
	// A frame column is a line the height of the box: its ink count is a
	// large share of the tallest column in the rect. A glyph's stroke is
	// shorter than the box (the box has padding above and below the digits),
	// and the oval's side reaches most rows while the arc's mid columns do
	// not — the remaining columns still hold the band together.
	colCount := make([]int, W)
	maxCol := 0
	for x := 0; x < W; x++ {
		n := 0
		for y := 0; y < H; y++ {
			if ink[y*W+x] {
				n++
			}
		}
		colCount[x] = n
		maxCol = max(maxCol, n)
	}
	frameCol := make([]bool, W)
	nonFrame := 0
	lim := (maxCol*55 + 99) / 100
	for x := 0; x < W; x++ {
		if colCount[x] >= lim && colCount[x]*2 >= H {
			frameCol[x] = true
		} else {
			nonFrame++
		}
	}
	if nonFrame == 0 {
		return nil
	}
	rows := make([]int, H)
	rule := make([]bool, H)
	for y := 0; y < H; y++ {
		n := 0
		for x := 0; x < W; x++ {
			if frameCol[x] || !ink[y*W+x] {
				continue
			}
			n++
		}
		rows[y] = n
		rule[y] = n*100 >= nonFrame*70
	}
	// Every contiguous run of ink rows that are not rules: the lines of the
	// display box.
	var out []Rect
	for y := 0; y < H; {
		if rows[y] == 0 || rule[y] {
			y++
			continue
		}
		y0 := y
		for y < H && rows[y] > 0 && !rule[y] {
			y++
		}
		if y-y0 < 2 {
			continue
		}
		// The ink's x extent inside the band.
		x0, x1 := W, 0
		for yy := y0; yy < y; yy++ {
			for x := 0; x < W; x++ {
				if frameCol[x] || !ink[yy*W+x] {
					continue
				}
				x0, x1 = min(x0, x), max(x1, x+1)
			}
		}
		if x1 > x0 {
			out = append(out, Rect{X0: r.X0 + x0, Y0: r.Y0 + y0, X1: r.X0 + x1, Y1: r.Y0 + y})
		}
	}
	// Tallest first; the sort is stable, so equal heights stay top to bottom.
	sort.SliceStable(out, func(i, j int) bool { return out[i].H() > out[j].H() })
	return out
}

// glyphShape is what a sign is made of as geometric primitives: strokes
// across, strokes down, diagonals, dots — the concept space's description of
// the glyph (an attribute of its glyph concept, seeded in symbolFor), read by
// readSignByShape. A sign a few pixels tall is better told by its strokes
// than by font masks (× and + are one blob apart at 5 px; a grey key label's
// − is three pixels of dash).
type glyphShape struct {
	H        int     `json:"hStrokes"`          // strokes across
	V        int     `json:"vStrokes"`          // strokes down
	Diag     int     `json:"diagonals"`         // diagonals inked
	Dots     int     `json:"dots"`              // dots besides the strokes
	AnyAxes  bool    `json:"anyAxes,omitempty"` // strokes across/down may be there (an asterisk has six arms)
	Arms     int     `json:"arms"`              // ink expected off the strokes (an asterisk's arms; a + has none)
	AnyDiag  bool    `json:"anyDiag,omitempty"` // the diagonals need not show (a five-pixel asterisk is a + with arms)
	AnyDots  bool    `json:"anyDots,omitempty"` // single pixels off the strokes are its arms' tips, not dots
	Dot      bool    `json:"dot,omitempty"`     // the sign is a dot itself
	AspectLo float64 `json:"aspectLo"`          // width / height, the least
	AspectHi float64 `json:"aspectHi"`          // width / height, the most
}

// signShapeOrder lists the sign shapes in a fixed order (the map alone would
// make '-' and '−' tie nondeterministically, so the plain hyphen is canonical).
var signShapeOrder = []rune{'+', '-', '=', '×', '*', '÷', '/', '%', '.'}

// glyphShapes: the signs a calculator's keys show, by their strokes.
var glyphShapes = map[rune]glyphShape{
	'+': {H: 1, V: 1, AspectLo: 0.6, AspectHi: 1.6},
	'-': {H: 1, AspectLo: 1.8, AspectHi: 12},
	'−': {H: 1, AspectLo: 1.8, AspectHi: 12},
	'=': {H: 2, AspectLo: 1.5, AspectHi: 12},
	'×': {Diag: 2, AspectLo: 0.6, AspectHi: 1.6},
	// An asterisk: six arms — across, down and both diagonals; at five
	// pixels tall the diagonals are single pixels off the strokes.
	'*': {Diag: 2, AnyAxes: true, AnyDots: true, Arms: 2, AspectLo: 0.5, AspectHi: 1.8},
	'÷': {H: 1, Dots: 2, AspectLo: 0.6, AspectHi: 1.6},
	'/': {Diag: 1, AspectLo: 0.2, AspectHi: 0.8},
	'%': {Diag: 1, Dots: 2, AspectLo: 0.5, AspectHi: 2},
	'.': {Dot: true},
}

// signFeatures measures a glyph's ink: bands of rows (columns) that are
// strokes (six tenths of the width inked), the two diagonals' ink, the
// connected pieces and the dots among them.
type signFeatures struct {
	hBands, vBands, comps, dots int
	holes                       int // enclosed background (a digit's loops; no sign has one)
	bare                        int // ink off the strokes (an asterisk's arms)
	diag0, diag1                float64
	centred                     bool // the strokes cross the middle of the glyph
}

func measureSign(bmp []bool, w, h int) signFeatures {
	var f signFeatures
	rowBand, colBand := make([]bool, h), make([]bool, w)
	for y := 0; y < h; y++ {
		n := 0
		for x := 0; x < w; x++ {
			if bmp[y*w+x] {
				n++
			}
		}
		if w >= 4 && float64(n)/float64(w) >= 0.6 {
			rowBand[y] = true
		}
	}
	for x := 0; x < w; x++ {
		n := 0
		for y := 0; y < h; y++ {
			if bmp[y*w+x] {
				n++
			}
		}
		if h >= 4 && float64(n)/float64(h) >= 0.6 {
			colBand[x] = true
		}
	}
	bands := func(v []bool) (int, float64) {
		n, first, last, sum := 0, -1, -1, 0
		for i, b := range v {
			if b {
				if i == 0 || !v[i-1] {
					n++
				}
				if first < 0 {
					first = i
				}
				last = i
				sum += i
			}
		}
		if n == 0 {
			return 0, 0
		}
		return n, float64(sum) / float64(last-first+1)
	}
	var hc, vc float64
	f.hBands, hc = bands(rowBand)
	f.vBands, vc = bands(colBand)
	// The ink off the strokes.
	bare := make([]bool, w*h)
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			bare[y*w+x] = bmp[y*w+x] && !rowBand[y] && !colBand[x]
			if bare[y*w+x] {
				f.bare++
			}
		}
	}
	// The strokes cross the middle: a + has its bar at mid-height and its
	// stem at mid-width; a 4's stem is to the right, a t's bar is high.
	f.centred = (f.hBands == 0 || math.Abs(hc-(float64(h-1)/2)) <= float64(h)*0.25) && (f.vBands == 0 || math.Abs(vc-(float64(w-1)/2)) <= float64(w)*0.25)
	// A diagonal's ink is the longest unbroken run along it, measured off
	// the strokes (the bar and the stem of a + are not its diagonals): a
	// slash is one stroke from corner to corner; the dots of a % lie on the
	// other diagonal in two short pieces, which is not a stroke.
	diag := func(x0, y0, dx int) float64 {
		n, best, run := 0, 0, 0
		for i := 0; i < h; i++ {
			x := x0 + dx*i
			y := y0 + i
			if x < 0 || x >= w || y < 0 || y >= h {
				continue
			}
			n++
			here := false
			for b := -1; b <= 1; b++ {
				if x+b >= 0 && x+b < w && bare[y*w+x+b] {
					here = true
					break
				}
			}
			if here {
				run++
				best = max(best, run)
			} else {
				run = 0
			}
		}
		if n == 0 {
			return 0
		}
		return float64(best) / float64(n)
	}
	f.diag0 = diag(0, 0, 1)    // top-left to bottom-right
	f.diag1 = diag(w-1, 0, -1) // top-right to bottom-left
	// Connected pieces (eight-connected) and the dots among them.
	seen := make([]bool, w*h)
	var sizes []int
	for i := range bmp {
		if !bmp[i] || seen[i] {
			continue
		}
		stack, n := []int{i}, 0
		seen[i] = true
		for len(stack) > 0 {
			p := stack[len(stack)-1]
			stack = stack[:len(stack)-1]
			n++
			px, py := p%w, p/w
			for dy := -1; dy <= 1; dy++ {
				for dx := -1; dx <= 1; dx++ {
					x, y := px+dx, py+dy
					if x < 0 || x >= w || y < 0 || y >= h {
						continue
					}
					q := y*w + x
					if bmp[q] && !seen[q] {
						seen[q] = true
						stack = append(stack, q)
					}
				}
			}
		}
		sizes = append(sizes, n)
	}
	f.comps = len(sizes)
	// Holes: background pieces that do not reach the border (8 has two,
	// 0 6 9 one; no sign has any).
	bgSeen := make([]bool, w*h)
	for i := range bmp {
		if bmp[i] || bgSeen[i] {
			continue
		}
		stack, touches := []int{i}, false
		bgSeen[i] = true
		for len(stack) > 0 {
			p := stack[len(stack)-1]
			stack = stack[:len(stack)-1]
			px, py := p%w, p/w
			if px == 0 || py == 0 || px == w-1 || py == h-1 {
				touches = true
			}
			for dy := -1; dy <= 1; dy++ {
				for dx := -1; dx <= 1; dx++ {
					x, y := px+dx, py+dy
					if x < 0 || x >= w || y < 0 || y >= h {
						continue
					}
					q := y*w + x
					if !bmp[q] && !bgSeen[q] {
						bgSeen[q] = true
						stack = append(stack, q)
					}
				}
			}
		}
		if !touches {
			f.holes++
		}
	}
	biggest := 0
	for _, n := range sizes {
		biggest = max(biggest, n)
	}
	for _, n := range sizes {
		if n <= 3 && n != biggest {
			f.dots++
		}
	}
	return f
}

// readSignByShape reads a small glyph as a sign by its strokes against the
// concept space's description of each sign; the reading and how well it
// matched (0 when nothing fits well enough or two signs fit alike).
func readSignByShape(bmp []bool, w, h int) (rune, float64) {
	if len(bmp) != w*h || w < 1 || h < 1 || h > 16 || w > 20 {
		return 0, 0
	}
	ink := 0
	for _, b := range bmp {
		if b {
			ink++
		}
	}
	if ink == 0 {
		return 0, 0
	}
	// Blobs: a row of pixels is a minus, a few pixels a dot (the masks have
	// no reading for either at this size).
	if h == 1 && w >= 3 {
		return '-', 0.75
	}
	if w <= 3 && h <= 3 {
		if ink <= 6 {
			return '.', 0.7
		}
		return 0, 0
	}
	if h <= 2 && w >= 3 && w >= h*2 {
		return '-', 0.75
	}
	if w <= 2 && h >= 3 {
		return 0, 0 // a bar: no sign here
	}
	f := measureSign(bmp, w, h)
	if f.holes > 0 {
		return 0, 0 // a loop is a digit's (0 6 8 9), never a sign's
	}
	diag := 0
	if f.diag0 >= 0.5 {
		diag++
	}
	if f.diag1 >= 0.5 {
		diag++
	}
	aspect := float64(w) / float64(h)
	type fit struct {
		r rune
		s float64
	}
	var fits []fit
	for _, r := range signShapeOrder {
		sh, ok := glyphShapes[r]
		if !ok || sh.Dot {
			continue
		}
		s := 1.0
		if !sh.AnyAxes {
			s -= 0.35 * float64(abs64(f.hBands-sh.H))
			s -= 0.35 * float64(abs64(f.vBands-sh.V))
		} else if f.hBands == 0 && f.vBands == 0 {
			s -= 0.2 // an asterisk has an arm across or down; a × has none
		}
		// An asterisk so small (eight pixels or less) that its diagonals are
		// a few single pixels off its strokes: its arms say it; every other
		// sign is read by its diagonals.
		if sh.Arms > 0 && f.hBands >= 1 && f.vBands >= 1 && (f.bare >= sh.Arms || f.dots >= 1) && f.bare <= 2*sh.Arms+2 && h <= 8 && w <= 8 {
			// At 6 px an asterisk's arms are single pixels off its strokes;
			// its arms say it even when the diagonals do not register.
			s -= 0.15 * float64(abs64(diag-sh.Diag))
		} else {
			s -= 0.4 * float64(abs64(diag-sh.Diag))
		}
		if !sh.AnyDots {
			s -= 0.3 * float64(abs64(f.dots-sh.Dots))
		}
		if aspect < sh.AspectLo || aspect > sh.AspectHi {
			s -= 0.5
		}
		if (sh.H > 0 && sh.V > 0) && !f.centred {
			s -= 0.6 // the strokes of a + cross the middle; a 4's or a t's do not
		}
		// A sign made of strokes has no ink off them (a + has none off its
		// bar and stem; a sign with dots has its dots off them).
		if sh.Arms == 0 && sh.Dots == 0 && (sh.H > 0 || sh.V > 0) && (f.bare >= 3 || f.dots >= 1) {
			s -= 0.5
		}
		fits = append(fits, fit{r, clamp(s, 0, 1)})
	}
	sort.SliceStable(fits, func(i, j int) bool { return fits[i].s > fits[j].s })
	if len(fits) == 0 || fits[0].s < 0.55 {
		return 0, 0
	}
	if len(fits) > 1 && fits[0].s-fits[1].s < 0.15 {
		return 0, 0
	}
	return fits[0].r, round(fits[0].s, 2)
}
