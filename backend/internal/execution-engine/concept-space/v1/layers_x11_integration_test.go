package conceptspace

import (
	"fmt"
	"os"
	"os/exec"
	"strings"
	"testing"
	"time"
)

// TestRealX11StackingIfDisplay runs against a real X server when
// LAYER_X11_DISPLAY is set (the container verification harness starts Xvfb,
// xfwm4 and two galculator windows). It positions the two windows so one
// crosses the other from top to bottom, then checks the real X11 stacking and
// the split visibility computed by the layer model.
func TestRealX11StackingIfDisplay(t *testing.T) {
	display := strings.TrimSpace(os.Getenv("LAYER_X11_DISPLAY"))
	if display == "" {
		t.Skip("LAYER_X11_DISPLAY not set; skipping real X11 integration test")
	}
	if _, err := exec.LookPath("wmctrl"); err != nil {
		t.Skip("wmctrl not installed:", err)
	}
	snap, err := X11Snapshot(display)
	if err != nil {
		t.Fatal(err)
	}
	ws := x11WindowsOf(&Observation{Windows: snap, W: 1920, H: 1080})
	var apps []x11Window
	for _, w := range ws {
		if w.app() && !w.Minimized && strings.Contains(strings.ToLower(w.Class), "galculator") {
			apps = append(apps, w)
		}
	}
	if len(apps) < 2 {
		t.Skipf("need two galculator windows, found %d", len(apps))
	}
	// Position the first window wide and the second narrow, crossing its full
	// height in the middle. wmctrl uses the client's outer geometry.
	run := func(args ...string) {
		cmd := exec.Command("wmctrl", args...)
		cmd.Env = append(os.Environ(), "DISPLAY="+display)
		if out, err := cmd.CombinedOutput(); err != nil {
			t.Logf("wmctrl %v: %v (%s)", args, err, strings.TrimSpace(string(out)))
		}
	}
	id := func(w x11Window) string { return fmt.Sprintf("0x%08x", w.ID) }
	run("-i", "-r", id(apps[0]), "-e", "0,480,300,820,400")
	run("-i", "-r", id(apps[1]), "-e", "0,650,240,200,520")
	time.Sleep(500 * time.Millisecond)

	snap, err = X11Snapshot(display)
	if err != nil {
		t.Fatal(err)
	}
	obs := &Observation{Windows: snap, W: 1920, H: 1080}
	m := obs.Layers()
	var wins []*Layer
	for _, l := range m.LayersOfKind(LayerWindow) {
		if strings.Contains(strings.ToLower(l.Class), "galculator") {
			wins = append(wins, l)
		}
	}
	if len(wins) < 2 {
		t.Fatalf("expected 2 galculator layers, got %v", layerSummary(m))
	}
	// Stack ranks must be distinct and ordered consistently with Z.
	lower, upper := wins[0], wins[1]
	if lower.StackRank == 0 || upper.StackRank == 0 {
		t.Fatalf("no stack ranks in snapshot: %+v", wins)
	}
	if lower.StackRank > upper.StackRank {
		lower, upper = upper, lower
	}
	if lower.Z >= upper.Z {
		t.Fatalf("stack order wrong: lower %s z=%d rank=%d, upper %s z=%d rank=%d", lower.ID, lower.Z, lower.StackRank, upper.ID, upper.Z, upper.StackRank)
	}
	for _, l := range m.Layers {
		t.Logf("layer %s kind=%s z=%d rank=%d rect=%v title=%q class=%q type=%q split=%v occ=%.2f", l.ID, l.Kind, l.Z, l.StackRank, l.Rect, l.Title, l.Class, l.Type, l.Split, l.Occlusion)
	}
	// The upper window crosses the lower one from top to bottom: the lower
	// window must be split into two visible wings. Other X11 layers (a helper
	// tooltip of the WM) may cover a little more, so compare conservatively.
	vis := subtractRects(lower.Rect, []Rect{upper.Rect})
	wantArea := sumArea(vis)
	if lower.VisibleArea > wantArea {
		t.Fatalf("visible area %d exceeds geometry-only upper bound %d", lower.VisibleArea, wantArea)
	}
	if lower.Occlusion <= 0.05 {
		t.Fatalf("windows do not overlap as expected: lower=%v upper=%v occlusion=%.3f", lower.Rect, upper.Rect, lower.Occlusion)
	}
	upperCutsThrough := upper.Rect.Y0 <= lower.Rect.Y0+12 && upper.Rect.Y1 >= lower.Rect.Y1-12 &&
		upper.Rect.X0 > lower.Rect.X0 && upper.Rect.X1 < lower.Rect.X1
	if upperCutsThrough {
		if !lower.Split || len(lower.VisibleFragments) != 2 {
			t.Fatalf("lower window should be split into two fragments: %v", lower.VisibleFragments)
		}
	} else if len(fragmentsOfVisible(vis)) >= 2 && !lower.Split {
		t.Fatalf("lower window should be split: fragments=%v", lower.VisibleFragments)
	}
	t.Logf("real X11: lower=%v (rank %d, occlusion %.2f, split=%v fragments=%v) upper=%v (rank %d)",
		lower.Rect, lower.StackRank, lower.Occlusion, lower.Split, lower.VisibleFragments, upper.Rect, upper.StackRank)
}
