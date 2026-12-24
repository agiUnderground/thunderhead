package conceptspace

// The frame is a real Xfce screenshot: a terminal (black body) on a black
// starfield wallpaper. The window is found by its title bar and followed down
// by its side borders — the body is the desktop's color.

import (
	"context"
	"image"
	"image/png"
	"os"
	"testing"
)

func TestTitlebarFindsBlackWindowOnBlackDesktop(t *testing.T) {
	f, err := os.Open("testdata/cur.png")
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
	ctx := context.Background()
	for _, cid := range []string{"desktop.panel", "desktop.label", "desktop.window"} {
		if err := s.ensureEvidence(ctx, obs, cid, 0); err != nil {
			t.Fatal(err)
		}
	}
	px := &Pixels{obs: obs, prober: "zz"}
	d := desktopColor(px, Scope{Space: s})
	t.Logf("desktop color %v  bgKnown any=%v  envStats desktop.color=%v", d, s.AnyBackgroundKnown(), s.envStats["desktop.color"])
	for y := 116; y <= 150; y += 4 {
		t.Logf("row %d: x=852 %v  x=900 %v  x=1200 %v  x=1560 %v", y, px.At(852, y), px.At(900, y), px.At(1200, y), px.At(1560, y))
	}
	for _, cid := range []string{"desktop.window", "desktop.window-header", "geo.rectangle"} {
		n := 0
		for _, e := range obs.RawEvidence()[cid] {
			if n < 6 {
				t.Logf("%s %s %v conf=%.2f %v", cid, e.ProberID, e.Rect, e.Conf, e.DetailString("from"))
			}
			n++
		}
		t.Logf("%s: %d raw evidence", cid, n)
	}
	_ = x11Window{}
}
