package conceptspace

import (
	"context"
	"image"
	"strings"
	"testing"

	executionengine "thunderhead/internal/execution-engine"
)

// "unmaximize the window": the maximized window is restored through the
// window manager by its id — its own maximized state is removed and read
// back, never a pixel button that could be the shade or the close button.
func TestRestoreWindowUnmaximizesThroughTheWM(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	w := d.add(&wdWin{id: 61, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{0, 27, 1920, 1056}, maximized: true, saved: Rect{0, 27, 827, 544}, active: true})
	rep, act, _ := runWD(t, d, "unmaximize the window")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if w.maximized || w.fullscreen {
		t.Fatalf("the window is still maximized")
	}
	if w.rect != (Rect{0, 27, 827, 544}) {
		t.Fatalf("window = %v, want its restored 827x517 at 0,27", w.rect)
	}
	if len(act.clicks) != 0 {
		t.Fatalf("restoring clicked the screen (%v): it is a window-manager state change", act.clicks)
	}
	if !strings.Contains(strings.ToLower(rep.detail), "no longer maximized") {
		t.Fatalf("detail = %q, want it to say the window is no longer maximized", rep.detail)
	}
}

// "maximize the window" on a window that already fills the screen leaves it
// alone: clicking its maximize button would toggle it back to its old size.
func TestMaximizeAlreadyMaximizedWindowIsNoOp(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	w := d.add(&wdWin{id: 62, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{0, 27, 1920, 1056}, maximized: true, active: true})
	rep, act, _ := runWD(t, d, "maximize the window")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if !w.maximized {
		t.Fatalf("the maximized window was toggled back to %v", w.rect)
	}
	if len(act.clicks) != 0 {
		t.Fatalf("a window already maximized was clicked (%v)", act.clicks)
	}
	if !strings.Contains(strings.ToLower(rep.detail), "already maximized") {
		t.Fatalf("detail = %q, want it to say the window was already maximized", rep.detail)
	}
}

// "maximize the window" on a small window: maximized through the window
// manager by id (its own maximize button need not be readable) and confirmed
// from the window manager's state.
func TestMaximizeSmallWindowThroughTheWM(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	w := d.add(&wdWin{id: 63, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{10, 85, 827, 568}, noButtons: true, active: true})
	rep, _, _ := runWD(t, d, "maximize the window")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if !w.maximized {
		t.Fatalf("the window was not maximized: %v", w.rect)
	}
	if w.rect != (Rect{0, 27, 1920, 1053}) {
		t.Fatalf("window = %v, want the work area (0,27) 1920x1026", w.rect)
	}
}

// The "no longer maximized" expectation follows the window by its
// window-manager id: after a restore the window is much smaller than the
// maximized rectangle, so an overlap test against the old rect would miss it.
func TestUnmaximizedExpectationCarriesTheWindowID(t *testing.T) {
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, Request: "unmaximize the window", NoSentinel: true})
	w := x11Window{ID: 64, Title: "Terminal - root@host: ~", Class: "Xfce4-terminal", Instance: "xfce4-terminal", Type: "normal",
		X: 0, Y: 27, Width: 1920, Height: 1053, Active: true}
	inst := x11Instance(w)
	res := &Resolution{ConceptID: CWindow, ConceptName: "window", ActionID: "act.restore", ActionName: "restore", ActOn: CWindow}
	plan := Plan{Goal: "act.restore", Primitive: "act.click", Target: "desktop.window-button.maximize", Scope: CWindow}
	var got *ExpectationState
	for _, e := range r.expectations(res, plan, inst) {
		if e.Relation == "unmaximized" {
			got = e
		}
	}
	if got == nil {
		t.Fatalf("no unmaximized expectation: %v", r.expectations(res, plan, inst))
	}
	if got.WindowID != 64 {
		t.Fatalf("unmaximized expectation window id = %d, want 64 (the restored window is smaller than the old rect)", got.WindowID)
	}
}

// "close the left terminal window" when that window lies wholly under the
// other one: it is closed through the window manager — by its own id, never a
// click that would land on the window covering it.
func TestCloseCoveredNamedWindowClosesItByWMID(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	cover := d.add(&wdWin{id: 71, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{0, 27, 1920, 1053}, active: true})
	d.add(&wdWin{id: 72, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{16, 295, 843, 812}})
	rep, _, _ := runWD(t, d, "close the left terminal window")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if d.byID(72) != nil {
		t.Fatalf("the covered left terminal window was not closed")
	}
	if d.byID(71) == nil {
		t.Fatalf("the covering terminal window was closed instead: only the named window may be closed")
	}
	_ = cover
}

// "close all windows except the terminal": the kept program's windows are not
// counted as ones left to close; every other window is.
func TestCloseAllExceptKeepsTheNamedProgram(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	d.add(&wdWin{id: 81, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{0, 27, 960, 1053}, active: true})
	d.add(&wdWin{id: 82, title: "root - Thunar", class: "Thunar", instance: "thunar",
		rect: Rect{960, 27, 1920, 1053}})
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, TaskID: "except", Request: "close all windows except the terminal", NoSentinel: true,
		Capture: func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows: func(ctx context.Context) (string, error) { return d.windowsJSON(), nil }})
	obs := r.observe(context.Background(), true)
	res := &Resolution{ConceptID: "desktop.terminal", ConceptName: "terminal", ActionID: "act.close-all", ActionName: "close everything", ActOn: "desktop.terminal"}
	if n := r.remainingWindowsFor(context.Background(), obs, res, "", "", "act.close-all", "desktop.terminal"); n != 1 {
		t.Fatalf("windows left to close with the terminal kept = %d, want 1 (the file manager only)", n)
	}
	if n := r.remainingWindowsFor(context.Background(), obs, res, "", "", "act.close-all"); n != 2 {
		t.Fatalf("windows left to close (plain close-all) = %d, want 2", n)
	}
	if !saysExcept("close all windows except the terminal") || saysExcept("close all windows") {
		t.Fatalf("saysExcept misreads the request")
	}
}
