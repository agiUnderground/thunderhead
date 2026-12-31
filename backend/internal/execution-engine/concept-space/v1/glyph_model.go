package conceptspace

import (
	"fmt"
	"image"
	"image/color"
	"image/draw"
	"io/fs"
	"math"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"unsafe"

	"golang.org/x/image/font"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"

	"thunderhead/internal/config"
)

// ---- Glyph shape model ---------------------------------------------------------------
//
// A glyph is represented as a small probability map: how much ink (0..1 after
// anti-aliasing) falls in each cell of a 12×16 grid over its tight bounding
// box. The map is the glyph's distribution of ink; the references are the
// same distributions rendered with the fonts installed on the machine. A
// reading is the rune whose rendered distribution lies closest, weighted by
// the line's x-height and cap-height so a 14 px capital does not match a
// 20 px lowercase glyph.

// digitAlphabet is what the digit/operator classifier may read where digits
// are expected: digits and the operators a calculator shows.
const digitAlphabet = "0123456789+-*/=.(),%×÷−"

// letterAlphabet is what a label is read with: the letters (both cases), the
// digits and the punctuation and math marks a desktop message or a key shows.
const letterAlphabet = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789.,:;!?'\"-_/()[]&%#@+*=<>|~$"

const (
	glyphGridW = 12
	glyphGridH = 16
	glyphGridN = glyphGridW * glyphGridH
)

// glyphFeatures is a glyph as the shape model sees it (also the raw entropy
// arguments: the grid cells are its ink distribution).
type glyphFeatures struct {
	w, h   int
	ink    float64 // mean ink probability inside the tight box
	aspect float64 // width / height
	dense  [glyphGridN]uint8
	valid  bool
	masks  []GlyphMask // only for the digit-mask catalogue (DigitMasks)
}

// maskRef is one rendered reference glyph with its features and the font
// metrics of the size it was rendered at.
type maskRef struct {
	r        rune
	font     string
	fontID   int16 // index into refFonts: the match loop compares ids, not strings
	px       int
	xh, capH int
	f        glyphFeatures
}

var (
	maskOnce      sync.Once
	maskRefs      []maskRef // digits and operators (a calculator's pad/display)
	letterRefs    []maskRef // letters, digits and punctuation (labels/messages)
	keyRefs       []maskRef // every label glyph plus the calculator's extra signs
	maskRefsByH   [][]int32 // indices into maskRefs, bucketed by glyph height
	letterRefsByH [][]int32 // indices into letterRefs, bucketed by glyph height
	keyRefsByH    [][]int32 // indices into keyRefs, bucketed by glyph height
	maskErr       error

	digitMasksOnce sync.Once
	digitMasks     map[rune][]GlyphMask

	refFonts      []refFont
	parsedFonts   map[string]*opentype.Font
	phaseMu       sync.Mutex
	phaseCache    = map[phaseKey]*[4]glyphFeatures{}
	refFontByName = map[string][]byte{}
)

type phaseKey struct {
	font string
	px   int
	r    rune
}

// maskSizes are the square-grid sizes of the small glyph entropy masks
// exposed through GlyphMask/DigitMasks.
var maskSizes = []int{3, 4, 5, 6}

// uiFontPaths are common desktop fonts, used in addition to the installed
// font directories. Fonts are only shape references (pixels), never an OCR
// engine.
var uiFontPaths = []string{
	"/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
	"/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
	"/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
	"/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf",
	"/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
	"/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
	"/usr/share/fonts/truetype/liberation/LiberationSansNarrow-Regular.ttf",
	"/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
	"/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
	"/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf",
	"/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
	"/usr/share/fonts/truetype/ubuntu/Ubuntu-B.ttf",
	"/usr/share/fonts/truetype/ubuntu/UbuntuMono-R.ttf",
	"/usr/share/fonts/truetype/freefont/FreeSans.ttf",
	"/usr/share/fonts/truetype/freefont/FreeSansBold.ttf",
}

// maskRefSizes are the reference render sizes. The normalized 12×16 map
// tolerates a size step of one or two pixels; rendering every common size
// keeps hinting differences small.
var maskRefSizes = []int{8, 10, 12, 14, 16, 18, 20, 24, 28, 32, 40, 48}

// glyphFeaturesOf measures a binary bitmap (kept for tests/debug helpers).
func glyphFeaturesOf(bmp []bool, w, h int) glyphFeatures {
	if w <= 0 || h <= 0 || len(bmp) < w*h {
		return glyphFeatures{}
	}
	cov := make([]float64, w*h)
	for i := range cov {
		if bmp[i] {
			cov[i] = 1
		}
	}
	return featuresFromCoverage(cov, w, h)
}

// featuresFromCoverage builds the normalized ink probability map from a
// coverage image (0..1), tight to its non-zero extent.
func featuresFromCoverage(cov []float64, w, h int) glyphFeatures {
	if w <= 0 || h <= 0 || len(cov) < w*h {
		return glyphFeatures{}
	}
	ink := 0.0
	for i := 0; i < w*h; i++ {
		ink += cov[i]
	}
	f := glyphFeatures{w: w, h: h, aspect: float64(w) / float64(h), ink: ink / float64(w*h), valid: true}
	// Bilinear resample to the canonical grid at cell centres.
	var buf [glyphGridN]float64
	at := func(x, y int) float64 {
		if x < 0 || y < 0 || x >= w || y >= h {
			return 0
		}
		return cov[y*w+x]
	}
	var xs [glyphGridW]int
	var xts [glyphGridW]float64
	for i := 0; i < glyphGridW; i++ {
		fx := (float64(i)+0.5)*float64(w)/float64(glyphGridW) - 0.5
		x0 := int(math.Floor(fx))
		xs[i] = x0
		xts[i] = fx - float64(x0)
	}
	for j := 0; j < glyphGridH; j++ {
		fy := (float64(j)+0.5)*float64(h)/float64(glyphGridH) - 0.5
		y0 := int(math.Floor(fy))
		ty := fy - float64(y0)
		for i := 0; i < glyphGridW; i++ {
			x0 := xs[i]
			tx := xts[i]
			v := (1-ty)*((1-tx)*at(x0, y0)+tx*at(x0+1, y0)) + ty*((1-tx)*at(x0, y0+1)+tx*at(x0+1, y0+1))
			if v < 0 {
				v = 0
			} else if v > 1 {
				v = 1
			}
			buf[j*glyphGridW+i] = v
		}
	}
	// A light 3×3 blur absorbs hinting and sub-pixel shift noise.
	var blur [glyphGridN]float64
	const gw = glyphGridW
	for j := 0; j < glyphGridH; j++ {
		for i := 0; i < glyphGridW; i++ {
			if i > 0 && i < gw-1 && j > 0 && j < glyphGridH-1 {
				// Interior cell: the eight neighbours all exist (the sum is
				// accumulated in the same order as the loop below).
				b := j*gw + i
				s := 0.5*buf[b-gw-1] + 0.5*buf[b-gw] + 0.5*buf[b-gw+1] +
					0.5*buf[b-1] + buf[b] + 0.5*buf[b+1] +
					0.5*buf[b+gw-1] + 0.5*buf[b+gw] + 0.5*buf[b+gw+1]
				blur[b] = s / 5
				continue
			}
			s, wt := 0.0, 0.0
			for dy := -1; dy <= 1; dy++ {
				for dx := -1; dx <= 1; dx++ {
					x, y := i+dx, j+dy
					if x < 0 || y < 0 || x >= gw || y >= glyphGridH {
						continue
					}
					wgt := 1.0
					if dx != 0 || dy != 0 {
						wgt = 0.5
					}
					s += wgt * buf[y*gw+x]
					wt += wgt
				}
			}
			blur[j*gw+i] = s / wt
		}
	}
	for i := 0; i < glyphGridN; i++ {
		v := int(math.Round(clamp(blur[i], 0, 1) * 255))
		f.dense[i] = uint8(v)
	}
	return f
}

