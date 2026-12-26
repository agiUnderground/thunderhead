package conceptspace

import (
	"image"
	"image/color"
	"image/draw"
	"os"
	"sort"
	"strings"
	"sync"

	"golang.org/x/image/font"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"

	"useless-agent/internal/config"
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

// maskSizes are the square-grid sizes the masks are taken at.
var maskSizes = []int{3, 4, 5, 6}

// GlyphMask is the ink share of each square of a k×k grid over a glyph's
// box, row by row from the top.
type GlyphMask struct {
	K    int
	Vals []float64 // ink share of each square in the glyph's box
	Rel  []float64 // the same as shares of the glyph's ink (shape only)
}

// glyphFeatures is a glyph as the mask classifier sees it.
type glyphFeatures struct {
	w, h   int
	ink    float64
	masks  []GlyphMask
	aspect float64
}

// maskRef is one rendered reference glyph with its features.
type maskRef struct {
	r    rune
	font string
	px   int
	f    glyphFeatures
}

// digitAlphabet is what the mask classifier may read: digits and the
// operators a calculator shows.
const digitAlphabet = "0123456789+-*/=.(),%×÷−"

var (
	maskOnce sync.Once
	maskRefs []maskRef
	maskErr  error
)

// uiFontPaths are the fonts desktops draw labels with, when installed.
var uiFontPaths = []string{
	"/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
	"/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
	"/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
	"/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf",
	"/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
	"/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
	"/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
}

func glyphFeaturesOf(bmp []bool, w, h int) glyphFeatures {
	f := glyphFeatures{w: w, h: h, aspect: float64(w) / float64(max(1, h))}
	if w == 0 || h == 0 || len(bmp) < w*h {
		return f
	}
	ink := 0
	for _, b := range bmp[:w*h] {
		if b {
			ink++
		}
	}
	f.ink = float64(ink) / float64(w*h)
	for _, k := range maskSizes {
		vals := make([]float64, k*k)
		for y := 0; y < h; y++ {
			cy := min(k-1, y*k/h)
			for x := 0; x < w; x++ {
				if bmp[y*w+x] {
					vals[cy*k+min(k-1, x*k/w)]++
				}
			}
		}
		for i := range vals {
			vals[i] = round(vals[i]/float64(w*h), 4)
		}
		f.masks = append(f.masks, GlyphMask{K: k, Vals: vals})
	}
	// The same masks as shares of the glyph's ink: the shape of the glyph
	// whatever the thickness of its strokes (a grey unfocused label and a
	// black one have the same shape).
	if f.ink > 0 {
		for i := range f.masks {
			rel := make([]float64, len(f.masks[i].Vals))
			for j, v := range f.masks[i].Vals {
				rel[j] = round(v/f.ink, 4)
			}
			f.masks[i].Rel = rel
		}
	}
	return f
}

// buildMaskRefs renders the alphabet in every available font at the sizes
// small labels come in, and measures each glyph like a glyph on screen.
func buildMaskRefs() {
	fonts := []struct {
		name string
		raw  []byte
	}{{"jetbrains-mono", nil}}
	if raw, err := config.Fonts.ReadFile("assets/fonts/JetBrainsMono-Regular.ttf"); err == nil {
		fonts[0].raw = raw
	} else {
		fonts = fonts[:0]
	}
	for _, p := range uiFontPaths {
		if raw, err := os.ReadFile(p); err == nil {
			fonts = append(fonts, struct {
				name string
				raw  []byte
			}{strings.ToLower(strings.TrimSuffix(baseName(p), ".ttf")), raw})
		}
	}
	for _, f := range fonts {
		parsed, err := opentype.Parse(f.raw)
		if err != nil {
			continue
		}
		for _, px := range []int{7, 8, 9, 10, 11, 12, 13, 14, 16, 18, 20, 22, 24, 26, 28, 32, 36, 40, 44, 48} {
			face, err := opentype.NewFace(parsed, &opentype.FaceOptions{Size: float64(px), DPI: 72, Hinting: font.HintingNone})
			if err != nil {
				continue
			}
			for _, r := range digitAlphabet {
				if feat, ok := renderMaskGlyph(face, r, px); ok {
					maskRefs = append(maskRefs, maskRef{r: r, font: f.name, px: px, f: feat})
				}
			}
			face.Close()
		}
	}
	if len(maskRefs) == 0 {
		maskErr = os.ErrNotExist
	}
}

func baseName(p string) string {
	if i := strings.LastIndexByte(p, '/'); i >= 0 {
		return p[i+1:]
	}
	return p
}

// renderMaskGlyph renders one rune and measures its ink box.
func renderMaskGlyph(face font.Face, r rune, px int) (glyphFeatures, bool) {
	size := 64
	img := image.NewRGBA(image.Rect(0, 0, size, size))
	draw.Draw(img, img.Bounds(), image.NewUniform(color.White), image.Point{}, draw.Src) // white paper
	d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(color.Black)}
	d.Dot = fixed.P(px, face.Metrics().Ascent.Ceil()+px)
	d.DrawString(string(r))
	box := Rect{X0: size, Y0: size}
	for y := 0; y < size; y++ {
		for x := 0; x < size; x++ {
			c := img.RGBAAt(x, y)
			if int(c.R)+int(c.G)+int(c.B) < 600 {
				box.X0, box.Y0 = min(box.X0, x), min(box.Y0, y)
				box.X1, box.Y1 = max(box.X1, x+1), max(box.Y1, y+1)
			}
		}
	}
	if box.Empty() || box.W() > 40 || box.H() > 40 {
		return glyphFeatures{}, false
	}
	w, h := box.W(), box.H()
	bmp := make([]bool, w*h)
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			c := img.RGBAAt(box.X0+x, box.Y0+y)
			bmp[y*w+x] = int(c.R)+int(c.G)+int(c.B) < 450
		}
	}
	return glyphFeaturesOf(bmp, w, h), true
}

