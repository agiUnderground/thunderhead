package conceptspace

import (
	"fmt"
	"image"
	"image/color"
	"image/draw"
	"math"
	"os"
	"sort"
	"strconv"
	"strings"
	"sync"

	"golang.org/x/image/font"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"

	"thunderhead/internal/config"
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

// digitAlphabet is what the mask classifier may read where digits are
// expected: digits and the operators a calculator shows.
const digitAlphabet = "0123456789+-*/=.(),%×÷−"

// letterAlphabet is what a label is read with: the letters (both cases), the
// digits and the punctuation and math marks a desktop message or a key shows.
const letterAlphabet = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789.,:;!?'\"-_/()[]&%#@+*=<>|~$"

var (
	maskOnce   sync.Once
	maskRefs   []maskRef // the digit/operator alphabet (a calculator's pad)
	letterRefs []maskRef // the letter alphabet (labels, messages)
	maskErr    error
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
			for _, r := range letterAlphabet {
				if strings.ContainsRune(digitAlphabet, r) {
					continue // already in the digit alphabet
				}
				if feat, ok := renderMaskGlyph(face, r, px); ok {
					letterRefs = append(letterRefs, maskRef{r: r, font: f.name, px: px, f: feat})
				}
			}
			face.Close()
		}
	}
	if len(maskRefs) == 0 {
		maskErr = os.ErrNotExist
	}
	// The letter alphabet also reads the digits and operators.
	letterRefs = append(letterRefs, maskRefs...)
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
			if int(c.R)+int(c.G)+int(c.B) < 450 {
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
	return classifyByMaskIn(g, false)
}

// classifyByMaskIn reads the glyph by its masks; where digits and signs are
// expected (a calculator's pad) a sign is also read by its strokes.
func classifyByMaskIn(g *glyph, signsExpected bool) (r rune, conf float64, second rune) {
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
	if h > 48 || w > 80 {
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
		if h < 4 || h > 48 || ref.f.h < h-2 || ref.f.h > h+2 {
			continue
		}
		hits = append(hits, hit{ref.r, maskDistance(f, ref.f), ref.px})
	}
	if len(hits) == 0 {
		// Nothing the masks can say (a − three pixels long, a dot): the
		// strokes may.
		if sr, sc := readSignByShape(bmp, w, h); sr != 0 && signsExpected {
			return sr, sc, 0
		}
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
	conf = round(clamp(margin/(1+margin), 0, 1), 3)
	// A sign is read by its strokes too (the concept space's description of
	// it): a few pixels tall, × and + are one blob apart for the masks, and
	// a − or a . has no mask reading at all. The strokes' reading stands
	// when the masks are unsure or read a sign; a digit the masks read
	// with confidence is never turned into a sign by it.
	if sr, sc := readSignByShape(bmp, w, h); sr != 0 && signsExpected {
		digit := strings.ContainsRune("0123456789", best.r)
		if sr == best.r {
			conf = max(conf, sc)
		} else if !digit || conf < 0.15 {
			best.r, conf = sr, sc
		}
	}
	return best.r, conf, sec.r
}

// glyphMaskBitmap is a glyph's ink cut at half its tone (the references are
// rendered black on white and cut the same way), in the glyph's own box.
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
	// The reference glyphs are cut at 450 of 765 (black ink on white paper:
	// about 40% of the tone), so the glyph is cut the same way. A stricter
	// cut drops the thin strokes of a small font and leaves an empty bitmap
	// (a bare "|" reference with no ink at all matched anything).
	thr := max(35, tone*40/100)
	bmp := make([]bool, W*H)
	for y := 0; y < H; y++ {
		for x := 0; x < W; x++ {
			if g.li != nil || g.px != nil {
				bmp[y*W+x] = g.ink(box.X0+x, box.Y0+y, thr)
			} else {
				bmp[y*W+x] = g.bmp[y*W+x] // already a bitmap: keep it as it is
			}
		}
	}
	return bmp, W, H
}

