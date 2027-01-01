package conceptspace

import (
	"context"
	"fmt"
	"strings"
	"time"
)

// ---- A program's own close-confirmation dialog ---------------------------------
//
// Closing a window whose program still has work running (a terminal with a
// process in it, an editor with unsaved text) does not close it at once: the
// program puts up its own dialog — "Warning: Close window? There is still a
// process running. Closing this window will kill it. [Cancel] [Close Window]".
// A person reads the dialog and clicks its positive button; the window then
// closes. The engine does the same: the dialog's words are read off its pixels
// (the letter reader), its positive button ("Close Window", "Close", "Quit",
// "Yes", …) is clicked — never the negative answer ("Cancel", "Keep") — and
// the original window is confirmed gone. When no caption can be read but the
// dialog plainly asks to close, Enter is pressed (the default button of a
// close confirmation closes). The dialog itself is never closed as if it were
// an ordinary window: its own close button cancels the close it asks about.

// closeDialog is a program's close-confirmation dialog found on screen: the
// window the window manager lists, the words read on it, and its positive
// button.
type closeDialog struct {
	win         x11Window
	companion   uint32 // the window the dialog asks about (0 when unknown)
	title       string
	text        string
	caption     string // the positive button's caption as read
	positive    Rect   // the caption's own rectangle
	button      Rect   // the button around the caption (else positive)
	hasBtn      bool
	answers     []dialogAnswer // every button-like caption read on it (a "Save changes?" dialog's Save / Discard / Cancel)
	saveChanges bool           // an editor's "Save changes?" question: answered by decision (saveDialogChoice), never by a blind positive
}

// companionOf returns the id of the window of the dialog's program the dialog
// asks about (the first other non-dialog window of the same program on
// screen), 0 when there is none.
func (r *Runner) companionOf(obs *Observation, d x11Window) uint32 {
	for _, o := range x11WindowsOf(obs) {
		if o.ID == d.ID || !o.app() || o.Minimized || confirmDialogWindow(o) {
			continue
		}
		if r.sameProgramWindow(o, d) {
			return o.ID
		}
	}
	return 0
}

// confirmDialogWindow reports whether a window the window manager lists can
// be a close-confirmation dialog at all (a dialog, an owned transient, or a
// window whose title says warning/close/confirm): a cheap filter before its
// text is read.
func confirmDialogWindow(w x11Window) bool {
	t := strings.ToLower(w.Type + " " + w.Title)
	for _, k := range []string{"dialog", "warning", "confirm", "close", "quit", "sure", "question", "alert"} {
		if strings.Contains(t, k) {
			return true
		}
	}
	return w.TransientFor != 0
}

// normLabelText lower-cases a button caption and strips punctuation and
// mnemonics so "Close &Window" and "Close Window" read the same.
func normLabelText(s string) string {
	s = strings.ToLower(strings.TrimSpace(s))
	s = strings.ReplaceAll(s, "&", "")
	s = strings.ReplaceAll(s, "_", " ") // GTK mnemonics ("_Save")
	s = strings.Trim(s, " .!?:;,()[]\"'")
	for strings.Contains(s, "  ") {
		s = strings.ReplaceAll(s, "  ", " ")
	}
	return strings.TrimSpace(s)
}

// confirmNegativeLabel reports whether a caption is the dialog's negative
// answer ("Cancel", "Keep", "No", …): clicking it leaves the window open.
func confirmNegativeLabel(t string) bool {
	if t == "" {
		return false
	}
	if t == "no" || strings.HasPrefix(t, "no ") || strings.HasPrefix(t, "no,") {
		return true
	}
	for _, w := range []string{"cancel", "keep", "stay", "abort", "go back", "don't", "dont", "not now"} {
		if strings.Contains(t, w) {
			return true
		}
	}
	return false
}