// coverageFromTones trims a tone map (distance from the background) to the
// glyph's ink extent, returning its normalized ink probability (anti-aliasing
// is a probability) and the tight box.
func coverageFromTones(x0, y0, w, h int, tone func(x, y int) int) ([]float64, int, int, int, int, bool) {
	return coverageFromMaskedTones(x0, y0, w, h, nil, tone)
}

// coverageFromMaskedTones is coverageFromTones with an optional ownership
// mask (aligned to the w×h rectangle): pixels belonging to a neighbouring
// glyph are ignored, so overlapping kerned letters do not pollute the shape.
func coverageFromMaskedTones(x0, y0, w, h int, mask []bool, tone func(x, y int) int) ([]float64, int, int, int, int, bool) {
	if w <= 0 || h <= 0 {
		return nil, 0, 0, 0, 0, false
	}
	vals := make([]int, w*h)
	maxTone := 0
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			i := y*w + x
			if mask != nil && (i >= len(mask) || !mask[i]) {
				continue
			}
			d := tone(x0+x, y0+y)
			vals[i] = d
			maxTone = max(maxTone, d)
		}
	}
	cov, sw, sh, bx0, by0, ok := coverageFromVals(vals, w, h, maxTone)
	if !ok {
		return nil, 0, 0, 0, 0, false
	}
	return cov, sw, sh, x0 + bx0, y0 + by0, true
}

// coverageFromVals finishes a glyph's coverage from an already-measured w×h
// tone map (the distance of each pixel from the background): it trims the
// map to the glyph's ink extent and returns the normalized ink probability
// (anti-aliasing is a probability) and the tight box inside the map.
func coverageFromVals(vals []int, w, h, maxTone int) ([]float64, int, int, int, int, bool) {
	if maxTone < 22 {
		return nil, 0, 0, 0, 0, false
	}
	// The tight box is the glyph's ink mass: a column (or row) belongs to it
	// when it carries a real share of the glyph's ink. A per-pixel cut is
	// brittle — an anti-aliased edge column carries 10-15% of the tone, so
	// the same stem renders 3 columns wide at one sub-pixel phase and 4 at
	// another, and its aspect ratio changes with it.
	thr := max(4, maxTone*8/100)
	colSum := make([]float64, w)
	rowSum := make([]float64, h)
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			if v := vals[y*w+x]; v > thr {
				d := float64(v - thr)
				colSum[x] += d
				rowSum[y] += d
			}
		}
	}
	maxCol, maxRow := 0.0, 0.0
	for _, v := range colSum {
		maxCol = math.Max(maxCol, v)
	}
	for _, v := range rowSum {
		maxRow = math.Max(maxRow, v)
	}
	if maxCol <= 0 || maxRow <= 0 {
		return nil, 0, 0, 0, 0, false
	}
	bx0, by0, bx1, by1 := w, h, 0, 0
	for x := 0; x < w; x++ {
		if colSum[x] >= 0.05*maxCol {
			bx0, bx1 = min(bx0, x), max(bx1, x+1)
		}
	}
	for y := 0; y < h; y++ {
		if rowSum[y] >= 0.05*maxRow {
			by0, by1 = min(by0, y), max(by1, y+1)
		}
	}
	if bx1 <= bx0 || by1 <= by0 {
		return nil, 0, 0, 0, 0, false
	}
	sw, sh := bx1-bx0, by1-by0
	cov := make([]float64, sw*sh)
	den := math.Max(1, float64(maxTone-thr))
	for y := 0; y < sh; y++ {
		for x := 0; x < sw; x++ {
			v := (float64(vals[(by0+y)*w+(bx0+x)]) - float64(thr)) / den
			cov[y*sw+x] = clamp(v, 0, 1)
		}
	}
	return cov, sw, sh, bx0, by0, true
}

// toneMap returns the tone (distance from the line background) at (x, y)
// for a glyph read from a line, a standalone pixel crop, or a bitmap.
func (g *glyph) toneMap() func(x, y int) int {
	if g.li != nil {
		return func(x, y int) int { return g.li.at(x, y) }
	}
	if g.px != nil {
		return func(x, y int) int { return dist(g.px.At(x, y), g.bg) }
	}
	return nil
}

// softGlyphFeatures extracts a glyph's ink probability map, tight to its
// half-tone core. It returns the feature and its tight box.
func softGlyphFeatures(g *glyph) (glyphFeatures, Rect, bool) {
	if g == nil {
		return glyphFeatures{}, Rect{}, false
	}
	box := g.raw
	if box.W() <= 0 || box.H() <= 0 {
		box = g.Rect
	}
	if box.W() <= 0 || box.H() <= 0 {
		return glyphFeatures{}, Rect{}, false
	}
	tone := g.toneMap()
	if tone == nil {
		return glyphFeatures{}, Rect{}, false
	}
	var mask []bool
	if g.mask != nil && len(g.mask) == box.W()*box.H() {
		mask = g.mask
	}
	cov, w, h, x0, y0, ok := coverageFromMaskedTones(box.X0, box.Y0, box.W(), box.H(), mask, tone)
	if !ok || w == 0 || h == 0 || w > 80 || h > 64 {
		return glyphFeatures{}, Rect{}, false
	}
	f := featuresFromCoverage(cov, w, h)
	if !f.valid {
		return glyphFeatures{}, Rect{}, false
	}
	return f, Rect{X0: x0, Y0: y0, X1: x0 + w, Y1: y0 + h}, true
}

// imageCoverage extracts a glyph's ink probabilities from a rendered RGBA
// image (white paper, black ink).
func imageCoverage(img image.Image, bg rgb) (glyphFeatures, bool) {
	var cov []float64
	var sw, sh int
	var ok bool
	if im, isRGBA := img.(*image.RGBA); isRGBA {
		cov, sw, sh, _, _, ok = coverageFromRGBA(im, bg)
	} else {
		b := img.Bounds()
		w, h := b.Dx(), b.Dy()
		tone := func(x, y int) int {
			r, g, bb, _ := img.At(x+b.Min.X, y+b.Min.Y).RGBA()
			return dist(rgb{uint8(r >> 8), uint8(g >> 8), uint8(bb >> 8)}, bg)
		}
		cov, sw, sh, _, _, ok = coverageFromTones(0, 0, w, h, tone)
	}
	if !ok || sw == 0 || sh == 0 {
		return glyphFeatures{}, false
	}
	f := featuresFromCoverage(cov, sw, sh)
	return f, f.valid
}

