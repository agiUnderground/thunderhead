package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"testing"
	"time"
)

// VLC refuses to run as root: the concept space knows the refusal, the probe
// and the fix — and the fix is not taken for a way of opening or installing
// VLC (it is scoped to its own action).
func TestVlcRootRefusalKnowledge(t *testing.T) {
	g := SeedGraph()
	found := false
	for _, e := range g.Out("app.vlc", RelDoneBy) {
		if e.MetaString("action") != rootRefusalAction {
			continue
		}
		found = true
		if !strings.Contains(e.MetaString("check"), "not supposed to be run as root") {
			t.Fatalf("check = %q, want VLC's refusal text", e.MetaString("check"))
		}
		if !strings.Contains(e.MetaString("cmd"), "geteuid/getppid") || !strings.Contains(e.MetaString("cmd"), "/usr/bin/vlc") {
			t.Fatalf("fix = %q, want the documented geteuid -> getppid switch on the launcher", e.MetaString("cmd"))
		}
		if e.MetaString("probe") != "vlc --version" {
			t.Fatalf("probe = %q", e.MetaString("probe"))
		}
	}
	if !found {
		t.Fatal("no root-refusal knowledge for VLC")
	}
	s := newTestSpace(t)
	r := &Runner{s: s, ep: &Episode{StartedAt: time.Now()}}
	for _, act := range []string{"act.open", "act.install"} {
		for _, c := range r.commandsFor(&Resolution{ConceptID: "app.vlc", ActOn: "app.vlc", ActionID: act}, Plan{Command: true}) {
			if strings.Contains(c, "sed ") {
				t.Fatalf("the root fix %q is listed as a %s command of VLC", c, act)
			}
		}
	}
	rr, ok := r.knownRootRefusal("app.vlc")
	if !ok || rr.fix == "" || rr.probe == "" || rr.check == "" {
		t.Fatalf("knownRootRefusal(app.vlc) = %+v, %v", rr, ok)
	}
	if _, ok := r.knownRootRefusal("app.gimp"); ok {
		t.Fatal("GIMP is not known to refuse root")
	}
}

// The probe reads the refusal from what the program prints.
func TestProgramRefusesRootProbe(t *testing.T) {
	refused, said := programRefusesRoot("echo 'VLC is not supposed to be run as root. Sorry.'; exit 1", "not supposed to be run as root")
	if !refused || !strings.Contains(said, "not supposed to be run as root") {
		t.Fatalf("refused = %v, said %q", refused, said)
	}
	refused, _ = programRefusesRoot("echo 'VLC version 3.0.23 Vetinari'", "not supposed to be run as root")
	if refused {
		t.Fatal("a version banner is not a refusal")
	}
	if refused, _ := programRefusesRoot("", "x"); refused {
		t.Fatal("no probe: nothing refused")
	}
}

// A program with no refusal recorded, or not root: nothing stands in the way
// and nothing is run. (On a root test host the known program is only probed
// when it is installed, and vlc is not a test dependency.)
func TestAllowRootLaunchNothingKnown(t *testing.T) {
	s := newTestSpace(t)
	r := &Runner{s: s, ep: &Episode{StartedAt: time.Now()}}
	if why := r.allowRootLaunch(context.Background(), &Resolution{ConceptID: "app.gimp", ConceptName: "GIMP"}, "app.gimp"); why != "" {
		t.Fatalf("GIMP has no root refusal, yet: %q", why)
	}
	if why := r.allowRootLaunch(context.Background(), &Resolution{ConceptID: "app.nosuchprogram", ConceptName: "nosuchprogram"}, "app.nosuchprogram"); why != "" {
		t.Fatalf("unknown program: %q", why)
	}
}

// The image editor's ways come from the graph: Ctrl+N for a new image in
// GIMP, R for the rectangle's tool — and nothing for a program that is not
// the editor the way requires.
func TestImageEditorKeysFromGraph(t *testing.T) {
	s := newTestSpace(t)
	r := &Runner{s: s, ep: &Episode{StartedAt: time.Now()}}
	if k := r.newImageKey("app.gimp"); k != "ctrl+n" {
		t.Fatalf("new image key for GIMP = %q, want ctrl+n", k)
	}
	if k := r.newImageKey("app.firefox"); k != "" {
		t.Fatalf("a browser got GIMP's new-image key %q", k)
	}
	key, tool := r.toolKeyForShape("geo.rectangle", "app.gimp")
	if key != "r" || !strings.Contains(tool, "rectangle") {
		t.Fatalf("rectangle tool = %q (%q), want r (rectangle select tool)", key, tool)
	}
	if key, _ := r.toolKeyForShape("geo.triangle", "app.gimp"); key != "" {
		t.Fatalf("a triangle got a tool key %q", key)
	}
	found := false
	for _, p := range r.imageEditorPrograms() {
		if p == "app.gimp" {
			found = true
		}
		if p == "app.vlc" {
			t.Fatal("VLC is not an image editor")
		}
	}
	if !found {
		t.Fatal("GIMP is not among the image editors")
	}
}

