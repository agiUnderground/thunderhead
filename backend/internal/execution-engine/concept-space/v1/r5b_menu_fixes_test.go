package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// r5b: follow-ups — "hover over X" names the thing hovered, and an entry name
// ("open system", "open multimedia") after a menu navigation stays an entry
// name: the previous subject is never appended to it (after "open
// applications menu->settings" it turned "hover over system" into "hover over
// system settings" and "open system" into "open system settings").
func TestR5bMenuFollowupsKeepEntryNames(t *testing.T) {
	g := SeedGraph()
	menuPrevs := []string{
		"open the applications menu",
		"open applications menu->settings",
		"open the applications menu and click settings",
	}
	for _, prev := range append([]string{"open settings"}, menuPrevs...) {
		for _, req := range []string{"hover over settings", "hover over system", "hover over multimedia"} {
			if eff, ok := CompleteFollowup(g, req, prev); ok {
				t.Fatalf("follow-up %q after %q was read as %q: a hover names the thing hovered", req, prev, eff)
			}
		}
	}
	for _, prev := range menuPrevs {
		for _, req := range []string{"open system", "open multimedia"} {
			if eff, ok := CompleteFollowup(g, req, prev); ok {
				t.Fatalf("follow-up %q after %q was read as %q: an entry of the open menu names itself", req, prev, eff)
			}
		}
	}
	// A pronoun still takes the previous subject.
	if eff, ok := CompleteFollowup(g, "hover over it", "open settings"); !ok || !strings.Contains(strings.ToLower(eff), "settings") {
		t.Fatalf("hover over it -> (%q, %v), want the previous subject", eff, ok)
	}
}

// r5b: the entry named is the line that IS the name ("Settings"), not a
// longer label that only starts with it ("Settings Manager"/"Settings
// Editor"): a submenu left open must not hijack which entry is hovered or
// clicked.
func TestR5bMenuEntryScorePrefersExactLabel(t *testing.T) {
	if got, want := menuEntryScore("Settings", "settings", nil), menuEntryScore("Settings Manager", "settings", nil); got <= want {
		t.Fatalf("literal score: Settings %d vs Settings Manager %d, want the exact line higher", got, want)
	}
	if got, want := menuEntryScore("Settings Manager", "settings manager", nil), menuEntryScore("Settings", "settings manager", nil); got <= want {
		t.Fatalf("literal score for 'settings manager': %d vs %d, want the exact line higher", got, want)
	}
	if got, want := menuEntryScore("Settings Editor", "settings", []string{"settings", "settings manager"}), menuEntryScore("Settings Manager", "settings", []string{"settings", "settings manager"}); got >= want {
		t.Fatalf("with a submenu open: Settings Editor %d vs Settings Manager %d, want the exact alias higher", got, want)
	}
}

// r5b: with the Settings submenu already open beside the applications menu,
// "hover over settings" moves the pointer onto the Settings row of the main
// menu (not the "Settings Manager" line of the submenu) and the submenu stays
// open.
func TestR5bHoverSettingsPrefersMenuEntryOverOpenSubmenu(t *testing.T) {
	raw := crashPageTestFont(t)
	sc := newSynthScreen(1920, 1080).withPanel().withApplicationsButton()
	img := sc.img
	main := Rect{0, 27, 320, 27 + 70 + 3*36}
	fill(img, main, color.RGBA{0xf7, 0xf7, 0xf7, 255})
	rects := map[string]Rect{}
	for i, name := range []string{"System", "Settings", "Help"} {
		rects[name] = drawTestLine(t, raw, img, 18, name, main.X0+40, main.Y0+30+i*36)
	}
	sub := Rect{330, 27, 650, 27 + 70 + 2*36}
	fill(img, sub, color.RGBA{0xf7, 0xf7, 0xf7, 255})
	for i, name := range []string{"Settings Manager", "Appearance"} {
		rects[name] = drawTestLine(t, raw, img, 18, name, sub.X0+40, sub.Y0+30+i*36)
	}
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) { return `{"windows":[]}`, nil }
	r := NewRunner(RunnerDeps{Space: s, TaskID: "r5b-hover-settings-submenu", Request: "hover over settings", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 10 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("hover over settings: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s), want completed", rep.status, rep.message)
	}
	if len(act.clicks) != 0 {
		t.Fatalf("a hover must not click: clicks = %v", act.clicks)
	}
	if len(act.moves) == 0 {
		t.Fatalf("moves = %v, want the pointer moved onto the Settings row of the main menu %v (not the submenu's Settings Manager %v)", act.moves, rects["Settings"], rects["Settings Manager"])
	}
	mx, my := act.moves[0][0], act.moves[0][1]
	lab := rects["Settings"]
	if !(my >= lab.Y0-8 && my <= lab.Y1+8 && mx >= main.X0 && mx <= main.X1) {
		t.Fatalf("move (%d,%d) is not on the Settings row of the main menu (label %v, menu %v); the submenu's Settings Manager is %v", mx, my, lab, main, rects["Settings Manager"])
	}
}

