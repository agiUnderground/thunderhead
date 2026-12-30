package conceptspace

import (
	"context"
	"image"
	"image/color"
	"image/png"
	"os"
	"testing"

	"golang.org/x/image/font"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"
)

// Synthetic text lines rendered with the fonts installed on the machine:
// the reader is tested against glyphs it did not draw with its own font.
type readFont struct{ name, path string }

var readFonts = []readFont{
	{"dejavu-sans", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"},
	{"dejavu-mono", "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"},
	{"liberation-sans", "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf"},
	{"ubuntu", "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf"},
	{"quicksand", "/usr/share/fonts/truetype/quicksand/Quicksand-Medium.ttf"},
	{"freesans", "/usr/share/fonts/truetype/freefont/FreeSans.ttf"},
}

// renderReadText draws text black on white at a pixel size and returns the
// frame and a box around the drawn line (as the text prober would hand it
// to the reader).
func renderReadText(t *testing.T, raw []byte, px int, text string) (*Observation, Rect) {
	t.Helper()
	f, err := opentype.Parse(raw)
	if err != nil {
		t.Fatal(err)
	}
	face, err := opentype.NewFace(f, &opentype.FaceOptions{Size: float64(px), DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		t.Fatal(err)
	}
	defer face.Close()
	const W, H = 1400, 90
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
	box := Rect{X0: 12, Y0: 15, X1: 20 + metrics.Ceil() + 12, Y1: 75}
	if box.X1 > W {
		box.X1 = W
	}
	return NewObservation(1, img, nil), box
}

// fontFile returns the font's bytes, skipping the test when the machine has
// no such font.
func fontFile(t *testing.T, path string) []byte {
	t.Helper()
	raw, err := os.ReadFile(path)
	if err != nil {
		t.Skipf("font %s not installed: %v", path, err)
	}
	return raw
}

// TestReadSyntheticLines reads whole lines rendered in real fonts: shapes
// come from ink distributions and font references, so text the engine never
// drew is still read, at 14 px and up exactly.
func TestReadSyntheticLines(t *testing.T) {
	cases := []struct {
		font string
		px   int
		text string
	}{
		{"dejavu-sans", 18, "Failed to execute child"},
		{"dejavu-sans", 24, "Calculator"},
		{"dejavu-sans", 24, "Hello, world!"},
		{"dejavu-mono", 14, "The quick brown fox jumps over the lazy dog"},
		{"dejavu-mono", 14, "2026-12-29"},
		{"dejavu-mono", 14, "13:47"},
		{"liberation-sans", 14, "The quick brown fox jumps over the lazy dog"},
		{"liberation-sans", 14, "File Edit View Calculator Help"},
		{"ubuntu", 14, "File System"},
		{"ubuntu", 14, "Hello, world!"},
		{"ubuntu", 14, "5 + 8 = 13"},
		{"ubuntu", 18, "The quick brown fox jumps over the lazy dog"},
		{"ubuntu", 24, "Hello, world!"},
		{"quicksand", 14, "Hello, world!"},
		{"quicksand", 18, "File Edit View Calculator Help"},
		{"quicksand", 24, "Home"},
		{"freesans", 18, "Hello, world!"},
		{"freesans", 18, "Thunderhead"},
	}
	byName := map[string]string{}
	for _, f := range readFonts {
		byName[f.name] = f.path
	}
	for _, c := range cases {
		raw := fontFile(t, byName[c.font])
		obs, box := renderReadText(t, raw, c.px, c.text)
		p := &Pixels{obs: obs, prober: "test"}
		if got := readLine(p, box, nil).Text; got != c.text {
			t.Errorf("%s %dpx %q -> %q", c.font, c.px, c.text, got)
		}
	}
}

// TestReadNumbersSynthetic reads numbers, dates, times and expressions
// (periods, commas, hyphens, colons, equals) by their glyphs alone.
func TestReadNumbersSynthetic(t *testing.T) {
	byName := map[string]string{}
	for _, f := range readFonts {
		byName[f.name] = f.path
	}
	texts := []string{"0.75", "3.14159265", "2026-12-29", "13:47", "-42", "5 + 8 = 13", "1,234.50"}
	for _, font := range []string{"dejavu-sans", "dejavu-mono", "liberation-sans", "ubuntu", "quicksand"} {
		raw := fontFile(t, byName[font])
		for _, px := range []int{14, 18, 24} {
			for _, text := range texts {
				obs, box := renderReadText(t, raw, px, text)
				p := &Pixels{obs: obs, prober: "test"}
				if got := readLine(p, box, nil).Text; got != text {
					t.Errorf("%s %dpx %q -> %q", font, px, text, got)
				}
			}
		}
	}
}

// TestReadDigitsIn synthetic displays: the whole display rect is handed in,
// the reader finds the digits' row band and reads the number in it.
func TestReadDigitsIn(t *testing.T) {
	raw := fontFile(t, "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")
	for _, text := range []string{"0", "1234", "1234.56", "-42", "3.14159265", "2026-12-29", "1,234.50"} {
		obs, box := renderReadText(t, raw, 24, text)
		if got := ReadDigitsIn(obs, box); got != text {
			t.Errorf("ReadDigitsIn %q -> %q", text, got)
		}
	}
}

// loadGalculator opens the real calculator screenshot (skipping when the
// sample image is not present).
func loadGalculator(t *testing.T) image.Image {
	t.Helper()
	f, err := os.Open("testdata/galculator.png")
	if err != nil {
		t.Skipf("galculator sample not present: %v", err)
	}
	defer f.Close()
	img, err := png.Decode(f)
	if err != nil {
		t.Fatal(err)
	}
	return img
}

// TestGalculatorTextAndDigits runs the pixel readers over a real galculator
// window: the title, the menu row, the display and every key of the keypad
// are read from their glyphs.
func TestGalculatorTextAndDigits(t *testing.T) {
	img := loadGalculator(t)
	s := newTestSpace(t)
	obs := s.NewObservation(img, "", image.Pt(0, 0), false, 0)
	obs.ReadText = true
	ctx := context.Background()
	if err := s.ensureEvidence(ctx, obs, "desktop.label", 0); err != nil {
		t.Fatal(err)
	}
	if err := s.ensureEvidence(ctx, obs, CWindow, 0); err != nil {
		t.Fatal(err)
	}
	if err := s.ensureProber(ctx, obs, "pixel.letters", "desktop.label", "desktop.label"); err != nil {
		t.Fatal(err)
	}
	in := func(e *Evidence, x0, y0, x1, y1 int) bool {
		return e.Rect.X0 >= x0 && e.Rect.X1 <= x1 && e.Rect.Y0 >= y0 && e.Rect.Y1 <= y1
	}
	texts := map[string]bool{}
	all := map[string]bool{}
	for _, l := range obs.Evidence("desktop.label") {
		txt := l.DetailString("text")
		all[txt] = true
		if in(l, 780, 360, 1150, 760) {
			texts[txt] = true
		}
	}
	for _, want := range []string{"galculator", "File Edit View Calculator Help", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "C", "AC", "sqrt", "+/-", "+", "-", "*", "/", "%", "=", ".", "(", ")"} {
		if !texts[want] {
			t.Errorf("calculator label %q not read; labels: %v", want, keysOf(texts))
		}
	}
	// The desktop icons' names are read too (from the coarse icon-name rects).
	for _, want := range []string{"Home", "File System"} {
		if !all[want] {
			t.Errorf("desktop label %q not read; labels: %v", want, keysOf(all))
		}
	}
	// The display: the pixels found the light box above the keypad and the
	// number in it reads "0" whatever the rect given (the box, the box with
	// its frame, the tight glyph).
	displays := obs.Evidence("desktop.display-area")
	if len(displays) == 0 {
		t.Fatalf("no display area found on the calculator")
	}
	for _, r := range []Rect{{789, 438, 1130, 465}, {789, 420, 1130, 490}, displays[0].Rect} {
		if got := ReadDigitsIn(obs, r); got != "0" {
			t.Errorf("ReadDigitsIn(%v) = %q, want 0", r, got)
		}
	}
	// Every digit key is named: the label's reading names the digit.
	for d := 0; d <= 9; d++ {
		found := false
		for _, l := range obs.Evidence("desktop.label") {
			if in(l, 780, 540, 1150, 760) && l.DetailString("text") == itoa(d) && l.DetailBool("named") {
				found = true
			}
		}
		if !found {
			t.Errorf("digit %d label not named", d)
		}
	}
}

func keysOf(m map[string]bool) []string {
	out := make([]string, 0, len(m))
	for k := range m {
		out = append(out, k)
	}
	return out
}
