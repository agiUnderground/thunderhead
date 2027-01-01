package conceptspace

import (
	"context"
	"fmt"
	"os/exec"
	"strings"
	"time"
)

// ---- A crash-reporter dialog left behind by an earlier task -------------------
//
// A program that crashed (GIMP, a browser, an editor) may leave its crash
// reporter window on screen after the task that ran it has ended — GIMP 3's
// "GIMP Crash Debug" dialog ("GIMP crashed with a fatal error: fatal error:
// Aborted" with Copy Bug Information / Open Bug Tracker / Close / Restart
// GIMP), Firefox's crash reporter, Chromium's crash dialog. The next task then
// meets a dialog it did not open: the dialog guard, which trusts nothing it
// did not open and only presses Escape, reports "a dialog or popup is open on
// screen that this task did not open and did not go away", and every way of
// the task fails behind it.
//
// A person closes the crash reporter — its Close button, never "Restart" or
// "Send report" — and goes on with what they asked; so does the engine. The
// dialog is closed by its own Close caption (read off its pixels), else with
// Escape, else through the window manager; and the task goes on as if the
// screen had been clean.

// crashReporter is a crash-reporter dialog found on screen: the window the
// window manager lists, the words read on it, and its Close button.
type crashReporter struct {
	win      x11Window
	text     string
	closeBtn Rect
	hasBtn   bool
}

// crashReporterTitle reports whether a window's title, class or instance
// names it as a crash reporter: GIMP's "GIMP Crash Debug" (class
// "Gimp-debug-tool-3.2"), a "Crash Reporter"/"Crash dialog"/"Bug report"
// window, a window that says it crashed.
func crashReporterTitle(w x11Window) bool {
	t := strings.ToLower(w.Title + " " + w.Class + " " + w.Instance)
	if t == "" {
		return false
	}
	// A browser window showing its own tab-crash page ("Tab crash reporter —
	// Mozilla Firefox", Chrome's "Aw, Snap! - Google Chrome") IS the browser
	// window: its tab is restored by the crash-page path (recoverCrashedTab)
	// and the window itself is never closed as a leftover crash dialog —
	// closing it would close the browser (a task asked of that window then
	// had no window of the program left at all).
	if tabCrashPageTitle(t) {
		return false
	}
	for _, k := range []string{"debug-tool", "crashreporter", "crash-reporter", "bug report", "bug-report"} {
		if strings.Contains(t, k) {
			return true
		}
	}
	if strings.Contains(t, "crash") {
		for _, k := range []string{"debug", "report", "reporter", "dialog", "handler", "recovery", "recovered", "crashed", "fatal"} {
			if strings.Contains(t, k) {
				return true
			}
		}
	}
	return false
}

// tabCrashPageTitle reports whether a window's title/class text names a
// browser window showing its tab-crash page (Firefox: "Tab crash reporter —
// Mozilla Firefox"; Chrome/Chromium: "Aw, Snap!"). Such a window is the
// browser itself, not a crash-reporter dialog left behind by a crash.
func tabCrashPageTitle(t string) bool {
	for _, k := range []string{"tab crash", "tab crashed", "tab just crashed", "aw, snap", "aw snap"} {
		if strings.Contains(t, k) {
			return true
		}
	}
	return false
}

// crashReporterWords reports whether the words read on a dialog describe a
// program that crashed (the message of a crash reporter, whichever program
// wrote it).
func crashReporterWords(text string) bool {
	t := strings.ToLower(text)
	if t == "" {
		return false
	}
	for _, phrase := range []string{
		"crashed with a fatal error", "crashed with", "has crashed", "application crashed",
		"program crashed", "app crashed", "crashed unexpectedly", "stopped unexpectedly",
		"has stopped working", "unexpectedly quit", "fatal error: aborted",
		"segmentation fault", "crash report", "report the crash", "report this crash",
		"send a crash report", "crash debug", "copy bug information", "open bug tracker",
		"bug information", "restart gimp",
	} {
		if strings.Contains(t, phrase) {
			return true
		}
	}
	return false
}

// crashCloseLabel reports whether a dialog caption is the crash reporter's
// way out (Close / Close Window / Dismiss / OK) — never Restart, Send report,
// Copy bug information or Open bug tracker.
func crashCloseLabel(t string) bool {
	n := normLabelText(t)
	if n == "" || len(strings.Fields(n)) > 4 {
		return false
	}
	for _, w := range []string{"restart", "report", "send", "copy", "bug", "tracker", "debug", "relaunch", "reopen", "recover"} {
		if strings.Contains(n, w) {
			return false
		}
	}
	switch n {
	case "close", "close window", "close it", "dismiss", "ok", "quit", "cancel":
		return true
	}
	return strings.HasPrefix(n, "close")
}

