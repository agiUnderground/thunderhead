package conceptspace

import (
	"context"
	"image"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// A program that is slow to put up its window (a cold start after its
// install: GIMP takes tens of seconds) is waited for while its process is
// running — the open is not counted a miss and the next way (a menu, an
// application finder, a second launch) is not tried while it starts.
func TestSlowStartingProgramIsWaitedFor(t *testing.T) {
	setWaitScale(t, 0.15)
	freshToolsOnPath(t, "apt-get", "firefox=/bin/true")
	old := terminalProgramProcessRunning
	terminalProgramProcessRunning = func(bin string) bool { return bin == "firefox" }
	t.Cleanup(func() { terminalProgramProcessRunning = old })

	s := newTestSpace(t)
	before := newSynthScreen(1920, 1080).withPanel().withApplicationsButton().img
	after := newSynthScreen(1920, 1080).withPanel().withApplicationsButton().withWindow(Rect{100, 100, 1100, 800}).img
	act := &fakeActuator{}
	rep := &fakeReporter{}
	const winJSON = `{"windows":[{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","state":["_NET_WM_STATE_MAXIMIZED_VERT","_NET_WM_STATE_MAXIMIZED_HORZ"],"x":100,"y":100,"width":1920,"height":1053}]}`
	start := time.Now()
	// The window comes up long after the usual look (8 s, scaled): the
	// program is slow to start, not failing.
	up := func() bool {
		return len(act.commands) > 0 && time.Since(start) >= 3500*time.Millisecond
	}
	capture := func(ctx context.Context) (image.Image, error) {
		if up() {
			return after, nil
		}
		return before, nil
	}
	windows := func(ctx context.Context) (string, error) {
		if !up() {
			return `{"windows":[]}`, nil
		}
		return winJSON, nil
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "slow-start", Request: "open a browser", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: capture, Windows: windows, PollBase: 50 * time.Millisecond, PollMax: 100 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 30 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open a browser: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		var notes []string
		for _, ev := range r.Episode().Timeline {
			if ev.Type != "observe" {
				notes = append(notes, ev.Type+" "+ev.Concept+": "+ev.Note)
			}
		}
		t.Fatalf("status = %s (%s), want completed after the slow start\n%s", rep.status, rep.message, strings.Join(notes, "\n"))
	}
	if len(act.commands) != 1 {
		t.Fatalf("commands = %v, want the browser's command run once (no second launch while it starts)", act.commands)
	}
	waited := false
	for _, ev := range r.Episode().Timeline {
		if ev.Type == "explore" && strings.Contains(ev.Note, "process is running but its window is not up yet") {
			waited = true
		}
	}
	if !waited {
		t.Fatalf("the slow start was not waited for: %+v", r.Episode().Timeline)
	}
}
