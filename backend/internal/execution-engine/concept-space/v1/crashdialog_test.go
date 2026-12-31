package conceptspace

import (
	"context"
	"image"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// A crash-reporter window is recognized by what the window manager calls it
// ("GIMP Crash Debug", class "Gimp-debug-tool-3.2", a crash reporter) or by
// the words it shows ("GIMP crashed with a fatal error: fatal error: Aborted").
// An ordinary window or dialog is not one.
func TestCrashReporterDetection(t *testing.T) {
	crash := x11Window{Title: "GIMP Crash Debug", Class: "Gimp-debug-tool-3.2", Instance: "gimp-debug-tool-3.2", Type: "dialog", Width: 782, Height: 458}
	if !crashReporterTitle(crash) {
		t.Error("GIMP's crash debug dialog must be recognized as a crash reporter")
	}
	for _, w := range []x11Window{
		{Title: "Mozilla Firefox", Class: "firefox", Instance: "Navigator"},
		{Title: "Terminal - root@host: ~", Class: "Xfce4-terminal", Instance: "xfce4-terminal"},
		{Title: "Save As", Class: "Gimp", Type: "dialog"},
		{Title: "Warning", Class: "Xfce4-terminal", Type: "dialog"},
		{Title: "Error", Class: "dialog", Type: "dialog"},
	} {
		if crashReporterTitle(w) {
			t.Errorf("%q must not be a crash reporter", w.Title)
		}
	}
	for _, s := range []string{
		"GIMP crashed with a fatal error: fatal error: Aborted",
		"The application crashed unexpectedly",
		"Firefox has stopped working",
		"Send a crash report to the developers",
		"Fatal error: Aborted",
	} {
		if !crashReporterWords(s) {
			t.Errorf("%q must read as a crash report", s)
		}
	}
	for _, s := range []string{
		"Save changes to the image before closing?",
		"Close window? There is still a process running.",
		"Are you sure you want to delete the file?",
	} {
		if crashReporterWords(s) {
			t.Errorf("%q must not read as a crash report", s)
		}
	}
	// The way out of a crash dialog is Close: never Restart, Send report,
	// Open Bug Tracker or Copy Bug Information.
	for _, s := range []string{"Close", "Close Window", "&Close", "Dismiss", "OK"} {
		if !crashCloseLabel(s) {
			t.Errorf("%q should be the crash reporter's Close", s)
		}
	}
	for _, s := range []string{"Restart GIMP", "Open Bug Tracker", "Copy Bug Information", "Send Report", "Report Crash", "Restart"} {
		if crashCloseLabel(s) {
			t.Errorf("%q must not be taken for Close", s)
		}
	}
}

// crashDialogDesk is a fake desktop with a terminal and the crash reporter an
// earlier task's GIMP left on screen.
func crashDialogDesk() (*wdDesktop, *wdWin, *wdWin) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	term := d.add(&wdWin{id: 63, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{10, 85, 827, 568}, noButtons: true})
	crash := d.add(&wdWin{id: 900, title: "GIMP Crash Debug", class: "Gimp-debug-tool-3.2", instance: "gimp-debug-tool-3.2",
		kind: "dialog", rect: Rect{574, 341, 1356, 799}, active: true, crashDialog: true,
		texts: []wdText{
			{"GIMP crashed with a fatal error: fatal error: Aborted", 600, 380},
			{"To help us improve GIMP, you can report the bug with these simple steps:", 600, 420},
		},
		buttons: []wdButton{
			{label: "Copy Bug Information", rect: Rect{590, 730, 750, 770}},
			{label: "Open Bug Tracker", rect: Rect{770, 730, 920, 770}},
			{label: "Close", rect: Rect{940, 730, 1050, 770}, positive: true},
			{label: "Restart GIMP", rect: Rect{1070, 730, 1230, 770}},
		}})
	return d, term, crash
}