// dialogLabel is one text line read inside a dialog window.
type dialogLabel struct {
	rect Rect
	text string
}

// dialogLabels reads the text captions drawn inside a window's rectangle off
// its pixels (the letter reader; the same reading the close-confirmation
// dialogs use).
func (r *Runner) dialogLabels(ctx context.Context, obs *Observation, dr Rect) []dialogLabel {
	if obs == nil || r.s == nil || dr.Empty() {
		return nil
	}
	_ = r.s.ensureEvidence(ctx, obs, "desktop.label", 0)
	px := &Pixels{obs: obs, prober: "pixel.letters"}
	vocab := r.s.words()
	var out []dialogLabel
	for _, l := range obs.Evidence("desktop.label") {
		if l.Rect.Empty() {
			continue
		}
		if !dr.ContainsRect(l.Rect) && dr.ContainmentOf(l.Rect) < 0.75 {
			continue
		}
		rd := readLine(px, l.Rect, vocab)
		if t := strings.TrimSpace(rd.Text); t != "" {
			out = append(out, dialogLabel{rect: l.Rect, text: t})
		}
	}
	return out
}

// crashCloseButton picks the Close caption of a crash dialog among the
// captions read on it and the button around it (the same enlargement a
// close dialog's positive button gets).
func crashCloseButton(obs *Observation, labels []dialogLabel) (Rect, bool) {
	var best *dialogLabel
	for i := range labels {
		if !crashCloseLabel(labels[i].text) {
			continue
		}
		// "Close" itself wins over "Close Window"/"OK"; the bottom-most, right-most otherwise.
		b := &labels[i]
		if best == nil {
			best = b
			continue
		}
		exact := func(l *dialogLabel) bool { return normLabelText(l.text) == "close" }
		if exact(b) != exact(best) {
			if exact(b) {
				best = b
			}
			continue
		}
		if b.rect.Y0 > best.rect.Y0+2 || (abs64(b.rect.Y0-best.rect.Y0) <= 2 && b.rect.X0 > best.rect.X0) {
			best = b
		}
	}
	if best == nil {
		return Rect{}, false
	}
	rect := best.rect
	if obs != nil {
		for _, cid := range []string{"desktop.press-button", "desktop.button"} {
			for _, b := range obs.Evidence(cid) {
				if b.Rect.ContainsRect(best.rect) || b.Rect.IoU(best.rect) >= 0.25 {
					if b.Rect.W() >= best.rect.W() && b.Rect.H() >= best.rect.H() && b.Rect.H() <= best.rect.H()*4+8 {
						rect = b.Rect
					}
				}
			}
		}
	}
	return rect, true
}

// crashReportersOn lists the crash-reporter dialogs on screen: a window the
// window manager names as one (its title/class), or a dialog whose words
// read as a program's crash.
func (r *Runner) crashReportersOn(ctx context.Context, obs *Observation) []crashReporter {
	if obs == nil || r.s == nil {
		return nil
	}
	var out []crashReporter
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Minimized || w.Width < 120 || w.Height < 60 {
			continue
		}
		named := crashReporterTitle(w)
		if !named && !isDialogWindow(w) {
			continue
		}
		labels := r.dialogLabels(ctx, obs, w.rect())
		var texts []string
		for _, l := range labels {
			texts = append(texts, l.text)
		}
		text := strings.Join(texts, " ")
		if !named && !crashReporterWords(text) {
			continue
		}
		cd := crashReporter{win: w, text: text}
		cd.closeBtn, cd.hasBtn = crashCloseButton(obs, labels)
		out = append(out, cd)
	}
	return out
}

// crashReporterAt finds the crash reporter whose window is at the given
// rectangle (an interruption the wait just saw appear).
func (r *Runner) crashReporterAt(ctx context.Context, rect Rect) (crashReporter, bool) {
	obs := r.observe(ctx, false)
	if obs == nil {
		return crashReporter{}, false
	}
	for _, cd := range r.crashReportersOn(ctx, obs) {
		if rect.Empty() || cd.win.rect().IoU(rect) >= 0.3 {
			return cd, true
		}
	}
	return crashReporter{}, false
}

// rawActuator is the actuator without the per-action dialog guard: a guard's
// own dismissal (closing a crash dialog it found) must not re-enter the guard.
func (r *Runner) rawActuator() Actuator {
	if r.raw != nil {
		return r.raw
	}
	return r.deps.Actuator
}

func crashReporterTail(text string) string {
	if strings.TrimSpace(text) == "" {
		return ""
	}
	return fmt.Sprintf(" (%q)", clipText(text, 90))
}

