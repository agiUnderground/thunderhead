package conceptspace

import (
	"context"
	"image"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// wdTermActuator is the fake window-manager desktop actuator plus what an
// "open a terminal" command does: a terminal window appears.
type wdTermActuator struct {
	wdActuator
}

func (a *wdTermActuator) addTerminal() {
	for _, w := range a.d.wins {
		if strings.Contains(strings.ToLower(w.class+w.title), "terminal") {
			return
		}
	}
	a.d.add(&wdWin{id: 501, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{120, 110, 820, 610}, active: true})
}

func (a *wdTermActuator) Run(ctx context.Context, cmd string) error {
	_ = a.wdActuator.Run(ctx, cmd)
	if strings.Contains(cmd, "terminal") {
		a.addTerminal()
	}
	return nil
}

func (a *wdTermActuator) RunSync(ctx context.Context, cmd string) error {
	_ = a.wdActuator.RunSync(ctx, cmd)
	if strings.Contains(cmd, "terminal") {
		a.addTerminal()
	}
	return nil
}

func (a *wdTermActuator) TypeText(ctx context.Context, text string) error {
	_ = a.wdActuator.TypeText(ctx, text)
	if strings.Contains(text, "terminal") {
		a.addTerminal()
	}
	return nil
}

// runOnWD runs a request on a fake desktop whose space is given (so memory
// kept by earlier tasks is there).
func runOnWD(t *testing.T, d *wdDesktop, s *Space, request string) (*fakeReporter, *Runner) {
	t.Helper()
	act := &wdActuator{fakeActuator: fakeActuator{}, d: d}
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "wd-" + request, Request: request, Reporter: rep, Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond,
		MaxTime: 120 * time.Second,
	})
	_ = r.Run(context.Background())
	return rep, r
}

// "never close the terminal window" then "close all windows": the terminal
// is kept open, the other windows are still closed, and the report says so.
func TestCloseAllKeepsConstrainedWindow(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	term := d.add(&wdWin{id: 201, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{100, 100, 800, 600}})
	calc := d.add(&wdWin{id: 202, title: "calculator", class: "Galculator", instance: "galculator",
		rect: Rect{900, 300, 1250, 700}, active: true})
	s := newTestSpace(t)
	applyRemember(t, s, "never close the terminal window")

	if c := s.Memory().ConstraintBlocks("act.close", "desktop.terminal"); c == nil {
		t.Fatal("ConstraintBlocks should forbid closing the terminal")
	}
	rep, _ := runOnWD(t, d, s, "close all windows")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if d.byID(term.id) == nil {
		t.Fatalf("the terminal was closed although a constraint protects it: %q", rep.detail)
	}
	if d.byID(calc.id) != nil {
		t.Fatalf("the calculator should have been closed (only the terminal is protected): %q", rep.detail)
	}
	if !strings.Contains(rep.detail, "kept the terminal open") {
		t.Fatalf("detail = %q, want it to say the terminal was kept open", rep.detail)
	}
}

// With only the protected terminal open, "close all windows" leaves it and
// says why (it does not silently close it, and does not fail either).
func TestCloseAllWithOnlyProtectedTerminal(t *testing.T) {
	d := newWD()
	term := d.add(&wdWin{id: 201, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{100, 100, 800, 600}, active: true})
	s := newTestSpace(t)
	applyRemember(t, s, "never close the terminal window")

	rep, _ := runOnWD(t, d, s, "close all windows")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if d.byID(term.id) == nil {
		t.Fatalf("the terminal was closed: %q", rep.detail)
	}
	if !strings.Contains(rep.detail, "kept the terminal open") || !strings.Contains(rep.detail, "never close the terminal window") {
		t.Fatalf("detail = %q, want it to say the terminal was kept and why", rep.detail)
	}
}

// A constraint that names no concept blocks every window of that action.
func TestConstraintWithoutConceptBlocksAnyWindow(t *testing.T) {
	s := newTestSpace(t)
	s.Memory().RememberElement(SemanticElement{
		Kind: ElemConstraint, Text: "never close any window", Importance: 0.9, Source: "user", Tier: TierLong,
		Value: map[string]any{"actionId": "act.close"},
	})
	if got := s.Memory().ConstraintsForAction("act.close"); len(got) != 1 {
		t.Fatalf("ConstraintsForAction = %+v", got)
	}
	if got := s.Memory().ConstraintsForAction("act.minimize"); len(got) != 0 {
		t.Fatalf("a close constraint must not forbid minimizing: %+v", got)
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "t", Reporter: &fakeReporter{}, NoSentinel: true})
	w := x11Window{ID: 9, Title: "calculator", Class: "Galculator", Instance: "galculator", Type: "normal", Width: 300, Height: 200}
	if c, _ := r.constraintBlockingX11Window("act.close", w); c == nil {
		t.Fatal("a constraint naming no concept should block every window")
	}
	if c, _ := r.constraintBlockingX11Window("act.minimize", w); c != nil {
		t.Fatal("act.minimize is not forbidden by a close constraint")
	}
}

