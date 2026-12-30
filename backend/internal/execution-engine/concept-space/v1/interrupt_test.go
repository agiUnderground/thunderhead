package conceptspace

import (
	"context"
	"image"
	"strings"
	"testing"
	"time"
)

// settle: evidence from two independent probers corroborates an instance and
// lifts it; a candidate held up only by the prober that proposed it, weakly,
// is discounted; a concept the graph says excludes it, confidently evidenced
// on the same spot, counts against it.
func TestSettleCorroborationAndContradiction(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).img
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	ev := s.NewEvaluator(obs)
	rect := Rect{400, 200, 1200, 800}

	mk := func() *Instance {
		return &Instance{
			ConceptID: "desktop.window", ConceptName: "window", Rect: rect,
			Anchor: &Evidence{ConceptID: "desktop.window", ProberID: "pixel.regions", Conf: 0.55, Rect: rect},
			Chain: []*ChainItem{
				{Order: 0, Relation: "candidate", Status: StatusSatisfied, ConceptID: "desktop.window",
					Evidence: []*Evidence{{ConceptID: "desktop.window", ProberID: "pixel.regions", Conf: 0.55, Rect: rect}}},
			},
		}
	}

	// One weak source: discounted below the raw odds.
	one := mk()
	one.LogOdds = 1.5
	ev.settle(one)
	if one.Corroborated || len(one.Sources) != 1 {
		t.Fatalf("one source: corroborated=%v sources=%v", one.Corroborated, one.Sources)
	}
	if one.LogOdds >= 1.5 {
		t.Fatalf("a lone weak prober must be discounted: logOdds = %v", one.LogOdds)
	}

	// Two independent probers: corroborated, the belief rises.
	two := mk()
	two.LogOdds = 1.5
	two.Chain = append(two.Chain, &ChainItem{Order: 1, Relation: RelHasPart, Status: StatusSatisfied,
		ConceptID: "desktop.window-header", Evidence: []*Evidence{{ConceptID: "desktop.window-header", ProberID: "pixel.header", Conf: 0.8, Rect: Rect{400, 200, 1200, 228}}}})
	ev.settle(two)
	if !two.Corroborated || len(two.Sources) != 2 {
		t.Fatalf("two sources: corroborated=%v sources=%v", two.Corroborated, two.Sources)
	}
	if two.LogOdds <= 1.5 {
		t.Fatalf("independent confirmation must lift the belief: logOdds = %v", two.LogOdds)
	}

	// Contradiction: a concept that excludes this one is confidently on the
	// same spot (state.open / state.closed are an exclusive pair in the seed).
	obs.Add(&Evidence{ConceptID: "state.closed", ProberID: "test", Conf: 0.9, Rect: rect})
	contra := &Instance{
		ConceptID: "state.open", ConceptName: "open", Rect: rect,
		Anchor:  &Evidence{ConceptID: "state.open", ProberID: "test", Conf: 0.9, Rect: rect},
		LogOdds: 1.5,
	}
	ev.settle(contra)
	if contra.LogOdds >= 1.0 {
		t.Fatalf("a contradicting concept on the same spot must count against it: logOdds = %v", contra.LogOdds)
	}
}

