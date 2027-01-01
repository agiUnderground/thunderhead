package conceptspace

import (
	"context"
	"image"
	"strings"
	"testing"
	"time"

	"thunderhead/internal/execution-engine"
)

// ---- 1. A terminal prompt whose last character was misread ----------------
//
// On the terminal's small font the letter reader takes the prompt's "$"/"#"
// for "*" or "|" ("root@host:/app* I"): a prompt shape before it is still a
// shell waiting for a command; a command's output line is not.

func TestR4hShellPromptLineMisreadPromptChar(t *testing.T) {
	prompts := []string{
		"root@f7ee75f3897l:/app* I",
		"root@f7ee75f3897l:/app* I |N",
		"root@host:/app| I",
		"root@host:/app|",
		"user@host:~*",
		"user@host:~* I",
		"[user@host ~]*",
		"root@host:/app# I",
		"user@host:/tmp$ l",
	}
	for _, line := range prompts {
		if !shellPromptLine(line) {
			t.Errorf("shellPromptLine(%q) = false, want true (a real terminal prompt with a misread prompt character)", line)
		}
	}
	notPrompts := []string{
		"total 4*",
		"-rw-r--r-- 1 root root 4096 notes*",
		"drwxr-xr-x 2 root root 4096 Desktop",
		"user@host:/tmp$ python3",
		"root@host:/app# ls",
		"root@host:/app# rm -rf /tmp/x*",
		"echo hello | grep h",
		"https://example.com/a*",
		"Linux 284df7a5dcf0 7.0.0-56-generic",
		">>> ",
	}
	for _, line := range notPrompts {
		if shellPromptLine(line) {
			t.Errorf("shellPromptLine(%q) = true, want false (a command's output is not a prompt)", line)
		}
	}
}

// ---- 2. The panel clock's two lines read with a misread zero ---------------

func TestR4hClockAndDateMisreadZero(t *testing.T) {
	for _, s := range []string{"2():36", "2()26-12-31 / 2():36", "20:36", "2O:36"} {
		if got := clockValue(s); got != "20:36" {
			t.Errorf("clockValue(%q) = %q, want 20:36", s, got)
		}
	}
	for _, s := range []string{"2()26-12-31", "2026-12-31", "2()26-12-31 / 2():36"} {
		if got := dateLineValue(s); !strings.Contains(got, "31 Dec 2026") {
			t.Errorf("dateLineValue(%q) = %q, want the date 31 Dec 2026", s, got)
		}
	}
}

// ---- 3. "show the desktop" with every window minimized --------------------

func TestR4hShowDesktopOnlyMinimizedWindows(t *testing.T) {
	s := newTestSpace(t)
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	d.add(&wdWin{id: 41, title: "root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal", rect: Rect{100, 120, 900, 620}, minimized: true})
	d.add(&wdWin{id: 42, title: "root - Thunar", class: "Thunar", instance: "Thunar", rect: Rect{300, 200, 1100, 700}, minimized: true})
	rep, _, _ := r3amRunner(t, s, d, "show the desktop")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q)", rep.status, rep.detail)
	}
	if strings.Contains(rep.detail, "nothing was open") {
		t.Fatalf("detail = %q: the windows are minimized, not absent", rep.detail)
	}
	if !strings.Contains(rep.detail, "minimized") {
		t.Fatalf("detail = %q, want it to say the windows are minimized", rep.detail)
	}
	for _, w := range d.wins {
		if !w.minimized {
			t.Errorf("window %q was restored: show the desktop must leave it minimized", w.title)
		}
	}
}

// ---- 4. "snap it to the left" is a tile action, not the snap tool ----------

