package conceptspace

import (
	"context"
	"fmt"
	"strings"
	"time"
)

// ---- A terminal whose child failed (a dead terminal) ---------------------------
//
// A terminal started with a program that is not on the computer ("xfce4-terminal
// -e \"www-browser …\"") shows an error dialog of its own — "Failed to execute
// child / Failed to execute child process \"www-browser\": Failed to execve: No
// such file or directory [Close]" — and has no shell behind it: dismissing the
// dialog leaves an empty black window that takes no typing. The engine ran into
// this with its own URL launch (xdg-open → www-browser instead of the installed
// Firefox); the terminal then stayed on the desktop and every later command
// typed into it was lost ("the command did not appear in the terminal").
//
// A terminal with no working shell is cleared away the way a person clears it:
// the dialog is dismissed (its Close button when its caption reads, Escape
// otherwise), and a terminal that is still empty is closed through the window
// manager and a fresh terminal is opened in its place.

// sameProgramClass reports whether two window manager windows are windows of
// the same program: the same WM_CLASS or instance (a terminal and its error
// dialog share both).
func sameProgramClass(a, b x11Window) bool {
	if a.Class != "" && strings.EqualFold(a.Class, b.Class) {
		return true
	}
	if a.Instance != "" && strings.EqualFold(a.Instance, b.Instance) {
		return true
	}
	return false
}

// terminalDialogWindows lists the dialog windows that belong to a terminal
// window: the window manager lists a dialog as a window of its own, either the
// terminal's transient or a dialog of the terminal's program. A terminal has
// no working prompt while one of these sits on it.
func terminalDialogWindows(obs *Observation, term *x11Window) []x11Window {
	if obs == nil || term == nil || term.ID == 0 {
		return nil
	}
	var out []x11Window
	for _, w := range x11WindowsOf(obs) {
		if w.ID == term.ID || w.Minimized || !w.app() {
			continue
		}
		if w.TransientFor == term.ID || (isDialogWindow(w) && sameProgramClass(w, *term)) {
			out = append(out, w)
		}
	}
	return out
}

// terminalCoveredByOthers reports whether another application window covers
// the terminal — the terminal's own dialogs are not "another window": they
// sit on the terminal and are what the recovery dismisses.
func terminalCoveredByOthers(obs *Observation, w x11Window, dialogs []x11Window) bool {
	if obs == nil {
		return false
	}
	own := map[uint32]bool{}
	for _, d := range dialogs {
		own[d.ID] = true
	}
	var others []x11Window
	for _, o := range x11WindowsOf(obs) {
		if own[o.ID] {
			continue
		}
		others = append(others, o)
	}
	return terminalCovered(w, others)
}

// terminalChildFailureText reports whether the words read off a terminal's
// dialog say the program the terminal started could not be executed.
func terminalChildFailureText(text string) bool {
	low := strings.ToLower(text)
	for _, s := range []string{
		"failed to execute child", "failed to execve", "failed to execute",
		"no such file or directory", "www-browser", "sensible-browser",
	} {
		if strings.Contains(low, s) {
			return true
		}
	}
	return false
}

// terminalShowsChildFailure reports whether the words drawn in the terminal's
// own area are a failed-child error box ("Failed to execute child process
// www-browser: ... No such file or directory"): the dialog window may be
// drawn inside the terminal and not even listed as a window of its own, and
// either way there is no shell behind it.
func terminalShowsChildFailure(obs *Observation, term *x11Window) bool {
	if obs == nil || term == nil || term.Width <= 0 || term.Height <= 0 {
		return false
	}
	if terminalCovered(*term, x11WindowsOf(obs)) {
		return false
	}
	return terminalChildFailureText(strings.Join(terminalLastLines(obs, term, 6), " "))
}

// terminalDialogWords reads the words of a dialog window off its pixels (the
// labels the letter reader finds inside its rect).
func (r *Runner) terminalDialogWords(ctx context.Context, obs *Observation, w x11Window) string {
	if obs == nil || r.s == nil || w.Width < 60 || w.Height < 30 {
		return ""
	}
	dr := w.rect()
	_ = r.s.ensureEvidence(ctx, obs, "desktop.label", 0)
	px := &Pixels{obs: obs, prober: "pixel.letters"}
	vocab := r.s.words()
	var words []string
	for _, l := range obs.Evidence("desktop.label") {
		if l.Rect.Empty() || !dr.ContainsRect(l.Rect) && dr.ContainmentOf(l.Rect) < 0.75 {
			continue
		}
		if t := strings.TrimSpace(readLine(px, l.Rect, vocab).Text); t != "" {
			words = append(words, t)
		}
	}
	return strings.Join(words, " ")
}

// terminalEmptyIn reports whether the terminal's content area holds no text at
// all: no shell prompt, no output — its shell never started, or exited (a
// terminal whose child program failed to execute is left like this once its
// dialog is dismissed). A terminal that is covered by another window cannot be
// read and is not judged.
func terminalEmptyIn(obs *Observation, term *x11Window) bool {
	if obs == nil || term == nil || term.Width <= 0 || term.Height <= 0 {
		return false
	}
	if terminalCovered(*term, x11WindowsOf(obs)) {
		return false
	}
	return len(terminalReadableLines(obs, term, 3)) == 0
}

// terminalDead reports whether a terminal window cannot take a command: a
// dialog of the terminal sits on it (the failed-child error, a confirmation),
// or its screen holds no text at all (no shell behind it).
func terminalDead(obs *Observation, term *x11Window) bool {
	if obs == nil || term == nil {
		return false
	}
	if len(terminalDialogWindows(obs, term)) > 0 {
		return true
	}
	return terminalEmptyIn(obs, term)
}

