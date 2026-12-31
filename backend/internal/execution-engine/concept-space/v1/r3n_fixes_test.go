package conceptspace

import (
	"context"
	"image"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// "open a terminal and a text editor": the action of the first clause carries
// onto the second thing — two steps, each opening its own program, never one
// step that drops the first program.
func TestOpenTwoProgramsInOneRequest(t *testing.T) {
	g := SeedGraph()
	clauses := Clauses("open a terminal and a text editor")
	if len(clauses) != 2 {
		t.Fatalf("clauses = %q, want two steps", clauses)
	}
	if clauses[0] != "open a terminal" || clauses[1] != "open a text editor" {
		t.Fatalf("clauses = %q, want [open a terminal, open a text editor]", clauses)
	}
	for i, want := range []string{"desktop.terminal", "desktop.text-editor"} {
		res := ResolveLocalCtx(g, clauses[i], ResolveContext{Whole: "open a terminal and a text editor"})
		if res == nil || res.ActionID != "act.open" || res.ActOn != want {
			t.Fatalf("clause %q → %+v, want act.open on %s", clauses[i], res, want)
		}
	}
	// A second clause that is a task of its own is left alone, and so is a
	// placement of the two things.
	for text, want := range map[string][]string{
		"open a terminal and type ls":                    {"open a terminal", "type ls"},
		"open a terminal and a python shell":             {"open a terminal", "open a python shell"},
		"close the terminal and the file manager":        {"close the terminal", "close the file manager"},
		"open the file manager and create a folder here": {"open the file manager", "create a folder here"},
	} {
		got := Clauses(text)
		if len(got) != len(want) {
			t.Errorf("%q → %q, want %q", text, got, want)
			continue
		}
		for i := range want {
			if got[i] != want[i] {
				t.Errorf("%q[%d] = %q, want %q", text, i, got[i], want[i])
			}
		}
	}
}

// The letter reader's misreads of a menu entry ("Terrninal Emulator") still
// name the program; a different word does not.
func TestWordSimilarForMenuEntries(t *testing.T) {
	for _, c := range []struct {
		read, want string
		ok         bool
	}{
		{"Terrninal", "terminal", true},
		{"tbrrninal", "terminal", true},
		{"terminal", "terminal", true},
		{"Fi1e", "file", true},
		{"Manager", "manager", true},
		{"help", "terminal", false},
		{"log", "terminal", false},
	} {
		if got := wordSimilar(c.read, c.want); got != c.ok {
			t.Errorf("wordSimilar(%q, %q) = %v, want %v", c.read, c.want, got, c.ok)
		}
	}
	if !containsSimilarPhrase([]string{"run", "Terrninal", "Emulator"}, []string{"terminal"}) {
		t.Fatal("a misread two-word entry should still name the terminal")
	}
	if containsSimilarPhrase([]string{"log", "out"}, []string{"terminal"}) {
		t.Fatal("an unrelated entry must not name the terminal")
	}
}

// The menu's read texts drifting by a line between two frames is the letter
// reader's noise, not a submenu: only a replaced list counts as one.
func TestSubmenuTextsChanged(t *testing.T) {
	before := map[string]bool{"run program": true, "terminal emulator": true, "file manager": true, "settings": true}
	noise := map[string]bool{"run program": true, "terrninal emulator": true, "file manager": true, "settings": true}
	if submenuTextsChanged(before, noise) {
		t.Fatal("one line read differently is not a submenu")
	}
	sub := map[string]bool{"general": true, "privacy": true, "about": true}
	if !submenuTextsChanged(before, sub) {
		t.Fatal("a replaced list is a submenu")
	}
	if submenuTextsChanged(before, before) {
		t.Fatal("an unchanged menu is not a submenu")
	}
}

// "open a terminal" while the applications menu is open: the terminal's own
// entry in the menu is clicked (the pointer moved into the item first) and
// the window the click opened is the confirmation.
func TestOpenTerminalFromOpenApplicationsMenu(t *testing.T) {
	raw := crashPageTestFont(t)
	img, rects := paintMenuScreen(t, raw, []string{"Run Program...", "Terminal Emulator", "File Manager"})
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img, img, img}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) {
		if src.acted == 0 {
			return `{"windows":[]}`, nil
		}
		return `{"windows":[{"id":42,"title":"Terminal - root@host: /app","class":"Xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":27,"width":900,"height":600,"active":true}]}`, nil
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "r3n-menu-term", Request: "open a terminal", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open a terminal: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s), want completed", rep.status, rep.message)
	}
	if len(act.clicks) == 0 || !inMenuRow(rects["Terminal Emulator"], act.clicks[0][0], act.clicks[0][1]) {
		for _, ev := range r.ep.Timeline {
			if ev.Type == "explore" || ev.Type == "act" || ev.Type == "judge" {
				t.Logf("  %s %s | %s", ev.Type, ev.Concept, ev.Note)
			}
		}
		t.Fatalf("clicks = %v, detail=%q, want a click inside the Terminal Emulator menu row %v", act.clicks, rep.detail, rects["Terminal Emulator"])
	}
	if len(act.moves) == 0 || act.moves[0][0] != act.clicks[0][0] || act.moves[0][1] != act.clicks[0][1] {
		t.Fatalf("moves = %v clicks = %v, want the pointer moved into the entry then clicked", act.moves, act.clicks)
	}
	if !strings.Contains(rep.detail, "Terminal") {
		t.Fatalf("detail = %q, want the opened window named", rep.detail)
	}
}