// confirmPositiveLabel reports whether a caption is a close confirmation's
// positive answer ("Close Window", "Close", "Quit", "Yes", …).
func confirmPositiveLabel(text string) bool {
	t := normLabelText(text)
	if t == "" || len(strings.Fields(t)) > 6 {
		return false
	}
	if strings.Contains(t, "ask me again") || strings.Contains(t, "do not ask") || strings.Contains(t, "don't ask") {
		return false
	}
	if confirmNegativeLabel(t) {
		return false
	}
	switch t {
	case "close window", "close windows", "close", "close it", "close anyway", "close all",
		"close without saving", "force close", "quit", "quit anyway", "quit without saving",
		"exit", "yes", "yes close", "discard", "discard changes", "don't save", "dont save":
		return true
	}
	for _, p := range []string{"close window", "close", "quit"} {
		if strings.HasPrefix(t, p) {
			return true
		}
	}
	return false
}

// buttonCaption reports whether a text reads like a button's caption and not
// a sentence: a few words, no sentence punctuation at the end.
func buttonCaption(text string) bool {
	t := strings.TrimSpace(text)
	if t == "" {
		return false
	}
	if strings.ContainsAny(t[len(t)-1:], ".?!,") {
		return false
	}
	return len(strings.Fields(t)) <= 4
}

// confirmContextText reports whether a dialog's words are about closing or
// leaving something that is still running or unsaved.
func confirmContextText(t string) bool {
	t = strings.ToLower(t)
	for _, w := range []string{"close", "clos", "quit", "exit", "kill", "process", "running", "still", "leave", "terminate", "unsaved"} {
		if strings.Contains(t, w) {
			return true
		}
	}
	return false
}

// closeDialogText reads the words of a dialog window off its pixels and finds
// its positive button (a short caption like "Close Window", "Close", "Quit",
// "Yes"): nil when the window does not read like a close confirmation.
func (r *Runner) closeDialogText(ctx context.Context, obs *Observation, w x11Window) *closeDialog {
	if obs == nil || r.s == nil || w.Width < 80 || w.Height < 30 {
		return nil
	}
	dr := w.rect()
	if dr.Intersection(Rect{X0: 0, Y0: 0, X1: obs.W, Y1: obs.H}).Empty() {
		return nil
	}
	_ = r.s.ensureEvidence(ctx, obs, "desktop.label", 0)
	px := &Pixels{obs: obs, prober: "pixel.letters"}
	vocab := r.s.words()
	var lines []string
	var cands []struct {
		rect Rect
		text string
	}
	var answers []dialogAnswer
	for _, l := range obs.Evidence("desktop.label") {
		if l.Rect.Empty() {
			continue
		}
		if !dr.ContainsRect(l.Rect) && dr.ContainmentOf(l.Rect) < 0.75 {
			continue
		}
		rd := readLine(px, l.Rect, vocab)
		t := strings.TrimSpace(rd.Text)
		if t == "" {
			continue
		}
		lines = append(lines, t)
		if buttonCaption(t) {
			answers = append(answers, dialogAnswer{rect: l.Rect, text: t})
		}
		if buttonCaption(t) && confirmPositiveLabel(t) {
			cands = append(cands, struct {
				rect Rect
				text string
			}{l.Rect, t})
		}
	}
	// The positive button is the bottom-most (and, on its row, the right-most)
	// caption that reads as a positive answer: a sentence above it ("Close
	// window? There is still a process running.") is the dialog's question,
	// not its button.
	var pos *Rect
	caption := ""
	if len(cands) > 0 {
		best := cands[0]
		for _, c := range cands[1:] {
			if c.rect.Y0 > best.rect.Y0+2 || (abs64(c.rect.Y0-best.rect.Y0) <= 2 && c.rect.X0 > best.rect.X0) {
				best = c
			}
		}
		rr := best.rect
		pos = &rr
		caption = best.text
	}
	text := strings.Join(lines, " ")
	saveDlg := saveChangesDialogText(text, w.Title)
	if text == "" || (!confirmContextText(text) && !saveDlg) {
		return nil
	}
	titleLow := strings.ToLower(w.Title)
	warnTitle := strings.Contains(titleLow, "warn") || strings.Contains(titleLow, "confirm") ||
		strings.Contains(titleLow, "close") || strings.Contains(titleLow, "quit") || strings.Contains(titleLow, "sure")
	if pos == nil && !warnTitle && !saveDlg {
		// no positive caption could be read and the title does not say it is
		// a warning/confirmation: not one to answer blindly
		return nil
	}
	d := &closeDialog{win: w, title: w.Title, text: text, caption: caption, answers: answers, saveChanges: saveDlg}
	if pos != nil {
		d.positive = *pos
		d.button = *pos
		for _, cid := range []string{"desktop.press-button", "desktop.button"} {
			for _, b := range obs.Evidence(cid) {
				if b.Rect.ContainsRect(*pos) || b.Rect.IoU(*pos) >= 0.25 {
					if b.Rect.W() >= pos.W() && b.Rect.H() >= pos.H() && b.Rect.H() <= pos.H()*4+8 {
						d.button = b.Rect
					}
				}
			}
		}
		d.hasBtn = true
	}
	return d
}

