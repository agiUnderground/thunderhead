package conceptspace

import (
	"context"
	"encoding/json"
	"fmt"
	"regexp"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- Undo: taking the previous task back -------------------------------------------
//
// Every action the engine performs remembers what undo needs: what it was
// for, what it typed, which windows were there before and after, and which
// window it acted on. "undo" (as a follow-up) walks the previous task's
// actions backwards and performs each one's inverse — a window opened is
// closed, one closed is reopened, a moved window is moved back, a resized
// one is sized back, typed text is erased, a maximized/shaded window is
// restored — through the same engine (each inverse is resolved, acted and
// verified like any step).

var undoRe = regexp.MustCompile(`(?i)^\s*(please\s+)?(undo|revert|take (it|that|this) back|undo (it|that|this|the last (task|action|step|thing))|revert (it|that|this))\s*[.!]?\s*$`)

// isUndo reports whether a request asks to take the previous task back.
func isUndo(request string) bool { return undoRe.MatchString(request) }

// inverseStep is one undo step: what to do and why.
type inverseStep struct {
	request string
	why     string
	erase   int // typed text to erase: backspaces pressed directly
}

// inverseSteps derives the undo of a finished task from its episodes: the
// actions that succeeded, reversed, each with its inverse.
func (s *Space) inverseSteps(taskID string) []inverseStep {
	s.mu.RLock()
	var eps []Episode
	for _, rec := range s.episodes {
		if rec.TaskID != taskID {
			continue
		}
		var ep Episode
		if json.Unmarshal(rec.Detail, &ep) == nil {
			eps = append(eps, ep)
		}
	}
	s.mu.RUnlock()
	var steps []inverseStep
	for i := len(eps) - 1; i >= 0; i-- {
		ep := eps[i]
		atts := ep.Attempts
		for j := len(atts) - 1; j >= 0; j-- {
			st, ok := inverseOf(ep, &atts[j])
			if ok {
				steps = append(steps, st)
			}
		}
	}
	return steps
}

// inverseOf is the inverse of one successful action, or none.
func inverseOf(ep Episode, att *Attempt) (inverseStep, bool) {
	if att.Outcome != "met" {
		return inverseStep{}, false
	}
	name := "window"
	if ep.Target != nil {
		if c, ok := graphName(ep.Target); ok {
			name = c
		}
	}
	switch att.Goal {
	case "act.open", "act.run":
		newOnes := diffIDs(att.WindowsAfter, att.WindowsBefore)
		if len(newOnes) == 0 {
			return inverseStep{}, false
		}
		return inverseStep{request: fmt.Sprintf("close %s windows", name), why: fmt.Sprintf("%s was opened (%d new window); close them", name, len(newOnes))}, true
	case "act.close":
		return inverseStep{request: fmt.Sprintf("open %s", name), why: fmt.Sprintf("%s was closed; open it again", name)}, true
	case "act.move", "act.drag":
		return inverseStep{request: fmt.Sprintf("move %s back to %d %d", name, att.Rect.X0, att.Rect.Y0), why: fmt.Sprintf("%s was moved from (%d,%d); move it back", name, att.Rect.X0, att.Rect.Y0)}, true
	case "act.resize":
		return inverseStep{request: fmt.Sprintf("resize %s back to %d by %d", name, att.Rect.W(), att.Rect.H()), why: fmt.Sprintf("%s was resized from %dx%d; size it back", name, att.Rect.W(), att.Rect.H())}, true
	case "act.maximize", "act.shade":
		if name == "window" {
			return inverseStep{request: "restore the window", why: fmt.Sprintf("the window was %sed; restore it", strings.TrimPrefix(att.Goal, "act."))}, true
		}
		return inverseStep{request: fmt.Sprintf("restore the %s", name), why: fmt.Sprintf("%s was %sed; restore it", name, strings.TrimPrefix(att.Goal, "act."))}, true
	case "act.minimize":
		return inverseStep{request: fmt.Sprintf("open %s", name), why: fmt.Sprintf("%s was minimized; show it again", name)}, true
	case "act.type":
		n := len([]rune(att.Text))
		if n == 0 {
			return inverseStep{}, false
		}
		return inverseStep{why: fmt.Sprintf("%q was typed; erase it", att.Text), erase: n}, true
	}
	return inverseStep{}, false
}

func graphName(res *Resolution) (string, bool) {
	// The concept's name is in the resolution already (ConceptName).
	if res.ConceptName != "" {
		return res.ConceptName, true
	}
	return "", false
}

func diffIDs(after, before []uint32) []uint32 {
	seen := map[uint32]bool{}
	for _, id := range before {
		seen[id] = true
	}
	var out []uint32
	for _, id := range after {
		if !seen[id] {
			out = append(out, id)
		}
	}
	return out
}

// undoPrevious takes the previous task back: its inverse steps are run in
// order through the engine (each resolved, acted and verified), and the
// report says what was taken back.
func undoPrevious(ctx context.Context, task *executionengine.Task, deps *executionengine.Dependencies, s *Space) error {
	steps := s.inverseSteps(task.PreviousTaskID)
	if len(steps) == 0 {
		return fmt.Errorf("nothing to take back: the previous task left no action that can be undone")
	}
	chain := &chainReporter{Reporter: deps.Reporter}
	cdeps := *deps
	cdeps.Reporter = chain
	var done []string
	for i, st := range steps {
		if ctx.Err() != nil {
			return ctx.Err()
		}
		what := st.request
		if st.erase > 0 {
			what = fmt.Sprintf("erase %d character(s)", st.erase)
		}
		chain.Reporter.UpdateSubtask(task.ID, 1, fmt.Sprintf("Undo %d of %d: %s", i+1, len(steps), what), true, nil)
		if st.erase > 0 {
			nr := NewRunner(RunnerDeps{Space: s, TaskID: task.ID, Request: what, Reporter: chain, Actuator: HostActuator{}, NoSentinel: true})
			for k := 0; k < st.erase && ctx.Err() == nil; k++ {
				_ = nr.deps.Actuator.TapKey(ctx, "backspace", nil)
				sleepCtx(ctx, 40*time.Millisecond)
			}
			done = append(done, st.why)
			continue
		}
		if _, err := runOneInContext(ctx, task, &cdeps, s, st.request, i+1, len(steps), false, st.request, nil); err != nil {
			chain.Reporter.UpdateTaskStatus(task.ID, executionengine.StatusBroken, fmt.Sprintf("undid %s; then could not %s (%s): %v", strings.Join(done, ", "), st.request, st.why, err))
			return err
		}
		done = append(done, st.why)
		sleepCtx(ctx, 200*time.Millisecond)
	}
	chain.Reporter.UpdateTaskStatus(task.ID, executionengine.StatusCompleted, "took back the previous task: "+strings.Join(done, "; "))
	return nil
}
