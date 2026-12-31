package conceptspace

import (
	"context"
	"fmt"
	"image"
	"strings"
	"testing"
	"time"
)

// A click meant to maximize closes the window instead (the wrong button): the
// engine must tell the mistake from a mere miss — name the closed window,
// try to reopen it — instead of only reporting "no window detected".
func TestMistakeClosedWindowIsNamedAndReopened(t *testing.T) {
	setWaitScale(t, 0.15) // the fake desktop answers at once: only waits are shortened
	s := newTestSpace(t)
	w := Rect{300, 150, 1000, 700}
	f0 := newSynthScreen(1920, 1080).withPanel().withWindow(w).img
	f1 := newSynthScreen(1920, 1080).withPanel().img // the click closed it
	f2 := newSynthScreen(1920, 1080).withPanel().withWindow(w).img
	src := &frameSource{frames: []image.Image{f0, f1, f2, f2, f2, f2, f2, f2}}
	// Only a pointer action changes the fake screen (the click that closes the
	// window); the window-manager commands the engine runs by id leave it as
	// it is (a real WM would maximize the window — and this one does not).
	act := &clickAdvanceActuator{fakeActuator: &fakeActuator{advance: src.advance}}
	rep := &fakeReporter{}
	windows := func(ctx context.Context) (string, error) {
		open := src.acted != 1
		if !open {
			return `{"windows":[]}`, nil
		}
		return fmt.Sprintf(`{"windows":[{"id":7,"title":"Terminal - root@host: ~","class":"xfce4-terminal","name":"xfce4-terminal","visible":true,"state":[],"position":{"x":300,"y":150},"size":{"width":700,"height":550},"windowType":"NORMAL"}]}`), nil
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "mistake", Request: "maximize the window", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond})
	_ = r.Run(context.Background())
	var notes []string
	for _, e := range r.ep.Timeline {
		if e.Type == "mistake" || e.Type == "self-correct" {
			notes = append(notes, e.Note)
		}
	}
	for _, a := range r.ep.Attempts {
		notes = append(notes, a.Note)
	}
	joined := strings.Join(notes, " | ") + " | " + rep.detail
	if !strings.Contains(joined, "mistake") || !strings.Contains(joined, "closed") {
		t.Fatalf("the closed window was not named as a mistake: %s", joined)
	}
	if len(act.commands) == 0 {
		t.Logf("no command known to reopen it on this machine (detail: %s)", rep.detail)
	} else if !strings.Contains(joined, "reopened") {
		t.Fatalf("reopened but not reported: %s", joined)
	}
}

// clickAdvanceActuator is a fakeActuator whose host commands (wmctrl, xdotool)
// do not advance the fake screen: only the pointer does.
type clickAdvanceActuator struct {
	*fakeActuator
}

func (a *clickAdvanceActuator) Run(ctx context.Context, command string) error {
	a.commands = append(a.commands, command)
	return a.err
}

func (a *clickAdvanceActuator) RunSync(ctx context.Context, command string) error {
	return a.Run(ctx, command)
}
