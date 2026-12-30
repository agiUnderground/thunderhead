package conceptspace

import (
	"context"
	"fmt"
	"image"
	"image/color"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// browserX11JSON is the window-manager list of one browser window.
func browserX11JSON(id uint32, title, class string, active bool, w Rect) string {
	return fmt.Sprintf(`{"windows":[{"id":%d,"title":%q,"class":%q,"instance":%q,"type":"normal","x":%d,"y":%d,"width":%d,"height":%d,"active":%t,"state":[]}]}`,
		id, title, class, class, w.X0, w.Y0, w.W(), w.H(), active)
}

// paintBrowserScreen draws a browser window with a title bar, a tab strip of
// real-text tab labels (the letter reader reads them) and a toolbar with the
// address bar.
func paintBrowserScreen(t *testing.T, raw []byte, tabs []string, title, url string) (*image.RGBA, map[string]Rect) {
	t.Helper()
	sc := newSynthScreen(1920, 1080)
	img := sc.img
	win := Rect{200, 100, 1700, 900}
	fill(img, win, color.RGBA{0xf2, 0xf2, 0xf2, 255})
	fill(img, Rect{win.X0, win.Y0, win.X1, win.Y0 + 28}, color.RGBA{0xc8, 0xc8, 0xc8, 255})
	drawTestLine(t, raw, img, 16, title, win.X0+win.W()/2-60, win.Y0+5)
	rects := map[string]Rect{}
	x := win.X0 + 24
	for _, name := range tabs {
		r := drawTestLine(t, raw, img, 16, name, x, win.Y0+36)
		rects[name] = r
		x = r.X1 + 70
		drawTestLine(t, raw, img, 12, "x", x, win.Y0+40)
		x += 90
	}
	drawTestLine(t, raw, img, 14, url, win.X0+400, win.Y0+72)
	fill(img, Rect{win.X0 + 10, win.Y0 + 100, win.X1 - 10, win.Y1 - 10}, color.RGBA{0xfa, 0xfa, 0xfa, 255})
	return img, rects
}

// "close browser tab" (and "close the tab" with a browser open) is the
// browser's own tab, closed as a tab (act.close-tab) — never the generic
// desktop tab and never the browser window.
func TestCloseBrowserTabResolvesToTheBrowsersTab(t *testing.T) {
	g := SeedGraph()
	browserOnScreen := ResolveContext{OnScreen: func(id string) bool {
		switch id {
		case "browser.tab", "browser.tab-bar", "desktop.web-browser":
			return true
		}
		return false
	}}
	for _, req := range []string{"close browser tab", "close the browser tab", "close the tab", "close this tab", "close tab"} {
		for _, rc := range []ResolveContext{browserOnScreen, {Site: "kernel.org"}, {}} {
			res := ResolveLocalCtx(g, req, rc)
			if res == nil {
				t.Fatalf("%q -> nil", req)
			}
			if res.ConceptID != "browser.tab" && !g.IsA(res.ConceptID, "browser.tab") {
				t.Fatalf("%q (ctx=%+v) resolved to %s, want the browser's tab", req, rc, res.ConceptID)
			}
			if res.ActionID != "act.close-tab" {
				t.Fatalf("%q resolved to action %s, want act.close-tab (closing the tab, not the window)", req, res.ActionID)
			}
		}
	}
	// The browser tab has its own aliases and its own way: Ctrl+W.
	if c, ok := g.Get("browser.tab"); !ok || !containsString(c.Aliases, "browser tab") {
		t.Fatalf("browser.tab must be named by its own words: %+v", c)
	}
	if len(PlansForTest(g, "act.close-tab", "browser.tab")) == 0 {
		t.Fatal("browser.tab has no way to close a tab (act.close-tab)")
	}
}

// PlansForTest lists the plans for goal on target.
func PlansForTest(g *Graph, goal, target string) []string {
	var out []string
	for _, e := range g.Out(goal, RelMeans) {
		out = append(out, e.To)
	}
	return out
}

// The browser chrome prober reads the tab strip from the pixels: one tab per
// tab label, not the toolbar row, not the window title, not the close marks.
func TestBrowserTabStripReadFromPixels(t *testing.T) {
	raw := crashPageTestFont(t)
	img2, _ := paintBrowserScreen(t, raw, []string{"Example Domain", "Wikipedia"}, "Wikipedia - Falkon", "https://example.com/")
	img1, _ := paintBrowserScreen(t, raw, []string{"Wikipedia"}, "Wikipedia - Falkon", "https://example.com/")
	s := newTestSpace(t)
	wr := Rect{200, 100, 1700, 900}
	wj := browserX11JSON(7, "Wikipedia - Falkon", "falkon", true, wr)
	obs2 := s.NewObservation(img2, wj, image.Pt(960, 540), true, 0)
	obs2.ReadText = true
	r := &Runner{s: s}
	tabs2 := r.browserTabRects(context.Background(), obs2, wr)
	if len(tabs2) != 2 {
		t.Fatalf("tabs read = %d (%v), want 2", len(tabs2), tabs2)
	}
	obs1 := s.NewObservation(img1, wj, image.Pt(960, 540), true, 0)
	obs1.ReadText = true
	tabs1 := r.browserTabRects(context.Background(), obs1, wr)
	if len(tabs1) != 1 {
		t.Fatalf("tabs read = %d (%v), want 1", len(tabs1), tabs1)
	}
	// The tab strip itself is on screen: the browser's context for "close the tab".
	if len(obs2.Evidence("browser.tab-bar")) == 0 {
		t.Fatal("no tab strip evidence")
	}
}

// Closing a browser tab: the browser is focused if needed, Ctrl+W is sent,
// and the tab strip is measured again — 2 tabs becoming 1 confirms it.
func TestCloseBrowserTabClosesAndVerifies(t *testing.T) {
	raw := crashPageTestFont(t)
	wr := Rect{200, 100, 1700, 900}
	img2, _ := paintBrowserScreen(t, raw, []string{"Example Domain", "Wikipedia"}, "Wikipedia - Falkon", "https://example.com/")
	img1, _ := paintBrowserScreen(t, raw, []string{"Wikipedia"}, "Wikipedia - Falkon", "https://example.com/")
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img2, img1}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) {
		if src.acted == 0 {
			return browserX11JSON(7, "Wikipedia - Falkon", "falkon", true, wr), nil
		}
		return browserX11JSON(7, "Example Domain - Falkon", "falkon", true, wr), nil
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "tab1", Request: "close the tab", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 10 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("close the tab: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s), want completed", rep.status, rep.message)
	}
	if len(act.keys) != 1 || act.keys[0] != "ctrl+w" {
		t.Fatalf("keys = %v, want [ctrl+w]", act.keys)
	}
	if len(act.clicks) != 0 {
		t.Fatalf("the active browser needs no focus click: clicks = %v", act.clicks)
	}
	found := false
	for _, e := range r.Episode().Expectations {
		if e.Relation == "tab-closed" && e.Status == "met" {
			found = true
		}
	}
	if !found {
		t.Fatalf("expectations = %+v, want the tab-closed expectation met", r.Episode().Expectations)
	}
	if !strings.Contains(rep.detail, "1 tab(s) instead of 2") {
		t.Fatalf("detail = %q, want the tab strip count 2 → 1", rep.detail)
	}
}