// dismissCrashReporter closes one crash-reporter dialog the way a person
// does: its Close button is clicked (never Restart, Send report or Open bug
// tracker); when no Close caption could be read, Escape is pressed and, if
// the dialog stays, the window manager closes the window. It reports whether
// the dialog is gone afterwards.
func (r *Runner) dismissCrashReporter(ctx context.Context, cd crashReporter) bool {
	act := r.rawActuator()
	if act == nil || cd.win.ID == 0 {
		return false
	}
	r.event("guard", "crash-dialog", "x11.windows", fmt.Sprintf(
		"a crash-reporter dialog (%q) is open at %v%s: closing it (Close — never Restart or Send report)",
		cd.win.Title, cd.win.rect(), crashReporterTail(cd.text)))
	r.s.Memory().RecordEvent("guard", "crash-dialog", "crash dialog",
		fmt.Sprintf("closed the stray crash dialog %q at %v%s", cd.win.Title, cd.win.rect(), crashReporterTail(cd.text)), 0)
	r.lastActionAt = time.Now()
	gone := func() bool {
		obs := r.observe(ctx, false)
		return obs != nil && x11WindowInObs(obs, cd.win.ID) == nil
	}
	waitGone := func(d time.Duration) bool {
		deadline := scaledDeadline(d)
		for time.Now().Before(deadline) {
			if ctx.Err() != nil {
				return false
			}
			sleepCtx(ctx, 150*time.Millisecond)
			if gone() {
				return true
			}
		}
		return gone()
	}
	if cd.hasBtn && !cd.closeBtn.Empty() {
		cx, cy := cd.closeBtn.Center()
		r.event("act", "crash-dialog", "pixel.letters", fmt.Sprintf("click Close at (%d,%d) on the crash dialog %q", cx, cy, cd.win.Title))
		_ = act.Click(ctx, cx, cy)
		if waitGone(3000 * time.Millisecond) {
			r.event("recover", "crash-dialog", "", "the crash dialog is gone")
			r.s.Memory().RecordEvent("recover", "crash-dialog", "crash dialog", "the crash dialog is gone (Close clicked)", 0)
			return true
		}
	}
	// No caption read as Close (or the click did not take): Escape, then the
	// window manager's own close.
	_ = act.TapKey(ctx, "esc", nil)
	if waitGone(1500 * time.Millisecond) {
		r.event("recover", "crash-dialog", "", "the crash dialog is gone (Escape)")
		r.s.Memory().RecordEvent("recover", "crash-dialog", "crash dialog", "the crash dialog is gone (Escape)", 0)
		return true
	}
	r.event("act", "crash-dialog", "x11.windows", fmt.Sprintf("close the crash dialog %q through the window manager", cd.win.Title))
	_ = closeWindowThroughWM(ctx, cd.win.ID)
	if waitGone(2500 * time.Millisecond) {
		r.event("recover", "crash-dialog", "", "the crash dialog is gone (closed through the window manager)")
		r.s.Memory().RecordEvent("recover", "crash-dialog", "crash dialog", "the crash dialog is gone (window manager closed it)", 0)
		return true
	}
	r.event("missed", "crash-dialog", "", fmt.Sprintf("the crash dialog %q is still on screen after Close, Escape and the window manager's close", cd.win.Title))
	return false
}

// closeWindowThroughWM asks the window manager to close a window by its id
// (EWMH _NET_CLOSE_WINDOW), without going through the dialog guard.
func closeWindowThroughWM(ctx context.Context, id uint32) error {
	cmd := fmt.Sprintf("wmctrl -i -c 0x%x 2>/dev/null || xdotool windowclose %d", id, id)
	return exec.CommandContext(ctx, "sh", "-c", cmd).Run()
}

// namedCrashReporterWindow returns the title of a crash reporter the window
// manager lists right now ("" when none): a cheap check of the window list
// alone, without a screenshot or a prober run — the dialog guard asks it
// before every action, even before the engine has looked at the screen.
func (r *Runner) namedCrashReporterWindow(ctx context.Context) string {
	if r.deps.Windows == nil || ctx.Err() != nil {
		return ""
	}
	raw, err := r.deps.Windows(ctx)
	if err != nil || raw == "" {
		return ""
	}
	for _, w := range x11WindowsOf(&Observation{Windows: raw}) {
		if w.app() && !w.Minimized && crashReporterTitle(w) {
			return w.Title
		}
	}
	return ""
}

// dismissStrayCrashReporters closes crash-reporter dialogs left on screen by a
// program that crashed after its task ended (a stray "GIMP Crash Debug" from
// an earlier request, a browser's crash reporter). It reports whether any was
// there and closed.
func (r *Runner) dismissStrayCrashReporters(ctx context.Context, obs *Observation) bool {
	if obs == nil || r.deps.Actuator == nil {
		return false
	}
	any := false
	for _, cd := range r.crashReportersOn(ctx, obs) {
		if cd.win.ID == 0 {
			continue
		}
		if r.dismissCrashReporter(ctx, cd) {
			any = true
		}
	}
	return any
}
