package conceptspace

import (
	"context"
	"encoding/json"
	"image"
	"regexp"
	"strconv"
	"strings"
	"testing"
	"time"
)

// closeWin is a window of a fake desktop: an entry of the window manager's
// list plus the rectangle the synthetic screen draws it at.
type closeWin struct {
	id        int
	title     string
	class     string
	instance  string
	rect      Rect
	minimized bool
	wtype     string // the window manager's type (NORMAL when empty: UTILITY, DIALOG…)
}

// fakeDesktop is a small stateful desktop for window-closing tests: the
// engine's clicks on a window's close button, Alt+F4 on the focused window
// and the window manager's close command really close the window, so every
// action can be checked against what is left open.
type fakeDesktop struct {
	wins []*closeWin
}

func (d *fakeDesktop) screen() image.Image {
	sc := newSynthScreen(1920, 1080).withPanel()
	for _, w := range d.wins {
		if !w.minimized {
			sc.withWindow(w.rect)
		}
	}
	return sc.img
}

func (d *fakeDesktop) windowsJSON() string {
	type winJSON struct {
		ID         int            `json:"id"`
		Title      string         `json:"title"`
		Class      string         `json:"class"`
		Instance   string         `json:"instance"`
		Visible    bool           `json:"visible"`
		State      []string       `json:"state"`
		Position   map[string]int `json:"position"`
		Size       map[string]int `json:"size"`
		WindowType string         `json:"windowType"`
	}
	out := struct {
		Windows []winJSON `json:"windows"`
	}{}
	for _, w := range d.wins {
		state := []string{}
		if w.minimized {
			state = []string{"_NET_WM_STATE_HIDDEN"}
		}
		out.Windows = append(out.Windows, winJSON{
			ID: w.id, Title: w.title, Class: w.class, Instance: w.instance,
			Visible: !w.minimized, State: state,
			Position:   map[string]int{"x": w.rect.X0, "y": w.rect.Y0},
			Size:       map[string]int{"width": w.rect.W(), "height": w.rect.H()},
			WindowType: w.wtype,
		})
		if w.wtype == "" {
			out.Windows[len(out.Windows)-1].WindowType = "NORMAL"
		}
	}
	b, _ := json.Marshal(out)
	return string(b)
}

// closeButtonRect is the rectangle the synthetic screen draws a window's
// close button in (the rightmost of the three header buttons).
func closeButtonRect(r Rect) Rect {
	return Rect{X0: r.X1 - 32, Y0: r.Y0 + 2, X1: r.X1 - 4, Y1: r.Y0 + 26}
}

func (d *fakeDesktop) remove(id int) bool {
	for i, w := range d.wins {
		if w.id == id {
			d.wins = append(d.wins[:i], d.wins[i+1:]...)
			return true
		}
	}
	return false
}

func (d *fakeDesktop) has(id int) bool {
	for _, w := range d.wins {
		if w.id == id {
			return true
		}
	}
	return false
}

// onClick applies a click: on a visible window's close button that window
// closes, anywhere else nothing happens.
func (d *fakeDesktop) onClick(x, y int) {
	for _, w := range d.wins {
		if w.minimized {
			continue
		}
		if closeButtonRect(w.rect).Pad(2).ContainsPoint(x, y) {
			d.remove(w.id)
			return
		}
	}
}

var (
	reWmctrlClose  = regexp.MustCompile(`wmctrl -i -c 0x([0-9a-fA-F]+)`)
	reXdotoolClose = regexp.MustCompile(`xdotool windowclose (\d+)`)
)

// onCommand applies a window-manager close command by window id.
func (d *fakeDesktop) onCommand(cmd string) {
	if m := reWmctrlClose.FindStringSubmatch(cmd); m != nil {
		if id, err := strconv.ParseInt(m[1], 16, 64); err == nil {
			d.remove(int(id))
		}
	}
	if m := reXdotoolClose.FindStringSubmatch(cmd); m != nil {
		if id, err := strconv.Atoi(m[1]); err == nil {
			d.remove(id)
		}
	}
}

// desktopActuator applies the engine's actions to the fake desktop.
type desktopActuator struct {
	fakeActuator
	d *fakeDesktop
}