// sameProgramWindow reports whether two windows belong to the same program:
// one transient for the other, the same WM_CLASS/instance, or the same
// program concept the graph names for them.
func (r *Runner) sameProgramWindow(a, b x11Window) bool {
	if a.ID != 0 && a.ID == b.ID {
		return true
	}
	if a.TransientFor != 0 && (a.TransientFor == b.ID || b.TransientFor == a.ID) {
		return true
	}
	if a.Class != "" && strings.EqualFold(a.Class, b.Class) {
		return true
	}
	if a.Instance != "" && strings.EqualFold(a.Instance, b.Instance) {
		return true
	}
	if r.s != nil && r.s.graph != nil {
		pa, pb := programNamedBy(r.s.graph, a), programNamedBy(r.s.graph, b)
		if pa != "" && pa == pb {
			return true
		}
	}
	return false
}

// closeConfirmDialogsOn lists the close-confirmation dialogs open on screen
// (the windows the window manager lists whose words ask to close something
// still running). When programID is set, only that program's dialogs.
func (r *Runner) closeConfirmDialogsOn(ctx context.Context, obs *Observation, programID string) []closeDialog {
	if obs == nil {
		return nil
	}
	var out []closeDialog
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Minimized || w.Width < 80 || w.Height < 30 || !confirmDialogWindow(w) {
			continue
		}
		if programID != "" && !r.windowNamesProgram(w, programID) {
			continue
		}
		if d := r.closeDialogText(ctx, obs, w); d != nil {
			d.companion = r.companionOf(obs, w)
			out = append(out, *d)
		}
	}
	return out
}

// closeConfirmDialogFor finds the close-confirmation dialog of the window
// named (target) or of the program being closed (programID); for closing
// everything (both empty) the dialog of any program that still has another
// window open.
func (r *Runner) closeConfirmDialogFor(ctx context.Context, obs *Observation, target *Instance, programID string) *closeDialog {
	if obs == nil {
		return nil
	}
	ws := x11WindowsOf(obs)
	targetID := x11WindowIDOf(target)
	var tw *x11Window
	if targetID != 0 {
		if w, ok := x11WindowByID(ws, targetID); ok {
			tw = &w
		}
	}
	var best *closeDialog
	for i := range ws {
		w := &ws[i]
		if !w.app() || w.Minimized || w.Width < 80 || w.Height < 30 || !confirmDialogWindow(*w) {
			continue
		}
		if targetID != 0 && w.ID == targetID {
			continue
		}
		switch {
		case tw != nil:
			if !r.sameProgramWindow(*w, *tw) {
				continue
			}
		case programID != "":
			if !r.windowNamesProgram(*w, programID) {
				continue
			}
		default:
			// closing everything: the dialog must accompany another window of
			// the same program on screen
			companion := false
			for j := range ws {
				o := &ws[j]
				if o.ID == w.ID || !o.app() || o.Minimized {
					continue
				}
				if r.sameProgramWindow(*o, *w) {
					companion = true
					break
				}
			}
			if !companion {
				continue
			}
		}
		if d := r.closeDialogText(ctx, obs, *w); d != nil {
			d.companion = targetID
			if d.companion == 0 {
				d.companion = r.companionOf(obs, *w)
			}
			best = d // the last (topmost) dialog wins
		}
	}
	return best
}

