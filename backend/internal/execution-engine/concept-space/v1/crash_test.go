package conceptspace

import (
	"context"
	"image"
	"image/color"
	"os"
	"testing"
	"time"

	"golang.org/x/image/font"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"
)

// drawTestLine writes a line of text on a frame with a real font (the reader
// is tested on glyphs it did not draw with its own font) and returns the box
// the text prober would hand to the letter reader.
func drawTestLine(t *testing.T, raw []byte, img *image.RGBA, px int, text string, x, y int) Rect {
	t.Helper()
	f, err := opentype.Parse(raw)
	if err != nil {
		t.Fatal(err)
	}
	face, err := opentype.NewFace(f, &opentype.FaceOptions{Size: float64(px), DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		t.Fatal(err)
	}
	defer face.Close()
	adv := face.Metrics().Ascent.Ceil()
	d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(color.RGBA{20, 20, 20, 255})}
	d.Dot = fixed.P(x, y+adv)
	d.DrawString(text)
	m := d.MeasureString(text)
	return Rect{X0: x - 2, Y0: y, X1: x + m.Ceil() + 2, Y1: y + face.Metrics().Height.Ceil() + 6}
}

// crashPageTestFont returns a bold sans font file, skipping when the machine
// has none.
func crashPageTestFont(t *testing.T) []byte {
	t.Helper()
	for _, p := range []string{
		"/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
		"/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
		"/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
	} {
		if raw, err := os.ReadFile(p); err == nil && len(raw) > 0 {
			return raw
		}
	}
	t.Skip("no sans font installed to render the crash page")
	return nil
}

// crashPageScreen paints the Firefox tab crash page ("Gah. Your tab just
// crashed." — We can help! — Close Tab / Restore This Tab) inside a window on
// a desktop and returns the frame and the box of the Restore This Tab label.
func crashPageScreen(t *testing.T) (*image.RGBA, Rect) {
	t.Helper()
	raw := crashPageTestFont(t)
	sc := newSynthScreen(1920, 1080).withPanel().withWindow(Rect{100, 100, 1100, 800})
	img := sc.img
	drawTestLine(t, raw, img, 28, "Gah. Your tab just crashed.", 160, 300)
	drawTestLine(t, raw, img, 18, "We can help!", 160, 380)
	drawTestLine(t, raw, img, 18, "Choose Restore This Tab to reload the page.", 160, 430)
	drawTestLine(t, raw, img, 20, "Close Tab", 160, 520)
	restore := drawTestLine(t, raw, img, 20, "Restore This Tab", 360, 520)
	return img, restore
}

// crashedPageLoaded returns the same screen with the crash page replaced by a
// loaded page (a coloured block where the crash text was).
func crashedPageLoaded(t *testing.T) *image.RGBA {
	t.Helper()
	img, _ := crashPageScreen(t)
	fill(img, Rect{140, 280, 900, 560}, color.RGBA{0x20, 0x80, 0xc0, 255})
	return img
}

// The concept space knows that programs — browsers in particular — can crash,
// and expects the crash dialog/window a crash shows.
func TestCrashKnowledgeConcepts(t *testing.T) {
	g := SeedGraph()
	for _, id := range []string{
		"state.crashed", "crash-dialog", "crash-dialog-message", "crash-report-button", "crash-restart-button",
		"browser.tab-crashed", "browser.crash-page", "browser.crash-message", "browser.crash-reload-button", "browser.crash-close-button",
	} {
		if _, ok := g.Get(id); !ok {
			t.Errorf("concept %q missing", id)
		}
	}
	has := func(from, rel, to string) bool {
		for _, e := range g.Out(from, rel) {
			if e.To == to {
				return true
			}
		}
		return false
	}
	for _, w := range []struct{ from, rel, to string }{
		{"state.crashed", RelIsA, "state"},
		{"program", RelHasState, "state.crashed"},
		{"program", RelExpect, "crash-dialog"},
		{"desktop.web-browser", RelHasState, "state.crashed"},
		{"desktop.web-browser", RelExpect, "crash-dialog"},
		{"desktop.web-browser", RelExpect, "browser.crash-page"},
		{"app.firefox", RelExpect, "crash-dialog"},
		{"crash-dialog", RelIsA, "desktop.dialog"},
		{"crash-dialog", RelIsA, "desktop.window"},
		{"crash-dialog", RelHasPart, "crash-dialog-message"},
		{"crash-dialog", RelHasPart, "crash-report-button"},
		{"crash-dialog", RelHasPart, "crash-restart-button"},
		{"crash-dialog", RelHasState, "state.crashed"},
		{"crash-dialog-message", RelIsA, CLabel},
		{"crash-report-button", RelIsA, "desktop.button"},
		{"crash-report-button", RelAffords, "act.click"},
		{"crash-restart-button", RelIsA, "desktop.button"},
		{"crash-restart-button", RelAffords, "act.click"},
	} {
		if !has(w.from, w.rel, w.to) {
			t.Errorf("missing edge %s -%s-> %s", w.from, w.rel, w.to)
		}
	}
	// The crashed-tab state is one part of the tab, not a duplicate edge.
	n := 0
	for _, e := range g.Out("browser.tab", RelHasState) {
		if e.To == "browser.tab-crashed" {
			n++
		}
	}
	if n != 1 {
		t.Errorf("browser.tab has %d has-state edges to browser.tab-crashed, want 1", n)
	}
}

