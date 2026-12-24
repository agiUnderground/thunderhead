package task

import (
	"testing"
	"time"
)

// A canceled task whose engine never returns must not keep the queue: after
// the grace period the next task runs without it.
func TestCancelDetachesStuckEngine(t *testing.T) {
	resetManagerForTest()
	orig := taskRunner
	defer func() { taskRunner = orig }()
	release := make(chan struct{})
	defer close(release)
	ran := make(chan string, 4)
	taskRunner = func(t *Task) {
		ran <- t.ID
		if t.ID == "stuck" {
			<-release // an engine stuck in a call that ignores its context
		}
		UpdateTaskStatus(t.ID, StatusCompleted, "done")
	}
	stuck := &Task{ID: "stuck", Status: StatusQueued, Message: "x", Context: nil}
	tasks[stuck.ID] = stuck
	next := &Task{ID: "next", Status: StatusQueued, Message: "y"}
	EnqueueTask(stuck)
	select {
	case id := <-ran:
		if id != "stuck" {
			t.Fatalf("first task = %s", id)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("the stuck task never started")
	}
	EnqueueTask(next)
	if !CancelTask("stuck") {
		t.Fatal("cancel refused")
	}
	// Within the grace period the queue still waits for the stuck engine.
	select {
	case id := <-ran:
		t.Fatalf("%s started before the grace period", id)
	case <-time.After(cancelGrace / 2):
	}
	select {
	case id := <-ran:
		if id != "next" {
			t.Fatalf("second task = %s", id)
		}
	case <-time.After(cancelGrace * 3):
		t.Fatal("the queue stayed blocked by the stuck engine")
	}
}
