package conceptspace

import (
	"context"
	"image"
	"image/png"
	"os"
	"testing"
)

func loadTestPNG(t *testing.T, name string) image.Image {
	t.Helper()
	f, err := os.Open(name)
	if err != nil {
		t.Skip(err)
	}
	defer f.Close()
	img, err := png.Decode(f)
	if err != nil {
		t.Fatal(err)
	}
	return img
}

// The real screenshots are pixel-only (no X11 window list): the layer model
// must still find the window/panel layers and a sensible working area.
func TestRealScreenshotLayerModel(t *testing.T) {
	t.Run("galculator_window", func(t *testing.T) {
		s := newTestSpace(t)
		img := loadTestPNG(t, "testdata/galculator.png")
		obs := s.NewObservation(img, "", image.Point{}, false, 0)
		ctx := context.Background()
		for _, cid := range []string{CWindow, "desktop.window-header", CPanel, CIcon} {
			if err := s.ensureEvidence(ctx, obs, cid, 0); err != nil {
				t.Fatal(err)
			}
		}
		m := obs.RefreshLayers(s)
		var best *Layer
		for _, l := range m.LayersOfKind(LayerWindow) {
			if l.Rect.Area() > 50000 && (best == nil || l.Rect.Area() < best.Rect.Area()) {
				best = l
			}
		}
		if best == nil {
			t.Fatalf("no window layer found: %v", layerSummary(m))
		}
		want := Rect{789, 365, 1130, 755}
		if best.Rect.IoU(want) < 0.6 {
			t.Logf("layers: %+v", layerSummary(m))
			t.Fatalf("window rect = %v, want near %v", best.Rect, want)
		}
		if best.WorkingArea.Empty() || best.WorkingArea.Y0 <= best.Rect.Y0+20 {
			t.Fatalf("working area = %v (window %v)", best.WorkingArea, best.Rect)
		}
		t.Logf("window %v working area %v chrome %d", best.Rect, best.WorkingArea, best.ChromeHeight)
	})

	t.Run("xfce_desktop_panels_icons", func(t *testing.T) {
		s := newTestSpace(t)
		img := loadTestPNG(t, "testdata/samples/xfce-applications.png")
		obs := s.NewObservation(img, "", image.Point{}, false, 0)
		ctx := context.Background()
		for _, cid := range []string{CPanel, CIcon, CMenu, CWindow} {
			if err := s.ensureEvidence(ctx, obs, cid, 0); err != nil {
				t.Fatal(err)
			}
		}
		m := obs.RefreshLayers(s)
		panels := m.LayersOfKind(LayerPanel)
		if len(panels) < 1 {
			t.Fatalf("no panel layer: %v", layerSummary(m))
		}
		icons := m.LayersOfKind(LayerIcon)
		if len(icons) < 1 {
			t.Fatalf("no icon layer: %v", layerSummary(m))
		}
		t.Logf("panels=%d icons=%d layers=%v", len(panels), len(icons), layerSummary(m))
	})
}
