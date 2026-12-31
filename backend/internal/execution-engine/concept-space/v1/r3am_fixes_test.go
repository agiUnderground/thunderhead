package conceptspace

import (
	"context"
	"encoding/json"
	"image"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// r3am: window management depth — follow-ups that keep the window, window
// moves with a file manager open, workspaces, and window questions answered
// from the window manager's own records.

// "tile it to the right" after "tile the terminal window to the left half":
// the pronoun is the terminal (the previous request's subject), not "the
// windows" — the terminal takes the right half, never two other windows side
// by side.
func TestR3amFollowupPronounKeepsTheWindowForPlacement(t *testing.T) {
	g := newTestSpace(t).Graph()
	cases := []struct {
		req, prev string
		action    string
		concept   string
		side      string
	}{
		{"tile it to the right", "tile the terminal window to the left half", "act.tile", "desktop.terminal", "right"},
		{"make it take the right half", "make the terminal window take the left half of the screen", "act.tile", "desktop.terminal", "right"},
		{"tile it to the left", "open terminal", "act.tile", "desktop.terminal", "left"},
		{"make it take the left half of the screen", "open terminal", "act.tile", "desktop.terminal", "left"},
	}
	for _, c := range cases {
		eff, ok := CompleteFollowup(g, c.req, c.prev)
		if !ok {
			t.Fatalf("CompleteFollowup(%q, %q) not completed", c.req, c.prev)
		}
		if strings.Contains(" "+strings.ToLower(eff)+" ", " it ") {
			t.Fatalf("CompleteFollowup(%q, %q) = %q, the pronoun is still there", c.req, c.prev, eff)
		}
		if !strings.Contains(strings.ToLower(eff), "terminal") {
			t.Fatalf("CompleteFollowup(%q, %q) = %q, want the terminal as the subject", c.req, c.prev, eff)
		}
		res := ResolveLocal(g, eff)
		if res == nil || res.ActionID != c.action || res.ConceptID != c.concept {
			t.Fatalf("%q resolves to %+v, want %s on %s", eff, res, c.action, c.concept)
		}
		if res.Params["side"] != c.side {
			t.Fatalf("%q side = %v, want %s", eff, res.Params["side"], c.side)
		}
	}
	// A request that names its own window is not completed.
	if eff, ok := CompleteFollowup(g, "tile firefox to the right", "tile the terminal window to the left half"); ok {
		t.Fatalf("tile firefox to the right was completed to %q", eff)
	}
	// "move it back to workspace 1": the file manager is the thing moved,
	// after the move or after a question about it.
	for _, prev := range []string{"move the file manager to workspace 2", "is the file manager on this workspace?"} {
		eff, ok := CompleteFollowup(g, "move it back to workspace 1", prev)
		if !ok || !strings.Contains(eff, "file manager") {
			t.Fatalf("CompleteFollowup(move it back to workspace 1, %q) = %q (%v), want the file manager", prev, eff, ok)
		}
		res := ResolveLocal(g, eff)
		if res == nil || res.ActionID != "act.switch-workspace" || res.ActOn != "desktop.file-manager" {
			t.Fatalf("%q resolves to %+v, want switching workspaces with the file manager's window moved", eff, res)
		}
	}
}

// "move the file manager to workspace 2": the workspace is the destination,
// not a folder the file manager's move tries to put a file into.
func TestR3amWorkspaceMoveResolvesToSwitchWorkspace(t *testing.T) {
	g := newTestSpace(t).Graph()
	for _, req := range []string{"move the file manager to workspace 2", "send the calculator to workspace 2"} {
		res := ResolveLocal(g, req)
		if res == nil || res.ActionID != "act.switch-workspace" {
			t.Fatalf("%q resolves to %+v, want act.switch-workspace", req, res)
		}
	}
	res := ResolveLocal(g, "move the file manager to workspace 2")
	if res.ActOn != "desktop.file-manager" {
		t.Fatalf("actOn = %q, want the file manager whose window moves", res.ActOn)
	}
	// A file moved into a folder is still a file move.
	if res := ResolveLocal(g, "move summary.txt to /root/archive/"); res == nil || res.ActionID != "act.move" {
		t.Fatalf("move summary.txt to /root/archive/ resolves to %+v, want act.move", res)
	}
}

func r3amRunner(t *testing.T, s *Space, d *wdDesktop, request string) (*fakeReporter, *wdActuator, *Runner) {
	t.Helper()
	act := &wdActuator{fakeActuator: fakeActuator{}, d: d}
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "r3am", Request: request, Reporter: rep, Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond,
		MaxTime: 120 * time.Second,
	})
	_ = r.Run(context.Background())
	return rep, act, r
}