// coverageFromRGBA is imageCoverage's fast path for an *image.RGBA: it reads
// the pixel buffer directly (no per-pixel interface call), finds the ink
// bounding box in one pass over the paper, and only then builds the tone map
// for the area that actually carries ink.
func coverageFromRGBA(im *image.RGBA, bg rgb) ([]float64, int, int, int, int, bool) {
	b := im.Bounds()
	w, h := b.Dx(), b.Dy()
	if w <= 0 || h <= 0 {
		return nil, 0, 0, 0, 0, false
	}
	bgR, bgG, bgB := int(bg.R), int(bg.G), int(bg.B)
	offX := (b.Min.X - im.Rect.Min.X) * 4
	offY := (b.Min.Y - im.Rect.Min.Y) * im.Stride
	ix0, iy0, ix1, iy1 := w, h, 0, 0
	maxTone := 0
	white := bgR == 255 && bgG == 255 && bgB == 255
	pix := im.Pix
	if white {
		// Black on white paper (the reference renders): a background pixel
		// is one test, and the tone is 255 - min(r,g,b) (the same max channel
		// distance as below, without the three absences).
		for y := 0; y < h; y++ {
			base := offY + y*im.Stride + offX
			inkRow := false
			for x := 0; x < w; x++ {
				i := base + x*4
				r, g, bb := pix[i], pix[i+1], pix[i+2]
				if r&g&bb == 0xff {
					continue
				}
				inkRow = true
				d := 255 - min(int(r), min(int(g), int(bb)))
				if x < ix0 {
					ix0 = x
				}
				if x+1 > ix1 {
					ix1 = x + 1
				}
				if d > maxTone {
					maxTone = d
				}
			}
			if inkRow {
				if y < iy0 {
					iy0 = y
				}
				iy1 = y + 1
			}
		}
	} else {
		for y := 0; y < h; y++ {
			base := offY + y*im.Stride + offX
			inkRow := false
			for x := 0; x < w; x++ {
				i := base + x*4
				d1 := int(pix[i]) - bgR
				if d1 < 0 {
					d1 = -d1
				}
				d2 := int(pix[i+1]) - bgG
				if d2 < 0 {
					d2 = -d2
				}
				d3 := int(pix[i+2]) - bgB
				if d3 < 0 {
					d3 = -d3
				}
				d := max(d1, max(d2, d3))
				if d > 0 {
					inkRow = true
					if x < ix0 {
						ix0 = x
					}
					if x+1 > ix1 {
						ix1 = x + 1
					}
					if d > maxTone {
						maxTone = d
					}
				}
			}
			if inkRow {
				if y < iy0 {
					iy0 = y
				}
				iy1 = y + 1
			}
		}
	}
	if maxTone < 22 || ix1 <= ix0 || iy1 <= iy0 {
		return nil, 0, 0, 0, 0, false
	}
	bw, bh := ix1-ix0, iy1-iy0
	vals := make([]int, bw*bh)
	if white {
		for y := 0; y < bh; y++ {
			base := offY + (iy0+y)*im.Stride + offX + ix0*4
			valsRow := vals[y*bw : (y+1)*bw]
			for x := 0; x < bw; x++ {
				i := base + x*4
				valsRow[x] = 255 - min(int(pix[i]), min(int(pix[i+1]), int(pix[i+2])))
			}
		}
	} else {
		for y := 0; y < bh; y++ {
			base := offY + (iy0+y)*im.Stride + offX + ix0*4
			valsRow := vals[y*bw : (y+1)*bw]
			for x := 0; x < bw; x++ {
				i := base + x*4
				d1 := int(pix[i]) - bgR
				if d1 < 0 {
					d1 = -d1
				}
				d2 := int(pix[i+1]) - bgG
				if d2 < 0 {
					d2 = -d2
				}
				d3 := int(pix[i+2]) - bgB
				if d3 < 0 {
					d3 = -d3
				}
				valsRow[x] = max(d1, max(d2, d3))
			}
		}
	}
	cov, sw, sh, bx0, by0, ok := coverageFromVals(vals, bw, bh, maxTone)
	if !ok {
		return nil, 0, 0, 0, 0, false
	}
	return cov, sw, sh, ix0 + bx0, iy0 + by0, true
}

var (
	glyphWhite = image.NewUniform(color.White)
	glyphBlack = image.NewUniform(color.Black)
)

// maskCanvasSize is the drawing canvas for a reference glyph at px: the same
// dot position as a full square canvas, cropped to the area a glyph can ink
// (blank paper costs a scan for every glyph rendered).
func maskCanvasSize(asc, px int) (int, int) {
	// The dot sits at (px/2+4, asc+px); the widest rune of the reference
	// alphabet reaches a little over 1.1× its size to the right and its
	// descender about px/8 below the baseline, so the canvas only needs a
	// small margin around that ink: every pixel of blank paper costs a scan
	// in the coverage measurement, and the bank renders every glyph.
	return px/2 + 4 + px*11/10 + 4, asc + px + px/8 + 6
}

// clearWhite resets a canvas to white paper.
func clearWhite(im *image.RGBA) {
	if len(im.Pix) < 4 {
		return
	}
	words := unsafe.Slice((*uint32)(unsafe.Pointer(&im.Pix[0])), len(im.Pix)/4)
	for i := range words {
		words[i] = 0xffffffff
	}
}

// renderMaskGlyphCanvas draws one rune black on white into a reusable canvas
// and measures its ink probability map. phase is the sub-pixel x offset in
// 1/64 px units (0 for the reference render).
func renderMaskGlyphCanvas(canvas *image.RGBA, face font.Face, r rune, px, phase int) (glyphFeatures, bool) {
	clearWhite(canvas)
	d := &font.Drawer{Dst: canvas, Face: face, Src: glyphBlack}
	asc := face.Metrics().Ascent.Ceil()
	if phase == 0 {
		d.Dot = fixed.P(px/2+4, asc+px)
	} else {
		d.Dot = fixed.Point26_6{
			X: fixed.Int26_6((px/2+4)<<6) + fixed.Int26_6(phase),
			Y: fixed.Int26_6((asc + px) << 6),
		}
	}
	d.DrawString(string(r))
	f, ok := imageCoverage(canvas, rgb{255, 255, 255})
	if !ok || f.w > 80 || f.h > 64 {
		return glyphFeatures{}, false
	}
	return f, true
}

// renderMaskGlyph renders one rune black on white and measures its ink
// probability map.
func renderMaskGlyph(face font.Face, r rune, px int) (glyphFeatures, bool) {
	w, h := maskCanvasSize(face.Metrics().Ascent.Ceil(), px)
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	return renderMaskGlyphCanvas(img, face, r, px, 0)
}

// renderMaskGlyphPhase renders a glyph at a sub-pixel x phase (0..63 in
// 1/64 px units). Text renderers position glyphs at fractional advances, so
// the same letter can have a slightly different anti-aliased bitmap from one
// word to the next; phase references cover that variation.
func renderMaskGlyphPhase(face font.Face, r rune, px, phase int) (glyphFeatures, bool) {
	w, h := maskCanvasSize(face.Metrics().Ascent.Ceil(), px)
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	return renderMaskGlyphCanvas(img, face, r, px, phase)
}

func renderGlyphHeight(face font.Face, r rune, px int) int {
	f, ok := renderMaskGlyph(face, r, px)
	if !ok {
		return 0
	}
	return f.h
}

