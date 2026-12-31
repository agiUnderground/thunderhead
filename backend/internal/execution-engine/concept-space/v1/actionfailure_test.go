package conceptspace

import (
	"context"
	"image"
	"os"
	"path/filepath"
	"strings"
	"testing"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- "in terminal, list files but arrange them in table" ---------------------

// The listing's object is the files: "in table" says how the listing is laid
// out, not that a table (or the terminal) is what is listed. The clause keeps
// its own object and "them" is never rewritten to the terminal the step
// before was about.
func TestTableListingResolvesToTheFilesNotTheTable(t *testing.T) {
	g := SeedGraph()
	clauses := Clauses("in terminal, list files but arrange them in table")
	if len(clauses) != 2 || clauses[0] != "in terminal" || clauses[1] != "list files but arrange them in table" {
		t.Fatalf("clauses = %q, want [\"in terminal\" \"list files but arrange them in table\"]", clauses)
	}
	// Whole request and bare clause: both are a listing of files — never
	// "open terminal" and never a listing of "table".
	for _, text := range []string{
		"in terminal, list files but arrange them in table",
		"list files but arrange them in table",
		"list files in table",
		"list files as table",
		"list files in a table",
		"list files in columns",
	} {
		res := ResolveLocal(g, text)
		if res == nil || res.ActionID != "act.list" {
			t.Fatalf("%q resolves to %+v, want act.list (not act.open on the terminal)", text, res)
		}
		switch res.ConceptID {
		case "file", "desktop.file-manager", "desktop.terminal":
		default:
			t.Fatalf("%q resolves to concept %q, want the files listed (file/file manager/terminal) — not the table", text, res.ConceptID)
		}
		if res.ConceptID == "desktop.terminal" && text != "in terminal, list files but arrange them in table" && text != "list files in terminal" {
			t.Fatalf("%q resolves to the terminal as the object; the listing's object is the files", text)
		}
	}
	// "list the table" still names the table: the layout filter is only for
	// a listing laid out as a table.
	if res := ResolveLocal(g, "list the table"); res == nil || res.ConceptID != "desktop.table" {
		t.Fatalf("list the table resolves to %+v, want desktop.table", res)
	}
	if !clauseOwnsPronounObject(g, "list files but arrange them in table") {
		t.Fatal("\"list files but arrange them in table\" should keep its own plural object (the files) for \"them\"")
	}
	if clauseOwnsPronounObject(g, "list them") {
		t.Fatal("\"list them\" names no plural object of its own: it takes the thing from the step before")
	}
	if clauseOwnsPronounObject(g, "copy them to /tmp") {
		t.Fatal("\"copy them to /tmp\" names no plural object of its own")
	}
	if clauseOwnsPronounObject(g, "close it") {
		t.Fatal("\"close it\" is not a plural pronoun with its own object")
	}
}

// The listing really is arranged in a table (column -t) in the terminal that
// is already open, and the table's names are read back.
func TestTableListingStepKeepsItsWordsAndRunsColumn(t *testing.T) {
	home := shortTempDir(t)
	work := filepath.Join(home, "samples")
	if err := os.MkdirAll(work, 0o755); err != nil {
		t.Fatal(err)
	}
	for _, n := range []string{"alpha.txt", "beta.txt"} {
		if err := os.WriteFile(filepath.Join(work, n), []byte("x"), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(work)
	r, rep := d.runner(s, "in terminal, list files but arrange them in table", true)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q)", rep.status, rep.detail)
	}
	if strings.Contains(rep.detail, "arrange terminal in table") {
		t.Fatalf("the listing resolved against the terminal instead of the files: %q", rep.detail)
	}
	if !strings.Contains(rep.detail, "arranged in a table") || !strings.Contains(rep.detail, "column -t") && !strings.Contains(rep.detail, "awk") {
		t.Fatalf("detail = %q, want the table listing and its command", rep.detail)
	}
	typed := strings.Join(d.typed, " | ")
	if !strings.Contains(typed, "ls -lah") || !(strings.Contains(typed, "column -t") || strings.Contains(typed, "awk")) {
		t.Fatalf("the table listing was not typed in the terminal: %q", typed)
	}
	if !strings.Contains(rep.detail, "alpha.txt") || !strings.Contains(rep.detail, "beta.txt") {
		t.Fatalf("detail = %q, want the names read from the table", rep.detail)
	}
	if len(d.commands) != 0 {
		// the terminal was already open: nothing is launched, the listing goes into it
		for _, c := range d.commands {
			if strings.Contains(c, "terminal") {
				t.Fatalf("a second terminal was launched although one was open: %q", c)
			}
		}
	}
}

// ---- A dead terminal (a failed child: "Failed to execute child process") ------

func TestTerminalChildFailureDialogDetected(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.deadTerminal(home, "www-browser")
	obs := s.NewObservation(d.screen(), d.windowsJSON(), image.Point{}, false, 0)
	var term *x11Window
	for _, w := range x11WindowsOf(obs) {
		if w.Class == "Xfce4-terminal" && !isDialogWindow(w) {
			ww := w
			term = &ww
		}
	}
	if term == nil {
		t.Fatal("the dead terminal window was not listed")
	}
	dialogs := terminalDialogWindows(obs, term)
	if len(dialogs) != 1 || dialogs[0].TransientFor != term.ID {
		t.Fatalf("dialogs = %+v, want the terminal's failed-child dialog (transient for %d)", dialogs, term.ID)
	}
	if !terminalDead(obs, term) {
		t.Fatal("a terminal with a failed-child dialog and no shell is dead")
	}
	for _, text := range []string{
		"Failed to execute child process “www-browser”: Failed to execve: No such file or directory",
		"failed to execute child",
		"www-browser",
	} {
		if !terminalChildFailureText(text) {
			t.Fatalf("%q should read as a child-process failure", text)
		}
	}
	if terminalChildFailureText("Are you sure you want to close this window?") {
		t.Fatal("a close confirmation is not a child-process failure")
	}

	// A terminal at its prompt is alive: not empty, no dialog.
	d2 := newFakeFSDesktop(t, home)
	d2.openTerminal(home)
	obs2 := s.NewObservation(d2.screen(), d2.windowsJSON(), image.Point{}, false, 0)
	var term2 *x11Window
	for _, w := range x11WindowsOf(obs2) {
		if w.Class == "Xfce4-terminal" {
			ww := w
			term2 = &ww
		}
	}
	if term2 == nil {
		t.Fatal("the healthy terminal window was not listed")
	}
	if len(terminalDialogWindows(obs2, term2)) != 0 || terminalDead(obs2, term2) {
		t.Fatal("a terminal at its shell prompt is not dead")
	}
}

// "list files in terminal" when the terminal on screen is dead (the
// www-browser error dialog from an earlier URL launch): the dialog is
// dismissed, the dead terminal closed through the window manager, a fresh
// terminal opened in its place, and the listing typed there.
func TestDeadTerminalIsClearedAndListRunsInAFreshTerminal(t *testing.T) {
	home := shortTempDir(t)
	if err := os.WriteFile(filepath.Join(home, "notes.txt"), []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.deadTerminal(home, "www-browser")
	r, rep := d.runner(s, "list files in terminal", true)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q)", rep.status, rep.detail)
	}
	if !strings.Contains(rep.detail, "ls -lah") || !strings.Contains(rep.detail, "notes.txt") {
		t.Fatalf("detail = %q, want the listing read in the fresh terminal", rep.detail)
	}
	typed := strings.Join(d.typed, " | ")
	if !strings.Contains(typed, "ls -lah") {
		t.Fatalf("the listing was not typed in the terminal: %q", typed)
	}
	cmds := strings.Join(d.commands, " | ")
	if !strings.Contains(cmds, "wmctrl -i -c 0x2") {
		t.Fatalf("the dead terminal was not closed through the window manager: %q", cmds)
	}
	if !strings.Contains(cmds, "terminal") {
		t.Fatalf("no fresh terminal was opened: %q", cmds)
	}
	if d.term == nil || d.term.dialog || d.term.dead || len(d.term.lines) == 0 {
		t.Fatalf("the terminal left on screen is not a working one: %+v", d.term)
	}
}

