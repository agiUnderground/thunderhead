package conceptspace

import (
	"context"
	"fmt"
	"regexp"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- The taskbar's button for a window ------------------------------------------
//
// Xfce's panel lists a button for every open window, named with its title
// ("galculator"). Clicking it toggles the window: the active window is
// minimized, a minimized or covered one is shown and raised. "click the
// calculator button on the panel", "minimize the calculator by clicking its
// taskbar button", "click it again": the button is found by its label on a
// panel (never the applications button or the switcher beside it), clicked,
// and the window's state read back from the window manager.

var (
	reTaskbarMention = regexp.MustCompile(`(?i)\b(task ?bar|task button|taskbar (?:button|item)|window button|panel button|(?:button|entry|item) on the panel|(?:button|entry|item) in the panel|(?:button|entry|item) in the taskbar|(?:button|entry|item) on the taskbar|on the panel|in the panel|in the taskbar|on the taskbar)\b`)
	reTaskbarPronoun = regexp.MustCompile(`(?i)^(?:please\s+)?(?:click|press|hit|push|toggle)\s+(?:it|that|the button|its button|the panel button|its panel button|the taskbar button|its taskbar button)\s*(?:again|once more)?\s*[?.!]*$`)
)

// taskbarButtonRequest reads a request about a program's taskbar button into
// the program and whether the taskbar is what the request names; the program
// is the one the request names, or — for "click it again" — the one the
// previous request was about (which named the panel itself).
func taskbarButtonRequest(g *Graph, request, previous string) (string, bool) {
	low := strings.ToLower(strings.TrimSpace(request))
	if low == "" {
		return "", false
	}
	mentions := reTaskbarMention.MatchString(low)
	prevLow := strings.ToLower(previous)
	if !mentions {
		// "click it again" after "click the calculator button on the panel".
		if !(reTaskbarPronoun.MatchString(low) && reTaskbarMention.MatchString(prevLow)) {
			return "", false
		}
	}
	text := request
	if reTaskbarPronoun.MatchString(low) {
		text = previous
	}
	tokens := Tokenize(text)
	progs := programsInText(g, tokens, vocabulary(g))
	// The panel and the taskbar are not programs; a program named elsewhere
	// in the sentence ("click the panel button of the calculator") counts.
	if len(progs) == 0 {
		return "", false
	}
	return progs[0].id, true
}

// taskbarButtonStep does a request about a program's taskbar button: the
// window's state is read, the button on the panel is clicked, and the new
// state is what the click means there (the active window minimized, a
// minimized one shown). handled is false when the request is not one.
func (r *Runner) taskbarButtonStep(ctx context.Context, res *Resolution, actOn string) (bool, error) {
	if res == nil || r.deps.Actuator == nil {
		return false, nil
	}
	switch res.ActionID {
	case "act.click", "act.minimize", "act.restore", "act.maximize", "act.press", "act.focus", "act.switch-window", "act.show", "act.key":
	default:
		return false, nil
	}
	pid, ok := taskbarButtonRequest(r.s.graph, r.deps.Request, r.deps.Previous)
	if !ok {
		return false, nil
	}
	name := shortName(pid)
	if c, ok := r.s.graph.Get(pid); ok && c.Name != "" {
		name = c.Name
	}
	obs := r.observe(ctx, true)
	if obs == nil {
		return true, r.cancel(ctx)
	}
	wins := r.x11ProgramWindows(obs, pid)
	if len(wins) == 0 {
		return true, r.fail(ctx, fmt.Sprintf("no %s window is open: there is no button for it on the panel", name))
	}
	win := wins[0]
	for _, w := range wins {
		if w.Active {
			win = w
			break
		}
	}
	btn, how := r.taskbarButtonFor(obs, win, name)
	if btn.Empty() {
		return true, r.fail(ctx, fmt.Sprintf("the %s's button could not be found on the panel (%s)", name, how))
	}
	wasMinimized := win.Minimized
	// Minimizing through the button only minimizes the active window: a
	// window that is not active is raised first, as a person would see it.
	if res.ActionID == "act.minimize" && !win.Minimized && !win.Active && r.raw != nil {
		r.event("act", pid, "x11.windows", fmt.Sprintf("the %s window is raised first: a taskbar click minimizes only the active window", name))
		_ = r.raw.RunSync(ctx, fmt.Sprintf("wmctrl -i -a %d", win.ID))
		sleepCtx(ctx, 400*time.Millisecond)
	}
	cx, cy := btn.Center()
	r.event("act", "desktop.taskbar-button", "pixel.panel-items", fmt.Sprintf("click the %s's button on the panel at (%d,%d): %v", name, cx, cy, btn))
	if err := r.deps.Actuator.Click(ctx, cx, cy); err != nil {
		return true, r.fail(ctx, fmt.Sprintf("the %s's panel button could not be clicked: %v", name, err))
	}
	// Verify from the window manager: the window's state changed as the
	// click means (minimized ↔ shown and active).
	deadline := time.Now().Add(3 * time.Second)
	var after []x11Window
	for time.Now().Before(deadline) {
		sleepCtx(ctx, 200*time.Millisecond)
		o := r.observe(ctx, false)
		if o == nil {
			break
		}
		after = r.x11ProgramWindows(o, pid)
		if len(after) > 0 {
			a := after[0]
			for _, w := range after {
				if w.ID == win.ID {
					a = w
				}
			}
			if a.Minimized != wasMinimized || (wasMinimized && a.Active) || (!wasMinimized && res.ActionID == "act.minimize" && a.Minimized) {
				break
			}
		}
	}
	msg := ""
	if len(after) == 0 {
		msg = fmt.Sprintf("clicked the %s's button on the panel", name)
	} else {
		a := after[0]
		for _, w := range after {
			if w.ID == win.ID {
				a = w
			}
		}
		switch {
		case a.Minimized && !wasMinimized:
			msg = fmt.Sprintf("clicked the %s's button on the panel: the window is minimized now", name)
		case !a.Minimized && wasMinimized:
			msg = fmt.Sprintf("clicked the %s's button on the panel: the window is shown again", name)
		case a.Active && !win.Active:
			msg = fmt.Sprintf("clicked the %s's button on the panel: the window is in front now", name)
		case !a.Active && win.Active && !a.Minimized:
			msg = fmt.Sprintf("clicked the %s's button on the panel: the window is no longer in front", name)
		default:
			msg = fmt.Sprintf("clicked the %s's button on the panel", name)
		}
	}
	r.event("met", "desktop.taskbar-button", "x11.windows", msg, 80, 2000, 0)
	r.s.Memory().RecordEvent("goal-met", "desktop.taskbar-button", "taskbar button", msg, 0)
	return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s", epRequest(r), msg))
}

// taskbarButtonFor finds the taskbar button of a window on a panel: the
// panel item holding a label that reads as the window's title (or the
// program's name) — never the applications button, the workspace switcher,
// the clock or the tray. how says what was looked for.
func (r *Runner) taskbarButtonFor(obs *Observation, win x11Window, name string) (Rect, string) {
	if obs == nil {
		return Rect{}, "no frame"
	}
	title := strings.ToLower(strings.TrimSpace(win.Title))
	want := []string{title, strings.ToLower(name)}
	labelMatches := func(text string) bool {
		t := strings.ToLower(strings.TrimSpace(text))
		if t == "" {
			return false
		}
		for _, w := range want {
			if w == "" {
				continue
			}
			if t == w || strings.HasPrefix(t, w) || strings.HasPrefix(w, t) || strings.Contains(t, w) {
				return true
			}
		}
		return false
	}
	// What is not a task button on a panel.
	excluded := append([]Rect{}, r.nonTaskbarPanelRects(obs)...)
	overlap := func(a Rect) bool {
		for _, e := range excluded {
			if a.Intersection(e).Area()*10 >= a.Area()*4 {
				return true
			}
		}
		return false
	}
	// The labels read on the panel: the one that names the window is on its
	// button; the button is the panel item containing it.
	var best Rect
	bestScore := 0.0
	for _, l := range obs.Evidence("desktop.label") {
		t := l.DetailString("text")
		if !labelMatches(t) {
			continue
		}
		for _, b := range obs.Evidence(CPanelButton) {
			if b.Conf < 0.5 || !b.Rect.ContainsRect(l.Rect) || b.Rect.W() < 40 || overlap(b.Rect) {
				continue
			}
			score := b.Conf
			if t == title {
				score += 0.2
			}
			if score > bestScore {
				best, bestScore = b.Rect, score
			}
		}
	}
	if !best.Empty() {
		return best, fmt.Sprintf("the panel button labelled %q", title)
	}
	// The label was read but the panel item around it was not proposed: the
	// taskbar button is the panel's height around the label (a click on the
	// label is a click on its button), not touching the excluded items.
	for _, l := range obs.Evidence("desktop.label") {
		if !labelMatches(l.DetailString("text")) {
			continue
		}
		for _, pn := range obs.Evidence("desktop.panel") {
			if pn.Conf < 0.5 || !pn.Rect.ContainsRect(l.Rect) {
				continue
			}
			btn := Rect{X0: max(pn.Rect.X0, l.Rect.X0-8), Y0: pn.Rect.Y0, X1: min(pn.Rect.X1, l.Rect.X1+28), Y1: pn.Rect.Y1}
			if overlap(btn) {
				continue
			}
			return btn, fmt.Sprintf("the panel's item labelled %q", title)
		}
	}
	// The label the reader did not read: a wide panel item next to the
	// applications button whose content is text-like (a title), not an icon.
	for _, b := range obs.Evidence(CPanelButton) {
		if b.Conf < 0.5 || b.Rect.W() < 60 || overlap(b.Rect) {
			continue
		}
		d := b.Details
		if w, _ := d["contentW"].(float64); w > 0 && w < float64(b.Rect.W())*0.5 {
			continue // an icon-sized content: a launcher, not a titled button
		}
		if best.Empty() || b.Rect.X0 < best.X0 {
			best = b.Rect
		}
	}
	if !best.Empty() {
		return best, "the first wide panel item after the applications button (its label was not read)"
	}
	return Rect{}, "no panel item names the window"
}

// nonTaskbarPanelRects lists the panel parts that are never a window's
// taskbar button: the applications button, the workspace switcher and its
// cells, the clock, the tray, launchers and the panel itself.
func (r *Runner) nonTaskbarPanelRects(obs *Observation) []Rect {
	var out []Rect
	for _, cid := range []string{CApplicationsButton, "de.workspace-switcher", "workspace", "de.panel-clock", "desktop.system-tray", "desktop.launcher", "desktop.panel"} {
		for _, e := range obs.Evidence(cid) {
			if cid == "desktop.panel" {
				continue // the panel contains everything; it does not exclude
			}
			out = append(out, e.Rect)
		}
	}
	// The clock's text and the switcher's cells, read as labels.
	for _, l := range obs.Evidence("desktop.label") {
		t := strings.ToLower(l.DetailString("text"))
		if t == "" || len(t) > 40 {
			continue
		}
		if regexp.MustCompile(`^\d{1,4}[-/.]\d{1,2}[-/.]\d{1,4}$|^\d{1,2}:\d{2}$`).MatchString(t) || t == "applications" {
			out = append(out, l.Rect.Pad(20))
		}
	}
	return out
}