// revalidateInstance: a window moved by hand while the way is being planned is
// found again where it went; a window that vanished stops the attempt instead
// of clicking where it was.
func TestRevalidateMovedWindow(t *testing.T) {
	s := newTestSpace(t)
	oldRect := Rect{400, 200, 1200, 800}
	newRect := Rect{600, 320, 1400, 920}
	imgOld := newSynthScreen(1920, 1080).withWindow(oldRect).img
	imgNew := newSynthScreen(1920, 1080).withWindow(newRect).img
	imgGone := newSynthScreen(1920, 1080).img

	src := &frameSource{frames: []image.Image{imgOld, imgNew, imgGone}}
	act := &fakeActuator{}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "reval", Request: "close the window", Reporter: &fakeReporter{}, Actuator: act, NoSentinel: true,
		Capture: src.capture, PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond})

	obs0 := s.NewObservation(imgOld, "", image.Point{}, false, 0)
	r.recogRef = obs0
	var inst *Instance
	for _, c := range s.NewEvaluator(obs0).Evaluate(context.Background(), CWindow, 8) {
		if c.Identified && (inst == nil || c.Posterior > inst.Posterior) {
			inst = c
		}
	}
	if inst == nil || inst.Rect.IoU(oldRect) < 0.7 {
		t.Fatalf("window not recognized: %+v", inst)
	}

	// Nothing changed: the same instance, no note.
	fresh, note, ok := r.revalidateInstance(context.Background(), CWindow, inst)
	if !ok || note != "" || fresh.Rect.IoU(oldRect) < 0.7 {
		t.Fatalf("unchanged screen: ok=%v note=%q rect=%v", ok, note, fresh.Rect)
	}

	// The window was moved: the instance follows it.
	src.acted = 1
	fresh, note, ok = r.revalidateInstance(context.Background(), CWindow, inst)
	if !ok {
		t.Fatalf("moved window reported gone: %q", note)
	}
	if !strings.Contains(note, "moved") || fresh.Rect.IoU(newRect) < 0.7 {
		t.Fatalf("moved window not followed: note=%q rect=%v", note, fresh.Rect)
	}

	// The window is gone: the attempt must stop, not click where it was.
	src.acted = 2
	_, note, ok = r.revalidateInstance(context.Background(), CWindow, fresh)
	if ok || !strings.Contains(note, "no longer on screen") {
		t.Fatalf("vanished window: ok=%v note=%q", ok, note)
	}
}

// A dialog the task did not open appears while the result of an action is
// awaited. It is detected, dismissed with Escape (never clicked), recorded,
// and the same way is retried against the fresh screen; the retry succeeds.
func TestUnexpectedDialogInterruptedAndRetried(t *testing.T) {
	s := newTestSpace(t)
	before := newSynthScreen(1920, 1080).withPanel().withApplicationsButton().withSystray().img
	withMenu := newSynthScreen(1920, 1080).withPanel().withApplicationsButton().withSystray().withMenu().img
	// Frames: before the click, the dialog (its pixels need not differ — the
	// window manager names it), after Escape, and the menu after the retry.
	src := &frameSource{frames: []image.Image{before, before, before, withMenu}}
	act := &fakeActuator{}
	act.advance = src.advance
	rep := &fakeReporter{}
	const dialogJSON = `{"windows":[{"id":7,"title":"Error","class":"dialog","type":"dialog","x":600,"y":300,"width":420,"height":180}]}`
	windows := func(ctx context.Context) (string, error) {
		if src.acted == 1 {
			return dialogJSON, nil
		}
		return `{"windows":[]}`, nil
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "intr", Request: "open applications menu", Reporter: rep, Actuator: act,
		Windows: windows, NoSentinel: true, Capture: src.capture,
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 15 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatal(err)
	}
	if rep.status != "completed" {
		t.Fatalf("status = %s (%s)", rep.status, rep.detail)
	}
	// Escape was pressed for the unexpected dialog (never a click on it), and
	// the way was tried again: the applications button is clicked twice.
	esc := false
	for _, k := range act.keys {
		if k == "esc" {
			esc = true
		}
	}
	if !esc {
		t.Fatalf("the unexpected dialog was not dismissed: keys = %v", act.keys)
	}
	if len(act.clicks) != 2 {
		t.Fatalf("clicks = %v, want two (one before the dialog, one after dismissing it)", act.clicks)
	}
	// The interruption is in the timeline and in working memory.
	found := false
	for _, ev := range r.Episode().Timeline {
		if ev.Type == "interrupt" || ev.Type == "recover" {
			found = true
		}
	}
	if !found {
		t.Fatalf("no interrupt/recover event in the timeline: %+v", r.Episode().Timeline)
	}
	if f, ok := s.Memory().GetFact("interrupt.last"); !ok || f.ConceptID != "desktop.dialog" {
		t.Fatalf("interruption fact not remembered: %+v %v", f, ok)
	}
}