// maskDistance is the squared distance between two glyph ink distributions:
// the 12×16 probability maps, plus aspect and overall ink density. A smaller
// number is a closer shape; the probability of a reading is a softmax over
// these distances (see classifyProbabilities).
func maskDistance(a, b *glyphFeatures) float64 {
	if !a.valid || !b.valid {
		return 1e9
	}
	var sum int32
	for i := 0; i < glyphGridN; i += 8 {
		d0 := int32(a.dense[i]) - int32(b.dense[i])
		d1 := int32(a.dense[i+1]) - int32(b.dense[i+1])
		d2 := int32(a.dense[i+2]) - int32(b.dense[i+2])
		d3 := int32(a.dense[i+3]) - int32(b.dense[i+3])
		d4 := int32(a.dense[i+4]) - int32(b.dense[i+4])
		d5 := int32(a.dense[i+5]) - int32(b.dense[i+5])
		d6 := int32(a.dense[i+6]) - int32(b.dense[i+6])
		d7 := int32(a.dense[i+7]) - int32(b.dense[i+7])
		sum += d0*d0 + d1*d1 + d2*d2 + d3*d3 + d4*d4 + d5*d5 + d6*d6 + d7*d7
	}
	d := float64(sum) / float64(glyphGridN*255*255)
	da := a.aspect - b.aspect
	di := a.ink - b.ink
	return d + 0.8*da*da + 0.8*di*di
}

// refFont is a font file (the raw bytes are parsed once per worker).
type refFont struct {
	name string
	raw  []byte
}

// fontCandidates lists the fonts used as shape references: the engine's own
// font, common desktop fonts, and every non-italic TrueType/OpenType face
// installed on the machine. All are pixel references, not a recognition
// library.
func fontCandidates() []refFont {
	var out []refFont
	seenName := map[string]bool{}
	addRaw := func(name, path string, raw []byte) {
		name = strings.ToLower(name)
		if name == "" || seenName[name] {
			return
		}
		seenName[name] = true
		out = append(out, refFont{name: name, raw: raw})
	}
	if raw, err := config.Fonts.ReadFile("assets/fonts/JetBrainsMono-Regular.ttf"); err == nil {
		addRaw("jetbrains-mono", "embedded:jetbrains-mono", raw)
	}
	paths := map[string]bool{}
	for _, p := range uiFontPaths {
		paths[p] = true
	}
	dirs := []string{"/usr/share/fonts", "/usr/local/share/fonts"}
	if home, err := os.UserHomeDir(); err == nil {
		dirs = append(dirs, filepath.Join(home, ".local/share/fonts"), filepath.Join(home, ".fonts"))
	}
	skipFont := func(path string) bool {
		low := strings.ToLower(path)
		if strings.Contains(low, "italic") || strings.Contains(low, "oblique") {
			return true
		}
		base := strings.ToLower(strings.TrimSuffix(baseName(path), filepath.Ext(path)))
		// Italic variants are often abbreviated (Ubuntu-BI, C059-Ita, ...).
		for _, suffix := range []string{"-bi", "-li", "-mi", "-ri", "-it", "-ita", "-bdita"} {
			if strings.HasSuffix(base, suffix) {
				return true
			}
		}
		// Very light strokes lose the same shape as normal text at tiny sizes.
		if strings.Contains(base, "light") || strings.Contains(base, "thin") || base == "ubuntu-l" || base == "ubuntu-th" {
			return true
		}
		if strings.Contains(base, "d050000l") || strings.Contains(base, "standardsymbolsps") {
			return true
		}
		return false
	}
	for _, dir := range dirs {
		_ = filepath.WalkDir(dir, func(path string, d fs.DirEntry, err error) error {
			if err != nil || d == nil || d.IsDir() {
				return nil
			}
			ext := strings.ToLower(filepath.Ext(path))
			if ext != ".ttf" && ext != ".otf" {
				return nil
			}
			if skipFont(path) {
				return nil
			}
			paths[path] = true
			return nil
		})
	}
	all := make([]string, 0, len(paths))
	for p := range paths {
		all = append(all, p)
	}
	sort.Strings(all)
	// Priority: common UI sans/mono families first, then other sans/mono,
	// then serif/display faces. At most 32 faces keep the reference bank
	// fast while covering everything a Linux desktop normally draws text in.
	priority := func(name string) int {
		n := strings.ToLower(name)
		for _, fam := range []string{"dejavusans", "liberationsans", "noto", "ubuntu", "freesans", "nimbussans", "quicksand", "jetbrains", "hack", "droid"} {
			if strings.HasPrefix(n, fam) {
				return 0
			}
		}
		if strings.Contains(n, "sans") || strings.Contains(n, "mono") || strings.Contains(n, "gothic") {
			return 1
		}
		return 2
	}
	type cand struct {
		path string
		pri  int
		name string
	}
	var cands []cand
	for _, p := range all {
		base := strings.ToLower(strings.TrimSuffix(baseName(p), filepath.Ext(p)))
		cands = append(cands, cand{path: p, pri: priority(base), name: base})
	}
	sort.SliceStable(cands, func(i, j int) bool {
		if cands[i].pri != cands[j].pri {
			return cands[i].pri < cands[j].pri
		}
		return cands[i].path < cands[j].path
	})
	const maxRefFonts = 32
	n := 0
	for _, c := range cands {
		if n >= maxRefFonts {
			break
		}
		if seenName[c.name] {
			continue
		}
		raw, err := os.ReadFile(c.path)
		if err != nil {
			continue
		}
		addRaw(c.name, c.path, raw)
		n++
	}
	return out
}

