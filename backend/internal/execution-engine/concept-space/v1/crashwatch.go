package conceptspace

import (
	"context"
	"image"
	"strings"
	"sync"
	"time"
)

// ---- Proactive crash watch ------------------------------------------------------
//
// A crashed browser tab is restored when it is seen — not only while a task is
// running: when the engine is idle a watcher looks at the screen every few
// seconds and, while a browser window is open and its crash page is there,
// clicks Restore This Tab the way a person would. A task that is running does
// its own restoring (Runner.recoverCrashedTab); the watcher keeps out of its
// way.

const (
	crashWatchPeriod   = 2 * time.Second
	crashWatchCooldown = 20 * time.Second
)

type crashWatch struct {
	mu            sync.Mutex
	cancel        context.CancelFunc
	sample        []rgb     // coarse samples of the frame last looked at
	restored      int       // tabs restored by the watcher
	cooldownUntil time.Time // no new look before this: the page is loading
}

// StartCrashWatch starts the idle crash watcher (idempotent). capture and
// windows are the session's screen and its window list; actuator clicks the
// restore button.
func (s *Space) StartCrashWatch(capture func(ctx context.Context) (image.Image, error), windows func(ctx context.Context) (string, error), actuator Actuator) {
	if capture == nil || actuator == nil {
		return
	}
	s.crashMu.Lock()
	defer s.crashMu.Unlock()
	if s.crashWatch != nil {
		return
	}
	ctx, cancel := context.WithCancel(context.Background())
	w := &crashWatch{cancel: cancel}
	s.crashWatch = w
	go w.loop(ctx, s, capture, windows, actuator)
}

// StopCrashWatch stops the idle crash watcher.
func (s *Space) StopCrashWatch() {
	s.crashMu.Lock()
	w := s.crashWatch
	s.crashWatch = nil
	s.crashMu.Unlock()
	if w != nil {
		w.cancel()
	}
}

func (w *crashWatch) loop(ctx context.Context, s *Space, capture func(context.Context) (image.Image, error), windows func(context.Context) (string, error), actuator Actuator) {
	t := time.NewTicker(crashWatchPeriod)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-t.C:
		}
		w.tick(ctx, s, capture, windows, actuator)
	}
}

// tick looks once for a crashed browser tab and restores it.
func (w *crashWatch) tick(ctx context.Context, s *Space, capture func(context.Context) (image.Image, error), windows func(context.Context) (string, error), actuator Actuator) {
	if ctx.Err() != nil || s.tasksActive.Load() > 0 {
		return // a task is running: it restores a crash page it meets itself
	}
	w.mu.Lock()
	waiting := time.Now().Before(w.cooldownUntil)
	w.mu.Unlock()
	if waiting {
		return // a tab was just restored: the page is loading
	}
	win := ""
	if windows != nil {
		if v, err := windows(ctx); err == nil {
			win = v
		}
	}
	if win != "" && !s.browserWindowOpen(win) {
		return // no browser window: there is no tab to crash
	}
	img, err := capture(ctx)
	if err != nil || img == nil {
		return
	}
	if !w.changed(img) {
		return // the screen is what was looked at last: nothing new to see
	}
	// A private observation: the watcher runs on its own goroutine, and a
	// task that starts meanwhile reads the latest frame of the shared ring —
	// two goroutines probing one observation's evidence is a race. Nothing
	// but this tick looks at it, so it is not put in the ring.
	if s.tasksActive.Load() > 0 {
		return
	}
	obs := s.NewPrivateObservation(img, win)
	prev := s.CurrentEpisode()
	r := NewRunner(RunnerDeps{Space: s, Request: "restore crashed tab", Capture: capture, Windows: windows, Actuator: actuator})
	ok := r.recoverCrashedTab(ctx, obs)
	s.SetCurrentEpisode(prev)
	if !ok {
		return
	}
	// Give the browser time to load the page before looking again; the frame
	// remembered is dropped so the next look starts afresh.
	w.mu.Lock()
	w.restored++
	w.cooldownUntil = time.Now().Add(crashWatchCooldown)
	w.sample = nil
	w.mu.Unlock()
}

// changed reports whether the frame differs from the one last looked at: a
// coarse grid of samples, so a blinking cursor or a clock is not a change. The
// frame is remembered as the one looked at.
func (w *crashWatch) changed(img image.Image) bool {
	pix, bw, bh := toRGB(img)
	if bw <= 0 || bh <= 0 {
		return false
	}
	const cols, rows = 16, 8
	cur := make([]rgb, 0, cols*rows)
	for gy := 0; gy < rows; gy++ {
		y := min(bh-1, (2*gy+1)*bh/(2*rows))
		for gx := 0; gx < cols; gx++ {
			x := min(bw-1, (2*gx+1)*bw/(2*cols))
			cur = append(cur, pix[y*bw+x])
		}
	}
	w.mu.Lock()
	defer w.mu.Unlock()
	same := len(w.sample) == len(cur)
	if same {
		diff := 0
		for i := range cur {
			if dist(cur[i], w.sample[i]) > 24 {
				diff++
			}
		}
		same = diff <= 2
	}
	w.sample = cur
	return !same
}

// browserWindowOpen reports whether the window manager lists a browser window
// (not minimized): only a browser shows a tab crash page.
func (s *Space) browserWindowOpen(winJSON string) bool {
	if winJSON == "" || s.graph == nil {
		return false
	}
	var names []string
	add := func(id string) {
		c, ok := s.graph.Get(id)
		if !ok {
			return
		}
		for _, n := range append([]string{c.Name}, c.Aliases...) {
			if n = strings.ToLower(strings.TrimSpace(n)); n != "" {
				names = append(names, n)
			}
		}
	}
	add("desktop.web-browser")
	for _, e := range s.graph.In("desktop.web-browser", RelIsA) {
		add(e.From)
	}
	for _, w := range x11WindowsOf(&Observation{Windows: winJSON}) {
		if !w.app() || w.Minimized {
			continue
		}
		hay := strings.ToLower(w.Title + " " + w.Class + " " + w.Instance)
		for _, n := range names {
			if strings.Contains(hay, n) {
				return true
			}
		}
	}
	return false
}
