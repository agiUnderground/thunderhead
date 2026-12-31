package conceptspace

import (
	"context"
	"fmt"
	"strings"
	"time"
)

// ---- Interruptions: the screen changes while the plan runs --------------------
//
// A task is planned against a screen a person is also using: a window is
// moved by hand, an error dialog appears in the middle of an action, a prompt
// asks for a permission. The plan expects none of it. Two mechanisms keep the
// task from clicking into the void or trusting a changed screen:
//
//   - revalidation, before doing something: the instance the way is about to
//     act on is checked against a fresh frame; a window that moved is found
//     again where it went (and the click is aimed there), a thing that
//     disappeared stops the attempt instead of clicking where it was;
//   - interruption detection, while waiting for the result of an action: a
//     dialog or a window the plan did not ask for is recognized as such,
//     recorded in the timeline and in working memory, dismissed with Escape
//     (never by its own buttons), and the way is tried again against the new
//     state of the screen. A dialog the way expects (its expectation names a
//     dialog concept or a dialog group: F2 opens the rename dialog, Delete
//     asks to confirm, Ctrl+Shift+N asks for the folder's name) is that what
//     the way was for — never an interruption.
//
// Nothing of the unexpected thing is clicked: it is not trusted.

// interruption is something on screen the plan did not ask for.
type interruption struct {
	ConceptID string
	Concept   string
	Rect      Rect
	Source    string
	Note      string
}

// detectInterruption looks for a dialog or a new window that appeared on the
// observation although the expectations do not allow for it. It reports nil
// when the screen holds only what the plan expects.
func (r *Runner) detectInterruption(ctx context.Context, obs *Observation, exps []*ExpectationState) *interruption {
	if obs == nil {
		return nil
	}
	// isDialogExpectation reports whether an expectation allows for a dialog:
	// it names a dialog, or it is a way's declared expectation of the dialog
	// it opens (Optional: the meta "expect" of its means edge — the rename
	// dialog after F2, the delete confirmation, the new-folder name field).
	// A program that has a dialog among its kinds is not one: the
	// applications button is expected to open a menu, and the Application
	// Finder being a program that is also a kind of run dialog must not make
	// every error dialog expected.
	isDialogExpectation := func(e *ExpectationState) bool {
		if e == nil || e.ConceptID == "" {
			return false
		}
		if e.ConceptID == "desktop.dialog" {
			return true
		}
		if e.Optional && r.s.graph.IsA(e.ConceptID, "desktop.dialog") {
			return true
		}
		return !r.s.graph.IsA(e.ConceptID, "program") && r.s.graph.IsA(e.ConceptID, "desktop.dialog")
	}
	// The plan's own expectation of a dialog is not an interruption: that is
	// what the way was for.
	expectsDialog := func() bool {
		for _, e := range exps {
			if isDialogExpectation(e) {
				return true
			}
		}
		return false
	}
	// A window an expectation is waiting for is what the way wanted, not an
	// interruption: the window manager's name tells (the Application Finder is
	// a dialog the applications button may open).
	expectedWindow := func(w x11Window) bool {
		for _, e := range exps {
			// A way that opens a dialog declares it (its expectation of a
			// dialog concept — "expect" on its means edge, Optional): a
			// dialog window that appeared is what the way was for (the
			// rename dialog after F2, the delete confirmation, the new-name
			// entry), never an interruption.
			if isDialogExpectation(e) {
				return true
			}
			if r.windowNamesProgram(w, e.ConceptID) {
				return true
			}
			if c := programNamedBy(r.s.graph, w); c != "" && (c == e.ConceptID || r.s.graph.IsA(c, e.ConceptID)) {
				return true
			}
		}
		return false
	}
	// 1. The window manager's list: a dialog window that was not there before
	// the action. The window manager knows a dialog is a dialog even when its
	// pixels look like any other window.
	if obs.Windows != "" {
		for _, w := range x11WindowsOf(obs) {
			if !w.app() || w.Minimized || w.Width <= 0 || w.Height <= 0 {
				continue
			}
			if r.windowExistedBefore(w) || expectedWindow(w) {
				continue
			}
			if !isDialogWindow(w) {
				continue
			}
			title := w.Title
			if len(title) > 60 {
				title = title[:60] + "…"
			}
			return &interruption{
				ConceptID: "desktop.dialog", Concept: "dialog", Rect: w.rect(), Source: "x11.windows",
				Note: fmt.Sprintf("a dialog the task did not open appeared: %q (%s) at %v", title, w.Class, w.rect()),
			}
		}
	}
	// The thing the way acts on itself (a dialog that is the target) is not
	// an interruption.
	if r.ep != nil && r.ep.Target != nil {
		if t := r.ep.Target; r.s.graph.IsA(t.ConceptID, "desktop.dialog") || t.ConceptID == "desktop.dialog" {
			return nil
		}
	}
	if expectsDialog() {
		return nil
	}
	// 2. Pixels: dialog evidence already on the frame that was not there
	// before the action (an x11 dialog entry not parsed above, a prober's
	// finding).
	for _, ev := range obs.Evidence("desktop.dialog") {
		if ev == nil || ev.Conf < 0.5 || ev.Rect.Empty() || r.existedBefore(ev.Rect) {
			continue
		}
		return &interruption{
			ConceptID: "desktop.dialog", Concept: "dialog", Rect: ev.Rect, Source: ev.ProberID,
			Note: fmt.Sprintf("a dialog the task did not open appeared at %v", ev.Rect),
		}
	}
	return nil
}