// buildMaskRefs renders every reference glyph for the installed fonts. The
// work is split by font (each worker parses its own face) and combined in a
// deterministic order.
func buildMaskRefs() {
	fonts := fontCandidates()
	refFonts = fonts
	refFontByName = make(map[string][]byte, len(fonts))
	parsedFonts = make(map[string]*opentype.Font, len(fonts))
	for _, bf := range fonts {
		refFontByName[bf.name] = bf.raw
		if p, err := opentype.Parse(bf.raw); err == nil {
			parsedFonts[bf.name] = p
		}
	}
	type fontResult struct {
		maskRefs   []maskRef
		letterRefs []maskRef
	}
	results := make([]fontResult, len(fonts))
	sem := make(chan struct{}, max(1, min(8, len(fonts))))
	var wg sync.WaitGroup
	for fi := range fonts {
		fi := fi
		wg.Add(1)
		go func() {
			defer wg.Done()
			sem <- struct{}{}
			defer func() { <-sem }()
			bf := fonts[fi]
			parsed := parsedFonts[bf.name]
			if parsed == nil {
				return
			}
			// One pass per size: measure the font's x-height and cap-height,
			// then render every glyph at that same size.
			alphabet := unionAlphabet()
			for _, px := range maskRefSizes {
				face, err := opentype.NewFace(parsed, &opentype.FaceOptions{Size: float64(px), DPI: 72, Hinting: font.HintingNone})
				if err != nil {
					continue
				}
				cw, ch := maskCanvasSize(face.Metrics().Ascent.Ceil(), px)
				canvas := image.NewRGBA(image.Rect(0, 0, cw, ch))
				xh := 0
				if f, ok := renderMaskGlyphCanvas(canvas, face, 'x', px, 0); ok {
					xh = f.h
				}
				capH := 0
				if f, ok := renderMaskGlyphCanvas(canvas, face, 'H', px, 0); ok {
					capH = f.h
				}
				if xh == 0 || capH == 0 {
					face.Close()
					continue // symbol fonts and fonts without Latin shapes
				}
				for _, r := range alphabet {
					feat, ok := renderMaskGlyphCanvas(canvas, face, r, px, 0)
					if !ok {
						continue
					}
					ref := maskRef{r: r, font: bf.name, fontID: int16(fi), px: px, xh: xh, capH: capH, f: feat}
					if strings.ContainsRune(digitAlphabet, r) {
						results[fi].maskRefs = append(results[fi].maskRefs, ref)
					}
					if strings.ContainsRune(letterAlphabet, r) {
						results[fi].letterRefs = append(results[fi].letterRefs, ref)
					}
				}
				face.Close()
			}
		}()
	}
	wg.Wait()
	maskRefs = nil
	letterRefs = nil
	for _, fr := range results {
		maskRefs = append(maskRefs, fr.maskRefs...)
		letterRefs = append(letterRefs, fr.letterRefs...)
	}
	if len(maskRefs) == 0 && len(letterRefs) == 0 {
		maskErr = os.ErrNotExist
		return
	}
	maskRefsByH = buildRefIndex(maskRefs)
	letterRefsByH = buildRefIndex(letterRefs)
	// A calculator's key labels also show ×, ÷ and −, which are not in the
	// ordinary text alphabet. They are the same concept glyphs, read by the
	// same ink distributions.
	keyRefs = append(keyRefs[:0], letterRefs...)
	for _, ref := range maskRefs {
		if !strings.ContainsRune(letterAlphabet, ref.r) {
			keyRefs = append(keyRefs, ref)
		}
	}
	keyRefsByH = buildRefIndex(keyRefs)
}

// buildRefIndex buckets reference indices by their rendered glyph height.
func buildRefIndex(refs []maskRef) [][]int32 {
	byH := make([][]int32, 64)
	for i := range refs {
		h := refs[i].f.h
		if h >= 0 && h < len(byH) {
			byH[h] = append(byH[h], int32(i))
		}
	}
	return byH
}

// unionAlphabet is every rune the references render (deterministic order).
func unionAlphabet() []rune {
	seen := map[rune]bool{}
	var out []rune
	for _, set := range []string{letterAlphabet, digitAlphabet} {
		for _, r := range set {
			if !seen[r] {
				seen[r] = true
				out = append(out, r)
			}
		}
	}
	return out
}

// refSizeFits checks the reference's font size against the observed line's
// x-height and cap/ascender band. This stops a 14 px capital from matching a
// lowercase glyph rendered at 20 px, which has the same pixel height.
func refSizeFits(ref *maskRef, g *glyph) bool {
	if g == nil || g.m.XH <= 0 {
		return true
	}
	xh := g.m.XH
	lineH := g.m.Base - min(g.m.AscTop, g.m.XTop) + 1
	if lineH < 1 {
		lineH = xh
	}
	// A glyph itself may be the whole observed text (a lone key label): its
	// height can stand for either x-height or cap-height. The height filter
	// on the glyph already constrains the class; here we only need the font
	// size to match one of the line's two scales.
	// The reference bank is rendered at fixed sizes (… 28, 32, 40, 48 …): a
	// display's digits at a size between two of them (a calculator's 34 px
	// display: 26 px tall) must still find a reference of their size, or a
	// letter reference (an 's' for a '5') takes their place. A font's
	// x-height/cap-height drifts a few pixels across sizes, so ±4 px is the
	// same size, ±2 px was too narrow on a desktop whose only font is DejaVu.
	if ref.xh > 0 && abs64(ref.xh-xh) <= 4 {
		return true
	}
	if ref.capH > 0 && abs64(ref.capH-lineH) <= 4 {
		return true
	}
	return false
}

// candidateHits returns the reference indices whose pixel height is close
// to h.
func candidateHits(byH [][]int32, h int) []int32 {
	if h < 0 || h >= len(byH) {
		return nil
	}
	var out []int32
	for dh := -2; dh <= 2; dh++ {
		hh := h + dh
		if hh >= 0 && hh < len(byH) {
			out = append(out, byH[hh]...)
		}
	}
	return out
}

// phaseVariants returns the four quarter-pixel renderings of a reference
// (phase 0 is the stored reference). They are computed on demand and cached:
// only glyphs/sizes actually seen on screen pay for the extra renders.
func phaseVariants(ref *maskRef) *[4]glyphFeatures {
	key := phaseKey{font: ref.font, px: ref.px, r: ref.r}
	phaseMu.Lock()
	if v, ok := phaseCache[key]; ok {
		phaseMu.Unlock()
		return v
	}
	phaseMu.Unlock()
	out := new([4]glyphFeatures)
	out[0] = ref.f
	if fnt := parsedFonts[ref.font]; fnt != nil {
		face, err := opentype.NewFace(fnt, &opentype.FaceOptions{Size: float64(ref.px), DPI: 72, Hinting: font.HintingNone})
		if err == nil {
			for i, ph := range []int{16, 32, 48} {
				if f, ok := renderMaskGlyphPhase(face, ref.r, ref.px, ph); ok {
					out[i+1] = f
				} else {
					out[i+1] = ref.f
				}
			}
			face.Close()
		} else {
			out[1], out[2], out[3] = ref.f, ref.f, ref.f
		}
	} else {
		out[1], out[2], out[3] = ref.f, ref.f, ref.f
	}
	phaseMu.Lock()
	phaseCache[key] = out
	phaseMu.Unlock()
	return out
}

// isLetterRune reports whether r is an ASCII letter.
func isLetterRune(r rune) bool {
	return r >= 'A' && r <= 'Z' || r >= 'a' && r <= 'z'
}

// shapeScale is the observed line's scale, computed once per classification:
// shapeDistance adds the size/class/height priors for every reference and
// the observed side of those ratios does not change between them.
type shapeScale struct {
	xh, lineH          int
	ratioXH, ratioLine float64
	hasXH              bool
}

func newShapeScale(g *glyph) shapeScale {
	if g == nil || g.m.XH <= 0 {
		return shapeScale{}
	}
	xh := g.m.XH
	lineH := g.m.Base - min(g.m.AscTop, g.m.XTop) + 1
	if lineH < 1 {
		lineH = xh
	}
	return shapeScale{xh: xh, lineH: lineH, ratioXH: 1, ratioLine: 1, hasXH: true}
}

