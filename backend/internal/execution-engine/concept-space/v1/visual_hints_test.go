package conceptspace

import (
	"image"
	"image/color"
	"strings"
	"testing"
)

func TestParseVisualHints(t *testing.T) {
	h := parseVisualHints("click on the file system icon, it looks like little blue rectangle")
	if h == nil || h.Empty() {
		t.Fatal("no hints parsed")
	}
	if len(h.Shapes) != 1 || h.Shapes[0].Shape != "rectangle" {
		t.Errorf("shapes = %+v", h.Shapes)
	}
	if len(h.Colors) != 1 || h.Colors[0].Family != "blue" {
		t.Errorf("colors = %+v", h.Colors)
	}
	if len(h.Sizes) != 1 || h.Sizes[0].Size != "small" {
		t.Errorf("sizes = %+v", h.Sizes)
	}
	if !h.Approx || !h.Qualified {
		t.Errorf("approx=%v qualified=%v, want both true", h.Approx, h.Qualified)
	}
	if !strings.Contains(h.Summary(), "blue") || !strings.Contains(h.Summary(), "rectangle") {
		t.Errorf("summary = %q", h.Summary())
	}

	h = parseVisualHints("the red circle on the left")
	if len(h.Colors) != 0 && h.Colors[0].Family != "red" || len(h.Shapes) == 0 || h.Shapes[0].Shape != "circle" || h.Region != "left" {
		t.Errorf("red circle on the left = %+v", h)
	}
	if h.Approx != true || h.Qualified {
		t.Errorf("a plain description is still approximate: approx=%v qualified=%v", h.Approx, h.Qualified)
	}

	h = parseVisualHints("a big dark blue square in the taskbar")
	if len(h.Colors) == 0 || h.Colors[0].Family != "blue" || h.Colors[0].Modifier != "dark" {
		t.Errorf("dark blue = %+v", h.Colors)
	}
	if len(h.Sizes) == 0 || h.Sizes[0].Size != "large" {
		t.Errorf("big = %+v", h.Sizes)
	}
	if len(h.Shapes) == 0 || h.Shapes[0].Shape != "square" {
		t.Errorf("square = %+v", h.Shapes)
	}
	if h.Container != "panel" {
		t.Errorf("container = %q, want panel", h.Container)
	}

	// A destination is not where the thing is, and "the window" a target is
	// not a container.
	if h := parseVisualHints("move the window to the top-left corner"); h != nil {
		if h.Region != "" || h.Container != "" {
			t.Errorf("destination read as appearance: %+v", h)
		}
	}
	if h := parseVisualHints("open terminal"); h != nil {
		t.Errorf("a plain command has visual hints: %+v", h)
	}
}

func TestColorFamilyMatching(t *testing.T) {
	blue := VisualColorHint{Family: "blue", Approx: true}
	for _, c := range []rgb{{50, 110, 220}, {150, 200, 255}, {20, 40, 120}, {0, 170, 240}} {
		if ok, _ := blue.matches(c); !ok {
			t.Errorf("blue family should match %+v", c)
		}
	}
	for _, c := range []rgb{{220, 45, 45}, {60, 180, 70}, {240, 220, 50}, {245, 245, 245}} {
		if ok, _ := blue.matches(c); ok {
			t.Errorf("blue family must not match %+v", c)
		}
	}
	// Light and dark blues are the same family; the modifier only prefers a shade.
	lightBlue := VisualColorHint{Family: "blue", Modifier: "light", Approx: true}
	if ok, _ := lightBlue.matches(rgb{150, 200, 255}); !ok {
		t.Error("light blue should match light blue")
	}
	if ok, _ := lightBlue.matches(rgb{50, 110, 220}); !ok {
		t.Error("light blue hint must still accept blue")
	}
	white := VisualColorHint{Family: "white", Approx: true}
	if ok, _ := white.matches(rgb{245, 245, 245}); !ok {
		t.Error("white should match white")
	}
	if ok, _ := white.matches(rgb{50, 110, 220}); ok {
		t.Error("white must not match blue")
	}
	black := VisualColorHint{Family: "black", Approx: true}
	if ok, _ := black.matches(rgb{12, 12, 12}); !ok {
		t.Error("black should match black")
	}
	if got := nearestColorFamily(rgb{50, 110, 220}); got != "blue" {
		t.Errorf("nearest family of blue = %q", got)
	}
}

// testHintScreen is a black screen with a blue rectangle and a red rectangle.
func testHintScreen() *Observation {
	img := image.NewRGBA(image.Rect(0, 0, 240, 160))
	for i := 0; i < len(img.Pix); i += 4 {
		img.Pix[i], img.Pix[i+1], img.Pix[i+2], img.Pix[i+3] = 0, 0, 0, 255
	}
	fill(img, Rect{40, 40, 100, 80}, color.RGBA{50, 110, 220, 255})   // blue
	fill(img, Rect{140, 40, 200, 80}, color.RGBA{220, 45, 45, 255})   // red
	return NewObservation(1, img, nil)
}