// "check kernel version" after a dead terminal: uname -r is typed in the
// fresh terminal (visible), not answered from a host command with a box.
func TestCheckKernelVersionAfterDeadTerminalTypesUnameInTheTerminal(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.deadTerminal(home, "www-browser")
	r, rep := d.runner(s, "check kernel version", true)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q)", rep.status, rep.detail)
	}
	if !strings.Contains(rep.detail, "7.0.0-56-generic") {
		t.Fatalf("detail = %q, want the kernel version", rep.detail)
	}
	if !strings.Contains(rep.detail, "uname -r") {
		t.Fatalf("detail = %q, want it to say the value was read with uname -r in the terminal", rep.detail)
	}
	typed := strings.Join(d.typed, " | ")
	if !strings.Contains(typed, "uname -r") {
		t.Fatalf("uname -r was not typed in the terminal: %q", typed)
	}
	for _, bad := range []string{"echo $?", "cat ", "| tee", ";"} {
		if strings.Contains(typed, bad) {
			t.Fatalf("the typed line carries a visible wrapper (%q): %q", bad, typed)
		}
	}
}

// A terminal whose screen shows only the block cursor (the letter reader makes
// ";" or "I" of it) has no shell behind it: it is not a terminal to type into.
func TestTerminalWithOnlyCursorNoiseIsDead(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	d.term.lines = []string{";"}
	obs := s.NewObservation(d.screen(), d.windowsJSON(), image.Point{}, false, 0)
	var term *x11Window
	for _, w := range x11WindowsOf(obs) {
		if w.Class == "Xfce4-terminal" && !isDialogWindow(w) {
			ww := w
			term = &ww
		}
	}
	if term == nil {
		t.Fatal("the terminal window was not listed")
	}
	if !terminalEmptyIn(obs, term) || !terminalDead(obs, term) {
		t.Fatalf("a terminal showing only cursor noise must read as dead (lines: %q)", terminalLastLines(obs, term, 3))
	}
	r, _ := d.runner(s, "list files in terminal", true)
	if got := r.shellTerminalIn(obs); got != nil {
		t.Fatalf("shellTerminalIn returned a cursor-only terminal: %+v", got)
	}
}
