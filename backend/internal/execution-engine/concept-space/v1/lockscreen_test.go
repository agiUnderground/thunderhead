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

func lockedScreenImage() *image.RGBA {
	img := newSynthScreen(1920, 1080).img
	fill(img, Rect{0, 0, 1920, 1080}, color.RGBA{0x2c, 0x4a, 0x3a, 255})
	return img
}

func lockedX11JSON() string {
	return `{"windows":[{"id":9,"title":"kscreenlocker_greet","class":"kscreenlocker_greet","instance":"kscreenlocker_greet","type":"normal","x":0,"y":0,"width":1920,"height":1080,"active":true,"state":[]}]}`
}

func unlockedX11JSON() string {
	return `{"windows":[{"id":3,"title":"Desktop","class":"plasmashell","instance":"plasmashell","type":"desktop","x":0,"y":0,"width":1920,"height":1080,"active":false,"state":[]}]}`
}

// On KDE Plasma the locker window (kscreenlocker_greet) names the locked
// screen: the X11 env prober proves it, even after another environment
// concept's lookup ran on the same frame, and a stale panel patch of
// wallpaper does not hide it.
func TestLockedScreenRecognizedOnKDE(t *testing.T) {
	s := newTestSpace(t)
	img := lockedScreenImage()
	obs := s.NewObservation(img, lockedX11JSON(), image.Pt(960, 540), true, 0)
	obs.ReadText = true
	ctx := context.Background()
	// A desktop-environment lookup runs first on the frame (shared prober).
	_ = s.NewEvaluator(obs).Evaluate(ctx, "kde", 4)
	var found *Instance
	for _, inst := range s.NewEvaluator(obs).Evaluate(ctx, "de.lock-screen", 4) {
		if inst.Identified {
			found = inst
			break
		}
	}
	if found == nil {
		t.Fatalf("de.lock-screen not identified on a KDE lock screen: %+v", obs.Evidence("de.lock-screen"))
	}
	// The pixel prober alone sees the locker window too, with or without
	// stale panel-shaped wallpaper patches.
	obs.Add(&Evidence{ConceptID: CPanel, ProberID: "pixel.panel", Conf: 0.7, Rect: Rect{1280, 1008, 1500, 1080}})
	evs := probe(t, &lockScreenProber{}, obs, Scope{Space: s, ConceptID: "de.lock-screen"})
	if len(evs) == 0 || evs[0].Conf < 0.9 {
		t.Fatalf("pixel.lock-screen on a locked KDE screen = %+v, want high-confidence evidence", evs)
	}
	// An unlocked desktop with a real full-width panel is not a lock screen.
	unlocked := newSynthScreen(1920, 1080).withPanel().img
	obs2 := s.NewObservation(unlocked, unlockedX11JSON(), image.Pt(960, 540), true, 0)
	if evs := probe(t, &lockScreenProber{}, obs2, Scope{Space: s, ConceptID: "de.lock-screen"}); len(evs) != 0 {
		t.Fatalf("an unlocked desktop was taken for a lock screen: %+v", evs)
	}
}

// The engine unlocks a locked screen (password + Enter), verifies it is
// gone, and CONTINUES the task that was asked for.
func TestUnlockScreenThenContinuesTask(t *testing.T) {
	t.Setenv("DESKTOP_PASSWORD", "secret")
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	locked := lockedScreenImage()
	unlocked := newSynthScreen(1920, 1080).withPanel().img
	src := &frameSource{frames: []image.Image{locked, unlocked}}
	act.advance = func() {
		for _, k := range act.keys {
			if k == "enter" {
				src.advance()
			}
		}
	}
	windows := func(ctx context.Context) (string, error) {
		if src.acted == 0 {
			return lockedX11JSON(), nil
		}
		return unlockedX11JSON(), nil
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "lock1", Request: "show time", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("show time on a locked screen: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s), want completed after unlocking", rep.status, rep.message)
	}
	typedPw := false
	for _, typed := range act.typed {
		if typed == "secret" {
			typedPw = true
		}
	}
	if !typedPw {
		t.Fatalf("typed = %v, want the desktop password typed into the greeter", act.typed)
	}
	if !strings.Contains(rep.detail, "current time") {
		t.Fatalf("detail = %q, want the task to continue after unlocking", rep.detail)
	}
}

// When the screen stays locked (no password, no unlock command works), the
// task fails with a clear message instead of acting on the hidden desktop.
func TestUnlockScreenFailureIsReported(t *testing.T) {
	t.Setenv("DESKTOP_PASSWORD", "")
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	locked := lockedScreenImage()
	src := &frameSource{frames: []image.Image{locked}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) { return lockedX11JSON(), nil }
	r := NewRunner(RunnerDeps{Space: s, TaskID: "lock2", Request: "show time", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("show time on a locked screen: %v", err)
	}
	if rep.status != executionengine.StatusBroken {
		t.Fatalf("status = %s (%s), want broken", rep.status, rep.message)
	}
	if !strings.Contains(rep.detail, "screen is locked") {
		t.Fatalf("detail = %q, want it to say the screen is locked and could not be unlocked", rep.detail)
	}
}