// "move the calculator to the top right corner" with the file manager open:
// a window move (the window manager places the frame at the corner), never a
// file move ("the file calculator is not in /root: nothing was moved").
func TestR3amMoveWindowCornerWithFileManagerOpen(t *testing.T) {
	s := newTestSpace(t)
	home := t.TempDir()
	s.Memory().SetFact("fm.folder", "folder", home, 0.95, "action", 30*time.Minute)
	s.Memory().SetFact("last.folder", "folder", home, 0.95, "action", 30*time.Minute)
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	d.add(&wdWin{id: 11, title: "root - Thunar", class: "Thunar", instance: "Thunar", rect: Rect{100, 120, 750, 634}})
	calc := d.add(&wdWin{id: 12, title: "galculator", class: "Galculator", instance: "galculator", rect: Rect{789, 365, 1130, 742}, active: true})
	rep, _, _ := r3amRunner(t, s, d, "move the calculator to the top right corner")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q)", rep.status, rep.detail)
	}
	if calc.rect.X1 < 1920-40 || calc.rect.Y0 > 27+40 {
		t.Fatalf("calculator is at %v, want the top right corner of the work area", calc.rect)
	}
	if calc.rect.W() != 341 || calc.rect.H() != 377 {
		t.Fatalf("moving changed the size: %v", calc.rect)
	}
	if strings.Contains(strings.ToLower(rep.detail), "not in") {
		t.Fatalf("detail = %q, a window move must not be a file move", rep.detail)
	}
}

// "move the file manager to workspace 2" with the file manager open: its
// window is moved to that workspace by the window manager and that workspace
// is shown — not "the file manager is not in /root: nothing was moved".
func TestR3amMoveFileManagerToWorkspace(t *testing.T) {
	s := newTestSpace(t)
	home := t.TempDir()
	s.Memory().SetFact("fm.folder", "folder", home, 0.95, "action", 30*time.Minute)
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	fm := d.add(&wdWin{id: 21, title: "root - Thunar", class: "Thunar", instance: "Thunar", rect: Rect{100, 120, 750, 634}, active: true})
	rep, act, _ := r3amRunner(t, s, d, "move the file manager to workspace 2")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q)", rep.status, rep.detail)
	}
	if fm.desktop != 1 {
		t.Fatalf("the file manager window's desktop = %d, want 1 (workspace 2); commands=%v detail=%q", fm.desktop, act.commands, rep.detail)
	}
	if d.curDesktop != 1 {
		t.Fatalf("the current desktop = %d, want 1 (workspace 2)", d.curDesktop)
	}
	if !strings.Contains(rep.detail, "moved the window") {
		t.Fatalf("detail = %q, want it to say the window was moved", rep.detail)
	}
}

