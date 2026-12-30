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

// paintMenuScreen paints the applications menu open under the panel's button,
// with real-text entries the letter reader reads (a "Settings" entry names
// the settings program).
func paintMenuScreen(t *testing.T, raw []byte, entries []string) (*image.RGBA, map[string]Rect) {
	t.Helper()
	sc := newSynthScreen(1920, 1080).withPanel().withApplicationsButton()
	img := sc.img
	menu := Rect{0, 27, 320, 27 + 70 + len(entries)*36}
	fill(img, menu, color.RGBA{0xf7, 0xf7, 0xf7, 255})
	rects := map[string]Rect{}
	for i, name := range entries {
		r := drawTestLine(t, raw, img, 18, name, menu.X0+40, menu.Y0+30+i*36)
		rects[name] = r
	}
	return img, rects
}

// inMenuRow reports whether a point lies on the menu row of a drawn entry
// (the menu items span the whole menu width, at the label's height).
func inMenuRow(label Rect, x, y int) bool {
	return y >= label.Y0-6 && y <= label.Y1+6 && x >= 0 && x <= 320
}

// "settings submenu" (the clause after "open applications menu") is opening
// the Settings entry of the open menu — never closing the menu.
func TestSettingsSubmenuClauseResolution(t *testing.T) {
	g := SeedGraph()
	whole := "open applications menu and then settings submenu"
	clauses := Clauses(whole)
	if len(clauses) != 2 {
		t.Fatalf("clauses = %q", clauses)
	}
	res := ResolveLocalCtx(g, clauses[1], ResolveContext{Whole: whole})
	if res == nil {
		t.Fatalf("%q -> nil", clauses[1])
	}
	if res.ActionID == "act.close" {
		t.Fatalf("%q resolved to %s (%s): the submenu is opened, not closed", clauses[1], res.ConceptID, res.ActionID)
	}
	if res.ActionID != "act.open" {
		t.Fatalf("%q resolved to action %s, want act.open", clauses[1], res.ActionID)
	}
	if res.ConceptID != "desktop.settings" && res.ConceptID != "app.settings" {
		t.Fatalf("%q resolved to %s, want the Settings entry", clauses[1], res.ConceptID)
	}
	if res.Params["menuEntry"] != true {
		t.Fatalf("params = %v, want menuEntry (an entry of the open menu)", res.Params)
	}
	// "open the settings submenu" is the same reading.
	if res := ResolveLocalCtx(g, "open the settings submenu", ResolveContext{}); res == nil || res.ActionID != "act.open" || res.Params["menuEntry"] != true {
		t.Fatalf("open the settings submenu = %+v", res)
	}
	// "close the settings submenu" still closes it.
	if res := ResolveLocalCtx(g, "close the settings submenu", ResolveContext{}); res == nil || res.ActionID != "act.close" {
		t.Fatalf("close the settings submenu = %+v", res)
	}
	// "close the menu" is closing the menu.
	if res := ResolveLocalCtx(g, "close the menu", ResolveContext{}); res == nil || res.ConceptID != CMenu || res.ActionID != "act.close" {
		t.Fatalf("close the menu = %+v", res)
	}
	// "hover over settings" moves the pointer (a hover), not a window drag.
	if res := ResolveLocalCtx(g, "hover over settings", ResolveContext{}); res == nil || res.ActionID != "act.move" || res.Params["hover"] != true {
		t.Fatalf("hover over settings = %+v", res)
	}
}

// Clicking "Settings" inside the open applications menu: the pointer is moved
// into the item first, the click opens the settings window, and the task is
// confirmed by that window — not by the menu closing.
func TestMenuEntryClickOpensSettingsWindow(t *testing.T) {
	raw := crashPageTestFont(t)
	img, rects := paintMenuScreen(t, raw, []string{"Falkon", "Settings", "Help"})
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img, img}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) {
		if src.acted == 0 {
			return `{"windows":[]}`, nil
		}
		return `{"windows":[{"id":42,"title":"Settings Manager","class":"xfce4-settings-manager","instance":"xfce4-settings-manager","type":"normal","x":300,"y":200,"width":900,"height":600,"active":true}]}`, nil
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "menu1", Request: "settings submenu", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("settings submenu: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s), want completed", rep.status, rep.message)
	}
	if len(act.moves) == 0 || len(act.clicks) == 0 {
		t.Fatalf("moves = %v clicks = %v, want the pointer moved into the item then clicked", act.moves, act.clicks)
	}
	mx, my := act.moves[0][0], act.moves[0][1]
	cx, cy := act.clicks[0][0], act.clicks[0][1]
	if !inMenuRow(rects["Settings"], mx, my) || !inMenuRow(rects["Settings"], cx, cy) {
		t.Fatalf("move (%d,%d) / click (%d,%d) are not inside the Settings menu item row %v", mx, my, cx, cy, rects["Settings"])
	}
	if mx != cx || my != cy {
		t.Fatalf("the click (%d,%d) is not where the pointer was moved (%d,%d)", cx, cy, mx, my)
	}
	if !strings.Contains(rep.detail, "Settings Manager") {
		t.Fatalf("detail = %q, want the opened window named", rep.detail)
	}
}

