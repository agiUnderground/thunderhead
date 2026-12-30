package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"testing"

	"golang.org/x/image/font"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"
)

// drawXcalcScreen draws the KDE image's calculator (xcalc): a window whose
// white display box has the number at the top right and the mode labels
// (DEG, DEC) at the bottom — the layout that made the display reader
// concatenate the digits and the labels.
func drawXcalcScreen(t *testing.T, digits string) (*image.RGBA, Rect) {
	t.Helper()
	win := Rect{700, 300, 926, 722}
	img := newSynthScreen(1920, 1080).withPanel().withWindow(win).img
	fillRect := func(r Rect, c color.RGBA) {
		for y := max(0, r.Y0); y < min(img.Bounds().Dy(), r.Y1); y++ {
			for x := max(0, r.X0); x < min(img.Bounds().Dx(), r.X1); x++ {
				img.SetRGBA(x, y, c)
			}
		}
	}
	// The display: a black frame around a white box at the top of the window.
	frame := Rect{win.X0 + 6, win.Y0 + 26, win.X1 - 6, win.Y0 + 74}
	fillRect(frame, color.RGBA{0, 0, 0, 255})
	box := Rect{frame.X0 + 5, frame.Y0 + 5, frame.X1 - 5, frame.Y1 - 5}
	fillRect(box, color.RGBA{255, 255, 255, 255})
	// The keypad: light buttons like xcalc's.
	for row := 0; row < 8; row++ {
		for col := 0; col < 5; col++ {
			x0 := win.X0 + 14 + col*42
			y0 := win.Y0 + 90 + row*36
			fillRect(Rect{x0, y0, x0 + 36, y0 + 30}, color.RGBA{0xf0, 0xf0, 0xf0, 255})
		}
	}
	raw := fontFile(t, "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")
	parsed, err := opentype.Parse(raw)
	if err != nil {
		t.Fatal(err)
	}
	draw := func(text string, size float64, x, baseline int) {
		face, err := opentype.NewFace(parsed, &opentype.FaceOptions{Size: size, DPI: 72, Hinting: font.HintingNone})
		if err != nil {
			t.Fatal(err)
		}
		defer face.Close()
		d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(color.Black)}
		w := d.MeasureString(text).Ceil()
		if x < 0 {
			x = box.X1 + x - w
		}
		d.Dot = fixed.P(x, baseline)
		d.DrawString(text)
	}
	if digits != "" {
		draw(digits, 16, -6, box.Y0+16) // top right
	}
	draw("DEG", 11, box.X0+24, box.Y1-4)
	draw("DEC", 11, box.X1-70, box.Y1-4)
	return img, box
}

// The display of xcalc holds the number on the top line and its mode labels
// (DEG DEC) at the bottom of the same box: the number is read, the labels
// are not mistaken for it.
func TestXcalcDisplayReadsNumberAboveModeLabels(t *testing.T) {
	img, box := drawXcalcScreen(t, "25")
	s := newTestSpace(t)
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	// The display box as the calculator-parts prober hands it over: the white
	// box, a little of the frame below it included (as on the live xcalc).
	evidenceBox := Rect{box.X0 + 2, box.Y0 + 6, box.X1 + 1, box.Y1 + 9}
	for _, r := range []Rect{box, evidenceBox} {
		if got := ReadDigitsIn(obs, r); got != "25" {
			t.Fatalf("ReadDigitsIn(%v) = %q, want the number 25 (the mode labels DEG DEC are not the number)", r, got)
		}
	}
	// The digits and the labels are two ink lines in one box: both are bands,
	// and only the number's band reads as a number.
	px := &Pixels{obs: obs, prober: "test", digits: true, digitsOnly: true}
	bg := lineBackground(px, box)
	bands := digitRowBands(px, box, bg)
	if len(bands) < 2 {
		t.Fatalf("bands of the xcalc display = %v, want the number line and the mode-label line", bands)
	}
}

// A display box with only its mode labels has no number in it: the reading
// is not a number, and a calculation cannot claim a result from it.
func TestXcalcDisplayModeLabelsAloneAreNotANumber(t *testing.T) {
	img, box := drawXcalcScreen(t, "")
	s := newTestSpace(t)
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	got := ReadDigitsIn(obs, box)
	if got != "" && isNumericReading(got) {
		t.Fatalf("ReadDigitsIn on a display with only mode labels = %q, taken as a number", got)
	}
}

// A calculation whose display cannot be read as a number fails honestly
// instead of completing with the garbage that was read ("0IIEEII1O8II1nII9-×").
func TestCalculateFailsHonestlyWhenDisplayIsUnreadable(t *testing.T) {
	img, _ := drawXcalcScreen(t, "")
	s := newTestSpace(t)
	win := Rect{700, 300, 926, 722}
	wins := `{"windows":[{"id":42,"title":"Calculator","class":"XCalc","instance":"xcalc","type":"normal","state":[],"x":` +
		itoa(win.X0) + `,"y":` + itoa(win.Y0) + `,"width":` + itoa(win.W()) + `,"height":` + itoa(win.H()) + `}]}`
	act := &calcActuator{}
	sess := &calcTestSession{
		img:  func() image.Image { return img },
		wins: func() string { return wins },
		act:  act,
	}
	rn := calcRunner(s, "calc-unreadable", "calculate 5*5 ", &fakeReporter{}, sess)
	res, err := rn.calculate(context.Background(), "5*5")
	if err == nil {
		t.Fatalf("calculate completed although the display shows no number (read %q)", res.Display)
	}
	if !strings.Contains(err.Error(), "could not be read") {
		t.Fatalf("error = %v, want it to say the display could not be read", err)
	}
}