func (a *desktopActuator) Click(ctx context.Context, x, y int) error {
	_ = a.fakeActuator.Click(ctx, x, y)
	a.d.onClick(x, y)
	return nil
}

func (a *desktopActuator) RunSync(ctx context.Context, command string) error {
	_ = a.fakeActuator.RunSync(ctx, command)
	a.d.onCommand(command)
	return nil
}

func (a *desktopActuator) Run(ctx context.Context, command string) error {
	_ = a.fakeActuator.Run(ctx, command)
	a.d.onCommand(command)
	return nil
}

// runCloseRequest runs a closing request against the fake desktop.
func runCloseRequest(t *testing.T, d *fakeDesktop, request string) (*fakeReporter, *desktopActuator) {
	t.Helper()
	s := newTestSpace(t)
	act := &desktopActuator{fakeActuator: fakeActuator{}, d: d}
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "close-test", Request: request, Reporter: rep, Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond,
		MaxTime: 120 * time.Second,
	})
	_ = r.Run(context.Background())
	return rep, act
}

// "close all thunar instances" closes every Thunar window and no other
// window: the browser's window is left alone, untouched.
func TestCloseAllThunarInstancesClosesOnlyThunarWindows(t *testing.T) {
	for _, request := range []string{"close all thunar instances", "close all thunar windows", "close every thunar window"} {
		t.Run(request, func(t *testing.T) {
			browser := Rect{200, 80, 1100, 780}
			th1 := Rect{60, 320, 660, 900}
			th2 := Rect{1000, 240, 1600, 820}
			d := &fakeDesktop{wins: []*closeWin{
				{id: 1, title: "Mozilla Firefox", class: "firefox", instance: "Navigator", rect: browser},
				{id: 2, title: "Home - Thunar", class: "Thunar", instance: "thunar", rect: th1},
				{id: 3, title: "Downloads - Thunar", class: "Thunar", instance: "thunar", rect: th2},
			}}
			rep, act := runCloseRequest(t, d, request)
			if rep.status != "completed" {
				t.Fatalf("status = %q (%q)", rep.status, rep.detail)
			}
			if d.has(2) || d.has(3) {
				t.Fatalf("Thunar windows are still open: %+v (detail %q)", d.wins, rep.detail)
			}
			if !d.has(1) {
				t.Fatalf("the browser window was closed: clicks=%v keys=%v commands=%v detail=%q", act.clicks, act.keys, act.commands, rep.detail)
			}
			for _, c := range act.clicks {
				if closeButtonRect(browser).Pad(2).ContainsPoint(c[0], c[1]) {
					t.Fatalf("clicked the browser's close button at %v (detail %q)", c, rep.detail)
				}
			}
			if len(act.keys) != 0 {
				t.Fatalf("sent keys while closing Thunar: %v", act.keys)
			}
			if len(act.commands) != 0 {
				t.Fatalf("ran commands while closing Thunar: %v", act.commands)
			}
		})
	}
}

