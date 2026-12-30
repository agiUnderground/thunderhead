package conceptspace

import (
	"context"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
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

// inverseStep is one undo step: what to do and why. A step is either a
// request run through the engine (close the window that was opened, erase
// typed text, move a window back) or a direct file-system inverse (remove a
// file or folder the task made, rename an entry back).
type inverseStep struct {
	request    string
	why        string
	erase      int    // typed text to erase: backspaces pressed directly
	removePath string // a file or folder the task created: removed on undo
	removeKind string // file | folder
	renameFrom string // a rename the task made: renamed back to renameTo
	renameTo   string
}

// inverseSteps derives the undo of a finished task from its episodes: the
// steps that succeeded, reversed, each with its inverse. skipped lists what
// the task did that cannot be taken back (a deleted file's content is not
// kept) so the report says so plainly instead of claiming it is undone.
func (s *Space) inverseSteps(taskID string) (steps []inverseStep, skipped []string) {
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
	// The space keeps episodes newest first: walking forward reverses the
	// chain from its last step back to its first.
	for i := 0; i < len(eps); i++ {
		ep := eps[i]
		if ep.Outcome != "" && ep.Outcome != executionengine.StatusCompleted {
			continue // a step that failed changed nothing to take back
		}
		// What the step changed on disk, last change first: created things
		// are removed, renames are renamed back, deletions are said plainly.
		for j := len(ep.Effects) - 1; j >= 0; j-- {
			ef := ep.Effects[j]
			switch ef.Op {
			case "create":
				kind := ef.Kind
				if kind == "" {
					kind = "file"
				}
				steps = append(steps, inverseStep{removePath: ef.Path, removeKind: kind,
					why: fmt.Sprintf("removed the %s %s (the task created it)", kind, ef.Path)})
			case "rename":
				steps = append(steps, inverseStep{renameFrom: ef.To, renameTo: ef.Path,
					why: fmt.Sprintf("renamed %s back to %s", ef.To, ef.Path)})
			case "delete":
				skipped = append(skipped, fmt.Sprintf("%s was deleted and its content is not kept, so it cannot be restored", ef.Path))
			}
		}
		// A file-system step that did not record an effect: read what its
		// target named.
		if len(ep.Effects) == 0 && ep.Target != nil {
			switch ep.Target.ActionID {
			case "act.create":
				if p, kind, ok := createdPathOf(s, ep.Target); ok {
					steps = append(steps, inverseStep{removePath: p, removeKind: kind,
						why: fmt.Sprintf("removed the %s %s (the task created it)", kind, p)})
				} else {
					skipped = append(skipped, fmt.Sprintf("what %q created could not be found to remove it", ep.Request))
				}
			case "act.delete":
				skipped = append(skipped, fmt.Sprintf("%q deleted a file, and a deleted file's content is not kept, so it cannot be restored", ep.Request))
			case "act.rename":
				if from, to, ok := renamedPathsOf(s, ep); ok {
					steps = append(steps, inverseStep{renameFrom: to, renameTo: from,
						why: fmt.Sprintf("renamed %s back to %s", to, from)})
				}
			}
		}
		// Window and typing actions from the attempts, in reverse.
		for j := len(ep.Attempts) - 1; j >= 0; j-- {
			switch ep.Attempts[j].Goal {
			case "act.create", "act.rename", "act.delete":
				continue // handled through the file-system effects above
			}
			if st, ok := inverseOf(ep, &ep.Attempts[j]); ok {
				steps = append(steps, st)
			}
		}
	}
	return steps, skipped
}

// createdPathOf derives the path a create step made from its resolution and
// the folder the task was working in. The thing must be on disk.
func createdPathOf(s *Space, res *Resolution) (path, kind string, ok bool) {
	if res == nil {
		return "", "", false
	}
	name := cleanEntryName(strParam(res.Params, "name"))
	if name == "" {
		return "", "", false
	}
	dir := strParam(res.Params, "path")
	if dir == "" {
		if f, ok := s.Memory().GetFact("last.folder"); ok {
			if p, ok := f.Value.(string); ok {
				dir = p
			}
		}
	}
	if dir == "" {
		return "", "", false
	}
	p := filepath.Join(expandPath(dir), name)
	st, err := os.Stat(p)
	if err != nil {
		return "", "", false
	}
	if st.IsDir() {
		return p, "folder", true
	}
	return p, "file", true
}

// renamedPathsOf derives the old and new paths of a rename step from its
// resolution and request.
func renamedPathsOf(s *Space, ep Episode) (from, to string, ok bool) {
	if ep.Target == nil || s == nil {
		return "", "", false
	}
	r := &Runner{s: s, deps: RunnerDeps{Space: s, Request: ep.Request}}
	oldName, newName := r.renameNames(ep.Target)
	if oldName == "" || newName == "" {
		return "", "", false
	}
	dir := r.fsPath(ep.Target)
	if dir == "" {
		if f, ok := s.Memory().GetFact("last.folder"); ok {
			if p, ok := f.Value.(string); ok {
				dir = p
			}
		}
	}
	if dir == "" {
		dir = homeDir()
	}
	resolve := func(n string) string {
		if filepath.IsAbs(n) || strings.HasPrefix(n, "~/") {
			return filepath.Clean(expandPath(n))
		}
		return filepath.Join(expandPath(dir), filepath.Base(n))
	}
	from, to = resolve(oldName), resolve(newName)
	if _, err := os.Stat(to); err != nil {
		return "", "", false
	}
	return from, to, true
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
	steps, skipped := s.inverseSteps(task.PreviousTaskID)
	if len(steps) == 0 {
		if len(skipped) > 0 {
			return fmt.Errorf("nothing to take back: %s", strings.Join(skipped, "; "))
		}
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
		switch {
		case st.erase > 0:
			what = fmt.Sprintf("erase %d character(s)", st.erase)
		case st.removePath != "":
			what = st.why
		case st.renameFrom != "":
			what = st.why
		}
		chain.Reporter.UpdateSubtask(task.ID, 1, fmt.Sprintf("Undo %d of %d: %s", i+1, len(steps), what), true, nil)
		if st.removePath != "" {
			// A created file or folder is taken away directly: a folder that
			// still holds something else is not wiped.
			err := os.Remove(st.removePath)
			if err != nil && os.IsNotExist(err) {
				err = nil
			}
			if err != nil {
				skipped = append(skipped, fmt.Sprintf("could not remove %s: %v", st.removePath, err))
			} else {
				done = append(done, st.why)
			}
			continue
		}
		if st.renameFrom != "" {
			if err := os.Rename(st.renameFrom, st.renameTo); err != nil {
				skipped = append(skipped, fmt.Sprintf("could not rename %s back to %s: %v", st.renameFrom, st.renameTo, err))
			} else {
				done = append(done, st.why)
			}
			continue
		}
		if st.erase > 0 {
			nr := NewRunner(RunnerDeps{Space: s, TaskID: task.ID, Request: what, Reporter: chain, Actuator: HostActuator{}, NoSentinel: true})
			for k := 0; k < st.erase && ctx.Err() == nil; k++ {
				_ = nr.deps.Actuator.TapKey(ctx, "backspace", nil)
				sleepCtx(ctx, 40*time.Millisecond)
			}
			done = append(done, st.why)
			continue
		}
		if _, err := runOneUndo(ctx, task, &cdeps, s, st.request, i+1, len(steps), st.request); err != nil {
			chain.Reporter.UpdateTaskStatus(task.ID, executionengine.StatusBroken, fmt.Sprintf("undid %s; then could not %s (%s): %v", strings.Join(done, ", "), st.request, st.why, err))
			return err
		}
		done = append(done, st.why)
		sleepCtx(ctx, 200*time.Millisecond)
	}
	msg := "took back the previous task: " + strings.Join(done, "; ")
	if len(skipped) > 0 {
		msg += "; could not undo: " + strings.Join(skipped, "; ")
	}
	chain.Reporter.UpdateTaskStatus(task.ID, executionengine.StatusCompleted, msg)
	return nil
}