// maskDistance is the distance between two glyphs' masks: the squared
// differences of the squares at every grid size, plus the aspect and the
// ink share; the finest grid weighs the most (it tells the most apart).
func maskDistance(a, b glyphFeatures) float64 {
	d := 0.0
	for i := range maskSizes {
		if i >= len(a.masks) || i >= len(b.masks) {
			break
		}
		w := 1.0 + float64(i)
		va, vb := a.masks[i].Vals, b.masks[i].Vals
		for j := range va {
			if j >= len(vb) {
				break
			}
			d += w * (va[j] - vb[j]) * (va[j] - vb[j])
		}
		ra, rb := a.masks[i].Rel, b.masks[i].Rel
		for j := range ra {
			if j >= len(rb) {
				break
			}
			d += 2 * w * (ra[j] - rb[j]) * (ra[j] - rb[j]) // the shape, whatever the stroke thickness
		}
	}
	d += 0.5 * (a.aspect - b.aspect) * (a.aspect - b.aspect)
	d += 0.5 * (a.ink - b.ink) * (a.ink - b.ink)
	return d
}

// classifyByMask reads a glyph as the digit or operator whose rendered masks
// lie closest; conf is the margin of the best over the second (0…1). The
// glyph is cut with a border of its background: the box is the ink's extent,
// as the prober measured it.
func classifyByMask(g *glyph) (r rune, conf float64, second rune) {
	maskOnce.Do(buildMaskRefs)
	if maskErr != nil || g == nil || len(g.bmp) == 0 {
		return 0, 0, 0
	}
	// The glyph is cut again to its ink: the segmentation of a line of one
	// small glyph may clip a row or a column; the box is the ink's extent
	// within the box grown by two pixels on every side.
	bmp, w, h := recutInk(g)
	if w == 0 || h == 0 {
		return 0, 0, 0
	}
	if h > 36 || w > 60 {
		return 0, 0, 0
	}
	g.bw, g.bh, g.bmp = w, h, bmp
	f := glyphFeaturesOf(bmp, w, h)
	type hit struct {
		r  rune
		d  float64
		px int
	}
	var hits []hit
	for _, ref := range maskRefs {
		if ref.f.h == 0 {
			continue
		}
		// The reference must be near the glyph's size: a 7 px "8" and a
		// 16 px "8" have the same masks but a 3 px glyph is not a digit.
		if h < 4 || h > 36 || ref.f.h < h-2 || ref.f.h > h+2 {
			continue
		}
		hits = append(hits, hit{ref.r, maskDistance(f, ref.f), ref.px})
	}
	if len(hits) == 0 {
		return 0, 0, 0
	}
	sort.SliceStable(hits, func(i, j int) bool { return hits[i].d < hits[j].d })
	best := hits[0]
	var sec hit
	for _, h := range hits[1:] {
		if h.r != best.r {
			sec = h
			break
		}
	}
	if sec.r == 0 {
		return best.r, 1, 0
	}
	margin := (sec.d - best.d) / max(0.02, best.d+0.02)
	return best.r, round(clamp(margin/(1+margin), 0, 1), 3), sec.r
}