// shapeDistance is the shape distance between an observed glyph feature and
// one reference feature: ink distribution plus size/class/height priors that
// stop a same-shaped glyph at another font size or case winning a tie.
func (sc shapeScale) shapeDistance(f *glyphFeatures, ref *maskRef, rf *glyphFeatures) float64 {
	d := maskDistance(f, rf) + 0.005*float64(abs64(f.h-rf.h))
	if sc.hasXH {
		// Prefer the reference whose x-height/cap-height is closest to the
		// observed line scale.
		sizeDelta := min(abs64(ref.xh-sc.xh), abs64(ref.capH-sc.lineH))
		if sizeDelta > 1 {
			d += 0.003 * float64(sizeDelta-1)
		}
		// Compare the glyph's height relative to the line's x-height/cap
		// band with the reference's own relative height. This separates an
		// uppercase I from an ascender l even when they tie as normalized
		// bars (a larger-size I used to match a smaller l exactly). Digits
		// and signs are exempt: their glyphs are often one pixel taller than
		// the font's cap-height, and a numeric line has no lowercase band.
		if isLetterRune(ref.r) {
			ratioXH := float64(f.h) / float64(max(1, sc.xh))
			ratioLine := float64(f.h) / float64(max(1, sc.lineH))
			refXH := float64(rf.h) / float64(max(1, ref.xh))
			refCap := float64(rf.h) / float64(max(1, ref.capH))
			classDelta := math.Min(math.Abs(ratioXH-refXH), math.Abs(ratioLine-refCap))
			if classDelta > 0.18 {
				d += 0.02 * (classDelta - 0.18)
			}
		}
	}
	return d
}

// classification memo: a glyph shape (its ink distribution) at a line scale
// is read the same way every time, and a screen's labels are read again on
// every observation. The key is everything classifyRefSet depends on; the
// memo is bounded so a long run cannot grow without limit.
type classifyKey struct {
	set     uint8
	useSize bool
	w, h    int16
	xh      int16
	lineH   int16
	ink     uint64
	aspect  uint64
	dense   [glyphGridN]uint8
}

type classifyVal struct {
	r, second  rune
	conf, dist float64
	tight      Rect
	probs      map[rune]float64
}

// classifyMemo is bounded FIFO: the oldest entries are evicted first, so a
// batch of test screens that reads thousands of different glyphs keeps the
// shapes still on screen instead of losing the whole cache at the cap.
var classifyMemo = struct {
	mu    sync.Mutex
	m     map[classifyKey]classifyVal
	order []classifyKey
}{}

const classifyMemoLimit = 8192

func cloneProbs(p map[rune]float64) map[rune]float64 {
	if p == nil {
		return nil
	}
	out := make(map[rune]float64, len(p))
	for k, v := range p {
		out[k] = v
	}
	return out
}

// runeSlots is the size of the per-rune arrays in the match loop: one slot
// per ASCII rune, then the calculator's × ÷ − and a spare bucket for any
// other rune a reference set might hold.
const runeSlots = 132

func runeSlot(r rune) int {
	if r >= 0 && r < 128 {
		return int(r)
	}
	switch r {
	case '×':
		return 128
	case '÷':
		return 129
	case '−':
		return 130
	}
	return 131
}

func anySeen(b [runeSlots]bool) bool {
	for _, v := range b {
		if v {
			return true
		}
	}
	return false
}

// classifyRefSet matches a glyph's ink distribution against one reference
// set. It returns the best rune, its posterior, the runner-up, the best
// distance, the tight box and the full posterior map. When useSize is set,
// references whose font size does not match the observed line are rejected;
// if that rejects everything, the filter is dropped once so a strange line
// metric can never make a glyph unreadable.
func classifyRefSet(g *glyph, refs []maskRef, byH [][]int32, useSize bool, set uint8) (r rune, conf float64, second rune, dist float64, tight Rect, probs map[rune]float64, ok bool) {
	f, tightBox, ok := softGlyphFeatures(g)
	if !ok {
		return 0, 0, 0, 0, Rect{}, nil, false
	}
	h := f.h
	if h <= 0 || h >= 64 {
		return 0, 0, 0, 0, Rect{}, nil, false
	}
	idxs := candidateHits(byH, h)
	if len(idxs) == 0 {
		return 0, 0, 0, 0, Rect{}, nil, false
	}
	memoKey := classifyKey{set: set, useSize: useSize, w: int16(f.w), h: int16(f.h), ink: math.Float64bits(f.ink), aspect: math.Float64bits(f.aspect), dense: f.dense}
	if g != nil && g.m.XH > 0 {
		lineH := g.m.Base - min(g.m.AscTop, g.m.XTop) + 1
		memoKey.xh = int16(g.m.XH)
		memoKey.lineH = int16(lineH)
	}
	classifyMemo.mu.Lock()
	cached, hit := classifyMemo.m[classifyKey(memoKey)]
	classifyMemo.mu.Unlock()
	if hit {
		return cached.r, cached.conf, cached.second, cached.dist, cached.tight, cloneProbs(cached.probs), true
	}
	// classifyRefSet is called thousands of times per process: the match
	// loop keeps its per-rune state in arrays (ASCII runes are their own slot,
	// the calculator's × ÷ − follow the ASCII range) and holds the references
	// by pointer, so the hot loop allocates nothing per reference.
	type candRef struct {
		d   float64
		idx int32
	}
	type fontCands struct {
		fontID int16
		font   string
		n      int8
		list   [3]candRef
	}
	const slots = runeSlots
	var bestByRune [slots]float64
	var seenRune [slots]bool
	var slotRune [slots]rune
	var byFont [slots][]fontCands
	// match returns the best distance per rune and, for each rune, the best
	// reference of each font (up to three sizes of every font). Keeping the
	// font identity lets the phase shortlist stay diverse instead of filling
	// up with monospaced clones.
	scale := newShapeScale(g)
	estPx := 0
	if g != nil && g.m.XH > 0 {
		lineH := g.m.Base - min(g.m.AscTop, g.m.XTop) + 1
		if lineH > 0 {
			estPx = int(math.Round(float64(lineH) / 0.72))
		}
	}
	match := func(applySize bool) float64 {
		for i := range bestByRune {
			bestByRune[i], seenRune[i], slotRune[i], byFont[i] = 0, false, 0, nil
		}
		dist := math.Inf(1)
		for _, ii := range idxs {
			ref := &refs[ii]
			if applySize && !refSizeFits(ref, g) {
				continue
			}
			// No size fit at all: fall back to the estimated font size, not
			// to a huge glyph whose normalized aspect happens to match.
			if !applySize && useSize && estPx > 0 && abs64(ref.px-estPx) > 4 {
				continue
			}
			d := scale.shapeDistance(&f, ref, &ref.f)
			sl := runeSlot(ref.r)
			if !seenRune[sl] || d < bestByRune[sl] {
				bestByRune[sl] = d
				seenRune[sl] = true
				slotRune[sl] = ref.r
			}
			fcs := byFont[sl]
			gi := -1
			for i := range fcs {
				if fcs[i].fontID == ref.fontID {
					gi = i
					break
				}
			}
			if gi < 0 {
				if fcs == nil {
					fcs = make([]fontCands, 0, 8)
				}
				fcs = append(fcs, fontCands{fontID: ref.fontID, font: ref.font})
				gi = len(fcs) - 1
				byFont[sl] = fcs
			}
			fc := &fcs[gi]
			pos := int(fc.n)
			for i := 0; i < int(fc.n); i++ {
				if d < fc.list[i].d {
					pos = i
					break
				}
			}
			if pos < 3 {
				if int(fc.n) < 3 {
					fc.n++
				}
				for i := int(fc.n) - 1; i > pos; i-- {
					fc.list[i] = fc.list[i-1]
				}
				fc.list[pos] = candRef{d: d, idx: ii}
			}
			if d < dist {
				dist = d
			}
		}
		return dist
	}
	d := match(useSize)
	if len(idxs) > 0 && !anySeen(seenRune) && useSize {
		d = match(false)
	}
	if !anySeen(seenRune) {
		return 0, 0, 0, 0, Rect{}, nil, false
	}
	// Refine the closest rune candidates with quarter-pixel reference phases.
	// The single-phase bank narrows the candidates; this pass removes the
	// 1-pixel differences that a fractional glyph advance causes in real text.
	type rc struct {
		r rune
		d float64
		slot int
	}
	rank := make([]rc, 0, len(idxs)/8+8)
	dmin := math.Inf(1)
	for sl := range seenRune {
		if !seenRune[sl] {
			continue
		}
		rank = append(rank, rc{slotRune[sl], bestByRune[sl], sl})
		dmin = math.Min(dmin, bestByRune[sl])
	}
	if len(rank) == 0 {
		return 0, 0, 0, 0, Rect{}, nil, false
	}
	sort.Slice(rank, func(i, j int) bool {
		if rank[i].d != rank[j].d {
			return rank[i].d < rank[j].d
		}
		return rank[i].r < rank[j].r
	})
	nRefine := len(rank)
	for i := 1; i < len(rank); i++ {
		if rank[i].d > dmin+0.10 || i >= 16 {
			nRefine = i
			break
		}
	}
	phaseRefine := func(sl int) {
		fm := byFont[sl]
		if len(fm) == 0 {
			return
		}
		// Pick the closest fonts first, then include each font's two closest
		// sizes: the exact font/size may not be the single lowest raw score
		// before phase correction.
		type fontGroup struct {
			name string
			d    float64
			n    int
			list [3]candRef
		}
		groups := make([]fontGroup, 0, len(fm))
		for i := range fm {
			d := math.Inf(1)
			for k := 0; k < int(fm[i].n); k++ {
				d = math.Min(d, fm[i].list[k].d)
			}
			groups = append(groups, fontGroup{name: fm[i].font, d: d, n: int(fm[i].n), list: fm[i].list})
		}
		sort.Slice(groups, func(i, j int) bool {
			if groups[i].d != groups[j].d {
				return groups[i].d < groups[j].d
			}
			return groups[i].name < groups[j].name
		})
		if len(groups) > 20 {
			groups = groups[:20]
		}
		bestRefined := bestByRune[sl]
		for gi := range groups {
			for k := 0; k < groups[gi].n; k++ {
				ref := &refs[groups[gi].list[k].idx]
				pv := phaseVariants(ref)
				for p := range pv {
					rf := &pv[p]
					if !rf.valid {
						continue
					}
					dd := scale.shapeDistance(&f, ref, rf)
					if dd < bestRefined {
						bestRefined = dd
					}
				}
			}
		}
		bestByRune[sl] = bestRefined
	}
	phaseRefine(rank[0].slot)
	for i := 1; i < nRefine; i++ {
		phaseRefine(rank[i].slot)
	}
	best := make(map[rune]float64, len(rank))
	d = math.Inf(1)
	for sl := range seenRune {
		if !seenRune[sl] {
			continue
		}
		best[slotRune[sl]] = bestByRune[sl]
		if bestByRune[sl] < d {
			d = bestByRune[sl]
		}
	}
	r, conf, second, probs = probabilityFromDistances(best)
	if r == 0 {
		return 0, 0, 0, 0, Rect{}, nil, false
	}
	classifyMemo.mu.Lock()
	if classifyMemo.m == nil {
		classifyMemo.m = make(map[classifyKey]classifyVal, 256)
	}
	if _, exists := classifyMemo.m[memoKey]; !exists {
		if len(classifyMemo.order) >= classifyMemoLimit {
			drop := classifyMemoLimit / 4
			for _, old := range classifyMemo.order[:drop] {
				delete(classifyMemo.m, old)
			}
			classifyMemo.order = append(classifyMemo.order[:0], classifyMemo.order[drop:]...)
		}
		classifyMemo.order = append(classifyMemo.order, memoKey)
	}
	classifyMemo.m[memoKey] = classifyVal{r: r, second: second, conf: conf, dist: d, tight: tightBox, probs: cloneProbs(probs)}
	classifyMemo.mu.Unlock()
	return r, conf, second, d, tightBox, probs, true
}

