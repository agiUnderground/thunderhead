package conceptspace

import (
	"image"
	"image/color"
	"testing"
)

// "move one terminal to the left and one to the right": the second clause
// names only the thing and the side. The placement verb of the step before
// carries over, so the clause is a move to the right side and not a press of
// the arrow key ("terminal to the right" alone resolves to act.key).
func TestCarriedPlacementClause(t *testing.T) {
	s := newTestSpace(t)
	req := "move one terminal to the left and one to the right"
	clauses := Clauses(req)
	if len(clauses) != 2 {
		t.Fatalf("clauses of %q = %q, want 2", req, clauses)
	}
	first := ResolveLocal(s.graph, clauses[0])
	if first == nil || first.ActionID != "act.move" {
		t.Fatalf("first clause %q resolved to %+v, want act.move", clauses[0], first)
	}
	second := replacePronoun(clauses[1], "terminal")
	if r := ResolveLocal(s.graph, second); r == nil || r.ActionID != "act.key" {
		t.Fatalf("clause %q alone resolved to %+v, want the arrow key (the premise of this fix)", second, r)
	}
	got, ok := carriedPlacementClause(s.graph, second, first, req)
	if !ok {
		t.Fatalf("carriedPlacementClause(%q) did not carry the placement", second)
	}
	r := ResolveLocal(s.graph, got)
	if r == nil || r.ActionID != "act.move" {
		t.Fatalf("%q resolved to %+v, want act.move", got, r)
	}
	if c, _ := r.Params["corner"].(string); c != "right-center" {
		t.Fatalf("%q corner = %v, want right-center", got, r.Params["corner"])
	}
	if r.ActOn != "desktop.terminal" {
		t.Fatalf("%q actOn = %q, want desktop.terminal", got, r.ActOn)
	}

	// A clause that says the key itself is left alone.
	if _, ok := carriedPlacementClause(s.graph, "press right", first, req); ok {
		t.Fatal("a press clause must not be rewritten into a placement")
	}
	// Without a placement step before, nothing is carried.
	if _, ok := carriedPlacementClause(s.graph, second, nil, req); ok {
		t.Fatal("no placement before: nothing to carry")
	}
	open := ResolveLocal(s.graph, "open a terminal")
	if _, ok := carriedPlacementClause(s.graph, second, open, req); ok {
		t.Fatal("a non-placement step before must not carry a placement")
	}
}

// A maximized file manager on a light desktop is a visible application
// window, not a lock screen: the window manager lists a normal window that
// covers the screen. (The lock screen prober runs before the pixel window
// evidence exists, so the window list has to rule it out.)
func TestMaximizedWindowIsNotALockScreen(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).img
	fill(img, Rect{0, 27, 1920, 1053}, color.RGBA{0xff, 0xff, 0xff, 255})
	wins := `{"windows":[{"id":7,"title":"root - Thunar","class":"Thunar","instance":"thunar","type":"normal","x":0,"y":27,"width":1920,"height":1026,"active":true,"state":["MAXIMIZED_HORZ","MAXIMIZED_VERT"]}]}`
	obs := s.NewObservation(img, wins, image.Pt(960, 540), true, 0)
	obs.ReadText = true
	// A big label in the middle (a file name in the window) does not make it
	// a lock screen's clock either.
	obs.Add(&Evidence{ConceptID: "desktop.label", ProberID: "pixel.text", Conf: 0.8, Rect: Rect{886, 649, 1172, 680}, Details: map[string]any{"text": "Downloads"}})
	if evs := probe(t, &lockScreenProber{}, obs, Scope{Space: s, ConceptID: "de.lock-screen"}); len(evs) != 0 {
		t.Fatalf("a maximized file manager window was taken for a lock screen: %+v", evs)
	}
	// A locker window listed by the window manager is still a lock screen.
	locked := `{"windows":[{"id":9,"title":"kscreenlocker_greet","class":"kscreenlocker_greet","instance":"kscreenlocker_greet","type":"normal","x":0,"y":0,"width":1920,"height":1080,"active":true,"state":[]}]}`
	obs2 := s.NewObservation(img, locked, image.Pt(960, 540), true, 0)
	if evs := probe(t, &lockScreenProber{}, obs2, Scope{Space: s, ConceptID: "de.lock-screen"}); len(evs) == 0 {
		t.Fatal("a locker window was not taken for a lock screen")
	}
}
