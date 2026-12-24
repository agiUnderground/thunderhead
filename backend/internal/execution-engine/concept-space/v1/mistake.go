package conceptspace

import (
	"context"
	"fmt"
	"strings"
	"time"
)

// ---- Mistakes ------------------------------------------------------------------
//
// An action that did not reach its goal may still have done something: the
// difference between "the expected state was not observed" and "an unwanted
// state was caused" is the difference between a miss and a mistake. A mistake
// is named as one, undone where the engine can, and the way that caused it
// is weakened like any failed way — but the task is not given up on.

// closingGoals are the goals whose nature is to make a window disappear.
var closingGoals = map[string]bool{"act.close": true, "act.minimize": true, "act.close-all": true, "act.close-others": true, "act.minimize-all": true, "act.show-desktop": true, "act.quit": true}

// lostWindows are the application windows that were on screen before the
// action and are gone now (closed, not minimized), for an action that was
// not meant to close anything.
func (r *Runner) lostWindows(obs *Observation, plan Plan) []x11Window {
	if closingGoals[plan.Goal] || len(r.x11Before) == 0 || obs == nil {
		return nil
	}
	now := map[uint32]bool{}
	for _, w := range x11WindowsOf(obs) {
		now[w.ID] = true
	}
	var lost []x11Window
	for _, w := range r.x11Before {
		if w.ID != 0 && w.app() && !w.Minimized && w.Title != "" && !now[w.ID] {
			lost = append(lost, w)
		}
	}
	return lost
}

// correctMistake looks for what an action broke: a window it made disappear
// is reopened (its program is known to the concept space by the window's
// name), and what happened is reported. The note describes the mistake and
// its correction; corrected tells whether the damage was undone.
func (r *Runner) correctMistake(ctx context.Context, res *Resolution, plan Plan) (string, bool) {
	obs := r.observe(ctx, true)
	if obs == nil {
		return "", false
	}
	lost := r.lostWindows(obs, plan)
	if len(lost) == 0 {
		return "", false
	}
	var notes []string
	corrected := true
	for _, w := range lost {
		cid := programNamedBy(r.s.graph, w)
		title := w.Title
		if len(title) > 40 {
			title = title[:40] + "…"
		}
		if cid == "" || r.deps.Actuator == nil {
			notes = append(notes, fmt.Sprintf("mistake: %q was closed by the %s, and it is not known how to reopen it", title, strings.TrimPrefix(plan.Goal, "act.")))
			corrected = false
			continue
		}
		c, _ := r.s.graph.Get(cid)
		name := cid
		if c != nil {
			name = c.Name
		}
		r.event("mistake", cid, "x11.windows", fmt.Sprintf("the %s closed %q instead of %sing it: reopened", strings.TrimPrefix(plan.Goal, "act."), title, strings.TrimPrefix(plan.Goal, "act.")))
		r.s.Memory().RecordEvent("mistake", cid, name, fmt.Sprintf("%s closed %q; reopened", plan.Goal, w.Title), 0)
		if !r.reopenProgram(ctx, cid, name) {
			corrected = false
			notes = append(notes, fmt.Sprintf("mistake: %q was closed by the %s; reopening the %s failed", title, strings.TrimPrefix(plan.Goal, "act."), name))
			continue
		}
		notes = append(notes, fmt.Sprintf("mistake: %q was closed by the %s — the %s was reopened", title, strings.TrimPrefix(plan.Goal, "act."), name))
	}
	return strings.Join(notes, "; "), corrected
}

// reopenProgram starts a program by its command and waits for one of its
// windows to be on screen again.
func (r *Runner) reopenProgram(ctx context.Context, conceptID, name string) bool {
	cmds := r.commandsFor(&Resolution{ConceptID: conceptID, ActOn: conceptID, ActionID: "act.open", ConceptName: name}, Plan{Command: true})
	if len(cmds) == 0 {
		return false
	}
	if err := r.deps.Actuator.Run(ctx, cmds[0]); err != nil {
		return false
	}
	deadline := time.Now().Add(6 * time.Second)
	for time.Now().Before(deadline) {
		if ctx.Err() != nil {
			return false
		}
		sleepCtx(ctx, 250*time.Millisecond)
		obs := r.observe(ctx, false)
		if obs == nil {
			return false
		}
		for _, w := range r.x11ProgramWindows(obs, conceptID) {
			if !w.Minimized {
				r.event("self-correct", conceptID, "x11.windows", fmt.Sprintf("%s is on screen again (%s)", name, w.Title))
				return true
			}
		}
	}
	return false
}