// normalizeProbs renormalizes a posterior map and picks its best and second
// runes deterministically.
func normalizeProbs(probs map[rune]float64) (rune, float64, rune) {
	sum := 0.0
	for _, p := range probs {
		sum += p
	}
	if sum <= 0 {
		return 0, 0, 0
	}
	bestR, secondR := rune(0), rune(0)
	bestP, secondP := 0.0, 0.0
	for r, p := range probs {
		p /= sum
		probs[r] = round(p, 4)
	}
	for r, p := range probs {
		if p > bestP || p == bestP && (bestR == 0 || r < bestR) {
			secondP, secondR = bestP, bestR
			bestP, bestR = p, r
		} else if p > secondP || p == secondP && (secondR == 0 || r < secondR) {
			secondP, secondR = p, r
		}
	}
	return bestR, round(bestP, 4), secondR
}

// boostProb multiplies one rune's posterior if it is already a candidate.
func boostProb(probs map[rune]float64, r rune, factor float64) {
	if v, ok := probs[r]; ok {
		probs[r] = v * factor
	}
}

// applyMarkPrior resolves punctuation that is too small to carry a font
// shape: a dot on the baseline is '.', a dot below it is ',', a mark above
// the x-height is a quote, a wide short bar is a hyphen, and two stacked
// dots are a colon. The dense shape model gives the candidates; the line
// position supplies the semantics.
func applyMarkPrior(g *glyph, tight Rect, probs map[rune]float64) bool {
	if g == nil || g.m.XH <= 0 || len(probs) == 0 {
		return false
	}
	xh := float64(g.m.XH)
	h, w := float64(tight.H()), float64(tight.W())
	if h > max(4, 0.70*xh) && w > max(4, 0.55*xh) {
		return false
	}
	changed := false
	ensure := func(r rune, base float64) {
		if probs[r] < base {
			probs[r] = base
		}
	}
	midY := float64(tight.Y0+tight.Y1-1) / 2
	aboveBase := float64(g.m.Base) - midY // how far above the baseline the mark sits
	// A line whose whole height is the mark itself (a lone minus or dot
	// label) has no baseline to place the mark on: position cannot say
	// "at the baseline" or "above the middle".
	lineH := g.m.Base - min(g.m.AscTop, g.m.XTop) + 1
	degenerate := g.m.Base-g.m.XTop <= 1 || (lineH <= 4 && tight.H() >= lineH-1)
	below := tight.Y1 > g.m.Base+1+max(1, g.m.XH/8)
	above := !degenerate && tight.Y1 <= g.m.XTop+max(1, g.m.XH/4)
	atBase := aboveBase <= 0.18*xh
	// A wide, short bar floating between the baseline and the x-height is a
	// hyphen/minus; the same bar sitting on the baseline is a period (a
	// 10 px decimal point is two pixels wide and one tall).
	// A hyphen is a horizontal bar: wider than tall (a 1-px stroke with its
	// anti-aliased row is 3x2), floating at the middle or the whole line.
	if h <= max(2, 0.30*xh) && w > h && w*2 >= h*3 && w >= 2 && (aboveBase >= 0.18*xh || degenerate) && !below {
		probs['-'] = math.Max(probs['-'], 0.85)
		boostProb(probs, '_', 0.15)
		boostProb(probs, '.', 0.2)
		boostProb(probs, ',', 0.2)
		changed = true
	} else if w <= max(3, 0.55*xh) && h <= max(4, 0.70*xh) {
		// Tiny compact marks carry almost no shape at 2–3 px: their place on
		// the line is the evidence that decides punctuation.
		ensure('.', 0.01)
		ensure(',', 0.01)
		ensure('\'', 0.01)
		ensure('"', 0.01)
		ensure(':', 0.01)
		ensure(';', 0.01)
		switch {
		case above:
			probs['\''] = math.Max(probs['\'']*4, 0.65)
			probs['"'] = math.Max(probs['"']*2, 0.2)
			probs['`'] = math.Max(probs['`']*2, 0.1)
			probs['.'] *= 0.2
			probs[','] *= 0.2
			probs['-'] *= 0.2
		case below:
			probs[','] = math.Max(probs[',']*5, 0.75)
			probs[';'] = math.Max(probs[';']*2, 0.15)
			probs['.'] *= 0.2
			probs['-'] *= 0.2
			probs['\''] *= 0.2
			probs['"'] *= 0.2
		case atBase:
			probs['.'] = math.Max(probs['.']*4, 0.8)
			probs[','] *= 0.25
			probs['\''] *= 0.2
			probs['-'] *= 0.15
		}
		changed = true
	}
	// Two stacked dots: ':' or ';' (a semicolon descends below the baseline).
	if h >= 0.35*xh && h <= 0.85*xh && w <= 0.5*xh {
		bmp, bw, bh := glyphMaskBitmap(g, tight)
		if bmp != nil && bw > 0 && bh > 0 {
			f := measureSign(bmp, bw, bh)
			if f.comps == 2 && f.holes == 0 {
				if below {
					boostProb(probs, ';', 4)
				} else {
					boostProb(probs, ':', 4)
				}
				changed = true
			}
		}
	}
	return changed
}

