package conceptspace

import (
	"context"
	"image"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// openBrowserRunner builds a runner for "open a browser" on a synthetic
// desktop where the browser window appears once its command has run. The
// window manager's list (windows) answers for the browser window.
func openBrowserRunner(t *testing.T, request string, windows func(ctx context.Context) (string, error)) (*Runner, *fakeActuator, *fakeReporter, *frameSource) {
	t.Helper()
	s := newTestSpace(t)
	before := newSynthScreen(1920, 1080).withPanel().withApplicationsButton().img
	after := newSynthScreen(1920, 1080).withPanel().withApplicationsButton().withWindow(Rect{100, 100, 1100, 800}).img
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{before, after}}
	act.advance = src.advance
	r := NewRunner(RunnerDeps{Space: s, TaskID: "openbrowser", Request: request, Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 10 * time.Second})
	return r, act, rep, src
}

// After "open a browser" runs the browser's command, the Firefox window that
// appears confirms the opening: the task completes. It used to fail with
// "response not confirmed" — an expectation on net.response (a client-server
// response) that the screen can never show — although the window was open.
func TestOpenBrowserVerifiesTheOpenedWindow(t *testing.T) {
	var act *fakeActuator
	windows := func(ctx context.Context) (string, error) {
		if act == nil || len(act.commands) == 0 {
			return `{"windows":[]}`, nil // nothing open before the browser is started
		}
		return `{"windows":[{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","state":["_NET_WM_STATE_MAXIMIZED_VERT","_NET_WM_STATE_MAXIMIZED_HORZ"],"x":100,"y":100,"width":1920,"height":1080}]}`, nil
	}
	r, a, rep, _ := openBrowserRunner(t, "open a browser", windows)
	act = a
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open a browser: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s), want completed", rep.status, rep.message)
	}
	if len(act.commands) == 0 || !strings.Contains(act.commands[0], "firefox") {
		t.Fatalf("commands = %v, want the browser's own command", act.commands)
	}
	var windowOf, netResponse bool
	for _, e := range r.Episode().Expectations {
		if e.ConceptID == CWindow && e.Relation == "window-of" && e.Target == "desktop.web-browser" {
			windowOf = true
			if e.Status != "met" {
				t.Errorf("the window-of expectation is %s, want met", e.Status)
			}
		}
		if e.ConceptID == "net.response" || e.ConceptID == "net.request" {
			netResponse = true
		}
	}
	if !windowOf {
		t.Fatalf("no window-of expectation for the opened browser: %+v", r.Episode().Expectations)
	}
	if netResponse {
		t.Fatalf("an expectation no screen can show (a network response) must not be awaited: %+v", r.Episode().Expectations)
	}
}

// The human-observer stage of opening a program: the window the browser
// opened is maximized the way a person does it — its maximize button is
// pressed and the window manager reports the window maximized.
func TestOpenBrowserMaximizesTheOpenedWindow(t *testing.T) {
	var act *fakeActuator
	windows := func(ctx context.Context) (string, error) {
		if act == nil || len(act.commands) == 0 {
			return `{"windows":[]}`, nil
		}
		if len(act.clicks) == 0 {
			return `{"windows":[{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","state":[],"x":100,"y":100,"width":1000,"height":700}]}`, nil
		}
		return `{"windows":[{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","state":["_NET_WM_STATE_MAXIMIZED_VERT","_NET_WM_STATE_MAXIMIZED_HORZ"],"x":0,"y":0,"width":1920,"height":1080}]}`, nil
	}
	r, a, rep, _ := openBrowserRunner(t, "open a browser", windows)
	act = a
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open a browser: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s)", rep.status, rep.message)
	}
	if len(act.clicks) != 1 {
		t.Fatalf("clicks = %v, want one click on the window's maximize button", act.clicks)
	}
	// The maximize button is the middle one of the header's three buttons.
	w := Rect{100, 100, 1100, 800}
	cx, cy := act.clicks[0][0], act.clicks[0][1]
	if cx < w.X1-70 || cx > w.X1-40 || cy < w.Y0 || cy > w.Y0+30 {
		t.Fatalf("clicked (%d,%d), not the maximize button of the window at %v", cx, cy, w)
	}
	met := false
	for _, ev := range r.Episode().Timeline {
		if ev.Type == "met" && strings.Contains(ev.Note, "human-observer stage") && strings.Contains(ev.Note, "maximized") {
			met = true
		}
	}
	if !met {
		t.Fatalf("the maximize was not confirmed in the timeline: %+v", r.Episode().Timeline)
	}
}

// A request that asks for the window to stay as it is opened is obeyed: the
// engine does not force-maximize the browser.
func TestOpenBrowserWithoutMaximizeLeavesTheWindow(t *testing.T) {
	var act *fakeActuator
	windows := func(ctx context.Context) (string, error) {
		if act == nil || len(act.commands) == 0 {
			return `{"windows":[]}`, nil
		}
		return `{"windows":[{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","state":[],"x":100,"y":100,"width":1000,"height":700}]}`, nil
	}
	r, a, rep, _ := openBrowserRunner(t, "open a browser without maximizing it", windows)
	act = a
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open a browser without maximizing it: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s)", rep.status, rep.message)
	}
	if len(act.clicks) != 0 {
		t.Fatalf("the window must not be maximized: clicks = %v", act.clicks)
	}
	found := false
	for _, ev := range r.Episode().Timeline {
		if ev.Type == "judge" && strings.Contains(ev.Note, "left as it was opened") {
			found = true
		}
	}
	if !found {
		t.Fatalf("the request not to maximize was not recorded: %+v", r.Episode().Timeline)
	}
}

func TestKeepOpenedWindowPhrases(t *testing.T) {
	for _, req := range []string{
		"open a browser without maximizing it",
		"open firefox without maximizing",
		"open firefox and don't maximize it",
		"open firefox, keep it small",
		"open the browser not maximized",
		"open firefox without fullscreen",
		"open browser and leave it as it is",
	} {
		if !keepOpenedWindow(req) {
			t.Errorf("%q: the window must be left as it opens", req)
		}
	}
	for _, req := range []string{"open a browser", "open firefox", "open firefox and go to example.com"} {
		if keepOpenedWindow(req) {
			t.Errorf("%q: a person maximizes the window that was opened", req)
		}
	}
}