// A browser page titled after Thunar is still the browser's window: the
// window manager's WM_CLASS (not the title) names the program.
func TestCloseAllThunarInstancesBrowserTitleDoesNotSpoof(t *testing.T) {
	d := &fakeDesktop{wins: []*closeWin{
		{id: 1, title: "Thunar - Mozilla Firefox", class: "firefox", instance: "Navigator", rect: Rect{200, 80, 1100, 780}},
		{id: 2, title: "Home - Thunar", class: "Thunar", instance: "thunar", rect: Rect{60, 320, 660, 900}},
	}}
	rep, act := runCloseRequest(t, d, "close all thunar instances")
	if rep.status != "completed" {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if !d.has(1) {
		t.Fatalf("the browser window (titled after Thunar) was closed: clicks=%v detail=%q", act.clicks, rep.detail)
	}
	if d.has(2) {
		t.Fatalf("the Thunar window is still open: %q", rep.detail)
	}
}

// A minimized Thunar window is closed by the window manager by its id: its
// saved rectangle is where the browser now is, and nothing may be clicked
// there — nor may Thunar be opened from a panel to close it.
func TestCloseAllThunarInstancesClosesMinimizedWithoutOpening(t *testing.T) {
	rect := Rect{200, 80, 1100, 780}
	d := &fakeDesktop{wins: []*closeWin{
		{id: 1, title: "Mozilla Firefox", class: "firefox", instance: "Navigator", rect: rect},
		// Minimized Thunar windows at the geometry the browser occupies.
		{id: 2, title: "Home - Thunar", class: "Thunar", instance: "thunar", rect: rect, minimized: true},
		{id: 3, title: "Downloads - Thunar", class: "Thunar", instance: "thunar", rect: Rect{120, 60, 1460, 900}, minimized: true},
	}}
	rep, act := runCloseRequest(t, d, "close all thunar instances")
	if rep.status != "completed" {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if len(act.clicks) != 0 || len(act.keys) != 0 {
		t.Fatalf("clicked or typed to close minimized windows: clicks=%v keys=%v detail=%q", act.clicks, act.keys, rep.detail)
	}
	if d.has(2) || d.has(3) {
		t.Fatalf("minimized Thunar windows are still open: %+v commands=%v detail=%q", d.wins, act.commands, rep.detail)
	}
	if !d.has(1) {
		t.Fatalf("the browser window was closed (%v): detail=%q", act.commands, rep.detail)
	}
	if len(act.commands) < 2 {
		t.Fatalf("expected a window-manager close per minimized window, got %v", act.commands)
	}
	for _, c := range act.commands {
		if !reWmctrlClose.MatchString(c) && !reXdotoolClose.MatchString(c) {
			t.Fatalf("unexpected command while closing minimized windows: %q", c)
		}
	}
}

// With no Thunar window open there is nothing to close: Thunar is not
// opened (nor clicked, nor run) just to be closed.
func TestCloseAllThunarInstancesDoesNotOpenThunar(t *testing.T) {
	d := &fakeDesktop{wins: []*closeWin{
		{id: 1, title: "Mozilla Firefox", class: "firefox", instance: "Navigator", rect: Rect{200, 80, 1100, 780}},
	}}
	rep, act := runCloseRequest(t, d, "close all thunar instances")
	if rep.status != "completed" {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if len(act.clicks)+len(act.keys)+len(act.doubleClick)+len(act.rightClicks)+len(act.commands) != 0 {
		t.Fatalf("acted with no Thunar window open: %+v", act)
	}
	if !d.has(1) {
		t.Fatalf("the browser window was closed: %q", rep.detail)
	}
	if !strings.Contains(rep.detail, "nothing") {
		t.Fatalf("detail should say there was nothing to close: %q", rep.detail)
	}
}

// "close all windows" still closes every window — the program filter applies
// only when the request names a program.
func TestCloseAllWindowsWithWindowManagerList(t *testing.T) {
	d := &fakeDesktop{wins: []*closeWin{
		{id: 1, title: "Mozilla Firefox", class: "firefox", instance: "Navigator", rect: Rect{200, 80, 1100, 780}},
		{id: 2, title: "Home - Thunar", class: "Thunar", instance: "thunar", rect: Rect{60, 320, 660, 900}},
	}}
	rep, act := runCloseRequest(t, d, "close all windows")
	if rep.status != "completed" {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if len(d.wins) != 0 {
		t.Fatalf("windows left open: %+v (clicks=%v detail=%q)", d.wins, act.clicks, rep.detail)
	}
}

// "close all windows at the left side" closes only the left windows, with
// the window manager's list present too (a window on the right is never
// added to the targets).
func TestCloseLeftWindowsWithWindowManagerList(t *testing.T) {
	d := &fakeDesktop{wins: []*closeWin{
		{id: 1, title: "Home - Thunar", class: "Thunar", instance: "thunar", rect: Rect{40, 80, 520, 440}},
		{id: 2, title: "Mozilla Firefox", class: "firefox", instance: "Navigator", rect: Rect{1250, 180, 1820, 760}},
	}}
	rep, act := runCloseRequest(t, d, "close all windows at the left side of the screen")
	if rep.status != "completed" {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if d.has(1) {
		t.Fatalf("the left window was not closed: clicks=%v detail=%q", act.clicks, rep.detail)
	}
	if !d.has(2) {
		t.Fatalf("the right window was closed: clicks=%v detail=%q", act.clicks, rep.detail)
	}
	for _, c := range act.clicks {
		if c[0] >= 960 {
			t.Fatalf("clicked the right-side window at %v", c)
		}
	}
}

// ---- Filters (fast unit tests) ---------------------------------------------

func TestWantsAllWindows(t *testing.T) {
	all := []string{"close all thunar instances", "close all thunar windows", "close every thunar window", "minimize all thunar windows", "close both terminal windows"}
	for _, r := range all {
		if !wantsAllWindows(r) {
			t.Errorf("%q should ask for all windows", r)
		}
	}
	one := []string{"close thunar", "close the file manager", "close the right terminal window", "close the window", "close 2 windows"}
	for _, r := range one {
		if wantsAllWindows(r) {
			t.Errorf("%q should not ask for all windows", r)
		}
	}
}

func TestCloseWindowCountRoutesPrograms(t *testing.T) {
	s := newTestSpace(t)
	g := s.Graph()
	cases := []struct {
		request, actOn string
		want           int
		ok             bool
	}{
		{"close all thunar instances", "app.thunar", 0, true},
		{"close all thunar windows", "app.thunar", 0, true},
		// A request naming only the program closes every window of it (the
		// program is what the person wants gone); a window singled out by a
		// side, a size or the word "window" is one window.
		{"close thunar", "app.thunar", 0, true},
		{"close the file manager", "desktop.file-manager", 0, true},
		{"close the calculator", "app.calculator", 0, true},
		{"close the terminal", "desktop.terminal", 0, true},
		{"close the right calculator", "app.calculator", 1, true},
		{"close the calculator window", "app.calculator", 1, true},
		{"close the window", CWindow, 1, true},
		{"close all the menus", CMenu, 0, false},
		{"close everything", "display", 0, false},
		{"close the desktop", "desktop", 0, false},
	}
	for _, c := range cases {
		r := NewRunner(RunnerDeps{Space: s, TaskID: "t", Request: c.request})
		n, ok := r.closeWindowCount(&Resolution{}, c.actOn)
		if n != c.want || ok != c.ok {
			t.Errorf("%q on %s → (%d, %v), want (%d, %v)", c.request, c.actOn, n, ok, c.want, c.ok)
		}
	}
	// "close all windows" names no program: the desktop's windows are all closed.
	r := NewRunner(RunnerDeps{Space: s, TaskID: "t", Request: "close all windows"})
	res := ResolveLocal(g, "close all windows")
	if got := r.closeProgramScope(res); got != "" {
		t.Errorf("close all windows program scope = %q, want none", got)
	}
	res = ResolveLocal(g, "close all thunar instances")
	if got := r.closeProgramScope(res); got != "app.thunar" {
		t.Errorf("close all thunar instances program scope = %q, want app.thunar", got)
	}
}

func TestWindowNamesProgramUsesClassNotTitle(t *testing.T) {
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, TaskID: "t", Request: "x"})
	cases := []struct {
		w       x11Window
		concept string
		want    bool
	}{
		{x11Window{Title: "Home - Thunar", Class: "Thunar", Instance: "thunar"}, "app.thunar", true},
		// A browser page titled after Thunar is the browser's window.
		{x11Window{Title: "Thunar - Mozilla Firefox", Class: "firefox", Instance: "Navigator"}, "app.thunar", false},
		{x11Window{Title: "Thunar - Mozilla Firefox", Class: "firefox", Instance: "Navigator"}, "app.firefox", true},
		// A window whose class names no program is still named by its title.
		{x11Window{Title: "Thunar"}, "app.thunar", true},
		{x11Window{Title: "Terminal - root@host: ~", Class: "xfce4-terminal", Instance: "xfce4-terminal"}, "desktop.terminal", true},
	}
	for _, c := range cases {
		if got := r.windowNamesProgram(c.w, c.concept); got != c.want {
			t.Errorf("windowNamesProgram(%q/%q, %s) = %v, want %v", c.w.Title, c.w.Class, c.concept, got, c.want)
		}
	}
}

func TestReconcileWithX11KeepsProgramFilter(t *testing.T) {
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, TaskID: "t", Request: "close all thunar instances"})
	img := newSynthScreen(1920, 1080).withPanel().withWindow(Rect{200, 80, 1100, 780}).withWindow(Rect{60, 320, 660, 900}).withWindow(Rect{1000, 240, 1600, 820}).img
	obs := s.NewObservation(img, `{"windows":[
		{"id":1,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","visible":true,"state":[],"position":{"x":200,"y":80},"size":{"width":900,"height":700},"windowType":"NORMAL"},
		{"id":2,"title":"Home - Thunar","class":"Thunar","instance":"thunar","visible":true,"state":[],"position":{"x":60,"y":320},"size":{"width":600,"height":580},"windowType":"NORMAL"},
		{"id":3,"title":"Downloads - Thunar","class":"Thunar","instance":"thunar","visible":true,"state":[],"position":{"x":1000,"y":240},"size":{"width":600,"height":580},"windowType":"NORMAL"}
	]}`, image.Pt(0, 0), true, 0)
	// Program-filtered: only the Thunar windows, never the browser.
	out := r.reconcileWithX11(nil, obs, &Resolution{ConceptID: "app.thunar", ActOn: "app.thunar"}, "app.thunar")
	if len(out) != 2 {
		t.Fatalf("program-filtered reconcile = %d targets %+v, want the 2 Thunar windows", len(out), out)
	}
	for _, o := range out {
		if o.Rect.X0 == 200 && o.Rect.Y0 == 80 {
			t.Fatalf("the browser window was added to a Thunar close request: %+v", out)
		}
	}
	// Unfiltered ("close all windows"): every window is reconciled.
	out = r.reconcileWithX11(nil, obs, &Resolution{ConceptID: "display", ActOn: "display"}, "")
	if len(out) != 3 {
		t.Fatalf("unfiltered reconcile = %d targets, want 3 windows", len(out))
	}
}

func TestRemainingWindowsCountsOnlyRequestedProgram(t *testing.T) {
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, TaskID: "t", Request: "close all thunar instances"})
	img := newSynthScreen(1920, 1080).withPanel().withWindow(Rect{200, 80, 1100, 780}).withWindow(Rect{60, 320, 660, 900}).img
	obs := s.NewObservation(img, `{"windows":[
		{"id":1,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","visible":true,"state":[],"position":{"x":200,"y":80},"size":{"width":900,"height":700},"windowType":"NORMAL"},
		{"id":2,"title":"Home - Thunar","class":"Thunar","instance":"thunar","visible":true,"state":[],"position":{"x":60,"y":320},"size":{"width":600,"height":580},"windowType":"NORMAL"}
	]}`, image.Pt(0, 0), true, 0)
	res := &Resolution{ConceptID: "app.thunar", ActOn: "app.thunar"}
	if n := r.remainingWindows(context.Background(), obs, res, "app.thunar", ""); n != 1 {
		t.Fatalf("remaining Thunar windows = %d, want 1 (the browser is not Thunar)", n)
	}
	if n := r.remainingWindows(context.Background(), obs, res, "", ""); n != 2 {
		t.Fatalf("remaining windows = %d, want 2 when every window was asked", n)
	}
}