// waitWindowGone polls the light frame until the window manager no longer
// lists the window (up to ~2.5 s, or until the context is done).
func waitWindowGone(ctx context.Context, r *Runner, id uint32) bool {
	deadline := time.Now().Add(2500 * time.Millisecond)
	for time.Now().Before(deadline) {
		if ctx.Err() != nil {
			return false
		}
		sleepCtx(ctx, 120*time.Millisecond)
		if cur := r.observe(ctx, false); cur != nil && x11WindowInObs(cur, id) == nil {
			return true
		}
	}
	return false
}

// dismissTerminalDialog ends a dialog sitting on a terminal the way a person
// does: its own Close button when the caption reads off its pixels, Escape
// otherwise (a GtkDialog takes the keyboard focus — and if it does not have
// it, it is raised and Escape pressed again). It reports whether the dialog
// went away.
func (r *Runner) dismissTerminalDialog(ctx context.Context, d *x11Window) bool {
	if d == nil || r.deps.Actuator == nil || ctx.Err() != nil {
		return false
	}
	obs := r.observe(ctx, false)
	if obs == nil {
		return false
	}
	if x11WindowInObs(obs, d.ID) == nil {
		return true
	}
	// 1. Its own Close button: the caption read off the dialog's pixels.
	if cd := r.closeDialogText(ctx, obs, *d); cd != nil && cd.hasBtn && !cd.button.Empty() {
		cx, cy := cd.button.Center()
		r.event("act", CWindow, "pixel.letters", fmt.Sprintf("dismiss the terminal dialog (%q): click %q at (%d,%d)",
			clipText(cd.text, 120), clipText(cd.caption, 30), cx, cy))
		_ = r.deps.Actuator.Click(ctx, cx, cy)
		if waitWindowGone(ctx, r, d.ID) {
			return true
		}
	}
	// 2. Escape: the dialog has the keyboard focus when it is put up.
	r.event("act", CWindow, "x11.windows", fmt.Sprintf("dismiss the terminal dialog %q with Escape", clipText(d.Title, 40)))
	_ = r.deps.Actuator.TapKey(ctx, "esc", nil)
	if waitWindowGone(ctx, r, d.ID) {
		return true
	}
	// 3. The dialog may not have the focus: raise it, then Escape again.
	_ = r.deps.Actuator.RunSync(ctx, fmt.Sprintf("wmctrl -i -a 0x%x 2>/dev/null || xdotool windowactivate %d", d.ID, d.ID))
	sleepCtx(ctx, 180*time.Millisecond)
	_ = r.deps.Actuator.TapKey(ctx, "esc", nil)
	return waitWindowGone(ctx, r, d.ID)
}

// recoverDeadTerminals clears away terminals that cannot take a command: the
// dialog on a terminal is dismissed, and a terminal left without a shell (its
// child program failed to start) is closed through the window manager so a
// fresh terminal can be opened in its place. A terminal that turns out to have
// its shell behind the dialog is left as it is. It reports how many dead
// terminals were cleared.
func (r *Runner) recoverDeadTerminals(ctx context.Context) int {
	if r.deps.Windows == nil || r.deps.Actuator == nil || ctx.Err() != nil {
		return 0
	}
	obs := r.observe(ctx, false)
	if obs == nil {
		return 0
	}
	cleared := 0
	for _, w := range r.terminalWindowsIn(obs) {
		dialogs := terminalDialogWindows(obs, &w)
		if terminalCoveredByOthers(obs, w, dialogs) {
			continue // its pixels are another program's window
		}
		empty := terminalEmptyIn(obs, &w)
		if len(dialogs) == 0 && !empty {
			continue
		}
		note := ""
		for i := range dialogs {
			if words := r.terminalDialogWords(ctx, obs, dialogs[i]); terminalChildFailureText(words) {
				note = clipText(words, 140)
			}
		}
		if len(dialogs) > 0 {
			if note != "" {
				r.event("recover", "desktop.terminal", "pixel.letters", fmt.Sprintf("a terminal shows a failed child (\"%s\"): dismissing the dialog", note))
			} else {
				r.event("recover", "desktop.terminal", "x11.windows", fmt.Sprintf("the terminal %q has a dialog on it: dismissing it", clipText(w.Title, 40)))
			}
			for i := range dialogs {
				r.dismissTerminalDialog(ctx, &dialogs[i])
			}
			sleepCtx(ctx, 200*time.Millisecond)
		}
		cur := r.observe(ctx, false)
		if cur == nil || ctx.Err() != nil {
			return cleared
		}
		t := x11WindowInObs(cur, w.ID)
		if t == nil {
			cleared++
			continue
		}
		if atPrompt, _ := terminalAtShellPrompt(cur, t); atPrompt || terminalShowsProgramPrompt(cur, t) {
			continue // the shell (or a program) was there all along: the dialog only covered it
		}
		// The terminal still shows no shell: its child did not start (or
		// exited). Close it through the window manager so the fresh terminal is
		// the only one on the desktop.
		r.event("recover", "desktop.terminal", "x11.windows", fmt.Sprintf("the terminal %q has no working shell (its child did not start): closing it for a fresh terminal", clipText(t.Title, 60)))
		if r.closeWindowByID(ctx, w.ID) {
			r.event("recover", "desktop.terminal", "", fmt.Sprintf("the dead terminal (id %d) is closed; a fresh terminal is opened in its place", w.ID))
		}
		cleared++
	}
	return cleared
}