func TestR4hSnapToLeftResolvesToTile(t *testing.T) {
	g := newTestSpace(t).Graph()
	for _, req := range []string{"snap it to the left", "snap the window to the left", "snap the terminal to the left", "open a terminal and snap it to the left", "snap the terminal to the left half"} {
		res := ResolveLocal(g, req)
		if res == nil {
			t.Fatalf("%q resolved to nil", req)
		}
		if res.ActionID != "act.tile" {
			t.Errorf("%q resolves to action %q (%s), want act.tile", req, res.ActionID, res.Reason)
		}
		if res.ActOn == "tool.snap" || res.ConceptID == "tool.snap" {
			t.Errorf("%q resolves to the snap tool program: %+v", req, res)
		}
		if l, _ := res.Params["left"].(string); l == "tool.snap" {
			t.Errorf("%q tiles the snap tool on the left: %+v", req, res.Params)
		}
		if side, _ := res.Params["side"].(string); side != "left" {
			t.Errorf("%q side = %q, want left (action %s on %s concept %s params %+v reason %s)", req, side, res.ActionID, res.ActOn, res.ConceptID, res.Params, res.Reason)
		}
	}
}

// "snap it to the left" with a terminal open: the terminal (the window in
// front) takes the left half; the other window is left where it is.
func TestR4hSnapItToLeftTilesTheFrontWindow(t *testing.T) {
	s := newTestSpace(t)
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	calc := d.add(&wdWin{id: 51, title: "galculator", class: "Galculator", instance: "galculator", rect: Rect{1000, 300, 1400, 700}})
	term := d.add(&wdWin{id: 52, title: "root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal", rect: Rect{200, 100, 900, 500}, active: true})
	rep, act, _ := r3amRunner(t, s, d, "snap it to the left")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q), commands=%v", rep.status, rep.detail, act.commands)
	}
	if term.rect.X1-term.rect.X0 < 900 || term.rect.X0 > 40 {
		t.Fatalf("the terminal is at %v, want the left half of the screen (detail %q)", term.rect, rep.detail)
	}
	if calc.rect.X0 != 1000 || calc.rect.X1 != 1400 {
		t.Fatalf("the calculator at %v was moved too; only the window in front takes the left half", calc.rect)
	}
}

// ---- 5. Moving a program to a workspace moves all its windows --------------

func TestR4hMoveWorkspaceMovesAllProgramWindows(t *testing.T) {
	s := newTestSpace(t)
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	term1 := d.add(&wdWin{id: 61, title: "root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal", rect: Rect{100, 120, 900, 620}})
	term2 := d.add(&wdWin{id: 62, title: "root@host: /tmp", class: "Xfce4-terminal", instance: "xfce4-terminal", rect: Rect{200, 180, 1000, 680}, active: true})
	rep, act, _ := r3amRunner(t, s, d, "move the terminal to workspace 2")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q), commands=%v", rep.status, rep.detail, act.commands)
	}
	if term1.desktop != 1 || term2.desktop != 1 {
		t.Fatalf("terminal desktops = %d, %d, want both 1 (workspace 2); commands=%v detail=%q", term1.desktop, term2.desktop, act.commands, rep.detail)
	}
}

var _ = context.Background

// "what time is it?" reads the panel clock (not the system time): the clock's
// own prober is run for the frame even when the kept concepts did not include
// it — the panel clock is not a salient concept, so it is never probed by the
// observation alone.
func TestR4hPanelClockAnsweredFromThePanel(t *testing.T) {
	raw := crashPageTestFont(t)
	img := newSynthScreen(1920, 1080).withPanel().withApplicationsButton().img
	drawTestLine(t, raw, img, 14, "16:09", 1740, 5)
	for _, req := range []string{"what time is it?", "what does the clock show?"} {
		s := newTestSpace(t)
		rep := &fakeReporter{}
		r := NewRunner(RunnerDeps{
			Space: s, TaskID: "r4h-clock", Request: req, Reporter: rep, Actuator: &fakeActuator{}, NoSentinel: true,
			Capture:  func(ctx context.Context) (image.Image, error) { return img, nil },
			PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond,
			MaxTime: 20 * time.Second,
		})
		_ = r.Run(context.Background())
		if strings.Contains(rep.detail, "could not be read") {
			t.Fatalf("%q: detail = %q: the panel clock was not read", req, rep.detail)
		}
		if !strings.Contains(rep.detail, "panel clock shows") || !strings.Contains(rep.detail, "16:09") {
			t.Fatalf("%q: detail = %q, want the time read off the panel clock", req, rep.detail)
		}
	}
}
