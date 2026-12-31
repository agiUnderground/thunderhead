package conceptspace

import (
	"fmt"
	"runtime"
	"testing"
	"time"
)

// TestSnapshotNoRecursiveReadLock is a regression test for recursive read
// locks under a waiting writer: Space.Snapshot took s.mu.RLock and then called
// s.SeenOnScreen (which takes s.mu.RLock again), and LatestProbedFrame took
// s.mu.RLock and called s.LatestFrame (again an RLock). Go's RWMutex gives a
// waiting writer priority, so as soon as a writer (recordRun, SetCurrentEpisode)
// queued between the two read locks the second RLock never returned: the
// calling goroutine held the read lock forever and every writer and reader of
// the space blocked from then on (the live server froze mid-task).
func TestSnapshotNoRecursiveReadLock(t *testing.T) {
	s := newTestSpace(t)
	s.SetSeenOnScreen([]*Instance{{ID: "inst-1", ConceptID: "desktop", Identified: true}})
	ep := &Episode{ID: "ep-x", Phase: "act", OnScreen: nil} // OnScreen empty: Snapshot reads the remembered list
	stop := make(chan struct{})
	writerDone := make(chan struct{})
	go func() {
		defer close(writerDone)
		for {
			select {
			case <-stop:
				return
			default:
			}
			// A writer that queues for the lock between the outer and the
			// inner read lock of Snapshot / LatestProbedFrame.
			s.mu.Lock()
			s.mu.Unlock()
			runtime.Gosched()
		}
	}()
	done := make(chan error, 1)
	go func() {
		deadline := time.Now().Add(1500 * time.Millisecond)
		for time.Now().Before(deadline) {
			if snap := s.Snapshot(ep); len(snap.OnScreen) != 1 || snap.OnScreen[0].ID != "inst-1" {
				done <- fmt.Errorf("Snapshot onScreen = %v, want the remembered list", snap.OnScreen)
				return
			}
			if f := s.LatestProbedFrame(); f != nil {
				done <- fmt.Errorf("LatestProbedFrame = %v, want nil with no frames", f)
				return
			}
		}
		done <- nil
	}()
	select {
	case err := <-done:
		close(stop)
		<-writerDone
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(8 * time.Second):
		close(stop)
		t.Fatal("Snapshot/LatestProbedFrame deadlocked with a concurrent writer: recursive read lock")
	}
}
