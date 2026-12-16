package conceptspace

import (
	"context"
	"image"
	"testing"
	"time"
)

func TestDbgClose2(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).withWindow(Rect{400, 200, 1200, 800}).img
	act := &fakeActuator{}
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "t", Request: "close the window", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: func(ctx context.Context) (image.Image, error) { return img, nil }, RetryDelay: time.Millisecond, PollBase: time.Millisecond, PollMax: 2 * time.Millisecond})
	obs := r.observe(context.Background(), true)
	for _, it := range s.NewEvaluator(obs).Evaluate(context.Background(), CWindow, 8) {
		t.Logf("window %+v p=%.2f ident=%v %s", it.Rect, it.Posterior, it.Identified, it.RejectReason)
		for _, item := range it.Chain {
			t.Logf("   %s %s status=%s conf=%.2f note=%s", item.Relation, item.ConceptID, item.Status, item.Conf, item.Note)
		}
	}
	for _, it := range s.NewEvaluator(obs).Evaluate(context.Background(), "desktop.window-button.close", 8) {
		t.Logf("close %+v p=%.2f ident=%v %s", it.Rect, it.Posterior, it.Identified, it.RejectReason)
	}
}
