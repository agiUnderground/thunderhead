package conceptspace

import (
	"context"
	"runtime"
	"testing"
	"time"
)

// Snapshot is read while writers (learning, the entropy prober's areas) take
// the space's lock: it must not re-lock under its own read lock (a recursive
// read lock deadlocks as soon as a writer is waiting), or every task after
// it freezes.
func TestSnapshotUnderWritersDoesNotDeadlock(t *testing.T) {
	s := newTestSpace(t)
	if e := s.graph.Edges()[0]; e != nil {
		_ = e
	}
	done := make(chan struct{})
	go func() {
		defer close(done)
		for i := 0; i < 40; i++ {
			s.setEntropyAreas(nil)
			_ = s.Snapshot(nil)
		}
	}()
	writers := make(chan struct{})
	go func() {
		defer close(writers)
		for i := 0; i < 40; i++ {
			for _, e := range s.graph.Edges() {
				s.Learn(e, "", true)
			}
			s.setEntropyAreas([]HighEntropyRegion{{Rect: Rect{X0: 0, Y0: 0, X1: 10, Y1: 10}, Color: 2}})
			time.Sleep(time.Millisecond)
		}
	}()
	select {
	case <-done:
	case <-time.After(60 * time.Second):
		buf := make([]byte, 1<<20)
		n := runtime.Stack(buf, true)
		t.Fatalf("Snapshot deadlocked against a writer\n%s", buf[:n])
	}
	select {
	case <-writers:
	case <-time.After(60 * time.Second):
		t.Fatal("writers did not finish")
	}
	_ = context.Background()
}