// The crash page and its Restore This Tab button are recognized from the
// pixels of the words on them (no OCR: the letter reader reads the lines).
func TestCrashPageRecognizedFromPixels(t *testing.T) {
	img, restoreBox := crashPageScreen(t)
	s := newTestSpace(t)
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	obs.ReadText = true
	if err := s.ensureProber(context.Background(), obs, "pixel.letters", "desktop.label", "desktop.label"); err != nil {
		t.Fatal(err)
	}
	ev := s.NewEvaluator(obs)
	var page *Instance
	for _, in := range ev.Evaluate(context.Background(), "browser.crash-page", 4) {
		if in.Identified {
			page = in
			break
		}
	}
	if page == nil {
		t.Fatal("the crash page was not recognized from its words")
	}
	if c, _ := s.Graph().Get("browser.crash-page"); !c.Salient {
		t.Fatal("the crash page must be looked for on every full look")
	}
	btn := s.crashRestoreButton(context.Background(), s.NewEvaluator(obs), obs)
	if btn == nil {
		t.Fatal("the Restore This Tab button was not recognized")
	}
	if btn.Rect.IoU(restoreBox) < 0.4 {
		t.Fatalf("restore button at %v, want the Restore This Tab label at %v", btn.Rect, restoreBox)
	}
	if page.Rect.IoU(btn.Rect) > 0.2 {
		t.Fatalf("the button must be its own thing, not the page: page %v button %v", page.Rect, btn.Rect)
	}
}

// A crashed tab is restored the way a person would: the Restore This Tab
// button is clicked (not the sentence that mentions it) and the page loads.
func TestRecoverCrashedTabClicksRestore(t *testing.T) {
	crashImg, restoreBox := crashPageScreen(t)
	pageImg := crashedPageLoaded(t)
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{crashImg, pageImg}}
	act.advance = src.advance
	r := NewRunner(RunnerDeps{Space: s, TaskID: "crash-1", Request: "restore the tab", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond})
	// Shorten the light-look polls so the test is quick.
	if !r.recoverCrashedTab(context.Background(), nil) {
		t.Fatal("the crashed tab was not restored")
	}
	if len(act.clicks) != 1 {
		t.Fatalf("clicks = %v, want one click on Restore This Tab", act.clicks)
	}
	cx, cy := restoreBox.Center()
	if abs64(cx-act.clicks[0][0]) > restoreBox.W()/2 || abs64(cy-act.clicks[0][1]) > restoreBox.H()/2 {
		t.Fatalf("clicked (%d,%d), not the Restore This Tab label at %v", act.clicks[0][0], act.clicks[0][1], restoreBox)
	}
}

// While the engine is idle the crash watcher restores a crashed browser tab
// by itself; a running task does its own restoring and the watcher stays out
// of its way.
func TestCrashWatcherRestoresWhileIdle(t *testing.T) {
	crashImg, _ := crashPageScreen(t)
	pageImg := crashedPageLoaded(t)
	browserWindows := `{"windows":[{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","x":100,"y":100,"width":1000,"height":700}]}`
	s := newTestSpace(t)
	if !s.browserWindowOpen(browserWindows) {
		t.Fatal("a Firefox window must count as a browser window")
	}
	if s.browserWindowOpen(`{"windows":[{"id":9,"title":"Terminal - root@host: ~","class":"xfce4-terminal","type":"normal","width":700,"height":550}]}`) {
		t.Fatal("a terminal window is not a browser window")
	}
	act := &fakeActuator{}
	src := &frameSource{frames: []image.Image{crashImg, pageImg}}
	act.advance = src.advance
	capture := src.capture
	windows := func(context.Context) (string, error) { return browserWindows, nil }
	w := &crashWatch{}
	// A running task restores its own crash page: the idle watcher does nothing.
	s.tasksActive.Add(1)
	w.tick(context.Background(), s, capture, windows, act)
	s.tasksActive.Add(-1)
	if len(act.clicks) != 0 {
		t.Fatalf("the watcher must not act while a task runs: clicks = %v", act.clicks)
	}
	// Idle: the crash page is seen and Restore This Tab is clicked.
	w.tick(context.Background(), s, capture, windows, act)
	if len(act.clicks) != 1 {
		t.Fatalf("the idle watcher must restore the crashed tab: clicks = %v", act.clicks)
	}
	// No second look while the page is loading.
	w.cooldownUntil = time.Now().Add(time.Minute)
	w.tick(context.Background(), s, capture, windows, act)
	if len(act.clicks) != 1 {
		t.Fatalf("the watcher must wait for the page after a restore: clicks = %v", act.clicks)
	}
}
