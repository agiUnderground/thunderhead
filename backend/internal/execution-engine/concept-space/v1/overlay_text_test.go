package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"testing"
)

// countColor counts the pixels of a colour in an image.
func countColor(img image.Image, c color.RGBA) int {
	n := 0
	b := img.Bounds()
	for y := b.Min.Y; y < b.Max.Y; y++ {
		for x := b.Min.X; x < b.Max.X; x++ {
			if img.At(x, y) == c {
				n++
			}
		}
	}
	return n
}

// The engine view shows which text the engine recognized: the readings of
// the letter reader are collected (the words and the confidence) and drawn
// as a pack of labels of their own.
func TestOverlayShowsRecognizedTextPack(t *testing.T) {
	img, _ := crashPageScreen(t)
	s := newTestSpace(t)
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	obs.ReadText = true
	if err := s.ensureProber(context.Background(), obs, "pixel.letters", "desktop.label", "desktop.label"); err != nil {
		t.Fatal(err)
	}
	texts := recognizedTexts(obs)
	if len(texts) == 0 {
		t.Fatal("no recognized text collected from the read labels")
	}
	found := false
	for _, tx := range texts {
		if tx.text == "" || tx.conf <= 0 || tx.rect.Empty() {
			t.Errorf("bad reading: %+v", tx)
		}
		if strings.Contains(strings.ToLower(tx.text), "your tab just crashed") {
			found = true
		}
	}
	if !found {
		t.Fatalf("the crash line was not collected: %+v", texts)
	}

	// The overlay draws the pack in the letter prober's colour.
	out, err := s.OverlayImageOn(nil, false)
	if err != nil {
		t.Fatal(err)
	}
	if n := countColor(out, proberColor("pixel.letters")); n < 20 {
		t.Fatalf("the recognized-text pack is not drawn (%d pixels of its colour)", n)
	}

	// A later light frame (a verification poll, no text read) still shows
	// the reading of the last full look.
	light := s.NewObservation(img, "", image.Point{}, false, 0)
	if got := s.recognizedTextsOn(light); len(got) == 0 {
		t.Fatal("the last reading must stand in for a light frame")
	}
}

// A label whose reading is known (the text prober's line, read by the letter
// reader) gets its pack even when no concept was identified on the frame;
// with no text at all there is no pack.
func TestTextPackDrawnWithoutConcepts(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).img
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	obs.Add(&Evidence{ConceptID: "desktop.label", ProberID: "pixel.text", Conf: 0.9, Rect: Rect{100, 100, 320, 122},
		Details: map[string]any{"line": true, "text": "hello world", "textConf": 0.95}})
	out, err := s.OverlayImageOn(nil, false)
	if err != nil {
		t.Fatal(err)
	}
	if n := countColor(out, proberColor("pixel.letters")); n < 20 {
		t.Fatalf("no text pack drawn (%d pixels of its colour)", n)
	}

	// A single glyph is not a line of text: no pack for it.
	s2 := newTestSpace(t)
	obs2 := s2.NewObservation(img, "", image.Point{}, false, 0)
	obs2.Add(&Evidence{ConceptID: "desktop.label", ProberID: "pixel.text", Conf: 0.6, Rect: Rect{100, 100, 112, 120},
		Details: map[string]any{"single": true, "text": "7", "textConf": 0.9}})
	if got := recognizedTexts(obs2); len(got) != 0 {
		t.Fatalf("a lone glyph must not be listed as recognized text: %+v", got)
	}
	out2, err := s2.OverlayImageOn(nil, false)
	if err != nil {
		t.Fatal(err)
	}
	if n := countColor(out2, proberColor("pixel.letters")); n != 0 {
		t.Fatalf("a text pack was drawn with no text read (%d px)", n)
	}
}