// A click on a menu entry that opens nothing (the menu stayed open, its text
// only read differently) is not a success: the normal ways run instead of
// reporting a submenu that never opened.
func TestMenuEntryClickNoiseIsNotSuccess(t *testing.T) {
	raw := crashPageTestFont(t)
	img1, _ := paintMenuScreen(t, raw, []string{"Run Program...", "Terminal` Emulator", "Help"})
	img2, _ := paintMenuScreen(t, raw, []string{"Run Program...", "Terminal Emulator", "Help"})
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img1, img2}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) { return `{"windows":[]}`, nil }
	r := NewRunner(RunnerDeps{Space: s, TaskID: "r3n-menu-noise", Request: "settings submenu", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 3 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("settings submenu: %v", err)
	}
	if rep.status == executionengine.StatusCompleted && strings.Contains(rep.message, "submenu opened") {
		t.Fatalf("one line read differently was reported as a submenu: %s", rep.message)
	}
}

// The applications menu the window manager lists as a popup (an x11 menu
// layer) is also read as a window by the pixels: the pixel "window" is that
// menu, not a window behind it. Kept apart, the menu layer lay above it and
// every label inside the menu counted as covered by the menu itself (an
// unreadable menu).
func TestPixelWindowOnX11MenuFoldsIntoTheMenuLayer(t *testing.T) {
	img := newSynthScreen(1920, 1080).withPanel().img
	wj := layerTestX11(x11Window{ID: 42, Class: "Xfce4-panel", Instance: "xfce4-panel", Type: "popup_menu", X: -6, Y: 22, Width: 185, Height: 274, StackRank: 3, OverrideRedirect: true, Desktop: 0})
	obs := layerTestObs(img, wj, image.Pt(5, 5))
	obs.Add(&Evidence{ConceptID: CWindow, ProberID: "pixel.cover", Conf: 0.88, Rect: Rect{0, 27, 176, 289}})
	m := obs.Layers()
	menu := layerByWindow(t, m, 42)
	if menu.Kind != LayerContextMenu {
		t.Fatalf("the x11 popup is a %s layer, want a context menu", menu.Kind)
	}
	for _, l := range m.Layers {
		if l.Kind == LayerWindow && l.Rect.IoU(Rect{0, 27, 176, 289}) >= 0.5 {
			t.Fatalf("a pixel window layer was left over the menu: %v", layerSummary(m))
		}
	}
	if rects := menuRectsOf(obs); len(rects) == 0 {
		t.Fatalf("the open menu is not found on screen: %v", layerSummary(m))
	}
}