// A window the window manager lists as another program is never identified
// as Thunar from the generic "program" anchor every application window
// carries (only the program's own evidence names it).
func TestEvaluateDirectDoesNotIdentifyOtherProgramsAsThunar(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).withPanel().withWindow(Rect{200, 80, 1100, 780}).img
	obs := s.NewObservation(img, `{"windows":[{"id":1,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","visible":true,"state":[],"position":{"x":200,"y":80},"size":{"width":900,"height":700},"windowType":"NORMAL"}]}`, image.Pt(0, 0), true, 0)
	for _, inst := range s.NewEvaluator(obs).EvaluateDirect(context.Background(), "app.thunar", 12) {
		if inst.Identified {
			t.Fatalf("a browser window was identified as Thunar from the generic program anchor: %+v", inst)
		}
	}
	// The browser is still identified as itself, and as a browser.
	ff := s.NewEvaluator(obs).EvaluateDirect(context.Background(), "app.firefox", 12)
	if len(ff) == 0 || !ff[0].Identified {
		t.Fatalf("the browser window was not identified as Firefox: %+v", ff)
	}
	wb := s.NewEvaluator(obs).EvaluateDirect(context.Background(), "desktop.web-browser", 12)
	if len(wb) == 0 || !wb[0].Identified {
		t.Fatalf("the browser window was not identified as a web browser: %+v", wb)
	}
}
