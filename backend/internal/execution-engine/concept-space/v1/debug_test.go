package conceptspace

import (
	"context"
	"errors"
	"image"
	"image/color"
	"testing"
	"time"
)

// Investigation: every action is a step the operator lets go or denies; a
// verdict is adopted like a verified outcome and tunables persist.
func TestStepModeVerdictAndTunables(t *testing.T) {
	s := newTestSpace(t)
	st := s.Step()
	if st.Enabled() || st.View() != nil {
		t.Fatal("step mode must be off by default")
	}
	st.Set(true)
	done := make(chan bool, 1)
	go func() { done <- st.Wait(context.Background(), "action", "click (1,2)") }()
	waitPaused(t, st)
	if v := st.View(); v == nil || !v.Paused || v.Kind != "action" || v.At != "click (1,2)" {
		t.Fatalf("step view = %+v", v)
	}
	if !st.Release(true) { // deny
		t.Fatal("release while paused must succeed")
	}
	if <-done {
		t.Fatal("a denied step must report false")
	}
	if st.Release(false) {
		t.Fatal("nothing was waiting")
	}

	act := &fakeActuator{}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "t", Actuator: act, NoSentinel: true})
	ctx := context.Background()
	go func() { waitPaused(t, st); st.Release(false) }()
	if err := r.deps.Actuator.Click(ctx, 10, 20); err != nil || len(act.clicks) != 1 {
		t.Fatalf("allowed click: err=%v clicks=%+v", err, act.clicks)
	}
	go func() { waitPaused(t, st); st.Release(true) }()
	if err := r.deps.Actuator.Click(ctx, 30, 40); !errors.Is(err, ErrDenied) || len(act.clicks) != 1 {
		t.Fatalf("denied click must not act: err=%v clicks=%+v", err, act.clicks)
	}
	st.Set(false)
	if err := r.deps.Actuator.Click(ctx, 50, 60); err != nil || len(act.clicks) != 2 {
		t.Fatalf("with step mode off actions run freely: err=%v clicks=%+v", err, act.clicks)
	}

	// Verdict on the target's recognition: its relation is reinforced, durably.
	edge := s.Graph().Edges()[0]
	s.SetCurrentEpisode(&Episode{Target: &Resolution{ConceptID: CWindow, ConceptName: "window"},
		Chain: []*ChainItem{{EdgeID: edge.ID, Evidence: []*Evidence{{ProberID: "pixel.regions", ConceptID: CWindow}}}}})
	if err := s.ApplyVerdict(0, true, "that is the window"); err != nil {
		t.Fatal(err)
	}
	if s.learned[edge.ID].Successes != 1 {
		t.Fatalf("verdict not learned: %+v", s.learned[edge.ID])
	}
	var verdict bool
	for _, ev := range s.Memory().Snapshot().Timeline {
		if ev.Kind == "verdict" {
			verdict = true
		}
	}
	if !verdict {
		t.Fatal("verdict not on the world timeline")
	}
	if err := s.ApplyVerdict(7, false, ""); err == nil {
		t.Fatal("unknown attempt must be refused")
	}

	// Tunables apply and persist.
	tu := Tunables{IdentifyThreshold: 0.7, HardThreshold: 0.6, MaxAnchors: 5, EntropySpike: 0.05, EnvLearnRate: 0.3}
	if err := s.SetTunables(tu); err != nil {
		t.Fatal(err)
	}
	if got := s.Tunables(); got != tu || s.config.IdentifyThreshold != 0.7 || s.config.MaxAnchors != 5 {
		t.Fatalf("tunables = %+v (config %+v)", got, s.config)
	}
	if err := s.SetTunables(Tunables{IdentifyThreshold: 2, HardThreshold: 0.5, MaxAnchors: 8, EntropySpike: 0.02, EnvLearnRate: 0.2}); err == nil {
		t.Fatal("out-of-range tunables must be refused")
	}
}

func waitPaused(t *testing.T, st *StepState) {
	t.Helper()
	deadline := time.Now().Add(2 * time.Second)
	for time.Now().Before(deadline) {
		if v := st.View(); v != nil && v.Paused {
			return
		}
		time.Sleep(time.Millisecond)
	}
	t.Fatal("engine never paused at the step")
}

// The overlay the session stream shows must render with evidence and recorded
// pixel reads present.
func TestOverlayRenders(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).withPanel().withWindow(Rect{400, 200, 1200, 800}).img
	s.SetRecordPixels(true)
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	_ = s.ensureEvidence(context.Background(), obs, CWindow, 0)
	_ = s.NewEvaluator(obs).Evaluate(context.Background(), CWindow, 8)
	s.SetRecordPixels(false)
	// A recognized object at the top-left corner: its tag must stay inside.
	s.SetCurrentEpisode(&Episode{OnScreen: []*Instance{{ID: "i1", ConceptID: CWindow, ConceptName: "window", Rect: Rect{0, 0, 600, 400}, Posterior: 0.92, Identified: true}}})
	data, err := s.Overlay(true)
	if err != nil || len(data) < 1000 {
		t.Fatalf("overlay: err=%v bytes=%d", err, len(data))
	}
	if v := s.Debug(); len(v.Probers) == 0 || v.Pixels == 0 {
		t.Fatalf("debug view should list probers and recorded pixels: %+v", v)
	}
}

func TestOverlayImageOnUsesFreshBase(t *testing.T) {
	s := newTestSpace(t)
	// The observation is black; the live base is a light gray screen.
	s.NewObservation(newSynthScreen(1920, 1080).img, "", image.Point{}, false, 0)
	base := newSynthScreen(1920, 1080).img
	fill(base, Rect{0, 0, 1920, 1080}, color.RGBA{200, 210, 220, 255})
	out, err := s.OverlayImageOn(base, false)
	if err != nil {
		t.Fatal(err)
	}
	// Nothing was found on the black observation, so the corner is the base.
	if c := out.RGBAAt(1919, 1079); c.R != 200 || c.G != 210 || c.B != 220 {
		t.Fatalf("overlay should sit on the fresh base, got %v", c)
	}
	// A nil base keeps the observation's own frame.
	own, err := s.OverlayImageOn(nil, false)
	if err != nil {
		t.Fatal(err)
	}
	if c := own.RGBAAt(1919, 1079); c.R != 0 || c.G != 0 || c.B != 0 {
		t.Fatalf("nil base should use the observation frame, got %v", c)
	}
}