// "undo that" after "open a terminal" closes the window the task opened: the
// attempt records the windows before and after the action, the inverse is
// "close terminal windows", and the window is really gone.
func TestUndoClosesOpenedTerminal(t *testing.T) {
	d := newWD()
	s := newTestSpace(t)
	act := &wdTermActuator{wdActuator: wdActuator{fakeActuator: fakeActuator{}, d: d}}
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "open-1", Request: "open a terminal", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 30 * time.Second,
	})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open a terminal: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("open status = %q (%q)", rep.status, rep.detail)
	}
	if len(d.wins) != 1 {
		t.Fatalf("windows after open = %+v", d.wins)
	}
	ep := r.Episode()
	if len(ep.Attempts) == 0 {
		t.Fatal("no attempt recorded: undo would have nothing to take back")
	}
	att := ep.Attempts[0]
	if len(att.WindowsBefore) != 0 {
		t.Fatalf("windowsBefore = %v, want none before the terminal opened", att.WindowsBefore)
	}
	if len(att.WindowsAfter) != 1 || att.WindowsAfter[0] != 501 {
		t.Fatalf("windowsAfter = %v, want the terminal window 501", att.WindowsAfter)
	}
	steps, skipped := s.inverseSteps("open-1")
	if len(skipped) != 0 || len(steps) != 1 || !strings.Contains(steps[0].request, "close") || !strings.Contains(strings.ToLower(steps[0].request), "terminal") {
		t.Fatalf("inverse steps = %+v", steps)
	}

	undoRep := &fakeReporter{}
	undoTask := &executionengine.Task{ID: "undo-1", Message: "undo that", PreviousTaskID: "open-1"}
	deps := &executionengine.Dependencies{Reporter: undoRep, Session: &wdSession{d: d, act: act}}
	if err := undoPrevious(context.Background(), undoTask, deps, s); err != nil {
		t.Fatalf("undo: %v", err)
	}
	if undoRep.status != executionengine.StatusCompleted {
		t.Fatalf("undo status = %q (%q)", undoRep.status, undoRep.detail)
	}
	if !strings.Contains(undoRep.detail, "terminal") {
		t.Fatalf("undo detail = %q, want it to say what was taken back", undoRep.detail)
	}
	if len(d.wins) != 0 {
		t.Fatalf("the terminal window is still open after undo: %+v", d.wins)
	}
}

// An explicit "undo that" right after the action is done as asked even when
// a standing constraint would otherwise forbid it (the user asked for the
// inverse of what they just asked for).
func TestUndoIsNotBlockedByStandingConstraint(t *testing.T) {
	d := newWD()
	s := newTestSpace(t)
	applyRemember(t, s, "never close the terminal window")
	act := &wdTermActuator{wdActuator: wdActuator{fakeActuator: fakeActuator{}, d: d}}
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "open-2", Request: "open a terminal", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 30 * time.Second,
	})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open a terminal: %v", err)
	}
	if len(d.wins) != 1 {
		t.Fatalf("windows after open = %+v", d.wins)
	}
	undoRep := &fakeReporter{}
	undoTask := &executionengine.Task{ID: "undo-2", Message: "undo that", PreviousTaskID: "open-2"}
	deps := &executionengine.Dependencies{Reporter: undoRep, Session: &wdSession{d: d, act: act}}
	if err := undoPrevious(context.Background(), undoTask, deps, s); err != nil {
		t.Fatalf("undo: %v", err)
	}
	if undoRep.status != executionengine.StatusCompleted || len(d.wins) != 0 {
		t.Fatalf("undo status=%q detail=%q windows=%+v", undoRep.status, undoRep.detail, d.wins)
	}
}

// Nothing to undo is reported as such (no action was taken).
func TestUndoSaysNothingToTakeBack(t *testing.T) {
	s := newTestSpace(t)
	rep := &fakeReporter{}
	task := &executionengine.Task{ID: "undo-3", Message: "undo that", PreviousTaskID: "no-such-task"}
	err := undoPrevious(context.Background(), task, &executionengine.Dependencies{Reporter: rep}, s)
	if err == nil || !strings.Contains(err.Error(), "nothing to take back") {
		t.Fatalf("err = %v, want nothing to take back", err)
	}
}

// A protected window that covers another (a maximized terminal with a
// calculator behind it) must not swallow the window behind it: "close all
// windows" still closes the calculator and keeps the terminal.
func TestCloseAllKeepsMaximizedProtectedWindowAndClosesBehind(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	term := d.add(&wdWin{id: 301, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{0, 27, 1920, 1080}, maximized: true})
	calc := d.add(&wdWin{id: 302, title: "calculator", class: "Galculator", instance: "galculator",
		rect: Rect{800, 300, 1150, 700}})
	s := newTestSpace(t)
	applyRemember(t, s, "never close the terminal window")

	rep, _ := runOnWD(t, d, s, "close all windows")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if d.byID(term.id) == nil {
		t.Fatalf("the terminal was closed although a constraint protects it: %q", rep.detail)
	}
	if d.byID(calc.id) != nil {
		t.Fatalf("the calculator behind the protected terminal was not closed: %q", rep.detail)
	}
}