// clipText shortens a text for an event note (one line, clipped).
func clipText(s string, n int) string {
	s = strings.Join(strings.Fields(s), " ")
	if len(s) > n {
		return s[:n] + "…"
	}
	return s
}

// confirmCloseDialog answers a close-confirmation dialog the way a person
// does — clicks its positive button (or presses Enter when no caption could
// be read) — and waits until the dialog and the window it asks about
// (targetID) are gone. It never clicks the negative answer ("Cancel"/"Keep").
func (r *Runner) confirmCloseDialog(ctx context.Context, d *closeDialog, targetID uint32) bool {
	if d == nil || r.deps.Actuator == nil {
		return false
	}
	if d.saveChanges {
		// "Save changes?": no blind positive answer — the request decides
		return r.answerSaveDialog(ctx, d, targetID)
	}
	if targetID == 0 {
		targetID = d.companion
	}
	for attempt := 0; attempt < 2; attempt++ {
		if d.hasBtn && !d.button.Empty() {
			cx, cy := d.button.Center()
			r.event("act", CWindow, "pixel.letters", fmt.Sprintf("confirm the %q close dialog (%q): click %q at (%d,%d)",
				d.title, clipText(d.text, 120), clipText(d.caption, 30), cx, cy))
			if err := r.deps.Actuator.Click(ctx, cx, cy); err != nil {
				return false
			}
		} else {
			r.event("act", CWindow, "pixel.letters", fmt.Sprintf("confirm the %q close dialog (%q): press Enter (its default button closes)",
				d.title, clipText(d.text, 120)))
			if err := r.deps.Actuator.TapKey(ctx, "enter", nil); err != nil {
				return false
			}
		}
		deadline := scaledDeadline(2500 * time.Millisecond)
		dialogGone := false
		for time.Now().Before(deadline) {
			if ctx.Err() != nil {
				return false
			}
			sleepCtx(ctx, 120*time.Millisecond)
			fresh := r.observe(ctx, false)
			if fresh == nil {
				continue
			}
			if x11WindowInObs(fresh, d.win.ID) != nil {
				continue // the dialog is still up
			}
			dialogGone = true
			if targetID == 0 || x11WindowInObs(fresh, targetID) == nil {
				return true
			}
			break // the dialog went, the window it asked about is still there
		}
		if !dialogGone {
			// the dialog may still be up (the click missed its button): read
			// it once more and retry
			fresh := r.observe(ctx, true)
			if fresh == nil {
				return false
			}
			nw := x11WindowInObs(fresh, d.win.ID)
			if nw == nil {
				return targetID == 0 || x11WindowInObs(fresh, targetID) == nil
			}
			d2 := r.closeDialogText(ctx, fresh, *nw)
			if d2 == nil {
				return false
			}
			d = d2
			continue
		}
		// the dialog went but the window is still open: give it a moment, then
		// fail honestly (the dialog may have been answered negatively)
		sleepCtx(ctx, 250*time.Millisecond)
		if fresh := r.observe(ctx, false); fresh != nil {
			if targetID != 0 && x11WindowInObs(fresh, targetID) != nil {
				return false
			}
			return true
		}
		return false
	}
	fresh := r.observe(ctx, false)
	return fresh != nil && (targetID == 0 || x11WindowInObs(fresh, targetID) == nil)
}

// countRealWindows counts the windows still open, not counting a program's
// own close-confirmation dialog as one more window when the window it asks
// about is among them: the dialog is part of that window (not a second
// independent window to fail on).
func (r *Runner) countRealWindows(ctx context.Context, obs *Observation, ws []x11Window) int {
	if len(ws) == 0 {
		return 0
	}
	dialogs := map[uint32]bool{}
	for _, w := range ws {
		if confirmDialogWindow(w) && r.closeDialogText(ctx, obs, w) != nil {
			dialogs[w.ID] = true
		}
	}
	n := 0
	for _, w := range ws {
		if dialogs[w.ID] {
			companion := false
			for _, o := range ws {
				if o.ID != w.ID && !dialogs[o.ID] && r.sameProgramWindow(o, w) {
					companion = true
					break
				}
			}
			if companion {
				continue
			}
		}
		n++
	}
	return n
}
