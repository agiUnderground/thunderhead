package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"testing"
)

// The address bar of a browser carries its own small glyphs beside the
// address (the tune icon, "Not secure"): the address is read alone. With the
// wide ink gap the icon and the URL merged into "o ts fmebsd.ow" and the
// site shown was never confirmed ("go to freebsd.org" opened tab after tab).
func TestAddressBarReadingKeepsIconOutOfTheURL(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	raw := widePageFont(t)
	img := newSynthScreen(1920, 1080).img
	fill(img, Rect{0, 0, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	field := Rect{144, 73, 1814, 108}
	fill(img, field, color.RGBA{232, 234, 237, 255})
	// The tune icon at the left of the field.
	fill(img, Rect{158, 83, 172, 97}, color.RGBA{95, 99, 104, 255})
	drawPageText(t, raw, img, 12, color.RGBA{32, 33, 36, 255}, "freebsd.org", 200, 82)
	s := newTestSpace(t)
	obs := s.NewObservation(img, "", image.Pt(0, 0), false, 0)
	px := &Pixels{obs: obs, prober: "pixel.browser"}
	txt := readAddressBarText(obs, px, field, s.words())
	if !siteShownMatches(txt, "freebsd.org") {
		t.Fatalf("address bar read %q (host %q), want the site freebsd.org", txt, hostInReading(txt))
	}
	if strings.Contains(strings.ToLower(txt), "o ts") {
		t.Fatalf("the icon merged into the address reading: %q", txt)
	}
}

// The window manager's list is the ground truth of what windows exist: a
// maximized window covers the screen and is a window still. The title bar
// prober used to prune every whole-screen candidate, the WM's own evidence
// included — a maximized browser then had no window evidence, so its body
// (the address bar, the page) was never read.
func TestMaximizedWindowKeepsItsWMWindowEvidence(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).withPanel().img
	browser := x11Window{ID: 21, Title: "The FreeBSD Project - Chromium", Class: "Chromium-browser", Instance: "chromium", Type: "normal", Active: true, X: 0, Y: 27, Width: 1920, Height: 1053, StackRank: 1, Maximized: true}
	obs := s.NewObservation(img, layerTestX11(browser), image.Pt(0, 0), false, 0)
	if err := s.ensureEvidence(context.Background(), obs, CWindow, 0); err != nil {
		t.Fatal(err)
	}
	found := false
	for _, e := range obs.Evidence(CWindow) {
		if e.ProberID == "x11.windows" && e.Rect.W() == 1920 && e.Rect.H() >= 1000 {
			found = true
		}
	}
	if !found {
		t.Fatalf("the maximized browser's x11.windows window evidence was pruned: %v", obs.Evidence(CWindow))
	}
}

// The site a browser shows is the page context of a request. The frame of the
// task before can be covered by the engine's own answer box (or be a poll
// taken before the page loaded): the site is read from the frames a moment
// before when the newest one cannot be read.
func TestSiteOnScreenWalksBackToTheLastReading(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).img
	r := &Runner{s: s}
	older := s.NewObservation(img, "", image.Pt(0, 0), false, 0)
	older.Add(&Evidence{ConceptID: "web.site", ProberID: "pixel.browser", Conf: 0.85, Rect: Rect{144, 73, 856, 108},
		Details: map[string]any{"site": "freebsd.org"}})
	// The newest frame carries no site reading of its own (the answer box
	// covers the address bar).
	newest := s.NewObservation(img, "", image.Pt(0, 0), false, 0)
	if got := r.siteOnScreen(context.Background(), newest); got != "freebsd.org" {
		t.Fatalf("siteOnScreen = %q, want freebsd.org from the recent frame", got)
	}
	if got := r.siteOnScreen(context.Background(), older); got != "freebsd.org" {
		t.Fatalf("siteOnScreen on the frame that has it = %q, want freebsd.org", got)
	}
	if got := r.siteOnScreen(context.Background(), nil); got != "" {
		t.Fatalf("siteOnScreen(nil) = %q, want empty", got)
	}
}

// A menu left open by the task before is an override-redirect popup: the
// host's window list names managed clients only, so the menu is read from the
// X server's own window tree.
func TestPopupMenuRectsFromTheX11Tree(t *testing.T) {
	snap := `{"windows":[
		{"id":1,"title":"xfce4-panel","class":"Xfce4-panel","type":"dock","x":0,"y":0,"width":1920,"height":27,"overrideRedirect":false},
		{"id":2,"title":"xfce4-panel","class":"Xfce4-panel","type":"popup_menu","x":-6,"y":22,"width":185,"height":274,"overrideRedirect":true},
		{"id":3,"title":"The FreeBSD Project - Chromium","class":"Chromium-browser","type":"normal","x":0,"y":27,"width":1920,"height":1053,"overrideRedirect":false}
	]}`
	rects := popupMenuRects(snap, 1920, 1080)
	if len(rects) != 1 {
		t.Fatalf("popup menus = %v, want the one menu popup", rects)
	}
	if got := rects[0]; got.W() != 179 || got.H() != 274 {
		t.Fatalf("popup rect = %v, want the menu clamped to the screen (179x274)", got)
	}
	if got := popupMenuRects(`{"windows":[]}`, 1920, 1080); len(got) != 0 {
		t.Fatalf("no window list, got %v", got)
	}
}
