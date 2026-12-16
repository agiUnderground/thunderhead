package conceptspace

import (
	"context"
	"image"
	"testing"
	"time"
)

func TestDbgUnknown(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).withDesktopIcon(Rect{100, 100, 148, 148}).withDesktopIcon(Rect{300, 100, 348, 148}).img
	act := &fakeActuator{}
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "t-fm", Request: "open file manager", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: func(ctx context.Context) (image.Image, error) { return img, nil }, RetryDelay: time.Millisecond, PollBase: time.Millisecond, PollMax: 2 * time.Millisecond})
	_ = r.Run(context.Background())
	for _, e := range r.Episode().Timeline {
		t.Logf("%s %s %s", e.Type, e.Concept, e.Note)
	}
	t.Logf("act=%v", act)
}
