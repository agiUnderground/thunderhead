package conceptspace

import (
	"context"
	"image"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// "open two calculators side by side" with one calculator already on the
// desktop: the missing instance is opened and both are tiled — one window on
// the left half with its partner never opened is not two calculators side by
// side. (Used to leave the single calculator on the left half and report the
// job done.)
func TestOpenTwoCalculatorsSideBySideOpensTheMissingOne(t *testing.T) {
	d := &fakeDesktop{wins: []*closeWin{
		{id: 1, title: "Calculator", class: "XCalc", instance: "xcalc", rect: Rect{700, 300, 900, 600}},
	}}
	act := &geomActuator{calcActuator: *calcLaunchActuator(d)}
	act.d = d
	s := newTestSpace(t)
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "open-two-calcs-side-by-side", Request: "open two calculators side by side", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond,
		MaxTime: 60 * time.Second,
	})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q), want completed", rep.status, rep.detail)
	}
	if n := calcWins(d); n != 2 {
		t.Fatalf("calculator windows = %d, want 2 (detail %q)", n, rep.detail)
	}
	launches := 0
	for _, cmd := range act.commands {
		if strings.Contains(cmd, "xcalc") || strings.Contains(cmd, "galculator") {
			launches++
		}
	}
	if launches != 1 {
		t.Fatalf("ran %d launch command(s) %v, want 1 (one calculator was already open)", launches, act.commands)
	}
	if !strings.Contains(rep.detail, "left half") || !strings.Contains(rep.detail, "right half") {
		t.Fatalf("detail = %q, want both halves reported", rep.detail)
	}
	var left, right *closeWin
	for _, w := range d.wins {
		if w.rect.X0 == 0 && w.rect.W() == 960 {
			left = w
		}
		if w.rect.X0 == 960 && w.rect.W() == 960 {
			right = w
		}
	}
	if left == nil || right == nil {
		t.Fatalf("windows not tiled left/right: %+v", d.wins)
	}
}
