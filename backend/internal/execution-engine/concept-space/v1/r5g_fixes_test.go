package conceptspace

import (
	"image"
	"image/color"
	"image/png"
	"os"
	"strings"
	"testing"

	"golang.org/x/image/font"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"
)

// renderBoldLine draws text black on white in a bold font at a pixel size.
// With smear > 0 every pixel takes on a fraction of its left neighbour's
// ink, the way LCD subpixel anti-aliasing leaves fringes that bridge the
// glyphs of bold 13 px text into one connected blob. It returns the frame
// and the line's box (as the text prober would hand it to the reader).
func renderBoldLine(t *testing.T, path string, px int, text string, smear float64) (*Observation, Rect) {
	t.Helper()
	raw := fontFile(t, path)
	f, err := opentype.Parse(raw)
	if err != nil {
		t.Fatal(err)
	}
	face, err := opentype.NewFace(f, &opentype.FaceOptions{Size: float64(px), DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		t.Fatal(err)
	}
	defer face.Close()
	const W, H = 400, 60
	img := image.NewRGBA(image.Rect(0, 0, W, H))
	for y := 0; y < H; y++ {
		for x := 0; x < W; x++ {
			img.SetRGBA(x, y, color.RGBA{255, 255, 255, 255})
		}
	}
	adv := face.Metrics().Ascent.Ceil()
	d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(color.Black)}
	d.Dot = fixed.P(20, 25+adv)
	d.DrawString(text)
	metrics := d.MeasureString(text)
	if smear > 0 {
		src := image.NewRGBA(image.Rect(0, 0, W, H))
		copy(src.Pix, img.Pix)
		for y := 0; y < H; y++ {
			for x := 1; x < W; x++ {
				ink := float64(255-src.RGBAAt(x, y).R) + smear*float64(255-src.RGBAAt(x-1, y).R)
				v := 255 - int(ink)
				if v < 0 {
					v = 0
				}
				img.SetRGBA(x, y, color.RGBA{uint8(v), uint8(v), uint8(v), 255})
			}
		}
	}
	if fn := os.Getenv("TH_R5G_DUMP_PNG"); fn != "" {
		if fh, err := os.Create(fn); err == nil {
			png.Encode(fh, img)
			fh.Close()
		}
	}
	box := Rect{X0: 12, Y0: 15, X1: 20 + metrics.Ceil() + 12, Y1: 45}
	return NewObservation(1, img, nil), box
}

// TestR5gBridgedBoldDigitsReadAsDigits: the bold 13 px version column of
// kernel.org's releases table renders as connected ink blobs (subpixel
// fringes bridge "197"), and no cut through the blob leaves one component
// on each side, so the reader had no valid partition and read the blob as
// one vague wide glyph ("m", ".W"). The reader now partitions such a blob
// by its even splits, reading each cut segment as the whole sub-box: the
// bridged digits read as digits.
func TestR5gBridgedBoldDigitsReadAsDigits(t *testing.T) {
	liberation := "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf"
	dejavu := "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"
	cases := []struct {
		font        string
		px          int
		smear       float64
		text, wants string
	}{
		{liberation, 13, 0.5, "linux-6.1.197.tar.xz", "197"},
		{liberation, 13, 0.7, "linux-6.1.197.tar.xz", "197"},
		{dejavu, 13, 0.5, "linux-6.1.197.tar.xz", "6.1.197"},
		{dejavu, 13, 0.7, "linux-6.1.197.tar.xz", "6.1.197"},
	}
	for _, c := range cases {
		obs, box := renderBoldLine(t, c.font, c.px, c.text, c.smear)
		p := &Pixels{obs: obs, prober: "test"}
		got := readLine(p, box, nil).Text
		if !strings.Contains(got, c.wants) {
			t.Errorf("%s %dpx smear %.1f %q -> %q, want it to read %q", c.font[strings.LastIndex(c.font, "/")+1:], c.px, c.smear, c.text, got, c.wants)
		}
	}
}

// TestR5gBridgedBlobHasNoCleanCut pins the mechanism: in a bridged bold
// line the blob holding "197" cannot be tiled with one-component segments
// (the strict partition fails on every cut), and the bridged partition —
// even splits, each segment read as the whole sub-box, then refined —
// reads the digits. Without it the blob is one box read as a wide glyph.
func TestR5gBridgedBlobHasNoCleanCut(t *testing.T) {
	liberation := "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf"
	obs, box := renderBoldLine(t, liberation, 13, "linux-6.1.197.tar.xz", 0.7)
	px := &Pixels{obs: obs, prober: "test"}
	bg := lineBackground(px, box)
	grown := Rect{X0: box.X0 - lineInkPadX, Y0: box.Y0 - lineInkPadY, X1: box.X1 + lineInkPadX, Y1: box.Y1 + lineInkPadY}
	li := newLineInk(px, grown, bg)
	line := expandLine(li, box)
	m := measureLine(li, line)
	lr := &lineReader{px: px, li: li, m: m, bg: bg, cache: map[Rect]glyphItem{}, masks: map[Rect][]bool{}}
	var boxes []Rect
	for _, sg := range segmentInk(li, line, m) {
		lr.setMask(sg.rect, sg.mask)
		boxes = append(boxes, sg.rect)
	}
	read := func(bs []Rect) string {
		s := ""
		for _, it := range lr.items(bs) {
			if it.g.Rect.W() > 0 && it.s.best != 0 {
				s += string(it.s.best)
			}
		}
		return s
	}
	found := false
	for _, b := range boxes {
		if float64(b.W()) <= 1.35*float64(m.XH) {
			continue
		}
		if _, ok := lr.partition(b, false); ok {
			continue // this blob has a clean partition: not the bridged case
		}
		if _, ok := lr.partition(b, true); !ok {
			continue
		}
		if got := read(lr.refineGlyphBox(b, 5)); strings.Contains(got, "197") {
			found = true
		}
	}
	if !found {
		t.Fatalf("no bridged blob without a clean cut was read as 197 by the bridged partition (segments: %v)", boxes)
	}
}

// TestR5gKernelOrgVersionCellReads197 reads the real thing: the bold
// monospace version cell of kernel.org's releases table ("6.1.197", a
// Chromium snapshot at 1920x1080, LCD anti-aliasing), captured live. Its
// "197" is one connected blob; read on its own the cell has no lone letter
// to measure the glyph width, so the band it measures is the digit height
// and the blob was cut into "W"+"7". A numeric line bounds a glyph by the
// digit height, and the bridged partition reads the digits.
func TestR5gKernelOrgVersionCellReads197(t *testing.T) {
	f, err := os.Open("testdata/kernel-org-version-cell.png")
	if err != nil {
		t.Skip(err)
	}
	defer f.Close()
	img, err := png.Decode(f)
	if err != nil {
		t.Fatal(err)
	}
	obs := NewObservation(1, img, nil)
	px := &Pixels{obs: obs, prober: "test"}
	cell := Rect{X0: 46, Y0: 12, X1: 92, Y1: 33}
	got := readLine(px, cell, nil).Text
	if !strings.Contains(got, "197") {
		t.Errorf("kernel.org version cell -> %q, want it to read 197", got)
	}
}