// r5b: a program asked for ("open settings") whose menu entry is a category
// (its submenu opens, no window) does not leak the half-open submenu into
// the next task: the menu is closed again when the task ends.
func TestR5bOpenSettingsCategoryClosesMenuAfterSubmenu(t *testing.T) {
	raw := crashPageTestFont(t)
	img1, rects := paintMenuScreen(t, raw, []string{"Falken", "Settings", "Help"})
	img2, _ := paintMenuScreen(t, raw, []string{"Accessibility", "Appearance", "Settings Manager"})
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img1, img2}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) { return `{"windows":[]}`, nil }
	r := NewRunner(RunnerDeps{Space: s, TaskID: "r5b-open-settings-category", Request: "open settings", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 10 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open settings: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s), want completed", rep.status, rep.message)
	}
	if len(act.clicks) == 0 || len(act.moves) == 0 {
		t.Fatalf("moves = %v clicks = %v, want the pointer moved into the entry then clicked", act.moves, act.clicks)
	}
	if !inMenuRow(rects["Settings"], act.moves[0][0], act.moves[0][1]) {
		t.Fatalf("move (%d,%d) is not on the Settings menu row %v", act.moves[0][0], act.moves[0][1], rects["Settings"])
	}
	// The submenu opened (the category), and the menu is put away again
	// (Escape) so nothing is left open for the next task.
	esc := false
	for _, k := range act.keys {
		if strings.EqualFold(k, "escape") || strings.EqualFold(k, "esc") {
			esc = true
		}
	}
	if !esc {
		t.Fatalf("keys = %v, want Escape to close the menu after the category submenu opened", act.keys)
	}
	if !strings.Contains(strings.ToLower(rep.detail), "submenu opened") {
		t.Fatalf("detail = %q, want the submenu opening reported", rep.detail)
	}
}

// r5b: "hover over multimedia" on an open menu that lists no such entry says
// so honestly (no blank "no usable way" after the other ways fail).
func TestR5bHoverMissingEntrySaysMenuHasNoSuchEntry(t *testing.T) {
	raw := crashPageTestFont(t)
	img, _ := paintMenuScreen(t, raw, []string{"Settings", "System", "Help"})
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) { return `{"windows":[]}`, nil }
	r := NewRunner(RunnerDeps{Space: s, TaskID: "r5b-hover-multimedia", Request: "hover over multimedia", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("hover over multimedia: %v", err)
	}
	if rep.status != executionengine.StatusBroken {
		t.Fatalf("status = %s (%s), want broken", rep.status, rep.message)
	}
	if !strings.Contains(strings.ToLower(rep.detail), "the open menu has no multimedia entry") {
		t.Fatalf("detail = %q, want the open menu named as lacking the entry", rep.detail)
	}
	if len(act.moves) != 0 {
		t.Fatalf("moves = %v, want no pointer move for an entry the menu does not list", act.moves)
	}
}