// "move the file manager to workspace 1" while it sits on workspace 2: its
// window is unmapped and absent from the on-screen snapshot, but the window
// manager's client list still knows it — its _NET_WM_DESKTOP changes.
func TestR3amMoveWindowBackFromAnotherWorkspace(t *testing.T) {
	s := newTestSpace(t)
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	fm := d.add(&wdWin{id: 71, title: "root - Thunar", class: "Thunar", instance: "Thunar", rect: Rect{0, 27, 960, 1053}, desktop: 1})
	d.curDesktop = 0 // workspace 1 shown; the file manager is on workspace 2 (unmapped)
	old := x11WindowDesktopsFn
	x11WindowDesktopsFn = func(display string) []x11DeskClient {
		var out []x11DeskClient
		for _, w := range d.wins {
			out = append(out, x11DeskClient{ID: w.id, Desktop: w.desktop, Class: w.class, Instance: w.instance, Title: w.title})
		}
		return out
	}
	defer func() { x11WindowDesktopsFn = old }()
	// The snapshot lists only what is on the current workspace (a window on
	// another workspace is unmapped, as the X server reports it).
	onCurrent := func(ctx context.Context) (string, error) {
		var snap struct {
			Desktop  int               `json:"desktop"`
			Desktops int               `json:"desktops"`
			Windows  []json.RawMessage `json:"windows"`
		}
		if err := json.Unmarshal([]byte(d.windowsJSON()), &snap); err != nil {
			return "", err
		}
		kept := snap.Windows[:0]
		for _, raw := range snap.Windows {
			var w struct {
				Desktop int `json:"desktop"`
			}
			_ = json.Unmarshal(raw, &w)
			if w.Desktop >= 0 && w.Desktop != d.curDesktop {
				continue
			}
			kept = append(kept, raw)
		}
		b, _ := json.Marshal(map[string]any{"desktop": snap.Desktop, "desktops": snap.Desktops, "windows": kept})
		return string(b), nil
	}
	act := &wdActuator{fakeActuator: fakeActuator{}, d: d}
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "r3am-ws", Request: "move it back to workspace 1", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  onCurrent,
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond,
		MaxTime: 60 * time.Second,
	})
	_ = r.Run(context.Background()) // "move it back to workspace 1": the active window... none on this workspace
	// The named form names the file manager whose window is on workspace 2.
	rep2 := &fakeReporter{}
	act2 := &wdActuator{fakeActuator: fakeActuator{}, d: d}
	r2 := NewRunner(RunnerDeps{
		Space: s, TaskID: "r3am-ws2", Request: "move the file manager to workspace 1", Reporter: rep2, Actuator: act2, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  onCurrent,
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond,
		MaxTime: 60 * time.Second,
	})
	_ = r2.Run(context.Background())
	if rep2.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q)", rep2.status, rep2.detail)
	}
	if fm.desktop != 0 {
		t.Fatalf("the file manager window's desktop = %d, want 0 (workspace 1); commands=%v detail=%q", fm.desktop, act2.commands, rep2.detail)
	}
	if !strings.Contains(rep2.detail, "moved the window") {
		t.Fatalf("detail = %q, want the moved window named", rep2.detail)
	}
}

// "close the window on the right" when every window is minimized (after
// "show the desktop"): the rightmost window is the one closed, not the first
// in the window manager's list (which closed the terminal beside the
// calculator that sat further right).
func TestR3amCloseWindowOnTheRightAmongMinimized(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	term := d.add(&wdWin{id: 31, title: "Terminal - root@host: /app", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{947, 29, 1904, 1078}, minimized: true})
	fm := d.add(&wdWin{id: 32, title: "root - Thunar", class: "Thunar", instance: "Thunar", rect: Rect{0, 27, 960, 1080}, minimized: true})
	calc := d.add(&wdWin{id: 33, title: "galculator", class: "Galculator", instance: "galculator", rect: Rect{960, 27, 2070, 1080}, minimized: true})
	rep, act, _ := r3amRunner(t, newTestSpace(t), d, "close the window on the right")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q)", rep.status, rep.detail)
	}
	if d.byID(calc.id) != nil {
		t.Fatalf("the window on the right (galculator) was not closed: %q commands=%v", rep.detail, act.commands)
	}
	if d.byID(term.id) == nil || d.byID(fm.id) == nil {
		t.Fatalf("another window was closed in its place: %q", rep.detail)
	}
}

