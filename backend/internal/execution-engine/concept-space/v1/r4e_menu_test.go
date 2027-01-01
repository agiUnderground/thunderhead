package conceptspace

import (
	"context"
	"image"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// A follow-up that names an entry of the menu the previous request opened
// ("open multimedia" after "open the applications menu") is about that
// entry: the previous subject must not be appended ("open multimedia
// applications menu" would reopen the menu instead of acting on its entry).
// A bare action ("open") and a pronoun ("close it") still take the subject.
func TestR4eMenuEntryFollowupKeepsEntryAsEntry(t *testing.T) {
	g := SeedGraph()
	prev := "open the applications menu"
	for _, req := range []string{"open multimedia", "open system", "hover over system", "click multimedia"} {
		if eff, ok := CompleteFollowup(g, req, prev); ok {
			t.Fatalf("follow-up %q read as %q: an entry of the open menu is not the menu itself", req, eff)
		}
	}
	if eff, ok := CompleteFollowup(g, "open", prev); !ok || eff != "open applications menu" {
		t.Fatalf("bare action %q → (%q, %v), want the previous menu", "open", eff, ok)
	}
	if eff, ok := CompleteFollowup(g, "close it", prev); !ok || !strings.Contains(eff, "applications menu") {
		t.Fatalf("pronoun %q → (%q, %v), want the previous menu", "close it", eff, ok)
	}
	// "hover over X" names X, not the calculator's divide button ("over" is
	// one of its aliases).
	res := ResolveLocal(g, "hover over system")
	if res == nil || res.ActionID != "act.move" || res.Params["hover"] != true {
		t.Fatalf("hover over system = %+v, want a hover", res)
	}
	if res.ConceptID == "desktop.button-op-divide" || res.ActOn == "desktop.button-op-divide" {
		t.Fatalf("hover over system resolved to the divide button: %+v", res)
	}
}

// "open multimedia" with the applications menu open (the entry is not a
// concept of the graph): the entry is read from the menu's lines, the pointer
// is moved onto it and it is clicked — the submenu opens.
func TestR4eMenuEntryByNameOpensSubmenu(t *testing.T) {
	raw := crashPageTestFont(t)
	img1, rects := paintMenuScreen(t, raw, []string{"Multimedia", "Settings", "Help"})
	img2, _ := paintMenuScreen(t, raw, []string{"Video", "Audio", "Subtitles"})
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img1, img2}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) { return `{"windows":[]}`, nil }
	r := NewRunner(RunnerDeps{Space: s, TaskID: "r4e-multimedia", Request: "open multimedia", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open multimedia: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s), want completed", rep.status, rep.message)
	}
	if len(act.moves) == 0 || len(act.clicks) == 0 {
		t.Fatalf("moves = %v clicks = %v, want the pointer moved into the entry then clicked", act.moves, act.clicks)
	}
	mx, my := act.moves[0][0], act.moves[0][1]
	cx, cy := act.clicks[0][0], act.clicks[0][1]
	if !inMenuRow(rects["Multimedia"], mx, my) || !inMenuRow(rects["Multimedia"], cx, cy) {
		t.Fatalf("move (%d,%d) / click (%d,%d) are not on the Multimedia menu row %v", mx, my, cx, cy, rects["Multimedia"])
	}
}

// "hover over system" with the menu open: the pointer is moved onto the
// System entry (by the name read in the menu) and rests there; the menu
// stays open and nothing is clicked.
func TestR4eMenuEntryByNameHoverKeepsPointerOnEntry(t *testing.T) {
	raw := crashPageTestFont(t)
	img, rects := paintMenuScreen(t, raw, []string{"Multimedia", "System", "Help"})
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) { return `{"windows":[]}`, nil }
	r := NewRunner(RunnerDeps{Space: s, TaskID: "r4e-hover-system", Request: "hover over system", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("hover over system: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s), want completed", rep.status, rep.message)
	}
	if len(act.clicks) != 0 {
		t.Fatalf("a hover must not click: clicks = %v", act.clicks)
	}
	if len(act.moves) == 0 || !inMenuRow(rects["System"], act.moves[0][0], act.moves[0][1]) {
		t.Fatalf("moves = %v, want the pointer moved onto the System menu row %v", act.moves, rects["System"])
	}
}

// Parking the pointer away while a popup menu is open in the X server would
// close the menu on a shell that follows the pointer: the pointer stays put.
func TestR4eParkCursorSkipsWhilePopupMenuOpen(t *testing.T) {
	old := hostPopupMenuOpen
	hostPopupMenuOpen = func() bool { return true }
	defer func() { hostPopupMenuOpen = old }()

	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, TaskID: "r4e-park", NoSentinel: true, Actuator: &fakeActuator{}, Cursor: func() (image.Point, bool) { return image.Pt(100, 100), true }})
	r.hostActuator = true
	r.parkCursor(context.Background())
	if r.parkedAt != (image.Point{}) {
		t.Fatalf("the pointer was parked at %v while a popup menu was open", r.parkedAt)
	}
	if len(r.ep.Timeline) == 0 || !strings.Contains(r.ep.Timeline[len(r.ep.Timeline)-1].Note, "popup menu is open") {
		t.Fatalf("timeline = %+v, want the skip noted", r.ep.Timeline)
	}
}