// probabilityFromDistances turns per-rune best distances into a calibrated
// probability distribution: p(r) ∝ exp(-(d(r)-min)/T). The temperature
// adapts to the best distance (renderer/hinting noise), so an exact font
// match gives a sharp posterior while a novel font stays soft enough for the
// word context to resolve close forms.
func probabilityFromDistances(best map[rune]float64) (rune, float64, rune, map[rune]float64) {
	if len(best) == 0 {
		return 0, 0, 0, nil
	}
	dmin := math.Inf(1)
	bestR := rune(0)
	for r, d := range best {
		if d < dmin || d == dmin && r < bestR {
			dmin, bestR = d, r
		}
	}
	temp := 0.004 + 0.55*dmin
	if temp < 0.004 {
		temp = 0.004
	}
	if temp > 0.012 {
		temp = 0.012
	}
	sum := 0.0
	probs := make(map[rune]float64, len(best))
	for r, d := range best {
		p := math.Exp(-(d - dmin) / temp)
		probs[r] = p
		sum += p
	}
	if sum <= 0 {
		return 0, 0, 0, nil
	}
	bestP := 0.0
	secondR := rune(0)
	secondP := 0.0
	for r, p := range probs {
		p /= sum
		probs[r] = round(p, 4)
	}
	for r, p := range probs {
		if r == bestR {
			bestP = p
			continue
		}
		if p > secondP || p == secondP && (secondR == 0 || r < secondR) {
			secondP, secondR = p, r
		}
	}
	return bestR, round(bestP, 4), secondR, probs
}

// baseName returns the file name of a path.
func baseName(p string) string {
	if i := strings.LastIndexByte(p, '/'); i >= 0 {
		return p[i+1:]
	}
	return p
}

// DigitMasks returns the approximate mask numbers of a digit or operator as
// the concept space holds them: the UI font's rendering at 10 px, else the
// engine's font. This is the public entropy-mask view used when seeding
// symbol concepts.
func DigitMasks(r rune) []GlyphMask {
	maskOnce.Do(buildMaskRefs)
	digitMasksOnce.Do(func() {
		digitMasks = map[rune][]GlyphMask{}
		fonts := fontCandidates()
		if len(fonts) == 0 {
			return
		}
		// Prefer DejaVu Sans when present, else the first usable font.
		bestIdx := -1
		for i, f := range fonts {
			if strings.Contains(f.name, "dejavusans") && !strings.Contains(f.name, "mono") {
				bestIdx = i
				break
			}
		}
		if bestIdx < 0 {
			bestIdx = 0
		}
		parsed, err := opentype.Parse(fonts[bestIdx].raw)
		if err != nil {
			return
		}
		face, err := opentype.NewFace(parsed, &opentype.FaceOptions{Size: 10, DPI: 72, Hinting: font.HintingNone})
		if err != nil {
			return
		}
		defer face.Close()
		for _, rr := range digitAlphabet {
			feat, ok := renderMaskGlyph(face, rr, 10)
			if !ok {
				continue
			}
			// Reconstruct a binary bitmap for the legacy square masks.
			w, h := feat.w, feat.h
			bmp := make([]bool, w*h)
			for y := 0; y < h; y++ {
				for x := 0; x < w; x++ {
					// The dense grid is already a normalized map; the public
					// catalogue wants the compact k×k ink-share masks. Use a
					// direct render for exact values.
					bmp[y*w+x] = false
				}
			}
			_ = bmp
			digitMasks[rr] = renderMaskGlyphMasks(face, rr)
		}
	})
	return digitMasks[r]
}

// renderMaskGlyphMasks renders a rune and returns its legacy 3..6 square
// ink-share masks (at a 40% tone cut, tight to its ink).
func renderMaskGlyphMasks(face font.Face, r rune) []GlyphMask {
	const size = 64
	img := image.NewRGBA(image.Rect(0, 0, size, size))
	draw.Draw(img, img.Bounds(), image.NewUniform(color.White), image.Point{}, draw.Src)
	d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(color.Black)}
	d.Dot = fixed.P(6, face.Metrics().Ascent.Ceil()+10)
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
	if box.Empty() || box.W() > 60 || box.H() > 60 {
		return nil
	}
	w, h := box.W(), box.H()
	bmp := make([]bool, w*h)
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			c := img.RGBAAt(box.X0+x, box.Y0+y)
			bmp[y*w+x] = int(c.R)+int(c.G)+int(c.B) < 450
		}
	}
	return masksFromBitmap(bmp, w, h)
}

// masksFromBitmap computes the legacy square masks over a binary glyph.
func masksFromBitmap(bmp []bool, w, h int) []GlyphMask {
	if w == 0 || h == 0 || len(bmp) < w*h {
		return nil
	}
	ink := 0
	for _, b := range bmp[:w*h] {
		if b {
			ink++
		}
	}
	if ink == 0 {
		return nil
	}
	var out []GlyphMask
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
		m := GlyphMask{K: k, Vals: make([]float64, len(vals)), Rel: make([]float64, len(vals))}
		for i := range vals {
			v := vals[i] / float64(w*h)
			m.Vals[i] = round(v, 4)
			m.Rel[i] = round(v/float64(ink), 4)
		}
		out = append(out, m)
	}
	return out
}

// fmtFontRef is a small debug helper.
func fmtFontRef(ref maskRef) string {
	return fmt.Sprintf("%s@%d", ref.font, ref.px)
}
