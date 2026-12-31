package conceptspace

import (
	"context"
	"os"
	"strings"
	"testing"
)

// ---- A shell prompt is not a running program's prompt ----------------------

func TestShellPromptLine(t *testing.T) {
	cases := []struct {
		line string
		want bool
	}{
		{"user@host:~$", true},
		{"root@th-fix-a-1:/app#", true},
		{"[user@host ~]%", true},
		{"user@host ~>", true},
		{"$", false},
		{">>>", false},
		{">>> ", false},
		{">>> 1+1", false},
		{"... ", false},
		{"Python 3.14.3 (main)", false},
		{"user@host:/tmp$ python3", false},
		{"", false},
	}
	for _, c := range cases {
		if got := shellPromptLine(c.line); got != c.want {
			t.Errorf("shellPromptLine(%q) = %v, want %v", c.line, got, c.want)
		}
	}
}

func TestLooksLikeShellScript(t *testing.T) {
	shell := []string{
		"cd '/root/Downloads' && apt-get download 'gimp'",
		"cd '/root/Downloads' && apt-get download 'gimp'; echo $? > /tmp/.thunderhead-exit-1",
		"mkdir -p -- /tmp/x && ls -d -- /tmp/x",
		"ls -d */ 2>/dev/null || echo '(no directories)'",
		"echo hello > /tmp/f",
		"export A=1",
		"cd /tmp",
	}
	for _, c := range shell {
		if !looksLikeShellScript(c) {
			t.Errorf("looksLikeShellScript(%q) = false, want true", c)
		}
	}
	programs := []string{"firefox", "gimp", "konsole", "libreoffice --writer", "google-chrome --new-window", "x-terminal-emulator"}
	for _, c := range programs {
		if looksLikeShellScript(c) {
			t.Errorf("looksLikeShellScript(%q) = true, want false", c)
		}
	}
	// The package download command is a shell script: it never goes to the run dialog.
	if cmd := packageDownloadCommand("apt-get", "gimp", "/root/Downloads"); !looksLikeShellScript(cmd) {
		t.Errorf("package download command is not a shell script: %q", cmd)
	}
}

// ---- runVisible: a terminal running a program is not a shell -----------------

// pythonReplTerminal makes the fake desktop's terminal run a Python REPL: its
// last line is the ">>>" prompt, not a shell prompt.
func pythonReplTerminal(d *fakeFSDesktop) {
	d.term.lines = []string{
		"user@host:" + d.term.cwd + "$ python3",
		"Python 3.14.3 (main, Aug 20 2026, 10:41:58) [GCC 15.2.0] on linux",
		"Type \"help\", \"copyright\", \"credits\" or \"license\" for more information.",
		">>> ",
	}
	d.term.repl = true
}

func TestRunVisibleRefusesTerminalRunningAProgram(t *testing.T) {
	home := shortTempDir(t)
	dl := home + "/Downloads"
	if err := os.MkdirAll(dl, 0o755); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	pythonReplTerminal(d)
	oldTerm := d.term
	// A terminal command opens a fresh terminal window (as a desktop does).
	d.newTerminalOnRun = true
	r, rep := d.runner(s, "download test", false)
	ran, err := r.runVisible(context.Background(), "cd '"+dl+"' && apt-get download 'gimp'", "downloading gimp", nil)
	if err != nil {
		t.Fatalf("runVisible: %v", err)
	}
	if !ran {
		t.Fatalf("runVisible did not run the command (rep %s)", rep.detail)
	}
	if len(oldTerm.typed) != 0 {
		t.Fatalf("a shell command was typed into the terminal running python3: %q", oldTerm.typed)
	}
	if d.term == oldTerm {
		t.Fatal("no fresh terminal was opened")
	}
	if len(d.term.typed) != 1 || !strings.Contains(d.term.typed[0], "apt-get download 'gimp'") {
		t.Fatalf("the fresh terminal did not get the full command: %q", d.term.typed)
	}
	if !strings.Contains(d.term.typed[0], "; echo $? > /tmp/.te-") {
		t.Fatalf("the exit-code write is missing from the typed command: %q", d.term.typed[0])
	}
	if f := newDownloadFile(dl, downloadBaseline{}, "gimp"); f == "" {
		t.Fatalf("the package file did not land in %s", dl)
	}
}