// "is the terminal maximized?" is answered from the window manager's state,
// never "Yes. The terminal is running, minimized". "which window is active?"
// names the focused window, or says the desktop has focus.
func TestR3amWindowStateAndActiveQuestions(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	term := d.add(&wdWin{id: 41, title: "Terminal - root@host: /app", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{0, 27, 827, 544}, minimized: true})
	_ = term
	rep, _, _ := r3amRunner(t, newTestSpace(t), d, "is the terminal maximized?")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q)", rep.status, rep.detail)
	}
	if !strings.HasPrefix(rep.detail, "No.") || !strings.Contains(rep.detail, "not maximized") {
		t.Fatalf("detail = %q, want No: the minimized terminal is not maximized", rep.detail)
	}
	if strings.Contains(rep.detail, "minimized (%d") || (strings.Contains(rep.detail, "Yes.") && strings.Contains(rep.detail, "running")) {
		t.Fatalf("detail = %q, still an existence answer", rep.detail)
	}

	// Shown, not maximized: still No.
	d2 := newWD()
	d2.docks = []Rect{{0, 1032, 1920, 1080}}
	d2.add(&wdWin{id: 42, title: "Terminal - root@host: /app", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{0, 27, 827, 544}, active: true})
	rep, _, _ = r3amRunner(t, newTestSpace(t), d2, "is the terminal maximized?")
	if !strings.HasPrefix(rep.detail, "No.") {
		t.Fatalf("detail = %q, want No for an 827x544 terminal", rep.detail)
	}

	// Maximized: Yes.
	d3 := newWD()
	d3.docks = []Rect{{0, 1032, 1920, 1080}}
	d3.add(&wdWin{id: 43, title: "Terminal - root@host: /app", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{0, 27, 1920, 1053}, maximized: true, active: true})
	rep, _, _ = r3amRunner(t, newTestSpace(t), d3, "is the terminal maximized?")
	if !strings.HasPrefix(rep.detail, "Yes.") || !strings.Contains(rep.detail, "maximized") {
		t.Fatalf("detail = %q, want Yes for a maximized terminal", rep.detail)
	}

	// The active window, by name and title.
	rep, _, _ = r3amRunner(t, newTestSpace(t), d2, "which window is active?")
	if !strings.Contains(rep.detail, "terminal") || !strings.Contains(rep.detail, "Terminal - root@host: /app") {
		t.Fatalf("detail = %q, want the active terminal window named", rep.detail)
	}

	// Every window minimized: no window is active (the desktop has focus).
	rep, _, _ = r3amRunner(t, newTestSpace(t), d, "which window is active?")
	if !strings.Contains(rep.detail, "No window is active") {
		t.Fatalf("detail = %q, want no active window with every window minimized", rep.detail)
	}
}

// "is the file manager on this workspace?" is answered from the window
// manager's workspaces: No when the file manager sits on workspace 1 while
// workspace 2 is shown, Yes once it is there — not "No. The file manager is
// installed but not running".
func TestR3amWorkspaceQuestion(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	fm := d.add(&wdWin{id: 51, title: "root - Thunar", class: "Thunar", instance: "Thunar",
		rect: Rect{0, 27, 960, 1053}, desktop: 0})
	_ = fm
	d.curDesktop = 1 // workspace 2 shown; the file manager is on workspace 1
	rep, _, _ := r3amRunner(t, newTestSpace(t), d, "is the file manager on this workspace?")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q)", rep.status, rep.detail)
	}
	if !strings.HasPrefix(rep.detail, "No.") || !strings.Contains(rep.detail, "workspace 1") || !strings.Contains(rep.detail, "workspace 2") {
		t.Fatalf("detail = %q, want No: on workspace 1 while workspace 2 is shown", rep.detail)
	}
	if strings.Contains(strings.ToLower(rep.detail), "not running") {
		t.Fatalf("detail = %q, a running window on another workspace is not 'not running'", rep.detail)
	}

	// The same window on the shown workspace: Yes.
	d.curDesktop = 0
	rep, _, _ = r3amRunner(t, newTestSpace(t), d, "is the file manager on this workspace?")
	if !strings.HasPrefix(rep.detail, "Yes.") || !strings.Contains(rep.detail, "workspace 1") {
		t.Fatalf("detail = %q, want Yes on workspace 1", rep.detail)
	}
}
