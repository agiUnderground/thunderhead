package conceptspace

import (
	"context"
	"image"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- 1. A browser window showing its tab-crash page is the browser ----------

// Firefox's tab-crash page is drawn inside the browser's own window, whose
// title becomes "Tab crash reporter — Mozilla Firefox" (Chrome's is "Aw,
// Snap! - Google Chrome"). That window is the browser itself, not the
// crash-reporter dialog a crash leaves behind: the crash-dialog guard must
// not close it (doing so closed the user's browser window — "maximize the
// firefox window" then found no Firefox window at all), and it still counts
// as the Firefox window. A real crash reporter dialog stays one.
func TestR5iTabCrashPageWindowIsNotACrashReporter(t *testing.T) {
	for _, w := range []x11Window{
		{Title: "Tab crash reporter — Mozilla Firefox", Class: "firefox", Instance: "Navigator", Type: "normal", Width: 1280, Height: 947},
		{Title: "Aw, Snap! - Google Chrome", Class: "Google-chrome", Instance: "google-chrome", Type: "normal", Width: 1280, Height: 947},
	} {
		if crashReporterTitle(w) {
			t.Errorf("%q (class %s) must not be a crash-reporter dialog: it is the browser window", w.Title, w.Class)
		}
	}
	for _, w := range []x11Window{
		{Title: "Mozilla Crash Reporter", Class: "firefox", Instance: "Navigator", Type: "dialog", Width: 500, Height: 300},
		{Title: "GIMP Crash Debug", Class: "Gimp-debug-tool-3.2", Instance: "gimp-debug-tool-3.2", Type: "dialog", Width: 782, Height: 458},
	} {
		if !crashReporterTitle(w) {
			t.Errorf("%q (class %s) must still be a crash-reporter dialog", w.Title, w.Class)
		}
	}
	// The tab-crash browser window is a Firefox window (the program's window),
	// so "maximize the firefox window"/"close the firefox window" find it.
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s})
	firefox := x11Window{ID: 9, Title: "Tab crash reporter — Mozilla Firefox", Class: "firefox", Instance: "Navigator", Type: "normal", Width: 1280, Height: 947}
	if !r.windowNamesProgram(firefox, "app.firefox") {
		t.Fatal("the Firefox window showing its tab-crash page must still be a Firefox window")
	}
}

// ---- 2. "open firefox" from workspace 2, Firefox minimized on workspace 1 ---

// The user complaint: "open firefox" called from workspace 2 while Firefox is
// minimized on workspace 1. The engine finds the minimized window on the
// other workspace, brings it back through the window manager (wmctrl -i -a
// de-iconifies it and switches to its workspace), reports that the window is
// shown again — and never starts a second Firefox. Live-verified with real
// Firefox on th-r5i (PASS, 2.5 s).
func TestR5iOpenFirefoxFromWorkspace2RestoresMinimizedOnWorkspace1(t *testing.T) {
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	restored := false
	windows := func(ctx context.Context) (string, error) {
		for _, c := range act.commands {
			if strings.Contains(c, "wmctrl -i -a 0x9") || strings.Contains(c, "windowactivate 9") || strings.Contains(c, "windowmap 9") {
				restored = true
			}
		}
		if restored {
			return `{"windows":[{"id":9,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","desktop":0,"x":0,"y":27,"width":1920,"height":1053,"active":true}],"desktop":0,"desktops":4}`, nil
		}
		return `{"windows":[{"id":9,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","desktop":0,"visible":false,"state":["_NET_WM_STATE_HIDDEN"],"x":0,"y":27,"width":1920,"height":1053}],"desktop":1,"desktops":4}`, nil
	}
	img := newSynthScreen(1920, 1080).withPanel().img
	r := NewRunner(RunnerDeps{Space: s, TaskID: "open-ff-ws2", Request: "open firefox", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: func(ctx context.Context) (image.Image, error) { return img, nil }, Windows: windows,
		PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 20 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open firefox from workspace 2: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q), want completed", rep.status, rep.detail)
	}
	if !restored {
		t.Fatalf("commands = %v, want the minimized window brought back through the window manager", act.commands)
	}
	for _, c := range act.commands {
		tm := strings.TrimSpace(c)
		start := tm == "firefox" || strings.HasPrefix(tm, "firefox ") ||
			strings.Contains(c, "&& firefox") || strings.Contains(c, "; firefox") || strings.Contains(c, "nohup firefox")
		if start {
			t.Fatalf("commands = %v: a second Firefox was started instead of showing the minimized window", act.commands)
		}
	}
	if !strings.Contains(rep.detail, "shown again") {
		t.Fatalf("detail = %q, want the window reported shown again", rep.detail)
	}
}