// The editor's window is found in the window manager's list; its welcome
// screen, lying over it, is not the window.
func TestImageEditorWindowSkipsWelcome(t *testing.T) {
	s := newTestSpace(t)
	r := &Runner{s: s, ep: &Episode{StartedAt: time.Now()}}
	img := image.NewRGBA(image.Rect(0, 0, 1920, 1080))
	wj := `{"windows":[{"id":1,"title":"GNU Image Manipulation Program","class":"Gimp","instance":"gimp","type":"normal","x":0,"y":27,"width":810,"height":634},` +
		`{"id":2,"title":"Welcome to GIMP 3.2.2","class":"Gimp","instance":"gimp","type":"dialog","x":81,"y":27,"width":657,"height":790}]}`
	obs := s.NewObservation(img, wj, image.Pt(960, 540), false, 0)
	win, editor, ok := r.imageEditorWindow(obs)
	if !ok || editor != "app.gimp" || win.ID != 1 || win.Title != "GNU Image Manipulation Program" {
		t.Fatalf("imageEditorWindow = %+v, %q, %v", win, editor, ok)
	}
	if wd := welcomeDialog(obs, "app.gimp"); wd == nil || wd.ID != 2 {
		t.Fatalf("welcome dialog = %+v", wd)
	}
	if _, _, ok := r.imageEditorWindow(nil); ok {
		t.Fatal("no observation, yet an editor window")
	}
}

// A request that names the canvas carries the shape in its words.
func TestShapeInRequest(t *testing.T) {
	s := newTestSpace(t)
	r := &Runner{s: s, ep: &Episode{StartedAt: time.Now()}}
	for text, want := range map[string]string{
		"draw a rectangle on the canvas": "geo.rectangle",
		"draw a Rect in gimp":            "geo.rectangle",
		"draw a square on the canvas":    "geo.rectangle", // a square is a rectangle
		"draw a circle on the canvas":    "",
		"draw something":                 "",
		"draw the rectangular thing":     "", // not an alias: only whole words
	} {
		if got := r.shapeInRequest(text); got != want {
			t.Errorf("shapeInRequest(%q) = %q, want %q", text, got, want)
		}
	}
}

// A button read on GIMP's header while its welcome dialog lies over it is
// the dialog's: it is not clicked (the dialog's close button closed GIMP's
// welcome screen instead of maximizing the window).
func TestButtonOfAnotherWindow(t *testing.T) {
	ws := []x11Window{
		{ID: 1, Title: "GNU Image Manipulation Program", Type: "normal", X: 0, Y: 27, Width: 810, Height: 634, StackRank: 1},
		{ID: 2, Title: "Welcome to GIMP 3.2.2", Type: "dialog", X: 81, Y: 27, Width: 657, Height: 790, StackRank: 2},
	}
	if !buttonOfAnotherWindow(ws, 1, Rect{712, 33, 732, 53}) {
		t.Fatal("the welcome dialog's close button was taken for GIMP's own")
	}
	if buttonOfAnotherWindow(ws, 1, Rect{762, 32, 782, 52}) {
		t.Fatal("GIMP's own maximize button, right of the dialog, was taken for another window's")
	}
	if buttonOfAnotherWindow(ws, 2, Rect{712, 33, 732, 53}) {
		t.Fatal("a window's own button is not another window's")
	}
}

// The canvas is the light area around the window's centre; a window whose
// centre is dark gives its central region and says so.
func TestCanvasRectLightArea(t *testing.T) {
	img := image.NewRGBA(image.Rect(0, 0, 1920, 1080))
	fill(img, Rect{0, 0, 1920, 1080}, color.RGBA{60, 60, 60, 255})
	fill(img, Rect{300, 200, 1500, 900}, color.RGBA{255, 255, 255, 255})
	obs := NewObservation(0, img, nil)
	win := x11Window{X: 0, Y: 27, Width: 1920, Height: 1053}
	c, light := canvasRect(obs, win)
	if !light || c != (Rect{300, 200, 1500, 900}) {
		t.Fatalf("canvas = %v light=%v, want the white image", c, light)
	}
	fill(img, Rect{300, 200, 1500, 900}, color.RGBA{60, 60, 60, 255})
	c, light = canvasRect(NewObservation(0, img, nil), win)
	want := Rect{480, 237, 1440, 869}
	if light || c != want {
		t.Fatalf("canvas on a dark window = %v light=%v, want the central region %v", c, light, want)
	}
}

// A selection's dashes along the dragged edges are told from a plain canvas.
func TestEdgeMarksSelectionOutline(t *testing.T) {
	img := image.NewRGBA(image.Rect(0, 0, 1920, 1080))
	fill(img, Rect{0, 0, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	r := Rect{400, 300, 800, 600}
	if share, ok := edgeMarks(NewObservation(0, img, nil), r); ok || share != 0 {
		t.Fatalf("a plain canvas shows marks: %v %.2f", ok, share)
	}
	black := color.RGBA{0, 0, 0, 255}
	for x := r.X0; x < r.X1; x++ {
		if x%8 < 4 {
			img.Set(x, r.Y0, black) // dashes along the top edge
		}
	}
	for y := r.Y0; y < r.Y1; y++ {
		if y%8 < 4 {
			img.Set(r.X0, y, black) // dashes along the left edge
		}
	}
	share, ok := edgeMarks(NewObservation(0, img, nil), r)
	if !ok || share < 0.05 || share > 0.5 {
		t.Fatalf("dashed outline: ok=%v share=%.2f", ok, share)
	}
}