// DigitMasks returns the approximate mask numbers of a digit or operator as
// the concept space holds them (the UI font's rendering at 10 px, else the
// engine's font): what a visual concept's entropy numbers are.
func DigitMasks(r rune) []GlyphMask {
	maskOnce.Do(buildMaskRefs)
	var best *maskRef
	for i := range maskRefs {
		ref := &maskRefs[i]
		if ref.r != r || ref.px != 10 {
			continue
		}
		if best == nil || (strings.HasPrefix(ref.font, "dejavusans") && !strings.HasPrefix(best.font, "dejavusans")) {
			best = ref
		}
	}
	if best == nil {
		return nil
	}
	return best.f.masks
}

// validateByMask reads a small glyph by its masks. Below about 13 px the
// forms (strokes, arcs, holes) do not tell a calculator's digits apart; the
// masks of the rendered digits and operators do. Where digits are expected
// (a number pad) the masks decide whenever they have a winner; elsewhere
// they decide only clearly, or when the forms read a letter uncertainly.
func (g *glyph) validateByMask(s glyphScores, digitsExpected bool) glyphScores {
	if g.bw == 0 {
		return s
	}
	r, conf, second := classifyByMask(g)
	if r == 0 {
		if debugDigits {
			bmp, w, h := recutInk(g)
			logf("mask: no reading for glyph %v bw %d bh %d recut %dx%d bmp %d", g.Rect, g.bw, g.bh, w, h, len(bmp))
		}
		return s
	}
	formReadsSymbol := strings.ContainsRune(digitAlphabet, s.best)
	_ = second
	decide := false
	switch {
	case digitsExpected && g.bw <= g.bh*3/2+2: // a key-shaped glyph (× and = are wider than tall; a word is much wider)
		decide = true // a key shows a digit or an operator: there is nothing else it could be (a word-shaped box is a word: "sqrt")
	case conf >= 0.35 && (!formReadsSymbol || s.conf < 0.5):
		decide = true
	case conf >= 0.25 && formReadsSymbol && r != s.best:
		decide = true // for signs and digits at this size the masks read better than the forms
	case conf >= 0.15 && !formReadsSymbol && s.conf < 0.35:
		decide = true
	}
	if !decide || r == s.best && formReadsSymbol {
		if decide && formReadsSymbol {
			s.byMask = true
			s.validated = true
		}
		return s
	}
	if r != s.best {
		s.corrected = true
	}
	s.best = r
	s.conf = round(clamp(0.45+conf*0.55, 0, 1), 3)
	if digitsExpected {
		s.conf = round(clamp(0.55+conf*0.45, 0, 1), 3) // where digits are expected the glyph is one of them; the masks pick which
	}
	s.validated, s.byMask = true, true
	// The per-rune scores are what names are matched by (a digit's score was
	// never in the map when the forms scored letters only): the mask's
	// reading is the glyph's score for that rune, and the others drop.
	if s.s == nil {
		s.s = map[rune]float64{}
	}
	for k := range s.s {
		if k != r && s.s[k] > s.conf*0.6 {
			s.s[k] = s.conf * 0.3
		}
	}
	if s.s[r] < s.conf {
		s.s[r] = s.conf
	}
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
}

// DebugReadDigits reads a line's glyphs with both readers (forms and masks).
func DebugReadDigits(obs *Observation, line Rect) []DebugGlyph {
	px := &Pixels{obs: obs, prober: "debug", digits: true}
	bg := lineBackground(px, line)
	m := measureLine(px, line, bg)
	maskOnce.Do(buildMaskRefs)
	var out []DebugGlyph
	for _, b := range segmentGlyphs(px, line, m, bg) {
		g := glyph{Rect: b, m: m}
		g.classify(px, bg)
		fs := g.score()
		r, conf, second := classifyByMask(&g)
		font := ""
		for _, ref := range maskRefs {
			if ref.r == r && ref.f.h == g.bh {
				font = ref.font
				break
			}
		}
		out = append(out, DebugGlyph{Rect: b, W: g.bw, H: g.bh, Form: fs.best, FormConf: fs.conf, Mask: r, MaskConf: conf, MaskNext: second, MaskRefs: len(maskRefs), Font: font})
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
			tone = max(tone, dist(g.px.At(x, y), g.bg))
		}
	}
	// Ink well past the anti-aliased edge; a grey unfocused label (a low
	// tone) spreads its darkness over more pixels, so its edge is nearer.
	thr := max(40, tone*62/100)
	if tone < 170 {
		thr = max(35, tone*48/100)
	}
	ink := func(x, y int) bool { return inkAt(g.px, x, y, g.bg, thr) }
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

