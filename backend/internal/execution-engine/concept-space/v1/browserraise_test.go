package conceptspace

import (
	"context"
	"image"
	"strings"
	"testing"
	"time"
)

// r_namesBrowser tells the requests that work in the browser open now (a
// site, its page, the browser's tabs and address bar) from the ones that ask
// for the browser program itself or for another program.
func TestNamesBrowserRequests(t *testing.T) {
	for _, tc := range []struct {
		res  *Resolution
		want bool
	}{
		{&Resolution{ConceptID: "web.site", ActionID: "act.open"}, true},
		{&Resolution{ConceptID: "web.page", ActionID: "act.click"}, true},
		{&Resolution{ConceptID: "desktop.web-browser", ActionID: "act.new-tab"}, true},
		{&Resolution{ConceptID: "browser.tab", ActionID: "act.close-tab"}, true},
		{&Resolution{ConceptID: "display", ActOn: "browser.url-bar", ActionID: "act.type"}, true},
		{&Resolution{ConceptID: "app.calculator", ActionID: "act.open"}, false},
		{&Resolution{ConceptID: "desktop.terminal", ActionID: "act.open"}, false},
		{nil, false},
	} {
		if got := r_namesBrowser(tc.res); got != tc.want {
			t.Errorf("r_namesBrowser(%+v) = %v, want %v", tc.res, got, tc.want)
		}
	}
}

// A request that works in the browser ("go to example.com", the web search's
// "go to https://duckduckgo.com/?q=…") must bring the browser window to the
// front when another window covers it: a browser handed an address by command
// does not raise its own window, so the page loads behind the covering window
// (a maximized player), the address bar is never on screen, and the open is
// retried — a new tab on every try.
func TestBrowserRequestRaisesCoveredBrowserWindow(t *testing.T) {
	covered := `{"windows":[
		{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","x":0,"y":27,"width":1920,"height":1053,"stackRank":1,"active":false},
		{"id":8,"title":"VLC media player","class":"vlc","instance":"vlc","type":"normal","x":0,"y":27,"width":1920,"height":1053,"stackRank":2,"active":true}
	]}`
	raised := `{"windows":[
		{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","x":0,"y":27,"width":1920,"height":1053,"stackRank":1,"active":true},
		{"id":8,"title":"VLC media player","class":"vlc","instance":"vlc","type":"normal","x":0,"y":27,"width":1920,"height":1053,"stackRank":2,"active":false}
	]}`
	act := &fakeActuator{}
	raiseSent := func(cmd string) bool {
		return strings.Contains(cmd, "wmctrl -i -a 0x7")
	}
	windows := func(ctx context.Context) (string, error) {
		for _, c := range act.commands {
			if raiseSent(c) {
				return raised, nil
			}
		}
		return covered, nil
	}
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).withPanel().img
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img}}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "browserraise", Request: "go to example.com", Reporter: rep, Actuator: act,
		NoSentinel: true, Capture: src.capture, Windows: windows,
		PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 400 * time.Millisecond})
	_ = r.Run(context.Background())
	found := false
	for _, c := range act.commands {
		if raiseSent(c) {
			found = true
			break
		}
	}
	if !found {
		t.Fatalf("commands = %v, want the covered browser window raised (wmctrl -i -a 0x7) first", act.commands)
	}
	if len(act.commands) == 0 || !raiseSent(act.commands[0]) {
		t.Fatalf("commands = %v, want the browser raised before anything else is tried", act.commands)
	}
	// The raise is reported on the timeline.
	noted := false
	for _, ev := range r.Episode().Timeline {
		if strings.Contains(ev.Note, "brought to the front") && strings.Contains(ev.Note, "web browser") {
			noted = true
		}
	}
	if !noted {
		t.Fatalf("timeline has no note that the browser was brought to the front: %v", r.Episode().Timeline)
	}
}

// The browser already on top is left alone: nothing to raise, no window
// manager command for it.
func TestBrowserRequestLeavesVisibleBrowserAlone(t *testing.T) {
	onTop := `{"windows":[
		{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","x":0,"y":27,"width":1920,"height":1053,"stackRank":2,"active":true},
		{"id":8,"title":"VLC media player","class":"vlc","instance":"vlc","type":"normal","x":0,"y":27,"width":1920,"height":1053,"stackRank":1,"active":false}
	]}`
	act := &fakeActuator{}
	windows := func(ctx context.Context) (string, error) { return onTop, nil }
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).withPanel().img
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img}}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "browserontop", Request: "go to example.com", Reporter: rep, Actuator: act,
		NoSentinel: true, Capture: src.capture, Windows: windows,
		PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 300 * time.Millisecond})
	_ = r.Run(context.Background())
	for _, c := range act.commands {
		if strings.Contains(c, "wmctrl -i -a") {
			t.Fatalf("commands = %v, want no window raise when the browser is on top already", act.commands)
		}
	}
}

// The hook leaves "open a browser" to the already-open program path (which
// brings a covered browser forward itself): the page hook must not fire for
// the program open.
func TestBrowserPageHookSkipsOpenBrowserProgram(t *testing.T) {
	if browserPageHook(&Resolution{ConceptID: "desktop.web-browser", ActionID: "act.open"}) {
		t.Fatal("browserPageHook(open a browser) = true, want false (handled as an open program)")
	}
	for _, res := range []*Resolution{
		{ConceptID: "desktop.web-browser", ActionID: "act.new-tab"},
		{ConceptID: "web.site", ActionID: "act.open"},
		{ConceptID: "browser.tab", ActionID: "act.close-tab"},
	} {
		if !browserPageHook(res) {
			t.Errorf("browserPageHook(%s %s) = false, want true", res.ActionID, res.ConceptID)
		}
	}
	if browserPageHook(&Resolution{ConceptID: "app.calculator", ActionID: "act.open"}) {
		t.Error("browserPageHook(open the calculator) = true, want false")
	}
	if browserPageHook(nil) {
		t.Error("browserPageHook(nil) = true, want false")
	}
}