// A click on a category/submenu entry that keeps the menu open and changes
// its contents is success too ("the submenu opened").
func TestMenuEntryClickOpensSubmenuKeepingMenuOpen(t *testing.T) {
	raw := crashPageTestFont(t)
	img1, rects := paintMenuScreen(t, raw, []string{"Falkon", "Settings", "Help"})
	img2, _ := paintMenuScreen(t, raw, []string{"General", "Privacy", "About"})
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img1, img2}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) { return `{"windows":[]}`, nil }
	r := NewRunner(RunnerDeps{Space: s, TaskID: "menu2", Request: "settings submenu", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("settings submenu: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s), want completed", rep.status, rep.message)
	}
	if !strings.Contains(rep.detail, "submenu opened") || !strings.Contains(rep.detail, "menu stayed open") {
		t.Fatalf("detail = %q, want the submenu + menu-stayed-open confirmation", rep.detail)
	}
	if len(act.clicks) == 0 || !inMenuRow(rects["Settings"], act.clicks[0][0], act.clicks[0][1]) {
		t.Fatalf("clicks = %v, want a click inside the Settings menu item row %v", act.clicks, rects["Settings"])
	}
}

// The bug: the click closed the menu (the pointer was outside the item) and
// the engine still reported success. A menu that merely closed is a failure.
func TestMenuEntryClickClosingTheMenuFails(t *testing.T) {
	raw := crashPageTestFont(t)
	img1, _ := paintMenuScreen(t, raw, []string{"Falkon", "Settings", "Help"})
	closed := newSynthScreen(1920, 1080).withPanel().withApplicationsButton().img
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img1, closed}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) { return `{"windows":[]}`, nil }
	r := NewRunner(RunnerDeps{Space: s, TaskID: "menu3", Request: "settings submenu", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("settings submenu: %v", err)
	}
	if rep.status == executionengine.StatusCompleted {
		t.Fatalf("the menu closed without opening anything, yet the task reported %s: %s", rep.status, rep.message)
	}
	if rep.status != executionengine.StatusBroken {
		t.Fatalf("status = %s, want broken", rep.status)
	}
	if !strings.Contains(rep.detail, "closed without opening") {
		t.Fatalf("detail = %q, want it to say the menu closed without opening the entry", rep.detail)
	}
}

// A menu open without the named entry: "settings submenu" fails honestly
// (saying the menu has no Settings entry, leaving the menu open and clicking
// nothing else in it).
func TestMenuEntryMissingFromMenuFailsHonestly(t *testing.T) {
	raw := crashPageTestFont(t)
	img, _ := paintMenuScreen(t, raw, []string{"Falkon", "Help", "Terminal"})
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) { return `{"windows":[]}`, nil }
	r := NewRunner(RunnerDeps{Space: s, TaskID: "menu6", Request: "settings submenu", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 6 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("settings submenu: %v", err)
	}
	if rep.status != executionengine.StatusBroken {
		t.Fatalf("status = %s (%s), want broken", rep.status, rep.message)
	}
	if !strings.Contains(strings.ToLower(rep.detail), "no settings entry") {
		t.Fatalf("detail = %q, want the missing entry named", rep.detail)
	}
	if len(act.clicks) != 0 || len(act.keys) != 0 {
		t.Fatalf("clicked/typed something in a menu without the entry: clicks=%v keys=%v", act.clicks, act.keys)
	}
}

// "hover over settings" with the applications menu open: the pointer is
// moved into the Settings entry and rests there; the menu stays open.
func TestHoverMenuEntryKeepsTheMenuOpen(t *testing.T) {
	raw := crashPageTestFont(t)
	img, rects := paintMenuScreen(t, raw, []string{"Falkon", "Settings", "Help"})
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) { return `{"windows":[]}`, nil }
	r := NewRunner(RunnerDeps{Space: s, TaskID: "menu4", Request: "hover over settings", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("hover over settings: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s), want completed", rep.status, rep.message)
	}
	if len(act.clicks) != 0 {
		t.Fatalf("a hover must not click: clicks = %v", act.clicks)
	}
	if len(act.moves) == 0 || !inMenuRow(rects["Settings"], act.moves[0][0], act.moves[0][1]) {
		t.Fatalf("moves = %v, want the pointer moved into the Settings menu item row %v", act.moves, rects["Settings"])
	}
}

func TestHoverMenuEntryFailsIfMenuCloses(t *testing.T) {
	raw := crashPageTestFont(t)
	img1, _ := paintMenuScreen(t, raw, []string{"Falkon", "Settings", "Help"})
	closed := newSynthScreen(1920, 1080).withPanel().withApplicationsButton().img
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img1, closed}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) { return `{"windows":[]}`, nil }
	r := NewRunner(RunnerDeps{Space: s, TaskID: "menu5", Request: "hover over settings", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 6 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("hover over settings: %v", err)
	}
	if rep.status == executionengine.StatusCompleted {
		t.Fatalf("the menu closed, yet the hover reported %s: %s", rep.status, rep.message)
	}
	if !strings.Contains(rep.detail, "menu closed") {
		t.Fatalf("detail = %q", rep.detail)
	}
}

// The applications button's menu and the Application Finder are alternative
// outcomes: the menu opening satisfies the open even when the finder (which
// this desktop does not have) never appears.
func TestApplicationsMenuExpectationsAreAlternatives(t *testing.T) {
	exps := []*ExpectationState{
		{ConceptID: "desktop.applications-menu", Group: "applications-button-opens", Status: "met"},
		{ConceptID: "de.appfinder", Group: "applications-button-opens", Status: "waiting"},
	}
	meetAlternatives(exps)
	if exps[1].Status != "met" {
		t.Fatalf("the alternative expectation stayed %s", exps[1].Status)
	}
	// Different groups are not alternatives.
	other := []*ExpectationState{
		{ConceptID: "desktop.applications-menu", Status: "met"},
		{ConceptID: "de.appfinder", Status: "waiting"},
	}
	meetAlternatives(other)
	if other[1].Status != "waiting" {
		t.Fatalf("an unrelated expectation was marked met")
	}
	_ = fmt.Sprint
}