// isDialogWindow reports whether the window manager's entry describes a
// dialog, a transient prompt or a notification (something that interrupts).
func isDialogWindow(w x11Window) bool {
	t := strings.ToLower(w.Type)
	for _, kind := range []string{"dialog", "utility", "popup", "notification", "splash", "toolbar"} {
		if strings.Contains(t, kind) {
			return true
		}
	}
	title := strings.ToLower(w.Title)
	for _, word := range []string{"error", "warning", "confirm", "question", "message", "dialog", "permission", "allow", "failed", "problem"} {
		if strings.Contains(title, word) {
			return true
		}
	}
	return false
}

// dismissInterruption ends an unexpected dialog the way a person backs out:
// Escape, never its own buttons (nothing of it is trusted). It reports whether
// the dialog is gone afterwards.
func (r *Runner) dismissInterruption(ctx context.Context, itr *interruption) bool {
	if r.deps.Actuator == nil || itr == nil {
		return false
	}
	// A crash reporter ("GIMP Crash Debug" saying the program crashed with a
	// fatal error) is not a dialog to back out of with Escape: it is closed by
	// its own Close button (never Restart or Send report), the way a person
	// dismisses it, and the task goes on.
	if cd, ok := r.crashReporterAt(ctx, itr.Rect); ok {
		return r.dismissCrashReporter(ctx, cd)
	}
	_ = r.deps.Actuator.TapKey(ctx, "esc", nil)
	// A dialog takes a moment to go down (a loaded desktop, a big dialog
	// GIMP draws): the screen is looked at for up to two seconds rather than
	// once, so a dialog that closes on Escape is not reported as staying.
	deadline := scaledDeadline(2 * time.Second)
	for {
		sleepCtx(ctx, 400*time.Millisecond)
		after := r.observe(ctx, false)
		if after == nil {
			return false
		}
		still := false
		// The window manager's list is the surest account of a dialog's life.
		if after.Windows != "" {
			for _, w := range x11WindowsOf(after) {
				if w.app() && !w.Minimized && w.rect().IoU(itr.Rect) >= 0.3 {
					still = true
				}
			}
		}
		for _, inst := range r.s.NewEvaluator(after).Evaluate(ctx, "desktop.dialog", 4) {
			if inst.Identified && inst.Rect.IoU(itr.Rect) >= 0.3 {
				still = true
			}
		}
		if !still || time.Now().After(deadline) || ctx.Err() != nil {
			return !still
		}
	}
}

// revalidateInstance checks an instance against a fresh frame before the way
// acts on it: the thing may have moved (a person dragged the window), been
// covered, or gone since it was recognized. A moved thing is found again
// where it is now and returned (so the click lands on it); a thing that is no
// longer there answers ok=false. A screen that has not changed costs one
// capture and one sampled comparison.
func (r *Runner) revalidateInstance(ctx context.Context, conceptID string, inst *Instance) (*Instance, string, bool) {
	if inst == nil || r.deps.Capture == nil || r.recogRef == nil || inst.Rect.Empty() {
		return inst, "", true
	}
	if conceptID == "" {
		conceptID = inst.ConceptID
	}
	switch conceptID {
	case "display", "desktop", "background", "desktop.cursor":
		return inst, "", true
	}
	cur := r.observe(ctx, false)
	if cur == nil || cur.W != r.recogRef.W || cur.H != r.recogRef.H {
		return inst, "", true
	}
	// The box still looks the same: the thing is where it was.
	if !boxChanged(cur, r.recogRef, inst.Rect.Pad(6)) {
		return inst, "", true
	}
	// The box changed: look the concept up on the fresh frame.
	var best *Instance
	for _, c := range r.s.NewEvaluator(cur).Evaluate(ctx, conceptID, r.s.config.MaxAnchors) {
		if !c.Identified || c.Rect.Empty() {
			continue
		}
		if best == nil || c.Rect.IoU(inst.Rect) > best.Rect.IoU(inst.Rect) {
			best = c
		}
	}
	if best == nil {
		return inst, fmt.Sprintf("the %s is no longer on screen where it was (%v)", inst.ConceptName, inst.Rect), false
	}
	if best.Rect.IoU(inst.Rect) >= 0.8 {
		return best, "", true // the same place, only repainted (focus ring, hover)
	}
	// The frame the thing was found on is now this one: its parts (a close
	// button, a header) are looked for around the new place.
	r.recogRef = cur
	return best, fmt.Sprintf("the %s moved from %v to %v; aiming at its new place", inst.ConceptName, inst.Rect, best.Rect), true
}

// boxChanged reports whether a box differs enough from the reference frame:
// an 8x8 grid of samples across the box, a share of them changed. A part of
// the box changing (a window moved by hand — most of it still overlaps its
// old place) counts, where a sequential test over the whole box would need
// most of it to change.
func boxChanged(obs, ref *Observation, r Rect) bool {
	if obs == nil || ref == nil || ref.W != obs.W || ref.H != obs.H || r.Empty() {
		return false
	}
	r = r.Clamp(obs.W, obs.H)
	if r.W() < 4 || r.H() < 4 {
		return false
	}
	const grid = 8
	changed, total := 0, 0
	for gy := 0; gy < grid; gy++ {
		y := r.Y0 + (gy*2+1)*r.H()/(grid*2)
		for gx := 0; gx < grid; gx++ {
			x := r.X0 + (gx*2+1)*r.W()/(grid*2)
			total++
			if dist(obs.Pix[y*obs.W+x], ref.Pix[y*ref.W+x]) > 40 {
				changed++
			}
		}
	}
	return total > 0 && changed*100 >= total*15
}
