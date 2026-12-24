package conceptspace

import (
	"fmt"
	"image"
	"image/color"
	"sync"

	"golang.org/x/image/font"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"

	"useless-agent/internal/config"
)

// ---- Reference glyphs ------------------------------------------------------------
//
// To know what a letter costs in entropy, every letter, digit and common
// symbol of English is rendered with the engine's own font and measured the
// way a glyph on screen is measured: the entropy inside its bounding box,
// its ink share, and its ink grid (the raw arguments of the entropy
// validator). The table is the reference the concept space's glyph concepts
// are seeded from — and the study of whether entropy alone tells letters
// apart.

// ReferenceGlyph is one rendered glyph's measurements.
type ReferenceGlyph struct {
	Rune    rune      `json:"rune"`
	W       int       `json:"w"`
	H       int       `json:"h"`
	Ink     float64   `json:"ink"`
	Entropy float64   `json:"entropy"`
	Color   float64   `json:"colorEntropy"`
	Grid    []float64 `json:"grid"`           // 4×3 ink shares, row by row
	Spatial float64   `json:"spatialEntropy"` // entropy of the ink distribution over the grid's cells (bits, 0…log2(cells))
	FontPx  int       `json:"fontPx"`
}

// ReferenceTable is every reference glyph plus how much entropy alone
// separates them.
type ReferenceTable struct {
	FontPx          int              `json:"fontPx"`
	Glyphs          []ReferenceGlyph `json:"glyphs"`
	BucketStep      float64          `json:"bucketStep"`
	Buckets         int              `json:"buckets"` // distinct entropy values after rounding
	Collisions      int              `json:"collisions"`
	Shareables      []string         `json:"shareables"` // entropy values shared by several glyphs, with the glyphs
	Distinguishable bool             `json:"distinguishable"`
}

const referenceRunes = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~"

var (
	referenceOnce sync.Once
	reference     *ReferenceTable
	referenceErr  error
)

// GlyphReference renders and measures the English reference glyphs at the
// default size (once).
func GlyphReference() (*ReferenceTable, error) {
	referenceOnce.Do(func() { reference, referenceErr = buildGlyphReference(24) })
	return reference, referenceErr
}

// Reference sizes the validator's arguments are taken at: the implied font
// size of a reading picks the nearest one (a grid taken at 24 px does not fit
// a letter printed at 10 px).
var referenceSizes = []int{8, 9, 10, 11, 12, 13, 14, 16, 18, 20, 24, 28, 32}

var (
	referenceMu   sync.Mutex
	referenceByPx = map[int]*ReferenceTable{}
)

// GlyphReferenceAt renders and measures the reference glyphs at a font size
// (cached per size).
func GlyphReferenceAt(fontPx int) (*ReferenceTable, error) {
	if fontPx <= 0 {
		return GlyphReference()
	}
	best := referenceSizes[0]
	for _, sz := range referenceSizes {
		if abs64(sz-fontPx) < abs64(best-fontPx) {
			best = sz
		}
	}
	referenceMu.Lock()
	t, ok := referenceByPx[best]
	referenceMu.Unlock()
	if ok {
		return t, nil
	}
	t, err := buildGlyphReference(best)
	if err != nil {
		return nil, err
	}
	referenceMu.Lock()
	referenceByPx[best] = t
	referenceMu.Unlock()
	return t, nil
}

func buildGlyphReference(fontPx int) (*ReferenceTable, error) {
	raw, err := config.Fonts.ReadFile("assets/fonts/JetBrainsMono-Regular.ttf")
	if err != nil {
		return nil, fmt.Errorf("read font: %w", err)
	}
	f, err := opentype.Parse(raw)
	if err != nil {
		return nil, fmt.Errorf("parse font: %w", err)
	}
	face, err := opentype.NewFace(f, &opentype.FaceOptions{Size: float64(fontPx), DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		return nil, fmt.Errorf("make face: %w", err)
	}
	defer face.Close()
	t := &ReferenceTable{FontPx: fontPx, BucketStep: 0.05}
	byEntropy := map[string]string{}
	for _, r := range referenceRunes {
		g := renderGlyph(face, r, fontPx)
		if g == nil {
			continue
		}
		t.Glyphs = append(t.Glyphs, *g)
		k := fmt.Sprintf("%.2f", g.Entropy)
		byEntropy[k] += string(r)
	}
	for k, rs := range byEntropy {
		if len([]rune(rs)) > 1 {
			t.Collisions++
			t.Shareables = append(t.Shareables, fmt.Sprintf("%s bits: %s", k, rs))
		}
	}
	t.Buckets = len(byEntropy)
	// Entropy alone distinguishes the glyphs only when no two share a value.
	t.Distinguishable = t.Collisions == 0
	return t, nil
}

// renderGlyph draws one rune in black on white and measures its box.
func renderGlyph(face font.Face, r rune, fontPx int) *ReferenceGlyph {
	size := max(64, fontPx*3)
	img := image.NewRGBA(image.Rect(0, 0, size, size))
	for i := 0; i < len(img.Pix); i += 4 {
		img.Pix[i], img.Pix[i+1], img.Pix[i+2], img.Pix[i+3] = 0xff, 0xff, 0xff, 0xff // white paper
	}
	d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(color.Black)}
	adv := face.Metrics().Ascent.Ceil()
	d.Dot = fixed.P(fontPx, adv+fontPx/2)
	d.DrawString(string(r))
	pix, pw, ph := toRGB(img)
	obs := &Observation{W: pw, H: ph, Pix: pix}
	// The glyph's box is the extent of the ink.
	box := Rect{X0: size, Y0: size}
	for y := 0; y < size; y++ {
		for x := 0; x < size; x++ {
			c := obs.Pix[y*size+x]
			if int(c.R)+int(c.G)+int(c.B) < 600 {
				box.X0, box.Y0 = min(box.X0, x), min(box.Y0, y)
				box.X1, box.Y1 = max(box.X1, x+1), max(box.Y1, y+1)
			}
		}
	}
	if box.Empty() {
		return nil
	}
	h, ink := DualEntropy(obs, box, 1, 0)
	grid := InkGrid(obs, box, 4, 3, 0)
	return &ReferenceGlyph{Rune: r, W: box.W(), H: box.H(), Ink: round(ink, 3), Entropy: h, Color: RegionEntropy(obs, box, 1), Grid: grid, Spatial: GridEntropy(grid), FontPx: 24}
}