// classifyByLetters reads a glyph as the letter, digit or punctuation whose
// rendered masks lie closest. Besides the winner and the margin over the
// second rune, it returns a score for every rune that was near: the shape of
// the glyph is the shape of its best candidate, and letters alike at a small
// size (l/I/1, o/c/e, rn/m) keep a share that the words of the line settle.
func classifyByLetters(g *glyph) (r rune, conf float64, second rune, dist float64, scores map[rune]float64) {
	maskOnce.Do(buildMaskRefs)
	if maskErr != nil || g == nil || len(g.bmp) == 0 {
		return 0, 0, 0, 0, nil
	}
	// A label's letters stand a pixel apart: the glyph's own box is its
	// ink (recutInk would grow into the neighbour). The ink is cut at half
	// the glyph's tone — how the rendered references are cut.
	box := g.Rect
	if g.raw.W() > 0 && g.raw.H() > 0 {
		box = g.raw
	}
	bmp, w, h := glyphMaskBitmap(g, box)
	if w == 0 || h == 0 || h > 48 || w > 80 {
		return 0, 0, 0, 0, nil
	}
	f := glyphFeaturesOf(bmp, w, h)
	type hit struct {
		r  rune
		d  float64
		px int
	}
	var hits []hit
	for _, ref := range letterRefs {
		if ref.f.h == 0 {
			continue
		}
		if h < 4 || h > 48 || ref.f.h < h-2 || ref.f.h > h+2 {
			continue
		}
		hits = append(hits, hit{ref.r, maskDistance(f, ref.f), ref.px})
	}
	if len(hits) == 0 {
		return 0, 0, 0, 0, nil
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
	// The nearest distance of every rune: the winner is the reading, the
	// others are scored by how much farther they lie.
	bestByRune := map[rune]float64{}
	for _, h := range hits {
		if d, ok := bestByRune[h.r]; !ok || h.d < d {
			bestByRune[h.r] = h.d
		}
	}
	scores = make(map[rune]float64, len(bestByRune))
	// A rune's score is how far its own nearest reference lies from the
	// winner's, on a fixed scale: the margin to the second letter alone is
	// tiny when two shapes are alike (o / Q / 0), and scoring by that margin
	// left every other candidate at zero — then a word could not settle them.
	for k, d := range bestByRune {
		if k == best.r {
			scores[k] = 1
			continue
		}
		scores[k] = round(clamp(1-(d-best.d)/0.25, 0, 0.9), 3)
	}
	if sec.r == 0 {
		return best.r, 1, 0, best.d, scores
	}
	margin := (sec.d - best.d) / max(0.02, best.d+0.02)
	conf = round(clamp(margin/(1+margin), 0, 1), 3)
	return best.r, conf, sec.r, best.d, scores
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
	if !digitsExpected {
		// A label is read by the masks of the whole alphabet: the geometric
		// forms were made for large type and misread the strokes of a 10 px
		// letter (a whole word of l's, an e read as c). The mask reading
		// replaces the forms when it has a margin, or when it agrees.
		lr, lc, _, dist, ls := classifyByLetters(g)
		if lr == 0 {
			return s
		}
		// The masks are the letter's shape: the nearest reference is the
		// reading. Its distance says how well the glyph fits it, its margin
		// over the next letter how much the reading is to be trusted — the
		// per-rune scores below keep the near ones for the words to settle.
		if lr != s.best {
			s.corrected = true
		}
		s.best = lr
		s.conf = round(clamp(0.55+0.45*(1-min(1, dist/0.5))+0.1*lc, 0, 1), 3)
		s.validated, s.byMask = true, true
		if s.s == nil {
			s.s = map[rune]float64{}
		}
		for k := range s.s {
			if k != lr && s.s[k] > s.conf*0.6 {
				s.s[k] = round(s.conf*0.3, 3)
			}
		}
		for k, v := range ls {
			if s.s[k] < v {
				s.s[k] = v
			}
		}
		if s.s[lr] < s.conf {
			s.s[lr] = s.conf
		}
		return s
	}
	r, conf, second := classifyByMaskIn(g, true)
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
	case g.bw <= g.bh*3/2+2: // a key-shaped glyph (× and = are wider than tall; a word is much wider)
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
	s.conf = round(clamp(0.55+conf*0.45, 0, 1), 3) // where digits are expected the glyph is one of them; the masks pick which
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
	for r, sh := range glyphShapes {
		if sh.Dot {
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
			s -= 0.2 * float64(abs64(diag-sh.Diag))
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