// A Ctrl+W that changes nothing (the tab is still there) is a failure: the
// engine must never report the tab closed when the strip still shows it.
func TestCloseBrowserTabFailsWhenTheTabStays(t *testing.T) {
	raw := crashPageTestFont(t)
	wr := Rect{200, 100, 1700, 900}
	img, _ := paintBrowserScreen(t, raw, []string{"Example Domain", "Wikipedia"}, "Wikipedia - Falkon", "https://example.com/")
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img, img}} // nothing closes
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) {
		return browserX11JSON(7, "Wikipedia - Falkon", "falkon", true, wr), nil
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "tab2", Request: "close the tab", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 6 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("close the tab: %v", err)
	}
	if rep.status == executionengine.StatusCompleted {
		t.Fatalf("the tab is still on screen but the task reported %s: %s", rep.status, rep.message)
	}
	if rep.status != executionengine.StatusBroken {
		t.Fatalf("status = %s, want broken", rep.status)
	}
	if !strings.Contains(rep.detail, "still shows 2 tab(s)") {
		t.Fatalf("detail = %q, want it to say the tab did not close", rep.detail)
	}
	// The engine must not have sent Escape or another key that tries to
	// "close" the browser window in place of the tab.
	for _, k := range act.keys {
		if k != "ctrl+w" {
			t.Fatalf("unexpected key %q", k)
		}
	}
}

// An inactive browser window is focused first (the pointer goes into its tab
// strip / title bar), then Ctrl+W closes the tab.
func TestCloseBrowserTabFocusesInactiveBrowser(t *testing.T) {
	raw := crashPageTestFont(t)
	wr := Rect{200, 100, 1700, 900}
	img2, _ := paintBrowserScreen(t, raw, []string{"Example Domain", "Wikipedia"}, "Wikipedia - Falkon", "https://example.com/")
	img1, _ := paintBrowserScreen(t, raw, []string{"Wikipedia"}, "Wikipedia - Falkon", "https://example.com/")
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img2, img1}}
	act.advance = func() {
		if len(act.keys) > 0 {
			src.advance()
		}
	}
	windows := func(ctx context.Context) (string, error) {
		return browserX11JSON(7, "Wikipedia - Falkon", "falkon", false, wr), nil
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "tab3", Request: "close browser tab", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("close browser tab: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s)", rep.status, rep.message)
	}
	if len(act.clicks) == 0 {
		t.Fatalf("the inactive browser was not focused: clicks = %v", act.clicks)
	}
	cx, cy := act.clicks[0][0], act.clicks[0][1]
	if !wr.ContainsPoint(cx, cy) {
		t.Fatalf("focus click (%d,%d) is outside the browser window %v", cx, cy, wr)
	}
	if len(act.keys) != 1 || act.keys[0] != "ctrl+w" {
		t.Fatalf("keys = %v, want [ctrl+w]", act.keys)
	}
}

// When no browser window is open, closing a browser tab fails honestly.
func TestCloseBrowserTabWithoutBrowserFails(t *testing.T) {
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	img := newSynthScreen(1920, 1080).img
	src := &frameSource{frames: []image.Image{img}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) { return `{"windows":[]}`, nil }
	r := NewRunner(RunnerDeps{Space: s, TaskID: "tab4", Request: "close browser tab", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond})
	if err := r.Run(context.Background()); err != nil {
		t.Fatal(err)
	}
	if rep.status == executionengine.StatusCompleted {
		t.Fatalf("reported success with no browser open: %s", rep.message)
	}
	if !strings.Contains(rep.detail, "no browser window") {
		t.Fatalf("detail = %q", rep.detail)
	}
	if len(act.keys) != 0 {
		t.Fatalf("keys sent without a browser: %v", act.keys)
	}
}
