package conceptspace

import (
	"context"
	"fmt"
	"image"
	"runtime"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

// heapAllocMB returns the live heap after a full collection: what the
// process really retains, not garbage still waiting to be swept.
func heapAllocMB() float64 {
	runtime.GC()
	runtime.GC()
	var ms runtime.MemStats
	runtime.ReadMemStats(&ms)
	return float64(ms.HeapAlloc) / (1024 * 1024)
}

// growthScreen paints a desktop with a window full of text that changes from
// frame to frame (a terminal's output), like a live session where every
// observation reads different lines. The screen is 960x540: the test is
// about what an observation retains, not about the frame size (one
// observation is ~3.5 MB RGBA+RGB here).
func growthScreen(d *textDrawer, i int) image.Image {
	img := newSynthScreen(960, 540).withPanel().withApplicationsButton().withSystray().img
	fill(img, Rect{120, 60, 760, 470}, windowBody)
	fill(img, Rect{120, 60, 760, 88}, windowHeader)
	for j := 0; j < 4; j++ {
		d.draw(img, 140, 120+j*24, fmt.Sprintf("file-%03d-%02d.txt  %4dK  Jan %2d", i, j, (i*7+j*13)%9999, j%28+1), textDark)
	}
	return img
}

// TestObservationHeapStaysBounded runs full observations over changing
// screens and asserts the retained heap stops growing once the frame ring and
// the caches have warmed up: an observation (its RGBA image and RGB buffer,
// ~3.5 MB at 960x540) must never be kept alive by a cache after it leaves
// the frame ring. Before the letter reader's memo stopped keeping the frame
// its glyphs were read from, every new line pinned its whole observation:
// 8 more observations pinned ~30 MB.
func TestObservationHeapStaysBounded(t *testing.T) {
	d := newTextDrawer(t)
	s := newTestSpace(t)
	ctx := context.Background()
	// Count the screen images that are still reachable after the
	// observations: only the ones in the frame ring (and at most the one
	// they compare against) may survive.
	var alive atomic.Int32
	observeCounted := func(i int) {
		img := growthScreen(d, i)
		rgba, ok := img.(*image.RGBA)
		if !ok {
			t.Fatalf("growthScreen is %T, want *image.RGBA", img)
		}
		alive.Add(1)
		runtime.SetFinalizer(rgba, func(*image.RGBA) { alive.Add(-1) })
		rn := NewRunner(RunnerDeps{
			Space: s, NoSentinel: true,
			Capture: func(context.Context) (image.Image, error) { return rgba, nil },
		})
		if err := rn.ObserveOnce(ctx, ""); err != nil {
			t.Fatalf("observe %d: %v", i, err)
		}
	}
	const warm, measured = 12, 8
	for i := 0; i < warm; i++ {
		observeCounted(i)
	}
	before := heapAllocMB()
	for i := warm; i < warm+measured; i++ {
		observeCounted(i)
	}
	after := heapAllocMB()
	t.Logf("heap after %d observations: %.1f MB, after %d more: %.1f MB (growth %.1f MB)",
		warm, before, measured, after, after-before)
	// Finalizers run on their own goroutine after the collection that found
	// the object unreachable: collect a few times so they have run.
	for i := 0; i < 10 && alive.Load() > int32(s.config.FrameRing)+2; i++ {
		runtime.GC()
		time.Sleep(20 * time.Millisecond)
	}
	t.Logf("%d of %d observations still alive (ring keeps %d)", alive.Load(), warm+measured, s.config.FrameRing)
	if n := alive.Load(); n > int32(s.config.FrameRing)+2 {
		t.Fatalf("%d of the %d observations are still alive after %d are kept in the frame ring: something pins whole frames (each ~3.5 MB)",
			n, warm+measured, s.config.FrameRing)
	}
	if s.FramesKept() > s.config.FrameRing {
		t.Fatalf("frames kept = %d, want at most %d", s.FramesKept(), s.config.FrameRing)
	}
	// The memos are bounded (a long session must not accumulate readings).
	readLineMemo.Lock()
	readLines := len(readLineMemo.m)
	readLineMemo.Unlock()
	if readLines > readLineMemoLimit {
		t.Fatalf("readLineMemo holds %d readings, want at most %d", readLines, readLineMemoLimit)
	}
	refineMemo.Lock()
	refines := len(refineMemo.m)
	refineMemo.Unlock()
	if refines > refineMemoLimit {
		t.Fatalf("refineMemo holds %d entries, want at most %d", refines, refineMemoLimit)
	}
	classifyMemo.mu.Lock()
	classifies := len(classifyMemo.m)
	classifyMemo.mu.Unlock()
	if classifies > classifyMemoLimit {
		t.Fatalf("classifyMemo holds %d entries, want at most %d", classifies, classifyMemoLimit)
	}
	// 8 more observations over new screens: the frames that left the ring
	// must be collectable. Allow a small margin for memo entries still
	// settling at their cap; three pinned observations are already ~10 MB.
	const maxGrowthMB = 13.0
	if growth := after - before; growth > maxGrowthMB {
		t.Fatalf("heap grew %.1f MB over %d more observations (%.1f → %.1f MB), want <= %.0f MB: an observation is being retained",
			growth, measured, before, after, maxGrowthMB)
	}
}

// TestGlyphReadingKeepsNoFrame checks what the letter reader returns (and
// memoizes) does not hold the observation it was read from: the glyphs keep
// their boxes, scores and posteriors (name matching reads them after the line
// returns) but no pixel reader (and through it the frame's RGBA image and RGB
// buffer), no line tone map, no glyph bitmap and no ownership mask.
func TestGlyphReadingKeepsNoFrame(t *testing.T) {
	raw := crashPageTestFont(t)
	sc := newSynthScreen(1920, 1080).withPanel().withWindow(Rect{100, 100, 1100, 800})
	img := sc.img
	box := drawTestLine(t, raw, img, 20, "Close Tab", 160, 520)
	obs := NewObservation(1, img, nil)
	px := &Pixels{obs: obs, prober: "pixel.letters"}
	rd := readLine(px, box, nil)
	if len(rd.Words) == 0 || strings.TrimSpace(rd.Text) == "" {
		t.Fatalf("reading of %q: words=%d text=%q", "Close Tab", len(rd.Words), rd.Text)
	}
	glyphs := 0
	for _, w := range rd.Words {
		for _, it := range w {
			glyphs++
			if it.g.px != nil || it.g.li != nil {
				t.Fatalf("memoized glyph keeps the frame/line ink (px=%v li=%v)", it.g.px != nil, it.g.li != nil)
			}
			if it.g.bmp != nil || it.g.mask != nil {
				t.Fatalf("memoized glyph keeps its pixel buffers")
			}
			if it.s.s == nil {
				t.Fatalf("memoized glyph lost its posteriors: name matching (alignScore) reads them after the line returns")
			}
		}
	}
	if glyphs == 0 {
		t.Fatal("no glyphs in the reading")
	}
	// The memoized entry is the same reading on a second look and stays detached from the frame.
	rd2 := readLine(px, box, nil)
	if rd2.Text != rd.Text {
		t.Fatalf("memoized reading changed: %q → %q", rd.Text, rd2.Text)
	}
	for _, w := range rd2.Words {
		for _, it := range w {
			if it.g.px != nil || it.g.li != nil {
				t.Fatal("memoized reading re-attached the frame")
			}
		}
	}
}