// ReadDigitsIn reads the digits written in a rect (a calculator's display):
// ink columns against the rect's own background, cut into glyphs by the
// gaps between them, each read by its masks against the rendered references
// of every size — the same reading the buttons get, for glyphs of any size.
func ReadDigitsIn(obs *Observation, r Rect) string {
	maskOnce.Do(buildMaskRefs)
	if maskErr != nil || obs == nil {
		return ""
	}
	r = r.Clamp(obs.W, obs.H)
	if r.W() < 8 || r.H() < 8 {
		return ""
	}
	px := &Pixels{obs: obs, prober: "verify"}
	bg := px.RectEstimate(r, 24, 24).Color
	tone := 0
	for y := r.Y0; y < r.Y1; y += 2 {
		for x := r.X0; x < r.X1; x += 2 {
			tone = max(tone, dist(px.At(x, y), bg))
		}
	}
	if tone < 60 {
		return ""
	}
	thr := max(40, tone*62/100)
	ink := func(x, y int) bool { return inkAt(px, x, y, bg, thr) }
	// The band of rows carrying ink: the tallest run of ink rows (a menu
	// bar's small text above the display is another, shorter run), then the
	// columns within it.
	// The box's own border (a frame line at its edges) is not ink: the rows
	// and columns are read a few pixels inside the rect.
	inner := Rect{X0: r.X0 + 6, Y0: r.Y0 + 3, X1: r.X1 - 6, Y1: r.Y1 - 3}
	if inner.W() < 8 || inner.H() < 6 {
		return ""
	}
	type band struct{ y0, y1 int }
	var bands []band
	run := band{-1, -1}
	for y := inner.Y0; y <= inner.Y1; y++ {
		n := 0
		if y < inner.Y1 {
			for x := inner.X0; x < inner.X1; x++ {
				if ink(x, y) {
					n++
				}
			}
		}
		if n >= 2 {
			if run.y0 < 0 {
				run.y0 = y
			}
			run.y1 = y + 1
		} else if run.y0 >= 0 {
			bands = append(bands, run)
			run = band{-1, -1}
		}
	}
	y0, y1 := -1, -1
	for _, b := range bands {
		if b.y1-b.y0 >= 6 && b.y1-b.y0 <= 40 && b.y1-b.y0 > y1-y0 {
			y0, y1 = b.y0, b.y1
		}
	}
	if y0 < 0 {
		return ""
	}
	var cols []int
	for x := inner.X0; x < inner.X1; x++ {
		for y := y0; y < y1; y++ {
			if ink(x, y) {
				cols = append(cols, x)
				break
			}
		}
	}
	if len(cols) == 0 {
		return ""
	}
	// Glyphs: runs of columns with gaps of at most a glyph's quarter.
	var out []rune
	start, prev := cols[0], cols[0]
	gapMax := max(2, (y1-y0)/8) // digits stand a couple of pixels apart; a quarter of the height would merge them
	flush := func(a, b int) {
		w := b - a + 1
		h := y1 - y0
		if w < 2 || w > h*2 {
			return
		}
		bmp := make([]bool, w*h)
		for y := 0; y < h; y++ {
			for x := 0; x < w; x++ {
				bmp[y*w+x] = ink(a+x, y0+y)
			}
		}
		g := &glyph{Rect: Rect{X0: a, Y0: y0, X1: b + 1, Y1: y1}, px: px, bg: bg, bmp: bmp, bw: w, bh: h}
		if r, conf, _ := classifyByMask(g); r != 0 && conf >= 0 {
			out = append(out, r)
		}
	}
	for _, x := range cols[1:] {
		if x-prev > gapMax {
			flush(start, prev)
			start = x
		}
		prev = x
	}
	flush(start, prev)
	return string(out)
}
