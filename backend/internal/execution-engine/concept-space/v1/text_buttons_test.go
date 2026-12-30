package conceptspace

import (
	"context"
	"image"
	"image/png"
	"os"
	"testing"
)

// A real galculator frame: the text prober reads a window's content band by
// band and finds the lone glyphs on its buttons (the digits), which the
// letter reader then reads and names as the digit keys.
func TestTextProberFindsButtonGlyphs(t *testing.T) {
	f, err := os.Open("testdata/galculator.png")
	if err != nil {
		t.Skip(err)
	}
	img, err := png.Decode(f)
	f.Close()
	if err != nil {
		t.Fatal(err)
	}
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
	// The "4" button's glyph lies around (826..834, 628..638) on this frame.
	var four *Evidence
	for _, l := range obs.Evidence("desktop.label") {
		if l.Rect.X0 >= 800 && l.Rect.X1 <= 860 && l.Rect.Y0 >= 620 && l.Rect.Y1 <= 650 {
			four = l
		}
	}
	if four == nil {
		t.Fatalf("no label on the 4 button; labels: %v", rectsOf(obs.Evidence("desktop.label")))
	}
	if got := four.DetailString("text"); got != "4" {
		t.Fatalf("4 button reads %q", got)
	}
	if !four.DetailBool("named") {
		t.Fatalf("4 button not named")
	}
}

func rectsOf(evs []*Evidence) []Rect {
	var out []Rect
	for _, e := range evs {
		out = append(out, e.Rect)
	}
	return out
}
