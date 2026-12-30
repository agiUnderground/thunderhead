package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// paintPanelClock draws a top panel with the applications button at the left
// and a text clock ("16:09") at the right.
func paintPanelClock(t *testing.T, raw []byte, text string) *image.RGBA {
	t.Helper()
	img := newSynthScreen(1920, 1080).withPanel().withApplicationsButton().img
	if text != "" {
		drawTestLine(t, raw, img, 14, text, 1740, 5)
	}
	return img
}

// The panel clock prober picks the panel item that reads a clock time — not
// the applications button, and not a blind panel corner when no clock can be
// read.
func TestPanelClockReadsTheClockItem(t *testing.T) {
	raw := crashPageTestFont(t)
	s := newTestSpace(t)
	img := paintPanelClock(t, raw, "16:09")
	obs := s.NewObservation(img, "", image.Pt(960, 540), true, 0)
	obs.ReadText = true
	evs := probe(t, &panelClockProber{}, obs, Scope{Space: s, ConceptID: "de.panel-clock"})
	if len(evs) == 0 {
		t.Fatal("the clock item reading 16:09 was not found")
	}
	r := evs[0].Rect
	if r.X0 < 1600 {
		t.Fatalf("clock at %v, want the right-end clock item (not the launcher at the left)", r)
	}
	// Without a clock reading there is no blind corner fallback.
	noClock := paintPanelClock(t, raw, "")
	obs2 := s.NewObservation(noClock, "", image.Pt(960, 540), true, 0)
	obs2.ReadText = true
	if evs2 := probe(t, &panelClockProber{}, obs2, Scope{Space: s, ConceptID: "de.panel-clock"}); len(evs2) != 0 {
		t.Fatalf("a panel without a clock yielded %v, want none (no blind corner fallback)", evs2)
	}
	if !clockTimeIn("16:09") || !clockTimeIn("4:09 pm") || !clockTimeIn("15.42") {
		t.Fatal("clockTimeIn must recognize clock times")
	}
	for _, no := range []string{"Falkon", "", "Settings", "2026-12-30", "127.0.0.1"} {
		if clockTimeIn(no) {
			t.Errorf("clockTimeIn(%q) = true, want false", no)
		}
	}
}

// "open clock": the panel clock is clicked and its popup opening near the
// clock confirms it.
func TestShowTimeOpensTheClockPopup(t *testing.T) {
	raw := crashPageTestFont(t)
	img1 := paintPanelClock(t, raw, "16:09")
	img2 := paintPanelClock(t, raw, "16:09")
	// The clock's popup (a calendar/time panel) opens under the clock.
	drawMenu(img2, Rect{1500, 40, 1900, 420})
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img1, img2}}
	act.advance = src.advance
	r := NewRunner(RunnerDeps{Space: s, TaskID: "clock1", Request: "open clock", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open clock: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s), want completed", rep.status, rep.message)
	}
	if len(act.clicks) != 1 {
		t.Fatalf("clicks = %v, want one click on the panel clock", act.clicks)
	}
	cx := act.clicks[0][0]
	if cx < 1600 {
		t.Fatalf("clicked (%d,%d), not the clock at the right end of the panel", cx, act.clicks[0][1])
	}
	if !strings.Contains(rep.detail, "clock popup") {
		t.Fatalf("detail = %q, want the clock popup named", rep.detail)
	}
}

// "open clock" whose click opens the applications menu instead (the click
// landed on the launcher) fails: it closes the menu and never claims the
// clock popup opened.
func TestOpenClockOpeningAMenuFails(t *testing.T) {
	raw := crashPageTestFont(t)
	img1 := paintPanelClock(t, raw, "16:09")
	img2 := paintPanelClock(t, raw, "16:09")
	// A menu opens at the far left (the applications menu), not by the clock.
	drawMenu(img2, Rect{0, 27, 500, 527})
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img1, img2}}
	act.advance = src.advance
	r := NewRunner(RunnerDeps{Space: s, TaskID: "clock2", Request: "open clock", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open clock: %v", err)
	}
	if rep.status == executionengine.StatusCompleted {
		t.Fatalf("a menu opened instead of the clock, yet the task reported %s: %s", rep.status, rep.message)
	}
	if rep.status != executionengine.StatusBroken {
		t.Fatalf("status = %s, want broken", rep.status)
	}
	if !strings.Contains(rep.detail, "opened a menu") {
		t.Fatalf("detail = %q, want it to say a menu opened, not the clock", rep.detail)
	}
	// It closes the menu it opened.
	foundEsc := false
	for _, k := range act.keys {
		if k == "esc" {
			foundEsc = true
		}
	}
	if !foundEsc {
		t.Fatalf("keys = %v, want Escape to dismiss the menu it opened", act.keys)
	}
}

// "open clock" when no other window/menu appears after the click fails too.
func TestOpenClockWithNoPopupFails(t *testing.T) {
	raw := crashPageTestFont(t)
	img := paintPanelClock(t, raw, "16:09")
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img}}
	act.advance = src.advance
	r := NewRunner(RunnerDeps{Space: s, TaskID: "clock3", Request: "open clock", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open clock: %v", err)
	}
	if rep.status == executionengine.StatusCompleted {
		t.Fatalf("nothing opened, yet the task reported success: %s", rep.message)
	}
	if !strings.Contains(rep.detail, "opened no clock popup") {
		t.Fatalf("detail = %q", rep.detail)
	}
}

// "show time" only reports the time: it does not click anything.
func TestShowTimeReportsWithoutClicking(t *testing.T) {
	raw := crashPageTestFont(t)
	img := paintPanelClock(t, raw, "16:09")
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img}}
	act.advance = src.advance
	r := NewRunner(RunnerDeps{Space: s, TaskID: "clock4", Request: "show time", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 6 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("show time: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s)", rep.status, rep.message)
	}
	if len(act.clicks) != 0 {
		t.Fatalf("show time must not click: clicks = %v", act.clicks)
	}
	if !strings.Contains(rep.detail, "current time:") {
		t.Fatalf("detail = %q", rep.detail)
	}
}

var _ = color.RGBA{}
