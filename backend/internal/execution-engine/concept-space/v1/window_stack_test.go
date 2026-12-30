package conceptspace

import (
	"image"
	"testing"
)

// Stacked windows that share the same rectangle (maximized windows): the
// rectangle alone cannot say which window an instance is, so the layer lookup
// must use the window manager's id. Without it a click meant for the active
// window was refused as "fully covered" by the windows above the bottom one
// that happens to claim the whole rectangle (observed live: "maximize the
// window" failed with three maximized windows open).
func TestStackedWindowsSameRectOwner(t *testing.T) {
	img := image.NewRGBA(image.Rect(0, 0, 800, 600))
	bottom := x11Window{ID: 101, Title: "Bottom - app", Class: "app", Type: "normal", X: 0, Y: 27, Width: 800, Height: 573, StackRank: 1, Desktop: -2}
	top := x11Window{ID: 102, Title: "Top - app", Class: "app", Type: "normal", X: 0, Y: 27, Width: 800, Height: 573, StackRank: 2, Active: true, Desktop: -2}
	obs := layerTestObs(img, layerTestX11(bottom, top), image.Pt(10, 10))
	lm := obs.Layers()
	if lm.FindWindow(102) == nil || lm.FindWindow(101) == nil {
		t.Fatalf("window layers missing: %v", layerSummary(lm))
	}
	r := &Runner{}
	instTop := x11Instance(top)
	if _, why, ok := r.visibleTargetPoint(obs, instTop, nil, nil, instTop.Rect, 400, 300); !ok {
		t.Fatalf("the top window has no visible point: %s", why)
	}
	instBottom := x11Instance(bottom)
	if _, why, ok := r.visibleTargetPoint(obs, instBottom, nil, nil, instBottom.Rect, 400, 300); ok {
		t.Fatalf("the covered bottom window must not be clickable through the top one (%s)", why)
	}
}