// A crash-reporter dialog left on screen from an earlier task is closed by
// its Close button (never Restart GIMP, never the report buttons) — the way a
// person dismisses it.
func TestStrayCrashDialogDismissed(t *testing.T) {
	if wdFontBytes() == nil {
		t.Skip("no sans font to render the dialog text")
	}
	setWaitScale(t, 0.15)
	d, _, crash := crashDialogDesk()
	s := newTestSpace(t)
	act := &wdActuator{fakeActuator: fakeActuator{}, d: d}
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "crash", Request: "open vlc", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond})
	obs := r.observe(context.Background(), true)
	if obs == nil {
		t.Fatal("no observation")
	}
	reps := r.crashReportersOn(context.Background(), obs)
	if len(reps) != 1 || reps[0].win.ID != crash.id {
		t.Fatalf("crash reporters on screen = %+v, want the GIMP Crash Debug dialog", reps)
	}
	if !reps[0].hasBtn {
		t.Fatal("the crash dialog's Close button was not found")
	}
	if !r.dismissStrayCrashReporters(context.Background(), obs) {
		t.Fatal("the stray crash dialog was not dismissed")
	}
	if d.byID(crash.id) != nil {
		t.Fatal("the crash dialog is still on screen")
	}
	if len(d.dialogClicks) != 1 || d.dialogClicks[0] != "Close" {
		t.Fatalf("dialog buttons clicked = %v, want exactly Close (never Restart GIMP / the report buttons)", d.dialogClicks)
	}
	found := false
	for _, ev := range r.Episode().Timeline {
		if ev.Type == "guard" && ev.Concept == "crash-dialog" {
			found = true
			if !strings.Contains(ev.Note, "GIMP Crash Debug") {
				t.Errorf("guard note = %q, want it to name the dialog", ev.Note)
			}
		}
	}
	if !found {
		t.Fatalf("no guard event for the crash dialog: %+v", r.Episode().Timeline)
	}
}

// The next task ("maximize the window") is not blocked by the stray crash
// dialog: it is closed first, the task completes and the dialog guard never
// fails the task for it.
func TestStrayCrashDialogDoesNotBlockTheNextTask(t *testing.T) {
	if wdFontBytes() == nil {
		t.Skip("no sans font to render the dialog text")
	}
	setWaitScale(t, 0.15)
	d, term, crash := crashDialogDesk()
	rep, _, r := runWD(t, d, "maximize the window")
	if rep.status != executionengine.StatusCompleted {
		var notes []string
		for _, ev := range r.Episode().Timeline {
			if ev.Type != "observe" {
				notes = append(notes, ev.Type+" "+ev.Concept+": "+ev.Note)
			}
		}
		t.Fatalf("status = %q (%q), want completed despite the stray crash dialog\n%s", rep.status, rep.detail, strings.Join(notes, "\n"))
	}
	if d.byID(crash.id) != nil {
		t.Fatal("the crash dialog is still on screen after the task")
	}
	if !term.maximized {
		t.Fatalf("the terminal was not maximized: %v", term.rect)
	}
	closeClicked := false
	for _, c := range d.dialogClicks {
		if c == "Close" {
			closeClicked = true
		}
		if c == "Restart GIMP" {
			t.Fatal("Restart GIMP must never be clicked on a crash dialog")
		}
	}
	if !closeClicked {
		t.Fatalf("dialog buttons clicked = %v, want Close on the crash dialog", d.dialogClicks)
	}
	if strings.Contains(strings.ToLower(rep.detail), "did not open") {
		t.Fatalf("the task failed for a dialog it did not open: %q", rep.detail)
	}
}

// A crash reporter named after its program ("GIMP Crash Debug", class
// "Gimp-debug-tool-3.2") is not the program open: "open gimp" must not answer
// "already so — GIMP is on screen" with only the crash dialog there.
func TestCrashDialogIsNotTheProgramOnScreen(t *testing.T) {
	if wdFontBytes() == nil {
		t.Skip("no sans font to render the dialog text")
	}
	setWaitScale(t, 0.15)
	d, _, crash := crashDialogDesk()
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, TaskID: "crash-open", Request: "open gimp", NoSentinel: true,
		Capture: func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows: func(ctx context.Context) (string, error) { return d.windowsJSON(), nil }})
	cw := x11Window{ID: crash.id, Title: crash.title, Class: crash.class, Instance: crash.instance, Type: "dialog", Width: 782, Height: 458}
	if got := programNamedBy(s.Graph(), cw); got != "" {
		t.Fatalf("programNamedBy(crash dialog) = %q, want none: the crash reporter is not the program", got)
	}
	if r.windowNamesProgram(cw, "app.gimp") {
		t.Fatal("the crash dialog must not name the program as a window of it")
	}
	res := &Resolution{ConceptID: "app.gimp", ActOn: "app.gimp", ActionID: "act.open", ConceptName: "GIMP"}
	if r.alreadySo(context.Background(), res, "app.gimp") {
		t.Fatal("a crash-reporter dialog named after the program must not make open say already so")
	}
	if n := r.programWindowCountNow(context.Background(), "app.gimp"); n != 0 {
		t.Fatalf("programWindowCountNow(app.gimp) = %d with only a crash dialog on screen, want 0", n)
	}
	// The real thing (a GIMP window) is still counted.
	gw := x11Window{ID: 77, Title: "*[Untitled]-1.0 (RGB color 8-bit non-linear integer, GIMP built-in sRGB, 1 layer) 1920x1080 – GIMP", Class: "Gimp", Instance: "gimp", Type: "normal", Width: 1920, Height: 1053}
	if !r.windowNamesProgram(gw, "app.gimp") {
		t.Fatal("a GIMP window must still name GIMP")
	}
}