func TestRunVisibleFallsBackToHostWhenNoShellTerminal(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	pythonReplTerminal(d)
	oldTerm := d.term
	d.failTerminalRun = true // no fresh terminal can be opened
	r, _ := d.runner(s, "download test", false)
	ran, err := r.runVisible(context.Background(), "cd '"+home+"' && apt-get download 'gimp'", "downloading gimp", nil)
	if err != nil {
		t.Fatalf("runVisible: %v", err)
	}
	if ran {
		t.Fatal("runVisible claimed to run the command in a terminal")
	}
	if len(oldTerm.typed) != 0 || len(d.typed) != 0 {
		t.Fatalf("something was typed although there is no shell: term=%q typed=%q", oldTerm.typed, d.typed)
	}
}

// ---- The keyboard focus must be on the terminal (never typed on the desktop) -

func TestRunVisibleDoesNotTypeWithoutTerminalFocus(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	d.krunner = true
	d.activeID = 99 // KDE's run dialog has the keyboard focus
	r, _ := d.runner(s, "download test", false)
	ran, err := r.runVisible(context.Background(), "cd '"+home+"' && apt-get download 'gimp'", "downloading gimp", nil)
	if err != nil {
		t.Fatalf("runVisible: %v", err)
	}
	if ran {
		t.Fatal("runVisible typed although the terminal did not have the keyboard focus")
	}
	if len(d.typed) != 0 || len(d.term.typed) != 0 {
		t.Fatalf("the command was typed without terminal focus: %q %q", d.typed, d.term.typed)
	}
}

func TestRunVisibleTypesWhenTerminalFocused(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	d.krunner = true
	d.activeID = 2 // the terminal has the focus
	r, _ := d.runner(s, "download test", false)
	ran, err := r.runVisible(context.Background(), "echo hi", "echoing", nil)
	if err != nil {
		t.Fatalf("runVisible: %v", err)
	}
	if !ran {
		t.Fatal("runVisible did not run with the terminal focused")
	}
	// The line starts with a space: the first key after the click is the one
	// the terminal can lose, and a lost space does no harm.
	if len(d.term.typed) != 1 || !strings.HasPrefix(strings.TrimLeft(d.term.typed[0], " "), "echo hi") {
		t.Fatalf("typed = %q", d.term.typed)
	}
}

// KDE's Konsole is a terminal window as much as Xfce's: its window is matched
// as one (a terminal at a shell prompt is where a command can be typed).
func TestKonsoleIsATerminalWindow(t *testing.T) {
	g := SeedGraph()
	if !g.IsA("app.konsole", "desktop.terminal") {
		t.Fatal("app.konsole must be a kind of desktop.terminal")
	}
	s := newTestSpace(t)
	obs := NewObservation(1, newSynthScreen(1920, 1080).img, nil)
	obs.Windows = `{"windows":[{"id":7,"title":"app : bash — Konsole","class":"konsole","instance":"konsole","visible":true,"x":100,"y":100,"width":800,"height":500,"windowType":"NORMAL"}]}`
	r := NewRunner(RunnerDeps{Space: s, TaskID: "t", Reporter: &fakeReporter{}})
	wins := r.x11ProgramWindows(obs, "desktop.terminal")
	if len(wins) != 1 || wins[0].ID != 7 {
		t.Fatalf("the Konsole window is not matched as a terminal window: %+v", wins)
	}
}

// A terminal covered by another window cannot be judged by its pixels: the
// pixels inside its rect are the covering window's.
func TestTerminalCovered(t *testing.T) {
	w := x11Window{ID: 2, Class: "Xfce4-terminal", Instance: "xfce4-terminal", X: 100, Y: 100, Width: 800, Height: 500, StackRank: 1, Type: "NORMAL"}
	inFront := x11Window{ID: 3, Class: "konsole", Instance: "konsole", X: 120, Y: 120, Width: 600, Height: 400, StackRank: 2, Type: "NORMAL"}
	behind := inFront
	behind.StackRank = 1
	if !terminalCovered(w, []x11Window{w, inFront}) {
		t.Fatal("a window stacked above the terminal must mark it covered")
	}
	if terminalCovered(w, []x11Window{w, behind}) {
		t.Fatal("a window at the same stacking rank does not cover the terminal")
	}
	if terminalCovered(inFront, []x11Window{w, inFront}) {
		t.Fatal("the window in front is not covered")
	}
	// Stacking not reported: a terminal that is not focused and is overlapped
	// cannot be judged from its pixels (they may be the covering window's).
	unknownFront := inFront
	unknownFront.StackRank = 0
	unknownW := w
	unknownW.StackRank = 0
	if !terminalCovered(unknownW, []x11Window{unknownW, unknownFront}) {
		t.Fatal("unknown stacking with an overlapping window and no focus must count as covered")
	}
	activeW := unknownW
	activeW.Active = true
	if terminalCovered(activeW, []x11Window{activeW, unknownFront}) {
		t.Fatal("the focused terminal is not covered")
	}
}