func TestHintScoreRectAndEvidenceAdjustment(t *testing.T) {
	obs := testHintScreen()
	px := &Pixels{obs: obs, prober: "test"}
	blueHints := parseVisualHints("a little blue rectangle")
	redHints := parseVisualHints("a little red rectangle")
	blueBox := Rect{40, 40, 100, 80}
	redBox := Rect{140, 40, 200, 80}

	sb := hintScoreRect(obs, px, blueBox, blueHints)
	sr := hintScoreRect(obs, px, blueBox, redHints)
	if rr := hintScoreRect(obs, px, redBox, redHints); rr.Adjustment <= 0 {
		t.Errorf("red box with red hint should gain: %+v", rr)
	}
	if sb.Adjustment <= 0 {
		t.Errorf("blue box with blue hint should gain: %+v", sb)
	}
	if sr.Adjustment >= 0 {
		t.Errorf("blue box with red hint should lose: %+v", sr)
	}
	if sr.Adjustment < -0.18 {
		t.Errorf("hint penalty too harsh for an approximation: %v", sr.Adjustment)
	}
	// A hint orders and nudges; it never removes evidence.
	ev := &Evidence{ConceptID: "desktop.icon", Conf: 0.7, Rect: blueBox}
	if !applyHintsToEvidence(obs, px, ev, blueHints) {
		t.Fatal("hints not applied")
	}
	if ev.Conf <= 0.7 || ev.Details["hintApplied"] != true {
		t.Errorf("blue hint on blue icon: conf=%v details=%v", ev.Conf, ev.Details)
	}
	evRed := &Evidence{ConceptID: "desktop.icon", Conf: 0.7, Rect: blueBox}
	applyHintsToEvidence(obs, px, evRed, redHints)
	if evRed.Conf >= 0.7 || evRed.Conf < 0.5 {
		t.Errorf("red hint on blue icon should nudge down gently: conf=%v", evRed.Conf)
	}
	// A second call does not adjust twice.
	before := ev.Conf
	if applyHintsToEvidence(obs, px, ev, blueHints) {
		t.Errorf("hints applied twice (conf %v -> %v)", before, ev.Conf)
	}
	// Text and digit evidence are not steered by a color hint.
	label := &Evidence{ConceptID: "desktop.label", Conf: 0.7, Rect: blueBox}
	if applyHintsToEvidence(obs, px, label, redHints) {
		t.Error("a label must not be re-scored by a visual hint")
	}
	if hintsApplyToConcept("desktop.button-digit-1") || hintsApplyToConcept("text.word") || !hintsApplyToConcept("desktop.icon") {
		t.Error("hint applicability wrong")
	}
}

func TestApplyHintsToHypothesisAndOrder(t *testing.T) {
	h := visualHypothesis{MinW: 12, MaxW: 1600, MinH: 8, MaxH: 1000}
	applyHintsToHypothesis(&h, parseVisualHints("a big blue circle on the right in the panel"))
	if h.ContainerID != CPanel || h.Region != "right" || h.Shape != "circle" {
		t.Errorf("hypothesis not narrowed: %+v", h)
	}
	if h.MinW < 64 || h.MinH < 64 {
		t.Errorf("large size did not raise the bounds: %+v", h)
	}
	h2 := visualHypothesis{MinW: 12, MaxW: 1600, MinH: 8, MaxH: 1000}
	applyHintsToHypothesis(&h2, parseVisualHints("a little blue rectangle"))
	if h2.MaxW > 128 || h2.MaxH > 128 {
		t.Errorf("small size did not cap the bounds: %+v", h2)
	}

	obs := testHintScreen()
	px := &Pixels{obs: obs, prober: "test"}
	boxes := []Rect{{140, 40, 200, 80}, {40, 40, 100, 80}}
	ordered := hintOrderBoxes(obs, px, boxes, parseVisualHints("a little blue rectangle"))
	if ordered[0] != boxes[1] {
		t.Errorf("blue hint did not put the blue box first: %+v", ordered)
	}
	if same := hintOrderBoxes(obs, px, boxes, nil); same[0] != boxes[0] {
		t.Errorf("no hints must keep the order: %+v", same)
	}
}

func TestSpaceVisualHintsRoundTrip(t *testing.T) {
	s := newTestSpace(t)
	h := parseVisualHints("the blue rectangle")
	s.SetVisualHints(h)
	if s.VisualHints() == nil || s.VisualHints().Colors[0].Family != "blue" {
		t.Fatalf("visual hints not stored: %+v", s.VisualHints())
	}
	s.SetVisualHints(&VisualHints{})
	if s.VisualHints() != nil {
		t.Fatalf("empty hints should clear: %+v", s.VisualHints())
	}
	s.SetVisualHints(h)
	s.SetVisualHints(nil)
	if s.VisualHints() != nil {
		t.Fatal("nil hints should clear")
	}
}
