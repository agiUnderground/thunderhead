package conceptspace

import (
	"context"

	"encoding/json"
	"fmt"
	"image"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	executionengine "thunderhead/internal/execution-engine"
	"time"

	"thunderhead/internal/config"

	"thunderhead/internal/llm"
)

// Thinking about a task before acting: is it realistic, is it critical,
// what does the concept space say, and — when it says nothing — what may
// be asked from outside (and trusted only as far as it checks out).

// alreadySo reports whether the goal holds already: the thing to open is
// on screen, the thing to close is not. Nothing is done then.
var reOrdinal = regexp.MustCompile(`\b(\d+)(?:st|nd|rd|th)?\b`)

func (r *Runner) alreadySo(ctx context.Context, res *Resolution, actOn string) bool {
	switch res.ActionID {
	case "act.open":
		// What must exist is the named thing (the menu), not what is acted
		// on to produce it (the button).
		thing := res.ConceptID
		if thing == "display" {
			return false
		}
		// Opening a named thing ("open /root/shopping.txt in a text editor")
		// is not done because the program is already open: the file named
		// has to be opened in it, so the program is run with the path.
		if p, _ := res.Params["path"].(string); p != "" {
			return false
		}
		// A program is open when the window manager lists one of its windows
		// on screen — its title, class or instance names it, or names a kind
		// of it — whatever the pixels make of its parts: a calculator's (or
		// another small utility's) window need not look like its taught
		// parts, and the same program can be named by a twin concept
		// (app.calculator / desktop.calculator). The window manager's word is
		// exact and cheap to ask, so it is asked before any pixel look; asking
		// it late (only after recognizing the program by its pixels) let a
		// second "open calculator" start another instance every time.
		if r.s.graph.IsA(thing, "program") && thing != "program" {
			obs := r.observe(ctx, true)
			if obs == nil {
				return false
			}
			if terminalHostedProgram(r.s.graph, thing) {
				// A TUI program (vim, neovim, nano, htop) runs inside a
				// terminal: it is on screen only when a terminal window shows
				// its own screen (the VIM/NVIM intro, the editor's ~ frame).
				// A terminal at a shell prompt — or any other window — is not
				// it, and must never be reported as "already so".
				if term, ev, ok := r.terminalProgramOnScreen(obs, thing); ok && !r.terminalAtPrompt(obs, term) {
					r.event("judge", thing, "desktop.output", fmt.Sprintf("%s is on screen already in the terminal: %s", res.ConceptName, ev))
					return true
				}
				r.event("judge", thing, "", fmt.Sprintf("%s is not on screen in any terminal window", res.ConceptName))
				return false
			}
			open := 0
			for _, w := range x11WindowsOf(obs) {
				if !w.app() || w.Minimized {
					continue
				}
				if r.windowNamesProgram(w, thing) {
					open++
					continue
				}
				if named := programNamedBy(r.s.graph, w); named != "" && (named == thing || r.s.graph.IsA(named, thing)) {
					open++
				}
			}
			if open == 0 {
				return false
			}
			r.event("judge", thing, "x11.windows", fmt.Sprintf("%s is on screen already (%d window(s))", res.ConceptName, open))
			return true
		}
		inst := r.recognize(ctx, thing)
		if inst == nil {
			return false
		}
		// A website: on screen only when the site the request names is the one
		// shown (the browser may be showing another site).
		if thing == "web.site" {
			if want, _ := res.Params["domain"].(string); want != "" {
				shown := ""
				if inst.Anchor != nil {
					shown = inst.Anchor.DetailString("site")
				}
				if shown == "" || !sameSite(shown, want) {
					r.event("judge", thing, "", fmt.Sprintf("the browser shows %q, not %s: the site named is opened", shown, want))
					return false
				}
			}
		}
		if r.s.graph.HasPartTo(thing, CWindow) && !r.s.graph.IsA(thing, CWindow) {
			// A program is open when its window is on screen, not when an
			// icon or a menu entry stands for it — and not when some other
			// window merely shows the word (a terminal printing the path
			// /opt/firefox/distribution is not Firefox). The window manager's
			// list says which window is the program's: its title, class or
			// instance names it, or names a kind of it.
			open := false
			if obs := r.recogRef; obs != nil {
				for _, w := range x11WindowsOf(obs) {
					if !w.app() || w.Minimized {
						continue
					}
					if r.windowNamesProgram(w, thing) {
						open = true
						break
					}
					if named := programNamedBy(r.s.graph, w); named != "" && (named == thing || r.s.graph.IsA(named, thing)) {
						open = true
						break
					}
				}
			}
			if !open {
				return false
			}
		}
		r.event("judge", thing, "", fmt.Sprintf("%s is on screen already (p=%.2f)", res.ConceptName, inst.Posterior))
		return true
	case "act.close", "act.close-all", "act.minimize-all", "act.show-desktop":
		if res.ActionID == "act.close" && actOn != CWindow && actOn != CMenu {
			return false
		}
		if inst := r.recognize(ctx, actOn); inst == nil {
			r.event("judge", actOn, "", fmt.Sprintf("no %s on screen: nothing to %s", res.ConceptName, res.ActionName))
			return true
		}
	}
	return false
}

// realism judges whether the goal can be reached at all from the concept
// space itself: a thing that is extinct or fictional does not exist, so
// nothing on the desktop can show it; an impossible action is refused before
// anything is tried.
func (r *Runner) realism(res *Resolution) string {
	g := r.s.graph
	absent := g.Out(res.ConceptID, RelExcludes)
	for _, e := range absent {
		if e.To == CExist {
			if c, ok := g.Get(e.From); ok {
				return fmt.Sprintf("%s does not exist (it is %s), so it cannot be %s — nothing to do", c.Name, strings.ToLower(r.describeState(e.From)), res.ActionName)
			}
		}
	}
	for _, cid := range g.Ancestors(res.ConceptID) {
		for _, e := range g.Out(cid, RelExcludes) {
			if e.To == CExist {
				if c, ok := g.Get(res.ConceptID); ok {
					return fmt.Sprintf("%s is a kind of %s, which does not exist, so it cannot be %s", c.Name, strings.ToLower(shortName(cid)), res.ActionName)
				}
			}
		}
	}
	for _, id := range []string{"de-extinction", "act.format-disk"} {
		_ = id
	}
	if p := g.IsAProbability(res.ActionID, "act.format-disk", r.s.EdgeProb); p > 0.5 {
		return "formatting a disk is refused: it would destroy everything on it"
	}
	return ""
}

// describeState names why something is absent (extinct, fictional).
func (r *Runner) describeState(id string) string {
	for _, e := range r.s.graph.Out(id, RelIs) {
		if c, ok := r.s.graph.Get(e.To); ok && (e.To == "extinct" || e.To == "fictional" || e.To == "dead") {
			return c.Description
		}
	}
	return "absent"
}

// criticalityOf returns how much harm a mistake in the goal could do, from
// the action concept itself and from the ways that reach it.
func (r *Runner) criticality(res *Resolution) (string, string) {
	level, why := "", ""
	g := r.s.graph
	if a, ok := g.Get(res.ActionID); ok {
		if l, _ := a.Attributes["criticality"].(string); l != "" {
			level, why = l, fmt.Sprintf("%s is %s: %s", a.Name, l, a.Description)
		}
	}
	for _, p := range r.s.Plans(res.ActionID, res.ActOn) {
		if a, ok := g.Get(p.Primitive); ok {
			if l, _ := a.Attributes["criticality"].(string); l != "" && criticalRank(l) > criticalRank(level) {
				level, why = l, fmt.Sprintf("the way %s is %s", r.describePlan(p), l)
			}
		}
		if l, _ := p.Params["criticality"].(string); l != "" && criticalRank(l) > criticalRank(level) {
			level, why = l, fmt.Sprintf("the way %s is %s", r.describePlan(p), l)
		}
	}
	return level, why
}

func criticalRank(level string) int {
	switch level {
	case "critical":
		return 4
	case "high":
		return 3
	case "medium":
		return 2
	case "low":
		return 1
	}
	return 0
}

// confirmed reports whether the person explicitly asked for a critical
// action (asked twice, or said so in so many words).
func confirmed(request string) bool {
	t := strings.ToLower(request)
	for _, w := range []string{"yes", "confirm", "confirmed", "i am sure", "i'm sure", "really", "definitely", "please do", "do it", "force"} {
		if strings.Contains(t, w) {
			return true
		}
	}
	return false
}

// closeAll closes every window and menu on screen (or, for one program, only
// its windows) through each thing's own way of being closed, confirming
// each is gone. "Everything" on a desktop means the windows, never the
// desktop itself.
func (r *Runner) closeAll(ctx context.Context, res *Resolution, minimize bool, others bool) error {
	return r.closeWindows(ctx, res, 0, minimize, others)
}

// closeWindows closes up to count windows (0 = all windows and menus) on
// screen, confirming each is gone. When a window's close button is not found
// visually, it focuses that specific window's header and sends Alt+F4.
// inScreenRegion reports whether rect r's center lies in the named screen
// region ("left", "right", "top", "bottom", "top-left", ...). Empty where
// matches the whole screen.
func inScreenRegion(r Rect, where string, screen Rect) bool {
	if where == "" || screen.W() <= 0 || screen.H() <= 0 {
		return true
	}
	cx, cy := r.Center()
	midX := screen.X0 + screen.W()/2
	midY := screen.Y0 + screen.H()/2
	switch where {
	case "left":
		return cx < midX
	case "right":
		return cx >= midX
	case "top":
		return cy < midY
	case "bottom":
		return cy >= midY
	case "top-left":
		return cx < midX && cy < midY
	case "top-right":
		return cx >= midX && cy < midY
	case "bottom-left":
		return cx < midX && cy >= midY
	case "bottom-right":
		return cx >= midX && cy >= midY
	case "center", "middle":
		return cx >= screen.X0+screen.W()/4 && cx <= screen.X0+screen.W()*3/4 &&
			cy >= screen.Y0+screen.H()/4 && cy <= screen.Y0+screen.H()*3/4
	}
	return true
}

// saveDialogSuffix says in a close report how a "Save changes?" dialog was
// answered before the window closed (saved / discarded; "" for an ordinary
// close confirmation).
func saveDialogSuffix(r *Runner) string {
	switch {
	case r.savedBeforeClose:
		return " (its unsaved changes were saved first)"
	case r.discardedBeforeClose:
		return " (its unsaved changes were discarded, as asked)"
	}
	return ""
}

func (r *Runner) closeWindows(ctx context.Context, res *Resolution, count int, minimize bool, others bool) error {
	var deadline time.Time
	if r.deps.MaxTime > 0 {
		deadline = time.Now().Add(r.deps.MaxTime)
	}
	timedOut := func() bool { return !deadline.IsZero() && time.Now().After(deadline) }
	screen := obsRectSize(r)
	where, _ := res.Params["where"].(string)
	// "the bigger terminal window", "the smallest one": the size picks which
	// window is meant (its area on screen — a maximized window is the
	// biggest there is), like a side or a corner does.
	size, _ := res.Params["size"].(string)
	programID := r.closeProgramScope(res)
	// "close the clock popup", "close the calendar", "close that menu": only
	// popups are candidates — never the windows of programs, whatever the
	// pixels make out elsewhere (the calculator under a clock popup stays).
	// A popup ("the clock popup", "the calendar") is no program's window: the
	// program a word like "calendar" also names (a calendar program) is not
	// the scope — popups only are closed.
	popupOnly := !minimize && res.ConceptID != CWindow && res.ConceptID != "display" && res.ConceptID != "desktop" && popupOnlyRequest(r.deps.Request, res)
	if popupOnly {
		programID = ""
	}
	// "close all windows except the terminal": the named program's windows are
	// kept and everything else is closed — the scope is every window, and the
	// kept program is excluded from the targets.
	keepID := ""
	if others && programID != "" {
		keepID = programID
		programID = ""
	}
	var report []string
	var unclosed []x11Window
	blockedNotes := map[string]bool{} // constraint notes already reported
	closed := 0
	closeAction := "act.close"
	if minimize {
		closeAction = "act.minimize"
	}
	verb, verbFail := "closed", "be closed"
	if minimize {
		verb, verbFail = "minimized", "be minimized"
	}
	maxRounds := 6
	if count > 0 {
		maxRounds = max(6, count*2+2)
	}
	for round := 0; round < maxRounds && !timedOut(); round++ {
		if count > 0 && closed >= count {
			break
		}
		obs := r.observe(ctx, true)
		if obs == nil && ctx.Err() != nil {
			return r.cancel(ctx)
		}
		// A program whose window was asked to close may put up its own
		// confirmation dialog ("Close window? There is still a process
		// running."): a person answers it with its positive button and the
		// window then closes. It is answered first — and it is never itself a
		// target to close (its own close button cancels the close it asks
		// about).
		if !minimize && r.deps.Actuator != nil && obs != nil {
			if d := r.closeConfirmDialogFor(ctx, obs, nil, programID); d != nil {
				var cid uint32
				for _, w := range x11WindowsOf(obs) {
					if w.ID != d.win.ID && w.app() && !w.Minimized && !confirmDialogWindow(w) && r.sameProgramWindow(w, d.win) {
						cid = w.ID
						break
					}
				}
				r.event("judge", res.ConceptID, "", fmt.Sprintf("a close-confirmation dialog is open (%q: %q): answering it with %q",
					d.title, clipText(d.text, 120), clipText(d.caption, 30)))
				if r.confirmCloseDialog(ctx, d, cid) {
					closed++
					report = append(report, fmt.Sprintf("the %q close dialog was confirmed and the window closed%s", d.title, saveDialogSuffix(r)))
					if next := r.observe(ctx, true); next != nil {
						obs = next
					}
					if count > 0 && closed >= count {
						break
					}
				} else if r.saveDialogNote != "" {
					// a "Save changes?" dialog on an untitled document: Cancel was clicked, nothing is lost
					return r.fail(ctx, r.saveDialogNote)
				}
			}
		}
		var targets []*Instance
		ev := r.s.NewEvaluator(obs)
		// Where the request says the thing is ("the right terminal window")
		// ranks the candidates: those in the named region first, then the one
		// closest to that side ("right" = rightmost). A region nothing lies in
		// (two windows left of the middle) still means the side among them.
		sortTargets := func() {
			sort.SliceStable(targets, func(i, j int) bool {
				a, b := targets[i].Rect, targets[j].Rect
				if size == "bigger" || size == "smaller" {
					if a.Area() != b.Area() {
						if size == "bigger" {
							return a.Area() > b.Area()
						}
						return a.Area() < b.Area()
					}
				}
				if inScreenRegion(a, where, screen) != inScreenRegion(b, where, screen) {
					return inScreenRegion(a, where, screen)
				}
				// A clearly better candidate in the named region comes first; of
				// equally good ones (and when no region is named) reading order
				// — top to bottom, then left to right — decides, as it does for a
				// person. Posterior differences of a few thousandths between
				// identical windows are noise, not a reason to start in the middle.
				if cs := cornerScore(where, a, obs) - cornerScore(where, b, obs); cs > 0.05 || cs < -0.05 {
					return cs > 0
				}
				if abs64(a.Y0-b.Y0) > 24 {
					return a.Y0 < b.Y0
				}
				return a.X0 < b.X0
			})
		}
		if programID != "" {
			// Inside one program ("close all thunar instances", "close the
			// terminal window"): only its windows. The window manager names
			// them exactly when it lists them (overlapping windows read as
			// one patch by the pixels, or as a patch that is neither).
			if wins := r.x11ProgramWindows(obs, programID); len(wins) > 0 {
				for _, w := range wins {
					if !w.Minimized {
						targets = append(targets, x11Instance(w))
					}
				}
				r.event("recognize", programID, "x11.windows", fmt.Sprintf("%d %s window(s) exactly as the window manager lists them", len(targets), res.ConceptName))
			} else {
				// The pixels know the program's windows: only those, and never
				// a minimized window's saved rectangle (the pixels there may
				// belong to another program's window).
				for _, inst := range r.programInstances(ctx, obs, programID, 12) {
					if !inst.Identified || instanceMinimized(inst) {
						continue
					}
					for _, w := range r.s.NewEvaluator(obs).Evaluate(ctx, CWindow, 24) {
						if w.Identified && !instanceMinimized(w) && !r.looksLikeMenu(ev, w.Rect) && !r.coveredByPanel(obs, w.Rect) && inst.Rect.Overlaps(w.Rect) {
							targets = append(targets, w)
						}
					}
				}
			}
			sortTargets()
		} else {
			for _, w := range ev.Evaluate(ctx, CWindow, 24) {
				if w.Identified && !instanceMinimized(w) && !r.looksLikeMenu(ev, w.Rect) && !r.coveredByPanel(obs, w.Rect) {
					targets = append(targets, w)
				}
			}
			sortTargets()
			if count == 0 && where == "" {
				for _, cid := range []string{CMenu, "desktop.dialog"} {
					for _, m := range r.s.NewEvaluator(obs).Evaluate(ctx, cid, 24) {
						if m.Identified {
							targets = append(targets, m)
						}
					}
				}
			}
		}
		// The window manager knows each window: overlapping windows read as
		// one patch by the pixels — such a target is split into the windows it
		// spans, and a window the pixels missed is added. For one program its
		// windows are the only ones considered: another program's window is
		// never added.
		targets = r.reconcileWithX11(targets, obs, res, programID)
		if popupOnly {
			// The window manager's own popup windows (a panel's clock
			// calendar, a menu, a tooltip-like surface) are candidates the
			// pixels may not have proposed.
			for _, w := range x11WindowsOf(obs) {
				if !w.app() && !w.Minimized && popupLikeWindow(w) {
					targets = append(targets, x11Instance(w))
				}
			}
			kept := targets[:0]
			for _, t := range targets {
				if r.popupTarget(obs, t) {
					kept = append(kept, t)
				}
			}
			targets = kept
			if len(targets) == 0 {
				what := "popup"
				if low := strings.ToLower(r.deps.Request); strings.Contains(low, "calendar") {
					what = "calendar"
				} else if strings.Contains(low, "clock") {
					what = "clock popup"
				} else if strings.Contains(low, "menu") {
					what = "menu"
				}
				return r.finish(executionengine.StatusCompleted, fmt.Sprintf("close %s: no %s is open — nothing to close", epRequest(r), what))
			}
		}
		if keepID != "" {
			kept := targets[:0]
			for _, t := range targets {
				if w := r.x11WindowFor(obs, t); w != nil && r.windowNamesProgram(*w, keepID) {
					continue
				}
				kept = append(kept, t)
			}
			targets = kept
		}
		sortTargets()
		if where != "" {
			// Only what lies in the named region: for "everything on the left"
			// strictly; for one named window ("the right one") the region may
			// name a side among the candidates, so when nothing lies in it they
			// all stay candidates, the side ranking first.
			inRegion := targets[:0]
			for _, t := range targets {
				if inScreenRegion(t.Rect, where, screen) {
					inRegion = append(inRegion, t)
				}
			}
			if len(inRegion) > 0 || count == 0 {
				targets = inRegion
			} else if round > 0 || closed > 0 {
				// Nothing lies in the named region any more once something was
				// acted on: "close the left window" is done — the window on
				// the right is never taken in its place (the end check below
				// verifies the region).
				break
			}
		}
		// A remembered constraint ("never close the terminal window") keeps
		// that window open: it is not acted on, the others still are, and the
		// report says what was kept and why. It is taken out before the
		// targets are folded together: a protected window that covers another
		// (a maximized terminal with a calculator behind it) must not swallow
		// the window behind it.
		{
			kept := targets[:0]
			for _, t := range targets {
				c, cname := r.constraintBlockingWindow(closeAction, obs, t)
				if c == nil {
					kept = append(kept, t)
					continue
				}
				key := c.Key // one note per constraint, however many of its windows are on screen
				if blockedNotes[key] {
					continue
				}
				blockedNotes[key] = true
				what := "the " + t.ConceptName
				if cname != "" {
					what = "the " + cname
				}
				note := fmt.Sprintf("kept %s open — you asked me not to %s it (%q)", what, strings.TrimPrefix(closeAction, "act."), c.Text)
				r.event("judge", t.ConceptID, "", note)
				report = append(report, note)
			}
			targets = kept
		}
		if count == 1 && (where != "" || size != "") && len(targets) > 1 {
			// "the right one", "the bigger one" names one window: if that one
			// cannot be closed the task fails — another window is never closed
			// in its place.
			targets = targets[:1]
		}
		if len(targets) == 0 {
			// Nothing to close on screen — but a window may be minimized: it
			// is not "not open". It is closed as it is through the window
			// manager, by its id: showing it first (a panel entry) could open
			// a new instance of the very program being closed.
			if r.deps.Actuator != nil && !minimize && !(count > 0 && closed >= count) {
				if mins := r.minimizedWindows(obs, programID, where); len(mins) > 0 {
					// A constrained window stays open whether it is on screen or
					// minimized.
					open := mins[:0]
					for _, w := range mins {
						if c, cname := r.constraintBlockingX11Window(closeAction, w); c != nil {
							key := c.Key
							if !blockedNotes[key] {
								blockedNotes[key] = true
								what := "the " + res.ConceptName
								if cname != "" {
									what = "the " + cname
								}
								note := fmt.Sprintf("kept %s open — you asked me not to close it (%q)", what, c.Text)
								r.event("judge", res.ConceptID, "", note)
								report = append(report, note)
							}
							continue
						}
						open = append(open, w)
					}
					mins = open
					if len(mins) == 0 {
						break
					}
					if count > 0 && count-closed < len(mins) {
						mins = mins[:count-closed]
					}
					r.event("judge", res.ConceptID, "x11.windows", fmt.Sprintf("%d minimized window(s) (%s): closing them through the window manager", len(mins), x11Titles(mins)))
					gone, leftMin := r.closeMinimized(ctx, mins)
					closed += gone
					if gone > 0 {
						report = append(report, fmt.Sprintf("%d minimized window(s) closed through the window manager", gone))
					}
					if len(leftMin) > 0 {
						unclosed = append(unclosed, leftMin...)
						report = append(report, fmt.Sprintf("%d minimized window(s) could not be closed (%s)", len(leftMin), x11Titles(leftMin)))
					}
					if count > 0 && closed >= count {
						break
					}
					if len(leftMin) == 0 {
						continue // look again: other windows may still be open
					}
				}
			}
			// "show the desktop" / "minimize all" with every window already
			// minimized: the desktop is shown — the windows are there,
			// minimized, not absent ("nothing was open" would be wrong).
			if minimize && r.deps.Actuator != nil && closed == 0 && len(report) == 0 {
				if mins := r.minimizedWindows(obs, programID, where); len(mins) > 0 {
					r.event("judge", res.ConceptID, "x11.windows", fmt.Sprintf("%d window(s) are minimized already (%s): the desktop is shown", len(mins), x11Titles(mins)))
					return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: the desktop is already shown — %d window(s) are minimized (%s)", epRequest(r), len(mins), x11Titles(mins)))
				}
			}
			break
		}
		// One thing once: a window seen as a window and as a dialog is one.
		// Two windows the window manager lists with different ids are two
		// windows however exactly they lie on one another (instances of one
		// program opened at the same place): they are never folded into one.
		// The window manager's own record of it is preferred over a pixel
		// guess (it carries the id and the whole frame).
		isX11 := func(i *Instance) bool { return i != nil && i.Anchor != nil && i.Anchor.ProberID == "x11.windows" }
		var uniq []*Instance
		for _, t := range targets {
			dup := -1
			tid := x11WindowIDOf(t)
			for i, u := range uniq {
				uid := x11WindowIDOf(u)
				if tid != 0 && uid != 0 {
					if tid == uid {
						dup = i
						break
					}
					continue
				}
				if u.Rect.IoU(t.Rect) >= 0.5 || u.Rect.ContainsRect(t.Rect) || t.Rect.ContainsRect(u.Rect) {
					dup = i
					break
				}
			}
			if dup < 0 {
				uniq = append(uniq, t)
			} else if isX11(t) && !isX11(uniq[dup]) {
				uniq[dup] = t
			}
		}
		targets = uniq
		// A close-confirmation dialog is not a window to close: its own close
		// button cancels the close it asks about (it is answered instead).
		if !minimize && obs != nil {
			dialogs := r.closeConfirmDialogsOn(ctx, obs, "")
			if len(dialogs) > 0 {
				kept := targets[:0]
				for _, t := range targets {
					isDialog := false
					tid := x11WindowIDOf(t)
					for _, d := range dialogs {
						if tid != 0 && d.win.ID == tid {
							isDialog = true
							break
						}
						if tid == 0 && (d.win.rect().ContainsRect(t.Rect) || d.win.rect().IoU(t.Rect) >= 0.5) {
							isDialog = true
							break
						}
					}
					if !isDialog {
						kept = append(kept, t)
					}
				}
				targets = kept
			}
		}
		r.recogRef = obs // each thing's controls are looked for on the frame it was found on
		{
			var named []string
			for _, t := range targets {
				src := "pixels"
				if t.Anchor != nil {
					src = t.Anchor.ProberID
				}
				named = append(named, fmt.Sprintf("%s %s via %s", t.ConceptID, fmtRect(t.Rect), src))
			}
			r.event("recognize", CWindow, "", fmt.Sprintf("round %d: %d thing(s) to act on (%s)", round, len(targets), strings.Join(named, "; ")))
		}
		for _, t := range targets {
			if ctx.Err() != nil {
				return r.cancel(ctx)
			}
			if timedOut() || (count > 0 && closed >= count) {
				break
			}
			goal := "act.close"
			if minimize && t.ConceptID == CWindow {
				goal = "act.minimize"
			}
			ways := r.s.Plans(goal, t.ConceptID)
			done := false
			retryAfterObstruction := false
			coveredByOther := false
			// A close-confirmation dialog for this window is already open
			// ("Close window? There is still a process running."): answer it
			// with its positive button. Its own controls are not clicked (its
			// close button cancels the close it asks about).
			dialogOpen := false
			if !minimize && r.deps.Actuator != nil && obs != nil {
				if d := r.closeConfirmDialogFor(ctx, obs, t, programID); d != nil {
					dialogOpen = true
					tid := x11WindowIDOf(t)
					if tid == 0 {
						if w := r.x11WindowFor(obs, t); w != nil {
							tid = w.ID
						}
					}
					r.event("judge", t.ConceptID, "", fmt.Sprintf("a close-confirmation dialog is open for the %s (%q: %q): answering it with %q",
						t.ConceptName, d.title, clipText(d.text, 120), clipText(d.caption, 30)))
					if r.confirmCloseDialog(ctx, d, tid) {
						closed++
						report = append(report, fmt.Sprintf("%s at (%d,%d) closed after answering its %q dialog%s", t.ConceptName, t.Rect.X0, t.Rect.Y0, d.title, saveDialogSuffix(r)))
						done = true
					} else if r.saveDialogNote != "" {
						return r.fail(ctx, r.saveDialogNote)
					}
				}
			}
			if !dialogOpen && t.Anchor != nil && t.Anchor.ProberID == "x11.windows" && !minimize {
				selfID, _ := t.Anchor.Details["id"].(uint32)
				all := x11WindowsOf(obs)
				// Stacked instances of one program lie at the same place: a
				// click at the close button closes whichever is on top, so
				// the window manager closes this one by its id — exactly
				// this window and no other.
				if stackedX11Window(t.Rect, all, selfID) && r.deps.Actuator != nil {
					if w, found := x11WindowByID(all, selfID); found {
						r.event("act", t.ConceptID, "x11.windows", fmt.Sprintf("%s at (%d,%d): closing it by its window id 0x%x through the window manager (other windows lie at the same place)", t.ConceptName, t.Rect.X0, t.Rect.Y0, selfID))
						gone, left := r.closeMinimized(ctx, []x11Window{w})
						if gone > 0 && len(left) == 0 {
							closed++
							report = append(report, fmt.Sprintf("%s at (%d,%d) closed through the window manager (by id 0x%x)", t.ConceptName, t.Rect.X0, t.Rect.Y0, selfID))
							done = true
						} else {
							report = append(report, fmt.Sprintf("%s at (%d,%d) could not be closed through the window manager (id 0x%x)", t.ConceptName, t.Rect.X0, t.Rect.Y0, selfID))
						}
					}
				}
				// A window exactly as the window manager lists it: a click on
				// its close button would need the pixels to find it under the
				// windows above; a point of it that no other listed window
				// covers focuses it, and Alt+F4 closes the focused window.
				px, py, uncovered := uncoveredPoint(t.Rect, all, selfID)
				onScreen := t.Rect.Intersection(Rect{X0: 0, Y0: 0, X1: obs.W, Y1: obs.H})
				if done {
					// closed above through the window manager by its id
				} else if uncovered && count == 1 && where != "" && onScreen.Area()*10 >= t.Rect.Area()*6 {
					r.event("act", t.ConceptID, "x11.windows", fmt.Sprintf("focus the window at (%d,%d) — a point no other window covers — and close it with Alt+F4", px, py))
					_ = r.deps.Actuator.Click(ctx, px, py)
					sleepCtx(ctx, 150*time.Millisecond)
					_ = r.deps.Actuator.TapKey(ctx, "f4", []string{"alt"})
					keyWay := Plan{Goal: goal, Primitive: "act.key", Params: map[string]any{"key": "alt+f4"}, P: 0.5, Scope: CWindow}
					r.plan = keyWay
					ok, att := r.actAndVerify(ctx, &Resolution{ConceptID: t.ConceptID, ConceptName: t.ConceptName, ActionID: goal, ActionName: shortName(goal), ActOn: t.ConceptID, Params: map[string]any{}}, Plan{Goal: goal, Primitive: "act.wait", P: 0.5, Scope: CWindow}, t, 0)
					_ = att
					if ok {
						closed++
						report = append(report, fmt.Sprintf("%s at (%d,%d) closed (focused where uncovered, Alt+F4)", t.ConceptName, t.Rect.X0, t.Rect.Y0))
						done = true
					}
				} else if !uncovered && onScreen.Area()*10 >= t.Rect.Area()*6 {
					if count == 1 && where != "" && selfID == 0 {
						// The named window is wholly under another and only the
						// pixels know it (no window id): nothing else is closed
						// in its place (its own buttons are under there too).
						report = append(report, fmt.Sprintf("%s at (%d,%d) is covered by another window; not closed", t.ConceptName, t.Rect.X0, t.Rect.Y0))
						break
					}
					// A covered window is still open — it is closed through the
					// window manager by its id below (exactly that window, never
					// the one covering it), without a click.
					coveredByOther = true
				}
				// Otherwise (a window not named by its place, or one mostly off
				// screen): its own controls — the ways below, then focus/Alt+F4
				// and the window manager's own close.
			}
			// An open menu or popup anywhere on the screen grabs the pointer and
			// the keyboard: a click on the window's close button only dismisses
			// the menu (or is swallowed by it) and the window cannot close. A
			// person first clicks the menu away, then presses the button again;
			// so does the engine. Hypothesis: something on the screen stands in
			// the way -> investigate -> dismiss it -> try again.
			if !done && !dialogOpen && !minimize && !popupOnly && r.deps.Actuator != nil {
				var obsList []screenObstruction
				for _, ob := range r.screenObstructions(obs, t.Rect, x11WindowIDOf(t)) {
					if ob.kind == "menu" {
						obsList = append(obsList, ob)
					}
				}
				if len(obsList) > 0 {
					r.event("judge", t.ConceptID, "", fmt.Sprintf("before closing the %s: investigating the screen — %s; it is dismissed first, as a person would, and the close is tried after",
						t.ConceptName, obsList[0].note))
					for _, ob := range obsList {
						ok, note := r.dismissObstruction(ctx, ob, t.Rect)
						if note != "" {
							report = append(report, note)
						}
						if ok {
							r.event("recover", t.ConceptID, "", "the obstruction is gone: the close is tried again on the clean screen")
						}
					}
					if fresh := r.observe(ctx, true); fresh != nil {
						obs = fresh
						r.recogRef = obs
					}
				}
			}
			for _, way := range ways {
				if done || coveredByOther || dialogOpen {
					break // already closed above (Alt+F4 on the focused window): one thing once
				}
				// Keys go to whatever has focus: with several things open, a
				// key meant for one closes another — or, with nothing focused,
				// reaches the session itself (Alt+F4 on a bare desktop asks to
				// log out). Only each thing's own controls are used here first.
				if way.Primitive == "act.key" {
					continue
				}
				r.plan = way
				ok, att := r.actAndVerify(ctx, &Resolution{ConceptID: t.ConceptID, ConceptName: t.ConceptName, ActionID: goal, ActionName: shortName(goal), ActOn: t.ConceptID, Params: map[string]any{}}, way, t, 0)
				if ok {
					closed++
					report = append(report, fmt.Sprintf("%s at (%d,%d) %s (%s)", t.ConceptName, t.Rect.X0, t.Rect.Y0, strings.TrimPrefix(goal, "act."), r.describePlan(way)))
					done = true
					break
				}
				_ = att
			}
			// The close did not take although a way is a confident one:
			// investigate the screen for something unusual standing in the way
			// (an open menu or popup grabbing the input, a dialog over the
			// window) — the failure is not the way but the obstruction. Get rid
			// of it, then try the close again on the clean frame (the next
			// round re-reads the screen and the window).
			if !done && !dialogOpen && !minimize && !popupOnly && r.deps.Actuator != nil {
				if cleared, note := r.clearWindowObstructions(ctx, t.Rect, x11WindowIDOf(t), fmt.Sprintf("the close of the %s did not take", t.ConceptName)); cleared {
					if note != "" {
						report = append(report, note)
					}
					retryAfterObstruction = true
					done = true // counted as handled for this round; the retry happens next round
					break
				}
			}
			// A window whose minimize button was not found: the window
			// manager minimizes by id, as it closes by id.
			if !done && !dialogOpen && minimize && r.deps.Actuator != nil {
				var wid uint32
				if t.Anchor != nil && t.Anchor.ProberID == "x11.windows" {
					wid, _ = t.Anchor.Details["id"].(uint32)
				}
				if wid == 0 && obs != nil {
					if w := r.x11WindowFor(obs, t); w != nil {
						wid = w.ID
					}
				}
				if wid != 0 && r.minimizeWindowByID(ctx, wid) {
					closed++
					report = append(report, fmt.Sprintf("%s at (%d,%d) minimized through the window manager (id %d)", t.ConceptName, t.Rect.X0, t.Rect.Y0, wid))
					done = true
				}
			}
			// Fallback for a window whose close button was not found (an
			// unfocused window whose controls are not drawn, a window mostly
			// or wholly off screen, a headerless/CSD window): click a safe
			// point of its frame to focus it (an unfocused window cannot be
			// closed by a key until it has the focus), verify the focus went
			// there, send Alt+F4; and when it cannot be focused or is off the
			// screen, close it through the window manager by its id — the
			// window manager knows every window it lists.
			if !done && !dialogOpen && !minimize && (t.ConceptID == CWindow || t.ConceptID == "desktop.dialog") && r.deps.Actuator != nil {
				var wid uint32
				if t.Anchor != nil && t.Anchor.ProberID == "x11.windows" {
					wid, _ = t.Anchor.Details["id"].(uint32)
				}
				if wid == 0 && obs != nil {
					if w := r.x11WindowFor(obs, t); w != nil {
						wid = w.ID
					}
				}
				if pt, ok := r.safeFocusPoint(t.Rect); ok && !coveredByOther {
					_ = r.deps.Actuator.Click(ctx, pt.X, pt.Y)
					sleepCtx(ctx, 150*time.Millisecond)
					if r.windowFocused(ctx, t.Rect) {
						keyWay := Plan{Goal: goal, Primitive: "act.key", Params: map[string]any{"key": "alt+f4"}, P: 0.5, Scope: CWindow}
						r.plan = keyWay
						if ok, _ := r.actAndVerify(ctx, &Resolution{ConceptID: t.ConceptID, ConceptName: t.ConceptName, ActionID: goal, ActionName: shortName(goal), ActOn: t.ConceptID, Params: map[string]any{}}, keyWay, t, 0); ok {
							closed++
							report = append(report, fmt.Sprintf("%s at (%d,%d) closed via focus+Alt+F4", t.ConceptName, t.Rect.X0, t.Rect.Y0))
							done = true
						}
					}
				}
				if !done && wid != 0 {
					if r.closeWindowByID(ctx, wid) {
						closed++
						report = append(report, fmt.Sprintf("%s at (%d,%d) closed through the window manager (id %d)", t.ConceptName, t.Rect.X0, t.Rect.Y0, wid))
						done = true
					}
				}
			}
			// The close may have raised the program's own confirmation dialog
			// ("Close window? There is still a process running."): answer it
			// with its positive button and confirm the window closes.
			if !done && !minimize && r.deps.Actuator != nil {
				if fresh := r.observe(ctx, true); fresh != nil {
					if d := r.closeConfirmDialogFor(ctx, fresh, t, programID); d != nil {
						tid := x11WindowIDOf(t)
						if tid == 0 {
							if w := r.x11WindowFor(fresh, t); w != nil {
								tid = w.ID
							}
						}
						if r.confirmCloseDialog(ctx, d, tid) {
							closed++
							report = append(report, fmt.Sprintf("%s at (%d,%d) closed after answering its %q dialog%s", t.ConceptName, t.Rect.X0, t.Rect.Y0, d.title, saveDialogSuffix(r)))
							done = true
						} else if r.saveDialogNote != "" {
							return r.fail(ctx, r.saveDialogNote)
						}
					}
				}
			}
			if retryAfterObstruction {
				// the obstruction was cleared: the next round reads the clean
				// screen and tries the close again (nothing is reported as a
				// failure yet)
				break
			}
			if !done {
				report = append(report, fmt.Sprintf("%s at (%d,%d) could not %s", t.ConceptName, t.Rect.X0, t.Rect.Y0, verbFail))
			} else if count == 0 || closed < count {
				// Re-observe fresh frame immediately after closing a window so
				// any stacked window uncovered underneath is detected at its
				// true position and controls.
				break
			}
		}
		_ = screen
	}
	if len(unclosed) > 0 && (count == 0 || closed < count) {
		return r.fail(ctx, fmt.Sprintf("did not succeed: %d minimized window(s) could not %s (%s)", len(unclosed), verbFail, x11Titles(unclosed)))
	}
	if count > 0 {
		if closed >= count {
			return r.finish("completed", fmt.Sprintf("%s: %s %d window(s) (%s)", epRequest(r), verb, closed, strings.Join(report, "; ")))
		}
		// Check if any windows still remain; if none remain, we closed every open window.
		if obs := r.observe(ctx, true); obs != nil {
			left := r.remainingWindowsFor(ctx, obs, res, programID, where, closeAction, keepID)
			if left == 0 {
				if closed == 0 {
					if programID != "" && len(report) > 0 {
						// A close was attempted on the window and it is gone now:
						// the close took effect even though its confirmation was
						// missed (a slow frame under load).
						return r.finish("completed", fmt.Sprintf("%s: closed the %s (%s)", epRequest(r), res.ConceptName, strings.Join(report, "; ")))
					}
					if programID != "" {
						// Nothing of the program is open: there is nothing to
						// close, and the program is not opened just to be
						// closed — say so plainly, not as a failure.
						r.event("judge", res.ConceptID, "", fmt.Sprintf("nothing to %s — no %s is on screen", res.ActionName, res.ConceptName))
						return r.finish("completed", fmt.Sprintf("%s: nothing to close — no %s is on screen", epRequest(r), res.ConceptName))
					}
					return r.finish("completed", fmt.Sprintf("%s: no windows were open", epRequest(r)))
				}
				return r.finish("completed", fmt.Sprintf("%s: %s %d window(s) (no more windows were open)", epRequest(r), verb, closed))
			}
			return r.fail(ctx, fmt.Sprintf("did not succeed: %s %d of %d requested window(s), %d still open (%s)", verb, closed, count, left, strings.Join(report, "; ")))
		}
	}
	// Look once more: nothing the request targets (in the requested region) should remain.
	// For one program only its own windows count: another program's windows are left open.
	if obs := r.observe(ctx, true); obs != nil {
		left := r.remainingWindowsFor(ctx, obs, res, programID, where, closeAction, keepID)
		if left > 0 {
			notes := strings.Join(report, "; ")
			if notes == "" {
				notes = "nothing to close"
			}
			return r.fail(ctx, fmt.Sprintf("did not succeed: %d window(s) still open (%s)", left, notes))
		}
	}
	if len(report) == 0 && closed == 0 && programID != "" {
		// Nothing of the program is open: there is nothing to close, and the
		// program is not opened just to be closed — said plainly, not as a
		// failure.
		r.event("judge", res.ConceptID, "", fmt.Sprintf("nothing to %s — no %s is on screen", res.ActionName, res.ConceptName))
		return r.finish("completed", fmt.Sprintf("%s: nothing to close — no %s is on screen", epRequest(r), res.ConceptName))
	}
	if len(report) == 0 {
		report = append(report, "nothing was open")
	}
	if closed > 0 {
		// Every window of the program ("close the calculator" with two
		// calculator windows open): the count is said, so the reply is not a
		// list that leaves the reader to count it.
		return r.finish("completed", fmt.Sprintf("%s: %s %d window(s) (%s)", epRequest(r), verb, closed, strings.Join(report, "; ")))
	}
	return r.finish("completed", fmt.Sprintf("%s: %s", epRequest(r), strings.Join(report, "; ")))
}

// coveredByPanel reports whether a "window" is really a panel strip (the
// panel runs the whole width at the top and is sometimes seen as a patch).
func (r *Runner) coveredByPanel(obs *Observation, rect Rect) bool {
	for _, pn := range obs.Evidence("desktop.panel") {
		if pn.Rect.Intersection(rect).Area()*10 >= rect.Area()*6 {
			return true
		}
	}
	return false
}

func epRequest(r *Runner) string {
	if r.ep != nil {
		return r.ep.Request
	}
	return "close"
}

// ---- Minimized windows --------------------------------------------------------

// minimizedWindows lists the application windows the window manager holds
// minimized: they run, but nothing of them is on screen except — where the
// desktop has one — their panel entry. conceptID "" or "program" means any
// program; where names a screen region as the request does.
func (r *Runner) minimizedWindows(obs *Observation, conceptID, where string) []x11Window {
	screen := obsRectSize(r)
	var out []x11Window
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || !w.Minimized || w.Width <= 0 || w.Height <= 0 {
			continue
		}
		if conceptID != "" && conceptID != "program" && !r.windowNamesProgram(w, conceptID) {
			continue
		}
		if !inScreenRegion(w.rect(), where, screen) {
			continue
		}
		out = append(out, w)
	}
	// The window a side names ranks first, as it does among the windows on
	// screen: "the window on the right" is the rightmost one even when every
	// window is minimized (closing the first listed window closed the
	// terminal beside the calculator that sat further right).
	if where != "" || len(out) > 1 {
		sideScore := func(r Rect) int {
			cx, cy := r.Center()
			switch where {
			case "right":
				return cx
			case "left":
				return -cx
			case "bottom":
				return cy
			case "top":
				return -cy
			case "top-right":
				return cx - cy
			case "top-left":
				return -cx - cy
			case "bottom-right":
				return cx + cy
			case "bottom-left":
				return -cx + cy
			}
			return 0
		}
		sort.SliceStable(out, func(i, j int) bool {
			a, b := out[i].rect(), out[j].rect()
			if inScreenRegion(a, where, screen) != inScreenRegion(b, where, screen) {
				return inScreenRegion(a, where, screen)
			}
			if sa, sb := sideScore(a), sideScore(b); sa != sb {
				return sa > sb
			}
			if abs64(a.Y0-b.Y0) > 24 {
				return a.Y0 < b.Y0
			}
			return a.X0 < b.X0
		})
	}
	return out
}

// windowNamesProgram reports whether the window manager's entry for the
// window names the program: its WM_CLASS class or instance names it (or a
// kind of it). The title names the program only when the class and instance
// name no program at all — a browser page titled after Thunar is still the
// browser's window.
func (r *Runner) windowNamesProgram(w x11Window, conceptID string) bool {
	// A crash reporter is never the program being open: "GIMP Crash Debug" is
	// the dialog a crashed GIMP left behind, not a GIMP window on screen — it
	// must not make "open gimp" answer "already so — GIMP is on screen".
	if crashReporterTitle(w) {
		return false
	}
	names := r.programKindNames(conceptID)
	if len(names) == 0 {
		return false
	}
	identity := strings.ToLower(w.Class + " " + w.Instance)
	for _, n := range names {
		if nameMatchesWindow(n, identity) {
			return true
		}
	}
	if programNamedByIdentity(r.s.graph, w) != "" {
		return false // the class/instance names another program
	}
	title := strings.ToLower(w.Title)
	for _, n := range names {
		if nameMatchesWindow(n, title) {
			return true
		}
	}
	return false
}

// nameMatchesWindow reports whether a program name is written in a window's
// class/instance or title. A short name ("vi", "sh", "R") is matched as a
// whole word only: as a bare substring it would match any word that happens
// to contain it ("vi" in "Vivaldi", "video", "view"), and an open browser
// would pass for the program asked for ("already so, vim is on the screen").
func nameMatchesWindow(name, text string) bool {
	if name == "" || text == "" {
		return false
	}
	if len(name) >= 4 {
		return strings.Contains(text, name)
	}
	fields := strings.FieldsFunc(text, func(c rune) bool {
		return !(c >= 'a' && c <= 'z' || c >= '0' && c <= '9' || c == '-' || c == '_')
	})
	for _, w := range fields {
		if w == name {
			return true
		}
	}
	return false
}

// programWindowCountNow counts the windows of the program (or of its kind)
// the window manager lists on screen now, after one more look.
func (r *Runner) programWindowCountNow(ctx context.Context, conceptID string) int {
	obs := r.observe(ctx, false)
	if obs == nil {
		return 0
	}
	n := 0
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Minimized || w.Width <= 0 || w.Height <= 0 {
			continue
		}
		if r.windowNamesProgram(w, conceptID) {
			n++
		}
	}
	return n
}

// programProcessRunning reports whether a process of the program (the binary
// of one of its own commands) is running on this computer now (pgrep -x). It
// is what tells a slow start (the program is coming up: wait for its window)
// from an open that did nothing (nothing runs: try another way).
func (r *Runner) programProcessRunning(conceptID string) bool {
	if r.s == nil || r.s.graph == nil {
		return false
	}
	for _, cid := range append([]string{conceptID}, r.s.graph.Lineage(conceptID)...) {
		for _, e := range r.s.graph.Out(cid, RelDoneBy) {
			cmd := e.MetaString("cmd")
			if cmd == "" || strings.ContainsAny(cmd, "{}") || e.MetaString("action") != "" {
				continue
			}
			if b := commandBinary(cmd); b != "" && terminalProgramProcessRunning(b) {
				return true
			}
		}
	}
	return false
}

// waitForProgramWindow waits for a window of a program that is starting to
// appear (its process is running, its window is not up yet — a cold GIMP
// takes tens of seconds): the window manager's list is looked at every half
// second up to the timeout. It reports whether a window of the program is on
// screen now (one more than the baseline before the open).
func (r *Runner) waitForProgramWindow(ctx context.Context, conceptID string, timeout time.Duration) bool {
	deadline := time.Now().Add(scaledDur(timeout))
	for {
		if r.programWindowCountNow(ctx, conceptID) > r.openBaseline {
			return true
		}
		if ctx.Err() != nil || time.Now().After(deadline) {
			return false
		}
		sleepCtx(ctx, 500*time.Millisecond)
	}
}

// visibleProgramWindows are the program's windows on screen (not minimized).
func (r *Runner) visibleProgramWindows(obs *Observation, conceptID string) []x11Window {
	var out []x11Window
	for _, w := range r.x11ProgramWindows(obs, conceptID) {
		if !w.Minimized {
			out = append(out, w)
		}
	}
	return out
}

// panelEntry is the panel item that stands for the program on screen: the
// label inside a panel that names it (a task list button reading its name).
func panelEntry(obs *Observation, conceptID string) *Evidence {
	if conceptID == "" || conceptID == "program" {
		return nil
	}
	panels := obs.Evidence("desktop.panel")
	for _, e := range obs.Evidence(conceptID) {
		if e.ProberID != "pixel.letters" {
			continue
		}
		for _, pn := range panels {
			if pn.Rect.Pad(2).ContainsRect(e.Rect) {
				return e
			}
		}
	}
	return nil
}

// topWindowOver reports the application window at the top of the stack and the
// window at rect when those differ: a window behind another one gets no click
// (the click lands on whatever covers it) until it is raised.
func topWindowOver(obs *Observation, inst *Instance) (top x11Window, self x11Window, covered bool) {
	if obs == nil || inst == nil || inst.Rect.Empty() {
		return
	}
	id := x11WindowIDOf(inst)
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Minimized || w.Width <= 0 || w.Height <= 0 || w.StackRank == 0 {
			continue
		}
		if w.StackRank >= top.StackRank {
			top = w
		}
		if id != 0 {
			if w.ID == id {
				self = w
			}
			continue
		}
		if w.rect().IoU(inst.Rect) >= 0.5 && w.StackRank > self.StackRank {
			self = w
		}
	}
	if top.ID == 0 || self.ID == 0 || top.ID == self.ID || self.Active {
		return top, self, false
	}
	return top, self, true
}

// bringToFront raises a window that is on screen but covered by another one:
// "open a terminal" with the terminal behind a full-screen editor means the
// terminal is to be seen, not that nothing is to be done. It reports whether
// it raised the window (a window already on top or active is left alone).
func (r *Runner) bringToFront(ctx context.Context, conceptID, name string) (bool, string) {
	if r.deps.Actuator == nil {
		return false, ""
	}
	obs := r.recogRef
	if obs == nil {
		obs = r.observe(ctx, false)
	}
	if obs == nil {
		return false, ""
	}
	ws := r.visibleProgramWindows(obs, conceptID)
	if len(ws) == 0 {
		return false, ""
	}
	// The application window that is on top now (the window manager's
	// stacking order, higher is above).
	top := x11Window{}
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Minimized || w.Width <= 0 || w.Height <= 0 {
			continue
		}
		if w.StackRank >= top.StackRank && w.StackRank > 0 {
			top = w
		}
	}
	// Without the window manager's stacking order (a synthetic screen, a
	// bare X server) there is nothing to say the window is covered.
	if top.StackRank == 0 {
		return false, ""
	}
	for _, w := range ws {
		if w.ID == top.ID || w.Active {
			return false, "" // its window is the one seen (or focused) already
		}
	}
	best := ws[0]
	for _, w := range ws[1:] {
		if w.StackRank > best.StackRank {
			best = w
		}
	}
	if best.ID == 0 {
		return false, ""
	}
	_ = r.deps.Actuator.RunSync(ctx, fmt.Sprintf("wmctrl -i -a 0x%x 2>/dev/null || xdotool windowactivate %d 2>/dev/null", best.ID, best.ID))
	sleepCtx(ctx, 400*time.Millisecond)
	// Confirm it: the window is the active one now.
	if after := r.observe(ctx, false); after != nil {
		for _, w := range x11WindowsOf(after) {
			if w.ID == best.ID && w.Active {
				cover := top.Title
				if cover == "" {
					cover = top.Class
				}
				if cover == "" {
					cover = "another window"
				}
				r.event("act", conceptID, "x11.windows", fmt.Sprintf("%s was open but covered by %q: its window is brought to the front", name, cover))
				return true, fmt.Sprintf("its window is brought to the front (it was covered by %q)", cover)
			}
		}
	}
	return false, ""
}

// restoreMinimizedWindow shows a minimized window again through the window
// manager by its id (wmctrl -a de-iconifies and activates it): "restore the
// terminal window" when the terminal is minimized has nothing to click on.
func (r *Runner) restoreMinimizedWindow(ctx context.Context, w x11Window, name string) (bool, string) {
	if r.deps.Actuator == nil || w.ID == 0 {
		return false, ""
	}
	r.event("act", CWindow, "x11.windows", fmt.Sprintf("restore the minimized %s window (id %d) through the window manager", name, w.ID))
	cmd := fmt.Sprintf("wmctrl -i -a 0x%x 2>/dev/null || xdotool windowmap %d 2>/dev/null || xdotool windowactivate %d 2>/dev/null", w.ID, w.ID, w.ID)
	_ = r.deps.Actuator.RunSync(ctx, cmd)
	deadline := scaledDeadline(3 * time.Second)
	restored := false
	activated := false

	for time.Now().Before(deadline) {
		if ctx.Err() != nil {
			return false, ""
		}
		sleepCtx(ctx, 150*time.Millisecond)
		obs := r.observe(ctx, false)
		if obs == nil {
			continue
		}
		for _, xw := range x11WindowsOf(obs) {
			if xw.ID == w.ID && !xw.Minimized {
				if !activated && !xw.Active {
					// wmctrl -a de-iconified the window but the window manager
					// did not focus it (the focus was elsewhere): a restored
					// window is the one in front, xdotool activates it.
					_ = r.deps.Actuator.RunSync(ctx, fmt.Sprintf("xdotool windowactivate %d 2>/dev/null", w.ID))
					activated = true
					break
				}
				restored = true
			}
		}
		if restored {
			return true, "its window is shown again (restored from minimized)"
		}
	}
	return false, ""
}

// showMinimized brings a minimized window back on screen: through its panel
// entry when the desktop shows one, otherwise through the window manager's
// own window switching (Alt+Tab). It reports whether a window of the program
// became visible.
func (r *Runner) showMinimized(ctx context.Context, conceptID, name string) (bool, string) {
	if r.deps.Actuator == nil {
		return false, ""
	}
	obs := r.observe(ctx, true)
	if obs == nil {
		return false, ""
	}
	// A minimized window on another workspace is brought back through the
	// window manager: wmctrl -i -a / xdotool windowactivate de-iconifies it
	// and switches to its workspace, while the panel's task list and Alt+Tab
	// only hold the windows of the current workspace ("open firefox" called
	// from workspace 2 with Firefox minimized on workspace 1).
	if mins := r.minimizedWindows(obs, conceptID, ""); len(mins) > 0 {
		cur, _ := x11Desktops(obs)
		for _, w := range mins {
			via := fmt.Sprintf("brought back through the window manager (wmctrl -i -a 0x%x)", w.ID)
			where := ""
			if w.Desktop >= 0 && cur >= 0 && w.Desktop != cur {
				where = fmt.Sprintf(" on workspace %d (now on workspace %d)", w.Desktop+1, cur+1)
			}
			r.event("act", conceptID, "x11.windows", fmt.Sprintf("the %s is minimized%s: %s", name, where, via))
			_ = r.deps.Actuator.RunSync(ctx, fmt.Sprintf("wmctrl -i -a 0x%x 2>/dev/null || xdotool windowactivate %d 2>/dev/null || xdotool windowmap %d 2>/dev/null", w.ID, w.ID, w.ID))
			deadline := scaledDeadline(4 * time.Second)
			for time.Now().Before(deadline) && ctx.Err() == nil {
				sleepCtx(ctx, 250*time.Millisecond)
				o := r.observe(ctx, false)
				if o == nil {
					break
				}
				for _, v := range x11WindowsOf(o) {
					if !v.app() || v.Minimized {
						continue
					}
					if conceptID == "" || conceptID == "program" || r.windowNamesProgram(v, conceptID) {
						return true, via
					}
				}
			}
		}
	}
	via := ""
	if entry := panelEntry(obs, conceptID); entry != nil {
		cx, cy := entry.Rect.Center()
		via = fmt.Sprintf("its panel entry at (%d,%d)", cx, cy)
		r.event("act", conceptID, "pixel.letters", "click the panel entry of the minimized "+name)
		_ = r.deps.Actuator.Click(ctx, cx, cy)
	} else {
		via = "Alt+Tab"
		r.event("act", conceptID, "", "no panel entry names the minimized "+name+": switch windows with Alt+Tab")
		_ = r.deps.Actuator.TapKey(ctx, "tab", []string{"alt"})
	}
	deadline := scaledDeadline(4 * time.Second)
	for time.Now().Before(deadline) {
		if ctx.Err() != nil {
			return false, via
		}
		sleepCtx(ctx, 250*time.Millisecond)
		obs := r.observe(ctx, false)
		if obs == nil {
			return false, via
		}
		for _, w := range x11WindowsOf(obs) {
			if !w.app() || w.Minimized {
				continue
			}
			if conceptID == "" || conceptID == "program" || r.windowNamesProgram(w, conceptID) {
				return true, via
			}
		}
	}
	return false, via
}

func x11Titles(ws []x11Window) string {
	var ts []string
	for _, w := range ws {
		ts = append(ts, strconv.Quote(w.Title))
	}
	return strings.Join(ts, ", ")
}

// isProgramConcept reports whether a concept is a program (or a kind of one):
// its instances are program windows, named by evidence of their own.
func isProgramConcept(g *Graph, id string) bool {
	return id == "program" || (id != "" && g.IsA(id, "program"))
}

// programInstances evaluates the program's own instances on the observation —
// named by its own evidence (its window's class/title from the window
// manager, its label, its taught pattern), never by the generic "program"
// anchor every application window carries, which would make another
// program's window pass as this one.
func (r *Runner) programInstances(ctx context.Context, obs *Observation, conceptID string, maxAnchors int) []*Instance {
	if obs == nil || conceptID == "" {
		return nil
	}
	ev := r.s.NewEvaluator(obs)
	if conceptID == CWindow {
		out := ev.Evaluate(ctx, CWindow, maxAnchors)
		// Every application window the window manager lists is a window with
		// its whole frame (also the one the pixels cannot make out): it stands
		// beside what the pixels proposed.
		seen := map[uint32]bool{}
		for _, w := range x11WindowsOf(obs) {
			if !w.app() || w.Minimized || w.Width <= 20 || w.Height <= 20 || seen[w.ID] {
				continue
			}
			seen[w.ID] = true
			out = append(out, x11Instance(w))
		}
		return out
	}
	if isProgramConcept(r.s.graph, conceptID) {
		out := ev.EvaluateDirect(ctx, conceptID, maxAnchors)
		// The window manager lists the program's windows with the window's
		// whole frame. An instance recognized from a word on it (its title
		// text, a menu line, a taskbar label) is only a fragment of that
		// window: what moves, resizes or tiles a window must act on the
		// window itself, so the window manager's window stands beside it.
		name := conceptID
		if c, ok := r.s.graph.Get(conceptID); ok && c.Name != "" {
			name = c.Name
		}
		seen := map[uint32]bool{}
		for _, w := range r.x11ProgramWindows(obs, conceptID) {
			if w.Minimized || w.Width <= 0 || w.Height <= 0 || seen[w.ID] {
				continue
			}
			seen[w.ID] = true
			out = append(out, x11ProgramInstance(w, conceptID, name))
		}
		return out
	}
	return ev.Evaluate(ctx, conceptID, maxAnchors)
}

// closeProgramScope returns the program whose windows alone a closing
// request is about ("close all thunar instances", "close the terminal",
// "minimize firefox"), or "" when the request is about the desktop's windows
// in general ("close all windows", "close everything", "close the window").
func (r *Runner) closeProgramScope(res *Resolution) string {
	if res == nil || res.ConceptID == "desktop" || res.ConceptID == "display" || res.ConceptID == CWindow {
		return ""
	}
	if !r.s.graph.IsA(res.ConceptID, "program") {
		return ""
	}
	id := res.ActOn
	if id == "" || r.s.graph.IsA(id, "action") {
		id = res.ConceptID
	}
	return id
}

// wantsAllWindows reports whether the request asks for every window of its
// target ("close all thunar instances", "close every thunar window",
// "close both terminal windows"), not one.
func wantsAllWindows(request string) bool {
	for _, tok := range Tokenize(request) {
		switch tok {
		case "all", "every", "each", "everything", "both":
			return true
		}
	}
	return false
}

// instanceMinimized reports whether the instance is a minimized window the
// window manager lists: it has nothing of its own on screen — only a saved
// rectangle which another window's pixels may occupy.
func instanceMinimized(inst *Instance) bool {
	if inst == nil || inst.Anchor == nil || inst.Anchor.ProberID != "x11.windows" {
		return false
	}
	m, _ := inst.Anchor.Details["minimized"].(bool)
	return m
}

// remainingWindows counts the windows the request targets that are still on
// screen in the named region: for one program only its own windows (from the
// window manager when it lists them, else from the pixels), otherwise every
// window. Used to confirm a close: another program's window is not counted
// when one program was asked for.
// constraintBlockingWindow returns the remembered constraint that forbids an
// action (act.close, act.minimize) on a window target, with the name of the
// thing it protects ("terminal"), or nil. A constraint that names a program
// blocks its windows (the window manager's class, instance or title names
// the program); one that names no concept blocks every window.
func (r *Runner) constraintBlockingWindow(actionID string, obs *Observation, t *Instance) (*SemanticElement, string) {
	if r.deps.Undo || t == nil || r.s == nil || r.s.Memory() == nil {
		return nil, ""
	}
	cons := r.s.Memory().ConstraintsForAction(actionID)
	if len(cons) == 0 {
		return nil, ""
	}
	var w x11Window
	hasWin := false
	if xw := r.x11WindowFor(obs, t); xw != nil {
		w, hasWin = *xw, true
	}
	for i := range cons {
		c := cons[i]
		v, _ := c.Value.(map[string]any)
		cid, _ := v["conceptId"].(string)
		switch strings.ToLower(strings.TrimSpace(cid)) {
		case "", "window", "desktop.window":
			return &cons[i], ""
		}
		if strings.EqualFold(cid, t.ConceptID) {
			return &cons[i], r.conceptName(cid)
		}
		if hasWin && r.windowNamesProgram(w, cid) {
			return &cons[i], r.conceptName(cid)
		}
	}
	return nil, ""
}

// constraintBlockingX11Window is constraintBlockingWindow for a window the
// window manager listed (a minimized window has no pixel instance).
func (r *Runner) constraintBlockingX11Window(actionID string, w x11Window) (*SemanticElement, string) {
	if r.deps.Undo || r.s == nil || r.s.Memory() == nil {
		return nil, ""
	}
	cons := r.s.Memory().ConstraintsForAction(actionID)
	for i := range cons {
		c := cons[i]
		v, _ := c.Value.(map[string]any)
		cid, _ := v["conceptId"].(string)
		switch strings.ToLower(strings.TrimSpace(cid)) {
		case "", "window", "desktop.window":
			return &cons[i], ""
		}
		if r.windowNamesProgram(w, cid) {
			return &cons[i], r.conceptName(cid)
		}
	}
	return nil, ""
}

func (r *Runner) remainingWindows(ctx context.Context, obs *Observation, res *Resolution, programID, where string) int {
	return r.remainingWindowsFor(ctx, obs, res, programID, where, "act.close")
}

func (r *Runner) remainingWindowsFor(ctx context.Context, obs *Observation, res *Resolution, programID, where, actionID string, keep ...string) int {
	screen := obsRectSize(r)
	ev := r.s.NewEvaluator(obs)
	keepID := ""
	if len(keep) > 0 {
		keepID = keep[0]
	}
	if programID != "" {
		if wins := r.x11ProgramWindows(obs, programID); len(wins) > 0 {
			var rem []x11Window
			for _, w := range wins {
				// A window a remembered constraint protects is not one left
				// to close: it stays open by the user's own wish.
				if c, _ := r.constraintBlockingX11Window(actionID, w); c != nil {
					continue
				}
				if !w.Minimized && inScreenRegion(w.rect(), where, screen) {
					rem = append(rem, w)
				}
			}
			return r.countRealWindows(ctx, obs, rem)
		}
		n := 0
		seen := map[Rect]bool{}
		for _, inst := range r.programInstances(ctx, obs, programID, 12) {
			if !inst.Identified || instanceMinimized(inst) {
				continue
			}
			for _, w := range ev.Evaluate(ctx, CWindow, 24) {
				if !w.Identified || instanceMinimized(w) || r.looksLikeMenu(ev, w.Rect) || r.coveredByPanel(obs, w.Rect) || !inScreenRegion(w.Rect, where, screen) {
					continue
				}
				if inst.Rect.Overlaps(w.Rect) && !seen[w.Rect] {
					seen[w.Rect] = true
					n++
				}
			}
		}
		return n
	}
	if ws := x11WindowsOf(obs); len(ws) > 0 {
		var rem []x11Window
		for _, w := range ws {
			if c, _ := r.constraintBlockingX11Window(actionID, w); c != nil {
				continue
			}
			// A window the request keeps open ("close all except the terminal")
			// is not one left to close.
			if keepID != "" && r.windowNamesProgram(w, keepID) {
				continue
			}
			if w.app() && !w.Minimized && inScreenRegion(w.rect(), where, screen) {
				rem = append(rem, w)
			}
		}
		return r.countRealWindows(ctx, obs, rem)
	}
	n := 0
	for _, w := range ev.Evaluate(ctx, CWindow, 24) {
		if w.Identified && !instanceMinimized(w) && !r.looksLikeMenu(ev, w.Rect) && !r.coveredByPanel(obs, w.Rect) && inScreenRegion(w.Rect, where, screen) {
			n++
		}
	}
	return n
}

// closeMinimized closes minimized windows as they are, through the window
// manager (EWMH _NET_CLOSE_WINDOW: `wmctrl -i -c <id>` or `xdotool
// windowclose <id>`), by window id. Nothing is shown, clicked or started to
// do it: a minimized window has no visible pixels of its own, and showing it
// first (a panel entry) could open a new instance of the very program being
// closed. It returns how many are confirmed gone and the ones still listed.
func (r *Runner) closeMinimized(ctx context.Context, ws []x11Window) (int, []x11Window) {
	if r.deps.Actuator == nil || len(ws) == 0 {
		return 0, ws
	}
	ids := map[uint32]bool{}
	for _, w := range ws {
		if w.ID == 0 {
			continue
		}
		ids[w.ID] = true
		r.event("act", "", "x11.windows", fmt.Sprintf("close the window %q (id %d) through the window manager", w.Title, w.ID))
		cmd := fmt.Sprintf("wmctrl -i -c 0x%x 2>/dev/null || xdotool windowclose %d", w.ID, w.ID)
		_ = r.deps.Actuator.RunSync(ctx, cmd)
	}
	if len(ids) == 0 {
		return 0, ws
	}
	deadline := scaledDeadline(3 * time.Second)
	for time.Now().Before(deadline) {
		if ctx.Err() != nil {
			break
		}
		sleepCtx(ctx, 100*time.Millisecond)
		obs := r.observe(ctx, false)
		if obs == nil {
			break
		}
		left := 0
		for _, w := range x11WindowsOf(obs) {
			if w.app() && ids[w.ID] {
				left++
			}
		}
		if left == 0 {
			return len(ids), nil
		}
	}
	var left []x11Window
	if obs := r.observe(ctx, false); obs != nil {
		for _, w := range x11WindowsOf(obs) {
			if w.app() && ids[w.ID] {
				left = append(left, w)
			}
		}
	} else {
		left = ws
	}
	return len(ids) - len(left), left
}

// toolAvailable reports whether a command-line tool exists on this computer.
func toolAvailable(name string) bool {
	if name == "" {
		return false
	}
	cmd := exec.Command("sh", "-c", "command -v "+strings.Fields(name)[0]+" >/dev/null 2>&1")
	return cmd.Run() == nil
}

// commandWorks reports whether a command on this computer can really run:
// some packages are only wrappers (Ubuntu's firefox is a snap stub — a shell
// script that exits 1 with "requires the firefox snap to be installed" when
// snapd, and /snap/bin/<name>, is not there; a container has none). A command
// that exists but only prints that is not the program. The check reads the
// file (a stub is a small text script, a real program is ELF): it never runs
// the command, so finding out has no side effect (no window opens).
func commandWorks(name string) bool {
	if name == "" {
		return false
	}
	exe, err := exec.LookPath(strings.Fields(name)[0])
	if err != nil {
		return false
	}
	f, err := os.Open(exe)
	if err != nil {
		return true // exists but unreadable: let the caller try it
	}
	defer f.Close()
	head := make([]byte, 4096)
	n, _ := f.Read(head)
	head = head[:n]
	if len(head) >= 4 && head[0] == 0x7f && head[1] == 'E' && head[2] == 'L' && head[3] == 'F' {
		return true // a real binary
	}
	body := strings.ToLower(string(head))
	if !strings.Contains(body, "snap") {
		return true // a script, but not a snap wrapper
	}
	// A snap wrapper only works when the snap is installed.
	base := filepath.Base(exe)
	if strings.HasSuffix(base, ".wrapper") {
		base = strings.TrimSuffix(base, ".wrapper")
	}
	if _, err := os.Stat("/snap/bin/" + base); err == nil {
		return true
	}
	return false
}

// commandWorksCache remembers commandWorks answers for a few seconds: the
// planner asks about the same commands many times in one pass, and each
// answer starts a process (cached, the check costs nothing).
var commandWorksCache struct {
	mu   sync.Mutex
	at   map[string]time.Time
	good map[string]bool
}

const commandWorksTTL = 30 * time.Second

// commandWorksCached is commandWorks with the short cache.
func commandWorksCached(name string) bool {
	key := strings.Fields(name)[0]
	commandWorksCache.mu.Lock()
	if t, ok := commandWorksCache.at[key]; ok && time.Since(t) < commandWorksTTL {
		good := commandWorksCache.good[key]
		commandWorksCache.mu.Unlock()
		return good
	}
	commandWorksCache.mu.Unlock()
	good := commandWorks(key)
	commandWorksCache.mu.Lock()
	if commandWorksCache.at == nil {
		commandWorksCache.at, commandWorksCache.good = map[string]time.Time{}, map[string]bool{}
	}
	commandWorksCache.at[key] = time.Now()
	commandWorksCache.good[key] = good
	commandWorksCache.mu.Unlock()
	return good
}

// forgetCommandWorks drops the cached answers: an install just changed what
// the computer has.
func forgetCommandWorks() {
	commandWorksCache.mu.Lock()
	commandWorksCache.at, commandWorksCache.good = nil, nil
	commandWorksCache.mu.Unlock()
	findAppCache.mu.Lock()
	findAppCache.at, findAppCache.cmd, findAppCache.ok = nil, nil, nil
	findAppCache.mu.Unlock()
}

// pickTool returns the first of the candidate tools that is installed here
// (the knowledge says which tools can do the thing; the machine says which
// of them it has).
func pickTool(candidates []string) string {
	for _, c := range candidates {
		if toolAvailable(c) {
			return c
		}
	}
	return ""
}

// askOutside asks a language model for the parts the concept space lacks —
// concepts and ways — in a form the engine can read. What comes back is
// knowledge from outside: it is added marked as such (trust: llm), and
// whatever it proposes is verified like any other way; critical actions
// are never taken on its word.
func (r *Runner) askOutside(ctx context.Context, res *Resolution, actOn string) {
	if r.deps.LLM == nil || !r.s.LLMAllowed() {
		return
	}
	client, model, err := r.deps.LLM.Client(r.deps.Provider, r.deps.Model)
	if err != nil || client == nil {
		r.s.RecordLLMFailure(err)
		return
	}
	r.ep.LLMRequests++
	if r.deps.LLMRequests != nil {
		r.deps.LLMRequests(1)
	}
	g := r.s.graph
	var kinds []string
	for _, c := range g.Lineage(res.ConceptID) {
		kinds = append(kinds, c)
	}
	var prims []string
	for p := range primitives {
		prims = append(prims, p)
	}
	prompt := fmt.Sprintf(`You extend a concept graph that a desktop automation engine reasons with.
Goal: %q on %q (a %s). The graph has no way to reach it yet.
Primitives the engine can perform: %s.
Known ways look like: {"goal":"act.open","primitive":"act.click","params":{"target":"desktop.menu-entry"},"p":0.7}.
Reply with JSON only:
{"concepts":[{"id":"desktop.xyz","name":"xyz","aliases":["x"],"isA":"program","description":"what it is"}],
 "ways":[{"goal":"%s","primitive":"act.click|act.key|act.type|act.run|act.drag|act.move|act.scroll|act.double-click|act.right-click","params":{"target":"<optional concept id>","key":"<optional>","cmd":"<optional command>"},"p":0.0,"note":"why"}]}
Only ways made of the primitives; params only those shown; at most 4 ways; p is your estimate of how often it works on Linux.`,
		res.ActionName, res.ConceptName, strings.Join(kinds, "/"), strings.Join(prims, ", "), res.ActionID)
	// What the user asked to keep (goals, preferences, constraints) and how
	// this request read semantically go in the prompt, so outside knowledge
	// is asked for in the light of the user's intent.
	if memCtx := r.s.Memory().SemanticContext(6); memCtx != "" {
		prompt = "What the user wants remembered (goals, preferences, constraints):\n" + memCtx + "\n" + prompt
	}
	if f := r.ep.Semantics; f != nil {
		semCtx := "The request reads as a " + f.Kind
		if f.Roles.Target != "" {
			semCtx += "; target: " + f.Roles.Target
		}
		if f.Intent != nil && f.Intent.ActionName != "" {
			semCtx += "; action: " + f.Intent.ActionName
		}
		if len(f.Goals) > 0 {
			semCtx += "; goal phrase: " + f.Goals[0].Text
		}
		if f.Visual != nil && !f.Visual.Empty() {
			semCtx += "; appearance: " + f.Visual.Summary()
		}
		prompt = semCtx + ".\n" + prompt
	}
	req := &llm.ChatCompletionRequest{Model: model, Messages: []llm.Message{
		{Role: llm.RoleSystem, Content: "You answer with JSON only."},
		{Role: llm.RoleUser, Content: prompt},
	}, JSONMode: true, MaxTokens: 600, ThinkingLevel: r.deps.Thinking}
	llmCtx, cancel := context.WithTimeout(ctx, 12*time.Second)
	defer cancel()
	resp, err := client.CreateChatCompletion(llmCtx, req)
	if err != nil || resp == nil || len(resp.Choices) == 0 {
		r.s.RecordLLMFailure(err)
		r.event("ask", res.ConceptID, "llm", fmt.Sprintf("asking outside failed (continuing locally): %v", err))
		return
	}
	content := resp.Choices[0].Message.Content
	if i, j := strings.Index(content, "{"), strings.LastIndex(content, "}"); i >= 0 && j > i {
		content = content[i : j+1]
	}
	var out struct {
		Concepts []struct {
			ID, Name, IsA, Description string
			Aliases                    []string
		} `json:"concepts"`
		Ways []struct {
			Goal, Primitive, Note string
			Params                map[string]any
			P                     float64
		} `json:"ways"`
	}
	if err := json.Unmarshal([]byte(content), &out); err != nil {
		r.event("ask", res.ConceptID, "llm", "the answer was not readable as JSON")
		return
	}
	added := 0
	for _, c := range out.Concepts {
		if c.ID == "" || c.Name == "" {
			continue
		}
		if !strings.HasPrefix(c.ID, "desktop.") && !strings.HasPrefix(c.ID, "program.") && !strings.HasPrefix(c.ID, "app.") {
			c.ID = "desktop." + c.ID
		}
		nc := &Concept{ID: c.ID, Name: c.Name, Description: c.Description, Kind: KindDesktop, Aliases: append([]string{strings.ToLower(c.Name)}, c.Aliases...), Taskable: true}
		r.s.AddConcept(nc, RevisionMeta{Cause: "llm", Source: "llm", Confidence: 0.6, Reason: "concept suggested by the LLM for " + res.ActionName})
		if c.IsA != "" {
			if _, ok := g.Get(c.IsA); ok {
				if _, _, err := r.s.AddEdge(c.ID, c.IsA, RelIsA, 0.6, map[string]any{"trust": "llm"}, RevisionMeta{Cause: "llm", Source: "llm", Confidence: 0.6, Reason: "kind suggested by the LLM"}); err != nil {
					g.AddEdge(c.ID, c.IsA, RelIsA, 0.6, map[string]any{"trust": "llm"})
				}
			}
		}
		added++
	}
	for _, w := range out.Ways {
		if !primitives[w.Primitive] || w.Goal == "" {
			continue
		}
		if a, ok := g.Get(w.Primitive); ok && criticalRank(fmt.Sprint(a.Attributes["criticality"])) >= 3 {
			r.event("ask", res.ConceptID, "llm", fmt.Sprintf("refused a suggested %s: it is critical and comes from outside", a.Name))
			continue
		}
		if w.Primitive == "act.run" && !r.s.graph.IsA(res.ActOn, "program") && res.ActionID != "act.set" {
			continue // commands only where the graph already knows they belong
		}
		meta := map[string]any{"trust": "llm", "note": w.Note}
		for k, v := range w.Params {
			if k == "target" || k == "scope" || k == "requires" || k == "key" {
				meta[k] = v
			}
		}
		if cmd, ok := w.Params["cmd"].(string); ok && w.Primitive == "act.run" {
			meta["cmd"] = cmd
			meta["command"] = true
		}
		if s, ok := meta["scope"].(string); !ok || s == "" {
			meta["scope"] = "program"
		}
		if _, _, err := r.s.AddEdge(w.Goal, w.Primitive, RelMeans, clamp(w.P, 0.05, 0.6), meta, RevisionMeta{Cause: "llm", Source: "llm", Confidence: 0.6, Reason: w.Note}); err != nil {
			g.AddEdge(w.Goal, w.Primitive, RelMeans, clamp(w.P, 0.05, 0.6), meta)
		}
		added++
	}
	r.event("ask", res.ConceptID, "llm", fmt.Sprintf("asked outside about %s: %d concept(s) and way(s) added, to be verified", res.ActionName, added))
}

// expandPath resolves ~ and standard prefixes to an absolute path.
func expandPath(p string) string {
	p = strings.TrimSpace(p)
	if p == "" {
		if h, err := os.UserHomeDir(); err == nil && h != "" {
			return h
		}
		return "/"
	}
	if p == "~" || strings.HasPrefix(p, "~/") {
		if h, err := os.UserHomeDir(); err == nil && h != "" {
			if p == "~" {
				return h
			}
			return filepath.Join(h, p[2:])
		}
	}
	return p
}

// findAppCache keeps findInstalledApp answers for a few seconds: the
// planner asks about the same programs many times in one pass, and every
// answer reads the desktop entry directories
var findAppCache struct {
	mu  sync.Mutex
	at  map[string]time.Time
	cmd map[string]string
	ok  map[string]bool
}

// findInstalledApp probes the local machine (PATH + standard XDG .desktop
// entries) for a program by name. Returns the executable command and true if
// installed; otherwise ("", false). Zero LLM calls.
func findInstalledApp(name string) (string, bool) {
	key := strings.ToLower(strings.TrimSpace(name))
	if key == "" {
		return "", false
	}
	findAppCache.mu.Lock()
	if at, has := findAppCache.at[key]; has && time.Since(at) < 20*time.Second {
		c, o := findAppCache.cmd[key], findAppCache.ok[key]
		findAppCache.mu.Unlock()
		return c, o
	}
	findAppCache.mu.Unlock()
	cmd, ok := findInstalledAppUncached(name)
	findAppCache.mu.Lock()
	if findAppCache.at == nil {
		findAppCache.at, findAppCache.cmd, findAppCache.ok = map[string]time.Time{}, map[string]string{}, map[string]bool{}
	}
	findAppCache.at[key], findAppCache.cmd[key], findAppCache.ok[key] = time.Now(), cmd, ok
	findAppCache.mu.Unlock()
	return cmd, ok
}

// xdgAppDirs are the desktop-entry directories findInstalledApp scans (a
// test points them at a directory of its own: the machine the tests run on
// has a browser installed).
var xdgAppDirs = []string{"/usr/share/applications", "/usr/local/share/applications"}

func findInstalledAppUncached(name string) (string, bool) {
	raw := strings.TrimSpace(name)
	if raw == "" {
		return "", false
	}
	low := strings.ToLower(raw)
	candidates := []string{raw, low, strings.ReplaceAll(low, " ", "-"), strings.ReplaceAll(low, " ", "")}
	for _, c := range uniqStrings(candidates) {
		if c == "" || strings.ContainsAny(c, "/ \t\n;&|$`") {
			continue
		}
		if _, err := exec.LookPath(c); err == nil {
			return c, true
		}
	}
	// Scan XDG desktop entry directories.
	dirs := append([]string{}, xdgAppDirs...)
	if h, err := os.UserHomeDir(); err == nil && h != "" {
		dirs = append(dirs, filepath.Join(h, ".local/share/applications"))
	}
	for _, dir := range dirs {
		entries, err := os.ReadDir(dir)
		if err != nil {
			continue
		}
		for _, e := range entries {
			if e.IsDir() || !strings.HasSuffix(e.Name(), ".desktop") {
				continue
			}
			base := strings.ToLower(strings.TrimSuffix(e.Name(), ".desktop"))
			data, err := os.ReadFile(filepath.Join(dir, e.Name()))
			if err != nil {
				continue
			}
			var entryName, execLine string
			inMain := false
			for _, line := range strings.Split(string(data), "\n") {
				line = strings.TrimSpace(line)
				if strings.HasPrefix(line, "[") {
					inMain = line == "[Desktop Entry]"
					continue
				}
				if !inMain {
					continue
				}
				if strings.HasPrefix(line, "Name=") && entryName == "" {
					entryName = strings.TrimSpace(strings.TrimPrefix(line, "Name="))
				} else if strings.HasPrefix(line, "Exec=") && execLine == "" {
					execLine = strings.TrimSpace(strings.TrimPrefix(line, "Exec="))
				}
			}
			if execLine == "" {
				continue
			}
			if base == low || strings.ToLower(entryName) == low || strings.HasSuffix(base, "."+low) {
				// Strip %u/%f/%F field codes and verify binary exists.
				fields := strings.Fields(execLine)
				var clean []string
				for _, f := range fields {
					if strings.HasPrefix(f, "%") {
						continue
					}
					clean = append(clean, f)
				}
				if len(clean) == 0 {
					continue
				}
				bin := strings.Trim(clean[0], `"'`)
				if _, err := exec.LookPath(bin); err == nil {
					return strings.Join(clean, " "), true
				}
			}
		}
	}
	return "", false
}

// handleUnknownProgram handles requests to launch/open a program that is not
// a known concept in the graph: probes locally whether it is installed,
// launches it if found, or fails immediately with a clear explanation if not.
func (r *Runner) handleUnknownProgram(ctx context.Context, res *Resolution) error {
	name, _ := res.Params["name"].(string)
	name = strings.TrimSpace(name)
	if name == "" {
		return nil
	}
	factKey := "installed:" + strings.ToLower(name)
	var cmd string
	var installed bool
	if f, ok := r.s.Memory().GetFact(factKey); ok {
		if s, ok := f.Value.(string); ok && s != "" {
			cmd, installed = s, true
		} else if b, ok := f.Value.(bool); ok && !b {
			installed = false
		}
	} else {
		cmd, installed = findInstalledApp(name)
		if installed {
			r.s.Memory().SetFact(factKey, "program", cmd, 1.0, "probe", 2*time.Minute)
		} else {
			r.s.Memory().SetFact(factKey, "program", false, 1.0, "probe", 2*time.Minute)
		}
	}
	if !installed {
		msg := fmt.Sprintf("%q is not installed on this computer (checked PATH and desktop applications)", name)
		r.event("judge", "program", "env.installed", msg)
		return r.fail(ctx, msg)
	}
	r.event("plan", "program", "env.installed", fmt.Sprintf("found %q installed (%s): launching", name, cmd))
	if r.deps.Actuator == nil {
		return r.fail(ctx, fmt.Sprintf("found %q (%s) but no actuator is available", name, cmd))
	}
	r.before = r.windowsBefore()
	r.s.Memory().RecordAction("program", name, "launch "+cmd)
	if err := r.deps.Actuator.Run(ctx, cmd); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not launch %q (%s): %v", name, cmd, err))
	}
	// Confirm a new window appears (best-effort short wait).
	exp := &ExpectationState{ConceptID: CWindow, ConceptName: name + " window", MinMs: 250, MaxMs: 4000}
	r.ep.Expectations = []*ExpectationState{exp}
	if r.verify(ctx, res, []*ExpectationState{exp}, &Instance{ConceptID: "program", ConceptName: name}, time.Now()) {
		r.s.Memory().SetFact("last.opened", "program", name, 0.95, "action", 0)
		return r.finish("completed", fmt.Sprintf("launched %s (%s)", name, cmd))
	}
	return r.fail(ctx, fmt.Sprintf("started %s (%s), but no window appeared within 4s", name, cmd))
}

// commandDelegates reports whether a way only hands the job to the desktop's
// default ("exo-open --launch WebBrowser", "xdg-open …"): the launcher being
// on the computer says nothing about the program itself being installed.
func (r *Runner) commandDelegates(conceptID, cmd string) bool {
	cmd = strings.TrimSpace(cmd)
	if cmd == "" {
		return false
	}
	bin := commandBinary(cmd)
	for _, e := range r.s.graph.Out(conceptID, RelDoneBy) {
		if !e.MetaBool("delegate") {
			continue
		}
		dc := strings.TrimSpace(e.MetaString("cmd"))
		if dc == cmd || (bin != "" && bin == commandBinary(dc)) {
			return true
		}
	}
	return false
}

// anyCommandInstalled reports whether at least one candidate command for a
// known program concept exists on this computer (or matches a .desktop entry).
func (r *Runner) anyCommandInstalled(conceptID string) bool {
	cmds := r.commandsFor(&Resolution{ConceptID: conceptID, ActOn: conceptID, ActionID: "act.open"}, Plan{Command: true})
	for _, c := range cmds {
		if r.commandDelegates(conceptID, c) {
			continue
		}
		fields := strings.Fields(c)
		if len(fields) > 0 && !strings.HasPrefix(fields[0], "{") && commandWorksCached(fields[0]) {
			return true
		}
	}
	if c, ok := r.s.graph.Get(conceptID); ok {
		// A desktop entry named after the concept may only run the desktop's
		// generic launcher (xfce4-web-browser.desktop → "exo-open --launch
		// WebBrowser"): that is not a browser installed.
		real := func(cmd string) bool {
			return cmd != "" && !r.commandDelegates(conceptID, cmd) && commandWorksCached(commandBinary(cmd))
		}
		if cmd, found := findInstalledApp(c.Name); found && real(cmd) {
			return true
		}
		for _, a := range c.Aliases {
			if cmd, found := findInstalledApp(a); found && real(cmd) {
				return true
			}
		}
	}
	return false
}

// findInFilesystem performs a fast, bounded local filesystem search without
// invoking an LLM or hanging on virtual filesystems.
func (r *Runner) findInFilesystem(ctx context.Context, res *Resolution) error {
	query, _ := res.Params["query"].(string)
	query = strings.TrimSpace(query)
	if query == "" {
		return r.fail(ctx, "no file or pattern name was given to search for")
	}
	rawPath, _ := res.Params["path"].(string)
	root := expandPath(rawPath)
	r.event("plan", res.ConceptID, "env.fs-find", fmt.Sprintf("searching for %q under %s", query, root))
	r.subtask(2, fmt.Sprintf("Search %s for %q", root, query), true, nil)

	searchCtx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	t0 := time.Now()
	lowQuery := strings.ToLower(query)
	isGlob := strings.ContainsAny(query, "*?[")
	skipDirs := map[string]bool{
		"/proc": true, "/sys": true, "/dev": true, "/run": true, "/snap": true,
	}
	skipNames := map[string]bool{
		".git": true, "node_modules": true, ".cache": true, "__pycache__": true,
	}
	rootDepth := strings.Count(filepath.Clean(root), string(os.PathSeparator))
	maxDepth := 8
	if root == "/" {
		maxDepth = 6
	}
	const maxMatches = 20
	var matches []string

	_ = filepath.WalkDir(root, func(p string, d fs.DirEntry, err error) error {
		if searchCtx.Err() != nil {
			return fs.SkipAll
		}
		if err != nil {
			if d != nil && d.IsDir() {
				return fs.SkipDir
			}
			return nil
		}
		if d.IsDir() {
			if p != root && (skipDirs[p] || skipNames[d.Name()]) {
				return fs.SkipDir
			}
			depth := strings.Count(filepath.Clean(p), string(os.PathSeparator)) - rootDepth
			if depth > maxDepth {
				return fs.SkipDir
			}
		}
		if p == root {
			return nil
		}
		name := d.Name()
		matched := false
		if isGlob {
			if ok, _ := filepath.Match(lowQuery, strings.ToLower(name)); ok {
				matched = true
			}
		} else if strings.Contains(strings.ToLower(name), lowQuery) {
			matched = true
		}
		if matched {
			matches = append(matches, p)
			if len(matches) >= maxMatches {
				return fs.SkipAll
			}
		}
		return nil
	})

	durMs := time.Since(t0).Milliseconds()
	r.s.Memory().SetFact("last.found.query", res.ConceptID, query, 1.0, "probe", 5*time.Minute)
	r.s.Memory().SetFact("last.found", res.ConceptID, matches, 1.0, "probe", 5*time.Minute)
	if len(matches) == 0 {
		msg := fmt.Sprintf("no files matching %q found in %s (%dms)", query, root, durMs)
		r.event("met", res.ConceptID, "env.fs-find", msg, 0, 5000, durMs)
		r.s.Memory().RecordEvent("goal-met", res.ConceptID, res.ConceptName, msg, durMs)
		return r.finish("completed", msg)
	}
	shown := matches
	more := ""
	if len(shown) > 5 {
		more = fmt.Sprintf(" (+%d more)", len(shown)-5)
		shown = shown[:5]
	}
	msg := fmt.Sprintf("found %d match(es) for %q in %s (%dms): %s%s", len(matches), query, root, durMs, strings.Join(shown, ", "), more)
	r.event("met", res.ConceptID, "env.fs-find", msg, 0, 5000, durMs)
	r.s.Memory().RecordEvent("goal-met", res.ConceptID, res.ConceptName, msg, durMs)
	return r.finish("completed", msg)
}

// showTime handles requests to show the current time or open the panel clock:
// clicks the recognized panel clock applet if present on screen (opening the
// desktop's clock/calendar popup) and always reports the current local time.
// switchToWindow brings the window of the program a request names ("switch
// to the terminal window") to the front: the window manager is asked to
// activate it (wmctrl/xdotool), and the window manager's own list is read to
// confirm the window is the active one.
func (r *Runner) switchToWindow(ctx context.Context, res *Resolution, actOn string) error {
	obs := r.observe(ctx, true)
	if obs == nil {
		return r.cancel(ctx)
	}
	var cands []x11Window
	for _, w := range r.x11ProgramWindows(obs, actOn) {
		if w.Width > 60 && w.Height > 40 {
			cands = append(cands, w)
		}
	}
	if len(cands) == 0 && (actOn == CWindow || actOn == "desktop" || actOn == "display" || actOn == "") {
		for _, w := range x11WindowsOf(obs) {
			if w.app() && w.Width > 60 && w.Height > 40 {
				cands = append(cands, w)
			}
		}
	}
	if len(cands) == 0 {
		return r.fail(ctx, fmt.Sprintf("no window of the %s is on screen to switch to", res.ConceptName))
	}
	// The frontmost window of the program (highest stacking rank).
	sort.SliceStable(cands, func(i, j int) bool { return tagRank(cands[i].StackRank) > tagRank(cands[j].StackRank) })
	w := cands[0]
	r.event("act", actOn, "", fmt.Sprintf("switch to the %s window (%q): the window manager activates it", res.ConceptName, w.Title))
	r.subtask(3, fmt.Sprintf("Switch to the %s window", res.ConceptName), true, nil)
	if r.deps.Actuator == nil {
		return r.fail(ctx, "no way to switch windows here")
	}
	_ = r.deps.Actuator.RunSync(ctx, fmt.Sprintf("wmctrl -i -a 0x%x 2>/dev/null || xdotool windowactivate %d 2>/dev/null", w.ID, w.ID))
	deadline := scaledDeadline(4 * time.Second)
	active := false
	for time.Now().Before(deadline) && ctx.Err() == nil {
		sleepCtx(ctx, 200*time.Millisecond)
		o := r.observe(ctx, false)
		if o == nil {
			continue
		}
		for _, cw := range x11WindowsOf(o) {
			if cw.ID == w.ID && cw.Active {
				active = true
				break
			}
		}
		if !active {
			for _, cw := range r.x11ProgramWindows(o, actOn) {
				if cw.Active {
					active = true
					break
				}
			}
		}
		if active {
			break
		}
	}
	if !active {
		return r.fail(ctx, fmt.Sprintf("the %s window could not be made the active window", res.ConceptName))
	}
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("switched to the %s window (%s)", res.ConceptName, w.Title))
}

// switchWorkspace goes to another virtual desktop: "another"/"next" is the
// one after the current (round the end), "previous" the one before, a
// number names it (1-based). The window manager is told which desktop to
// show (EWMH's _NET_CURRENT_DESKTOP through wmctrl or xdotool); the
// desktop's own shortcut is the fallback. Verified by the window manager's
// current desktop being another one.
func (r *Runner) switchWorkspace(ctx context.Context, res *Resolution) error {
	obs := r.observe(ctx, true)
	if obs == nil {
		return r.cancel(ctx)
	}
	cur, n := x11Desktops(obs)
	cells, currentCell := PagerCells(obs)
	if cur < 0 && len(cells) > 0 {
		cur, n = currentCell, len(cells) // no word from the window manager: the switcher's own cells
	}
	text := strings.ToLower(r.deps.Request)
	prev := strings.Contains(text, "prev") || strings.Contains(text, "back")
	target := cur + 1
	if prev {
		target = cur - 1
	}
	if m := reOrdinal.FindStringSubmatch(text); m != nil {
		if v, err := strconv.Atoi(m[1]); err == nil && v >= 1 {
			target = v - 1
		}
	}
	// "the first workspace", "the third one": ordinal words are numbers.
	for i, w := range []string{"first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth"} {
		if strings.Contains(text, w) {
			target = i
			break
		}
	}
	if strings.Contains(text, "last workspace") || strings.Contains(text, "final workspace") {
		if n > 0 {
			target = n - 1
		}
	}
	if cur >= 0 && n > 0 && n == 1 && r.raw != nil {
		// Only one workspace exists: "another" one is added (the window
		// manager's desktop count is the number of them), then gone to.
		r.event("plan", "workspace", "", "only one workspace exists: add a second one, then go to it")
		if err := r.raw.RunSync(ctx, "xdotool set_num_desktops 2"); err != nil {
			r.event("judge", "workspace", "", "the window manager would not add a workspace: "+err.Error())
		} else {
			sleepCtx(ctx, 400*time.Millisecond)
			if o := r.observe(ctx, true); o != nil {
				if _, k := x11Desktops(o); k > 1 {
					n = k
				}
			}
		}
	}
	if cur >= 0 && n > 0 {
		target = ((target % n) + n) % n
		// "move the calculator to workspace 2", "open calc and move it to
		// another workspace": the window is moved to that workspace (through
		// the window manager, verified by the workspace the window manager
		// reports the window on) and that workspace is shown.
		movedNote := ""
		if moveProg := r.workspaceMoveProgram(res, text); moveProg != "" {
			note, ok := r.moveWindowToWorkspace(ctx, moveProg, target, n)
			if !ok {
				return r.fail(ctx, fmt.Sprintf("did not succeed: no window of the %s could be moved to workspace %d of %d", res.ConceptName, target+1, n))
			}
			movedNote = note
		}
		if target == cur {
			if movedNote != "" {
				return r.finish(executionengine.StatusCompleted, movedNote+" (already on workspace "+strconv.Itoa(target+1)+")")
			}
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("workspace %d of %d is already the current one", cur+1, n))
		}
		// The switcher on the panel is the way a person goes about it: the
		// cell of the workspace is clicked. The window manager is told directly
		// when there is no switcher or the click did not take.
		if target < len(cells) && r.deps.Actuator != nil {
			cell := cells[target]
			cx, cy := cell.Center()
			r.event("act", "workspace", "pixel.pager", fmt.Sprintf("go from workspace %d to workspace %d of %d: click cell %d of the workspace switcher at (%d,%d)", cur+1, target+1, n, target+1, cx, cy))
			_ = r.deps.Actuator.Click(ctx, cx, cy)
			if r.workspaceNow(ctx, target, len(cells)) {
				msg := fmt.Sprintf("switched to workspace %d of %d (clicked it in the workspace switcher)", target+1, n)
				if movedNote != "" {
					msg = movedNote + "; " + msg
				}
				return r.finish(executionengine.StatusCompleted, msg)
			}
			r.event("judge", "workspace", "pixel.pager", "the click on the switcher did not change the workspace: telling the window manager instead")
		}
		r.event("act", "workspace", "x11.windows", fmt.Sprintf("go from workspace %d to workspace %d of %d: tell the window manager", cur+1, target+1, n))
		if act := r.raw; act != nil {
			// wmctrl switches with -s (its -n is not an option in 1.07); xdotool
			// sends the same _NET_CURRENT_DESKTOP message.
			if err := act.RunSync(ctx, fmt.Sprintf("wmctrl -s %d 2>/dev/null || xdotool set_desktop %d", target, target)); err != nil {
				r.event("judge", "workspace", "", "the window manager could not be told: "+err.Error())
			}
		}
		if r.workspaceNow(ctx, target, n) {
			msg := fmt.Sprintf("switched to workspace %d of %d", target+1, n)
			if movedNote != "" {
				msg = movedNote + "; " + msg
			}
			return r.finish(executionengine.StatusCompleted, msg)
		}
		return r.fail(ctx, fmt.Sprintf("did not succeed: the current workspace is still %d of %d", cur+1, n))
	}
	// No word from the window manager about the desktops: the desktop's own
	// shortcut for the next (or previous) workspace, then a look at the screen.
	key := "right"
	if prev {
		key = "left"
	}
	r.event("act", "workspace", "", "no desktop count from the window manager: the desktop's shortcut ctrl+alt+"+key)
	ref := r.actRef
	if r.deps.Actuator != nil {
		if img, err := r.deps.Capture(ctx); err == nil {
			ref = NewObservation(0, img, nil)
		}
		_ = r.deps.Actuator.TapKey(ctx, key, []string{"ctrl", "alt"})
	}
	deadline := scaledDeadline(3 * time.Second)
	for time.Now().Before(deadline) {
		if o := r.observe(ctx, false); o != nil {
			if ref != nil && sentinelDiff(o, ref) >= 12 {
				r.event("met", "workspace", "", fmt.Sprintf("the screen changed to another workspace (%d samples)", sentinelDiff(o, ref)), 100, 3000, 0)
				return r.finish(executionengine.StatusCompleted, "switched workspace (ctrl+alt+"+key+")")
			}
		}
		sleepCtx(ctx, 150*time.Millisecond)
	}
	return r.fail(ctx, "did not succeed: the screen did not change to another workspace")
}

// workspaceMoveProgram returns the program whose window the request moves to
// another workspace ("move the calculator to workspace 2", "open calc and
// move it to another workspace", "move the terminal window to the next
// workspace" → its program id, "active" for "move the window" with no
// program named, "" when the request only switches workspaces.
func (r *Runner) workspaceMoveProgram(res *Resolution, text string) string {
	moving := false
	for _, w := range []string{"move", "send", "put", "take", "bring", "shift"} {
		if strings.Contains(" "+text+" ", " "+w+" ") {
			moving = true
			break
		}
	}
	if !moving {
		return ""
	}
	same := func(id string) bool {
		switch id {
		case "", "workspace", "desktop", "display", CWindow, "window", "background":
			return true
		}
		return false
	}
	if res != nil && !same(res.ActOn) {
		return res.ActOn
	}
	if res != nil && !same(res.ConceptID) {
		return res.ConceptID
	}
	if id, _ := windowConceptInText(r.s.graph, text); id != "" {
		return id
	}
	if strings.Contains(text, "window") || strings.Contains(text, " it ") {
		return "active"
	}
	return ""
}

// moveWindowToWorkspace moves every window of the program (or the active
// window) to the given virtual desktop (0-based) through the window manager
// (_NET_WM_DESKTOP: wmctrl -r -t / xdotool set_desktop_for_window) and
// verifies the window manager now lists each of them on that desktop. The
// scope is the same as closing a program's windows: all of them move
// together, never only the first one.
func (r *Runner) moveWindowToWorkspace(ctx context.Context, prog string, target, n int) (string, bool) {
	obs := r.observe(ctx, false)
	if obs == nil || r.deps.Actuator == nil {
		return "", false
	}
	type moveTarget struct {
		id    uint32
		title string
	}
	var wins []moveTarget
	seen := map[uint32]bool{}
	add := func(id uint32, title string) {
		if id == 0 || seen[id] {
			return
		}
		seen[id] = true
		wins = append(wins, moveTarget{id: id, title: title})
	}
	all := x11WindowsOf(obs)
	if prog == "active" || prog == "" {
		var pick *x11Window
		for _, w := range all {
			if w.Active && w.app() && !w.Minimized {
				ww := w
				pick = &ww
				break
			}
		}
		if pick == nil {
			for _, w := range all {
				if w.app() && !w.Minimized && w.Width > 80 && w.Height > 60 {
					ww := w
					pick = &ww
					break
				}
			}
		}
		if pick != nil {
			add(pick.ID, pick.Title)
		}
	} else {
		// All windows of the program (the window manager lists them,
		// minimized ones included) — the same scope rule as closing a whole
		// program ("close all terminal windows").
		for _, w := range r.x11ProgramWindows(obs, prog) {
			if w.Width <= 0 || w.Height <= 0 {
				continue
			}
			add(w.ID, w.Title)
		}
		// A window on another workspace is unmapped and absent from the
		// on-screen snapshot: the window manager's client list still knows
		// it ("move it back to workspace 1" while the file manager is on
		// workspace 2).
		for _, c := range x11WindowDesktopsFn(*config.Display) {
			if c.Desktop == -1 {
				continue // on every workspace (sticky): not this program's window
			}
			cw := x11Window{ID: c.ID, Class: c.Class, Instance: c.Instance, Title: c.Title, Desktop: c.Desktop, Width: 1, Height: 1}
			if !r.windowNamesProgram(cw, prog) {
				continue
			}
			add(c.ID, c.Title)
		}
	}
	if len(wins) == 0 {
		r.event("judge", "workspace", "x11.windows", fmt.Sprintf("no window of %s on the desktop to move to workspace %d", prog, target+1))
		return "", false
	}
	run := r.deps.Actuator.RunSync
	if r.raw != nil {
		run = r.raw.RunSync
	}
	for _, w := range wins {
		r.event("act", "workspace", "x11.windows", fmt.Sprintf("move the window %q (id %d) to workspace %d of %d through the window manager", w.title, w.id, target+1, n))
		cmd := fmt.Sprintf("wmctrl -i -r 0x%x -t %d 2>/dev/null || xdotool set_desktop_for_window %d %d", w.id, target, w.id, target)
		if err := run(ctx, cmd); err != nil {
			r.event("judge", "workspace", "", "the window manager could not move the window: "+err.Error())
		}
	}
	// Verify: every window of the program is on the target workspace as the
	// window manager reports it (_NET_WM_DESKTOP; a window moved away is
	// unmapped and leaves the screen snapshot).
	onTarget := func() []moveTarget {
		var left []moveTarget
		o := r.observe(ctx, false)
		for _, w := range wins {
			if o != nil {
				if cur := x11WindowInObs(o, w.id); cur != nil && cur.Desktop == target {
					continue
				}
			}
			if d, ok := x11DesktopOfWindow(*config.Display, w.id); ok && d == target {
				continue
			}
			left = append(left, w)
		}
		return left
	}
	deadline := scaledDeadline(3 * time.Second)
	for time.Now().Before(deadline) {
		if ctx.Err() != nil {
			return "", false
		}
		sleepCtx(ctx, 150*time.Millisecond)
		if left := onTarget(); len(left) == 0 {
			break
		}
	}
	if left := onTarget(); len(left) > 0 {
		r.event("judge", "workspace", "x11.windows", fmt.Sprintf("%d of %d window(s) did not reach workspace %d of %d", len(left), len(wins), target+1, n))
		return "", false
	}
	if len(wins) == 1 {
		r.event("met", "workspace", "x11.windows", fmt.Sprintf("the window manager put the window %q on workspace %d of %d (its _NET_WM_DESKTOP changed)", wins[0].title, target+1, n), 100, 2500, 0)
		return fmt.Sprintf("moved the window %q to workspace %d of %d", wins[0].title, target+1, n), true
	}
	var titles []string
	for _, w := range wins {
		titles = append(titles, w.title)
	}
	r.event("met", "workspace", "x11.windows", fmt.Sprintf("the window manager put all %d window(s) on workspace %d of %d (their _NET_WM_DESKTOP changed)", len(wins), target+1, n), 100, 2500, 0)
	return fmt.Sprintf("moved the %d windows (%s) to workspace %d of %d", len(wins), strings.Join(titles, ", "), target+1, n), true
}

// workspaceNow waits for the workspace to be the given one: the window
// manager's current desktop, else the switcher's shaded cell.
func (r *Runner) workspaceNow(ctx context.Context, target, n int) bool {
	deadline := scaledDeadline(3 * time.Second)
	for time.Now().Before(deadline) {
		if o := r.observe(ctx, false); o != nil {
			if now, _ := x11Desktops(o); now >= 0 {
				if now == target {
					r.event("met", "workspace", "x11.windows", fmt.Sprintf("the window manager's current desktop is %d now", target+1), 100, 2000, 0)
					return true
				}
			} else if _, cur := PagerCells(o); cur == target {
				r.event("met", "workspace", "pixel.pager", fmt.Sprintf("the switcher shades cell %d as the current workspace now", target+1), 100, 2000, 0)
				return true
			}
		}
		sleepCtx(ctx, 150*time.Millisecond)
	}
	return false
}

// panelClockOnPanel finds the panel clock and confirms it is on a real panel:
// the clock whose text was read as a time (pixel.panel-clock), or a clock
// instance lying on a full-width panel along a screen edge. A clock-like
// proposal inside a window's title bar (pixel.synth from a window strip) is
// not the panel clock.
func (r *Runner) panelClockOnPanel(ctx context.Context, obs *Observation) *Instance {
	if obs == nil {
		return nil
	}
	// The clock's own prober (the panel item whose text reads a time) is run
	// here: on a frame that did not change the concepts are kept and their
	// probers are not run again, and the clock's text may have been
	// unreadable on the frame that did (a misread at that minute) — a
	// stale pixel.synth proposal of the workspace switcher would be clicked
	// instead of the clock.
	_ = r.s.ensureEvidence(ctx, obs, "de.panel-clock", 0)
	var panels []Rect
	for _, pn := range obs.Evidence("desktop.panel") {
		pr := pn.Rect.Clamp(obs.W, obs.H)
		if pr.W() < max(200, obs.W/2) || pr.H() < 14 || pr.H() > obs.H/6 || stripInWindow(obs, pr) {
			continue
		}
		if pr.Y0 > 4 && pr.Y1 < obs.H-4 && pr.X0 > 4 && pr.X1 < obs.W-4 {
			continue
		}
		panels = append(panels, pr)
	}
	onPanel := func(inst *Instance) bool {
		if inst == nil {
			return false
		}
		cx, cy := inst.Rect.Center()
		for _, p := range panels {
			if p.Pad(6).ContainsPoint(cx, cy) {
				return true
			}
		}
		return false
	}
	var best *Instance
	for _, inst := range r.s.NewEvaluator(obs).Evaluate(ctx, "de.panel-clock", 12) {
		if !inst.Identified || inst.Anchor == nil {
			continue
		}
		if inst.Anchor.ProberID == "pixel.panel-clock" && (len(panels) == 0 || onPanel(inst)) {
			return inst
		}
		if onPanel(inst) && (best == nil || inst.Posterior > best.Posterior) {
			best = inst
		}
	}
	return best
}

func (r *Runner) showTime(ctx context.Context, res *Resolution) error {
	now := time.Now()
	formatted := now.Format("15:04:05 MST (Mon, 02 Jan 2006)")
	r.s.Memory().SetFact("current.time", "de.panel-clock", formatted, 1.0, "probe", 15*time.Second)
	report := func() error {
		r.event("met", "de.panel-clock", "env.clock", "current time: "+formatted)
		r.s.Memory().RecordEvent("goal-met", "de.panel-clock", "clock", "time: "+formatted, 0)
		return r.finish("completed", fmt.Sprintf("current time: %s", formatted))
	}
	// "show time" / "what time is it": the time is the answer — nothing is
	// clicked. "open clock" (and "show time on the panel") opens the panel
	// clock's popup; "open clock" must actually open it or fail honestly.
	openPopup := res.ActionID != "act.ask" && (res.ConceptID == "de.panel-clock" || (res.ConceptID == "fn.show-time" && containsAnyToken(res.Tokens, "panel", "clock")))
	if !openPopup {
		return report()
	}
	strict := res.ConceptID == "de.panel-clock"
	r.setPhase(PhaseObserve)
	obs := r.observe(ctx, true)
	if obs == nil {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		if strict {
			return r.fail(ctx, "open clock did not succeed: the screen could not be captured")
		}
		return report()
	}
	clk := r.panelClockOnPanel(ctx, obs)
	if clk == nil || r.deps.Actuator == nil {
		if strict {
			return r.fail(ctx, "open clock did not succeed: the panel clock could not be confirmed on the panel (no panel item reads a clock time)")
		}
		r.event("judge", "de.panel-clock", "", "the panel clock could not be confirmed; the time is reported without clicking")
		return report()
	}
	// A popup already open next to the clock (from an earlier click) is the
	// clock popup itself: clicking the clock again would close it.
	for _, w := range x11WindowsOf(obs) {
		if !clockPopupWindow(w) || w.app() {
			continue
		}
		wr := w.rect()
		if wr.X1 >= clk.Rect.X0-480 && wr.X0 <= clk.Rect.X1+480 && wr.Y1 >= clk.Rect.Y0-520 && wr.Y0 <= clk.Rect.Y1+520 {
			r.event("met", "desktop.popup", "x11.windows", fmt.Sprintf("the clock's popup %q is already open near the clock at %v", w.Title, wr))
			r.s.Memory().RecordEvent("goal-met", "de.panel-clock", "clock", "time: "+formatted+"; popup already open "+w.Title, 0)
			return r.finish("completed", fmt.Sprintf("current time: %s (the panel clock popup is already open at %d,%d)", formatted, wr.X0, wr.Y0))
		}
	}
	menusBefore := menuRectsOf(obs)
	winsBefore := map[uint32]bool{}
	for _, w := range x11WindowsOf(obs) {
		winsBefore[w.ID] = true
	}
	screen := obsRectSize(r)
	cx, cy := clk.Rect.Center()
	r.setPhase(PhaseAct)
	_ = r.deps.Actuator.MoveTo(ctx, cx, cy)
	sleepCtx(ctx, 100*time.Millisecond)
	if err := r.deps.Actuator.Click(ctx, cx, cy); err != nil {
		if strict {
			return r.fail(ctx, fmt.Sprintf("open clock did not succeed: the panel clock at (%d,%d) could not be clicked: %v", cx, cy, err))
		}
		r.event("judge", "de.panel-clock", "", fmt.Sprintf("the panel clock at (%d,%d) could not be clicked: %v", cx, cy, err))
		return report()
	}
	r.event("act", "de.panel-clock", "pixel.panel-clock", fmt.Sprintf("clicked panel clock at (%d,%d)", cx, cy))
	r.s.Memory().RecordAction("de.panel-clock", "clock", fmt.Sprintf("click panel clock at (%d,%d)", cx, cy))
	r.ep.Attempts = append(r.ep.Attempts, Attempt{Index: 1, Rect: clk.Rect, ActionID: "act.click", At: time.Now(), PlanEdge: "human:panel-clock", Goal: "act.open", ConceptID: "de.panel-clock"})

	exp := &ExpectationState{ConceptID: "desktop.popup", ConceptName: "clock popup", Relation: "clock-popup", MinMs: 150, MaxMs: 2500, Status: "waiting"}
	r.ep.Expectations = []*ExpectationState{exp}
	r.event("expect", "desktop.popup", "", "the clock's popup/calendar opens near the clock in 0.2–2.5s", exp.MinMs, exp.MaxMs, 0)
	r.setPhase(PhaseVerify)
	r.subtask(4, "Verify the clock popup opened (not a menu)", true, nil)
	actStart := time.Now()
	deadline := actStart.Add(2500 * time.Millisecond)
	// The area around the clock where its popup opens: above a bottom panel,
	// below a top one.
	area := Rect{X0: max(0, clk.Rect.X0-360), X1: min(screen.X1, clk.Rect.X1+360)}
	if cy < screen.H()/2 {
		area.Y0, area.Y1 = clk.Rect.Y0-4, min(screen.Y1, clk.Rect.Y1+520)
	} else {
		area.Y0, area.Y1 = max(0, clk.Rect.Y0-520), min(screen.Y1, clk.Rect.Y1+4)
	}
	for ctx.Err() == nil {
		sleepCtx(ctx, 200*time.Millisecond)
		o := r.observe(ctx, true)
		if o == nil {
			break
		}
		// A new window near the clock / a small dialog (a calendar window).
		// The clock's popup may be the panel's own window (a utility/popup
		// window owned by the panel, as Xfce's clock calendar is) and it may
		// overlap another window (a calculator): overlapping is not a failure.
		for _, w := range x11WindowsOf(o) {
			if winsBefore[w.ID] || !clockPopupWindow(w) {
				continue
			}
			wr := w.rect()
			if r.windowNamesProgram(w, "de.appfinder") || programNamedBy(r.s.graph, w) == "de.appfinder" {
				continue // the application finder is not the clock
			}
			if !wr.Overlaps(area) && (wr.W() > screen.W()*3/4 || wr.H() > screen.H()*3/4) {
				continue // a full-size window opened elsewhere is not the clock popup
			}
			exp.Status = "met"
			exp.ActualMs = time.Since(actStart).Milliseconds()
			exp.Posterior = 0.9
			r.event("met", "desktop.popup", "x11.windows", fmt.Sprintf("the clock's popup window opened: %q", w.Title), exp.MinMs, exp.MaxMs, exp.ActualMs)
			r.subtask(4, fmt.Sprintf("Clock popup opened (%q)", w.Title), false, nil)
			r.s.Memory().RecordEvent("goal-met", "de.panel-clock", "clock", "time: "+formatted+"; popup "+w.Title, exp.ActualMs)
			return r.finish("completed", fmt.Sprintf("current time: %s (opened the panel clock popup %q at %d,%d)", formatted, w.Title, cx, cy))
		}
		// A menu-like surface near the clock is the clock's popup (a panel
		// applet's popup is a menu-shaped surface).
		menusNow := menuRectsOf(o)
		for _, m := range menusNow {
			if overlapsAny(m, menusBefore) {
				continue // a menu that was already open
			}
			if m.Overlaps(area) || m.Overlaps(clk.Rect) {
				exp.Status = "met"
				exp.ActualMs = time.Since(actStart).Milliseconds()
				exp.Posterior = 0.85
				r.event("met", "desktop.popup", "pixel.menu", fmt.Sprintf("the clock popup opened next to the clock at %v", m), exp.MinMs, exp.MaxMs, exp.ActualMs)
				r.subtask(4, "Clock popup opened next to the clock", false, nil)
				r.s.Memory().RecordEvent("goal-met", "de.panel-clock", "clock", "time: "+formatted+"; popup at the clock", exp.ActualMs)
				return r.finish("completed", fmt.Sprintf("current time: %s (opened the panel clock popup at %d,%d)", formatted, cx, cy))
			}
			// A menu that opened somewhere else (the applications menu at the
			// other end of the panel): the click hit the wrong panel item.
			r.event("judge", "de.panel-clock", "", fmt.Sprintf("the click at (%d,%d) opened a menu at %v, not the clock popup", cx, cy, m))
			_ = r.deps.Actuator.TapKey(ctx, "esc", nil)
			sleepCtx(ctx, 200*time.Millisecond)
			exp.Status = "missed"
			if strict {
				return r.fail(ctx, fmt.Sprintf("open clock did not succeed: the click at (%d,%d) opened a menu, not the clock popup — the panel clock was not where it was clicked", cx, cy))
			}
			r.event("judge", "de.panel-clock", "", "the click opened a menu, not the clock popup; the clock popup is not opened")
			return report()
		}
		// A client-side popup drawn by the panel over the wallpaper: the
		// pixels around the clock changed substantially.
		if regionChanged(o, obs, area) {
			exp.Status = "met"
			exp.ActualMs = time.Since(actStart).Milliseconds()
			exp.Posterior = 0.8
			r.event("met", "desktop.popup", "pixel.verify", fmt.Sprintf("a popup was drawn next to the panel clock at (%d,%d)", cx, cy), exp.MinMs, exp.MaxMs, exp.ActualMs)
			r.subtask(4, "Clock popup drawn next to the clock", false, nil)
			r.s.Memory().RecordEvent("goal-met", "de.panel-clock", "clock", "time: "+formatted+"; popup drawn at the clock", exp.ActualMs)
			return r.finish("completed", fmt.Sprintf("current time: %s (opened the panel clock popup at %d,%d)", formatted, cx, cy))
		}
		if time.Now().After(deadline) {
			break
		}
	}
	if ctx.Err() != nil {
		return r.cancel(ctx)
	}
	exp.Status = "missed"
	exp.ActualMs = time.Since(actStart).Milliseconds()
	r.event("missed", "desktop.popup", "", fmt.Sprintf("no clock popup appeared after clicking (%d,%d)", cx, cy), exp.MinMs, exp.MaxMs, exp.ActualMs)
	if strict {
		return r.fail(ctx, fmt.Sprintf("open clock did not succeed: clicking the panel clock at (%d,%d) opened no clock popup", cx, cy))
	}
	return report()
}

// closePanelClockPopup closes the panel clock's calendar popup the way a
// person does: clicking the clock again (or Escape). The panel keeps the
// popup's open/closed state itself — closing its window through the window
// manager (wmctrl -c) leaves the panel thinking the calendar is still open,
// so the next click on the clock shows nothing. handled is false when no
// panel popup is on screen (the windows path is used then).
func (r *Runner) closePanelClockPopup(ctx context.Context, res *Resolution) (bool, error) {
	if r.deps.Actuator == nil {
		return false, nil
	}
	obs := r.observe(ctx, true)
	if obs == nil {
		return false, nil
	}
	var popup x11Window
	havePopup := false
	for _, w := range x11WindowsOf(obs) {
		if clockPopupWindow(w) && !w.app() {
			popup, havePopup = w, true
			break
		}
	}
	if !havePopup {
		return false, nil
	}
	gone := func() bool {
		o := r.observe(ctx, false)
		if o == nil {
			return false
		}
		for _, w := range x11WindowsOf(o) {
			if w.ID == popup.ID && !w.Minimized {
				return false
			}
		}
		return true
	}
	wait := func() bool {
		deadline := time.Now().Add(1500 * time.Millisecond)
		for time.Now().Before(deadline) {
			if gone() {
				return true
			}
			sleepCtx(ctx, 150*time.Millisecond)
		}
		return false
	}
	// A person clicks the clock again: the calendar folds away.
	if clk := r.panelClockOnPanel(ctx, obs); clk != nil {
		cx, cy := clk.Rect.Center()
		r.event("act", "desktop.popup", "pixel.panel-clock", fmt.Sprintf("close the clock's popup: click the panel clock again at (%d,%d)", cx, cy))
		_ = r.deps.Actuator.Click(ctx, cx, cy)
		if wait() {
			return true, r.finish(executionengine.StatusCompleted, epRequest(r)+": closed the clock popup (clicked the panel clock again)")
		}
	}
	// Escape closes a panel popup that has the focus.
	r.event("act", "desktop.popup", "key.escape", "close the popup with Escape")
	_ = r.deps.Actuator.TapKey(ctx, "Escape", nil)
	if wait() {
		return true, r.finish(executionengine.StatusCompleted, epRequest(r)+": closed the clock popup (Escape)")
	}
	return false, nil // the windows path closes it through the window manager
}

// popupOnlyRequest reports whether a close request is about a popup surface
// (a panel's clock calendar, a menu, "that popup") rather than a program's
// window or dialog: popups only are closed then — the calculator under a
// clock popup stays.
func popupOnlyRequest(request string, res *Resolution) bool {
	low := strings.ToLower(request)
	if res == nil {
		return false
	}
	// A menu named by the concept alone ("close a menu") is closed the
	// graph's way (Escape — act.close means act.key esc for desktop.menu);
	// only a popup/calendar/clock-popup request takes the popup-only path.
	if res.ConceptID == "desktop.popup" || res.ConceptID == "de.panel-clock" {
		return true
	}
	return strings.Contains(low, "popup") || strings.Contains(low, "calendar") || strings.Contains(low, "clock menu")
}

// popupLikeWindow reports whether a window the window manager lists is a
// popup surface — a dialog, utility, popup, menu or combo window, or an
// override-redirect window — rather than a program's window, a panel, the
// desktop or a dock.
func popupLikeWindow(w x11Window) bool {
	if w.Minimized || w.Width <= 0 || w.Height <= 0 {
		return false
	}
	t := strings.ToLower(w.Type)
	if strings.Contains(t, "desktop") || strings.Contains(t, "dock") || strings.Contains(t, "panel") {
		return false
	}
	if strings.Contains(t, "dialog") || strings.Contains(t, "utility") || strings.Contains(t, "popup") ||
		strings.Contains(t, "menu") || strings.Contains(t, "combo") || w.OverrideRedirect {
		return true
	}
	return false
}

// popupTarget reports whether a close target is a popup (a popup window the
// window manager lists, a menu or popup the pixels found) — never a
// program's window.
func (r *Runner) popupTarget(obs *Observation, t *Instance) bool {
	if t == nil {
		return false
	}
	if w := r.x11WindowFor(obs, t); w != nil {
		return popupLikeWindow(*w)
	}
	return t.ConceptID == CMenu || t.ConceptID == "desktop.popup"
}

// clockPopupWindow reports whether a window the window manager lists can be
// the clock's popup: an application window, or the panel's own popup — a
// dialog/utility/popup/menu window (Xfce's clock calendar is a utility
// window of xfce4-panel, which is not an application window) or an
// override-redirect popup. Panels and the desktop themselves are not.
func clockPopupWindow(w x11Window) bool {
	if w.Minimized || w.Width < 60 || w.Height < 40 {
		return false
	}
	if w.Title == "" && w.Class == "" && w.Instance == "" {
		return false
	}
	if w.app() {
		return true
	}
	t := strings.ToLower(w.Type)
	if strings.Contains(t, "desktop") {
		return false
	}
	if strings.Contains(t, "dialog") || strings.Contains(t, "utility") || strings.Contains(t, "popup") ||
		strings.Contains(t, "menu") || strings.Contains(t, "combo") || w.OverrideRedirect {
		return true
	}
	return false
}

// reconcileWithX11 splits pixel window targets that span several of the
// window manager's windows into those windows, and adds windows the pixels
// did not find. When the request is about one program (programID != ""),
// only that program's windows are considered: another program's window is
// never added.
func (r *Runner) reconcileWithX11(targets []*Instance, obs *Observation, res *Resolution, programID string) []*Instance {
	xw := x11WindowsOf(obs)
	if len(xw) == 0 {
		return targets
	}
	var apps []x11Window
	for _, w := range xw {
		// Every application window the window manager lists is a window —
		// including one mostly or wholly off screen (only its header, or
		// nothing, visible) and one the pixels cannot make out (unfocused,
		// different colors): the window manager's list is the ground truth.
		if !w.app() || w.Minimized || w.Width <= 0 || w.Height <= 0 || w.Title == "" {
			continue
		}
		if programID != "" && !r.windowNamesProgram(w, programID) {
			continue
		}
		apps = append(apps, w)
	}
	if len(apps) == 0 {
		return targets
	}
	covered := map[int]bool{}
	var out []*Instance
	for _, t := range targets {
		// A window the window manager already listed is itself exactly that
		// window: it is not split or replaced by the windows that happen to
		// lie at the same place (stacked instances of one program).
		if id := x11WindowIDOf(t); id != 0 {
			out = append(out, t)
			for i, w := range apps {
				if w.ID == id {
					covered[i] = true
				}
			}
			continue
		}
		inside := []int{}
		for i, w := range apps {
			wr := w.rect()
			if wr.Empty() {
				continue
			}
			inter := wr.Intersection(t.Rect).Area()
			if inter*10 >= wr.Area()*6 && inter*10 >= t.Rect.Area()*3 { // the target spans this window (and is not merely a sliver of it)
				inside = append(inside, i)
			}
		}
		if len(inside) >= 2 {
			for _, i := range inside {
				out = append(out, x11Instance(apps[i]))
				covered[i] = true
			}
			continue
		}
		if len(inside) == 1 && t.ConceptID != CWindow && t.ConceptID != "desktop.dialog" {
			// A pixel guess (a "menu" read over an application window's text
			// lines, a dialog-shaped patch) that lies on an application window
			// is that window: the window manager's record of it is what is
			// acted on and closed (it carries the id), not the guess.
			out = append(out, x11Instance(apps[inside[0]]))
			covered[inside[0]] = true
			continue
		}
		out = append(out, t)
		for _, i := range inside {
			covered[i] = true
		}
	}
	for i, w := range apps {
		if !covered[i] && !r.looksLikeMenu(r.s.NewEvaluator(obs), w.rect()) {
			out = append(out, x11Instance(w))
		}
	}
	return out
}

// x11Instance is a window instance as the window manager describes it.
func x11Instance(w x11Window) *Instance {
	c, _ := "window", "window"
	_ = c
	return &Instance{ID: "x11-" + strconv.Itoa(int(w.ID)), ConceptID: CWindow, ConceptName: "window", Rect: w.rect(), Prior: 1, Posterior: 0.9,
		Identified: true, EvaluatedAt: time.Now(), Anchor: &Evidence{ID: "x11-" + strconv.Itoa(int(w.ID)), ConceptID: CWindow, ProberID: "x11.windows", Conf: 0.9, Rect: w.rect(), At: time.Now(),
			Details: map[string]any{"static": true, "title": w.Title, "class": w.Class, "id": w.ID, "active": w.Active}}}
}

// x11WindowIDOf returns the window manager's id of an instance the window
// manager listed (0 for an instance found only by the pixels).
func x11WindowIDOf(inst *Instance) uint32 {
	if inst == nil || inst.Anchor == nil || inst.Anchor.ProberID != "x11.windows" {
		return 0
	}
	id, _ := inst.Anchor.Details["id"].(uint32)
	return id
}

// x11WindowByID finds a window of the window manager's list by its id.
func x11WindowByID(ws []x11Window, id uint32) (x11Window, bool) {
	for _, w := range ws {
		if w.ID == id {
			return w, true
		}
	}
	return x11Window{}, false
}

// stackedX11Window reports whether another listed application window lies
// at (mostly over) the same place as r: windows of one program opened at
// the same spot lie exactly on one another, and a click at r's close button
// closes whichever of them is on top, not the one meant. Such a window is
// closed through the window manager by its id instead.
func stackedX11Window(r Rect, all []x11Window, self uint32) bool {
	if r.Empty() || self == 0 {
		return false
	}
	for _, w := range all {
		if w.ID == self || w.Minimized || !w.app() || w.Width <= 0 || w.Height <= 0 {
			continue
		}
		if w.rect().IoU(r) >= 0.5 {
			return true
		}
	}
	return false
}

// uncoveredPoint is a point of a window that no other listed window covers
// (the title band first: a click there only focuses). Windows later in the
// window manager's list are above earlier ones.
func uncoveredPoint(r Rect, all []x11Window, self uint32) (int, int, bool) {
	if r.Empty() {
		return 0, 0, false
	}
	candidates := [][2]int{}
	// A dense grid, right to left (a window partly under another usually
	// shows on its right and lower side), the title band first — but not the
	// band's right end (the window buttons: a click there shades or closes
	// the window instead of focusing it) nor its left end (the icon).
	for fy := 0; fy <= 12; fy++ {
		for fx := 12; fx >= 1; fx-- {
			x := r.X0 + r.W()*fx/13
			y := r.Y0 + 8 + fy*10
			if fy > 2 {
				y = r.Y0 + r.H()*fy/13
			} else if x > r.X1-140 || x < r.X0+48 || y > r.Y0+26 {
				continue
			}
			candidates = append(candidates, [2]int{x, y})
		}
	}
	covered := func(x, y int) bool {
		for _, w := range all {
			if w.ID == self || w.Minimized || !w.app() {
				continue
			}
			wr := w.rect()
			// The target's own window (found by the pixels, so without the
			// window manager's id here) does not cover itself. When the
			// window manager's id is known the target is exactly `self`
			// (skipped above), so any other window over it does cover it —
			// even a maximized one that contains the whole rectangle.
			if self == 0 && (wr.IoU(r) >= 0.5 || r.ContainsRect(wr) || wr.ContainsRect(r)) {
				continue
			}
			if wr.ContainsPoint(x, y) {
				return true
			}
		}
		return false
	}
	for _, c := range candidates {
		if r.ContainsPoint(c[0], c[1]) && !covered(c[0], c[1]) {
			return c[0], c[1], true
		}
	}
	return 0, 0, false
}

// windowFocused reports whether the window manager's active window lies over
// the rect (after a click meant to focus it).
func (r *Runner) windowFocused(ctx context.Context, rct Rect) bool {
	obs := r.observe(ctx, false)
	if obs == nil {
		return false
	}
	for _, w := range x11WindowsOf(obs) {
		if !w.Active {
			continue
		}
		wr := w.rect()
		if wr.IoU(rct) >= 0.5 {
			return true
		}
		// A bigger window that contains the target is the window on top of
		// it (a maximized terminal over a calculator), not the target: a
		// click meant to focus the target focused the window covering it, and
		// Alt+F4 would close that one instead.
		if wr.ContainsRect(rct) && wr.Area() > rct.Area()*3/2 {
			continue
		}
		if wr.Overlaps(rct) {
			return true
		}
	}
	return false
}

// safeFocusPoint is a point of the window's frame that is on screen and is
// not one of its buttons: a click there only gives it the keyboard focus.
// The header band is used first; when only the body shows (a window partly
// above the screen) the visible middle of it is used.
func (r *Runner) safeFocusPoint(rct Rect) (image.Point, bool) {
	screen := obsRectSize(r)
	vis := rct.Intersection(screen)
	if vis.Empty() || vis.W() < 10 || vis.H() < 4 {
		return image.Point{}, false
	}
	band := Rect{X0: rct.X0, Y0: rct.Y0, X1: rct.X1, Y1: min(rct.Y1, rct.Y0+30)}.Intersection(screen)
	if band.Empty() || band.H() < 4 {
		band = vis
	}
	x := band.X0 + min(band.W()/4, 140)
	if x < band.X0+6 {
		x = band.X0 + 6
	}
	if x >= band.X1-4 {
		x = band.X1 - 6
	}
	y := band.Y0 + band.H()/2
	return image.Point{X: x, Y: y}, true
}

// closeWindowByID closes a window through the window manager (EWMH
// _NET_CLOSE_WINDOW: wmctrl -i -c or xdotool windowclose) by its id, and
// confirms the window manager no longer lists it. It works for an unfocused
// window whose controls the pixels cannot see and for a window mostly or
// wholly off the screen.
func (r *Runner) closeWindowByID(ctx context.Context, id uint32) bool {
	if r.deps.Actuator == nil || id == 0 {
		return false
	}
	r.event("act", CWindow, "x11.windows", fmt.Sprintf("close the window (id %d) through the window manager", id))
	cmd := fmt.Sprintf("wmctrl -i -c 0x%x 2>/dev/null || xdotool windowclose %d", id, id)
	if err := r.deps.Actuator.RunSync(ctx, cmd); err != nil {
		return false
	}
	deadline := scaledDeadline(3 * time.Second)
	for time.Now().Before(deadline) {
		if ctx.Err() != nil {
			return false
		}
		sleepCtx(ctx, 120*time.Millisecond)
		obs := r.observe(ctx, false)
		if obs == nil {
			continue
		}
		if x11WindowInObs(obs, id) == nil {
			return true
		}
	}
	return false
}

// uncoverDesktop brings the desktop's own icons back into view when the
// windows on the workspace cover them: every visible application window is
// minimized (what "show desktop" does), so the icons lie on the desktop
// again. It reports whether anything was hidden.
func (r *Runner) uncoverDesktop(ctx context.Context) bool {
	if r.deps.Actuator == nil || ctx.Err() != nil {
		return false
	}
	obs := r.observe(ctx, false)
	if obs == nil {
		return false
	}
	var ids []uint32
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Minimized || w.OverrideRedirect {
			continue
		}
		if w.Width < 120 || w.Height < 80 {
			continue
		}
		ids = append(ids, w.ID)
	}
	if len(ids) == 0 {
		return false
	}
	r.event("act", "desktop.icon", "x11.windows", fmt.Sprintf("the icon is hidden behind %d window(s) on the workspace: showing the desktop to reach it", len(ids)))
	minimized := 0
	for _, id := range ids {
		if r.minimizeWindowByID(ctx, id) {
			minimized++
		}
	}
	return minimized > 0
}

// minimizeWindowByID minimizes a window through the window manager by its
// id: the way a person does when the window's own minimize button cannot be
// seen (covered, unfocused, a headerless window).
func (r *Runner) minimizeWindowByID(ctx context.Context, id uint32) bool {
	if r.deps.Actuator == nil || id == 0 {
		return false
	}
	r.event("act", CWindow, "x11.windows", fmt.Sprintf("minimize the window (id %d) through the window manager", id))
	cmd := fmt.Sprintf("xdotool windowminimize %d 2>/dev/null || wmctrl -i -r 0x%x -b add,hidden", id, id)
	if err := r.deps.Actuator.RunSync(ctx, cmd); err != nil {
		return false
	}
	deadline := scaledDeadline(3 * time.Second)
	for time.Now().Before(deadline) {
		if ctx.Err() != nil {
			return false
		}
		sleepCtx(ctx, 120*time.Millisecond)
		obs := r.observe(ctx, false)
		if obs == nil {
			continue
		}
		for _, w := range x11WindowsOf(obs) {
			if w.ID == id && (w.Minimized || w.Width == 0 || w.Height == 0) {
				return true
			}
		}
	}
	return false
}

// ---- Installing and multiplying -------------------------------------------------

// realizeKind picks the program that realizes a kind ("web browser") when
// the request names the kind itself: an installed program that is that kind
// first; otherwise one that fits this desktop and has the most known ways to
// be installed (Firefox: the package manager, and its own release archive
// when the package is only a snap wrapper). "" when the kind has no program
// of its own to realize it.
func (r *Runner) realizeKind(kind string) string {
	g := r.s.graph
	if kind == "" || kind == "program" {
		return ""
	}
	de := r.activeDE()
	best := ""
	bestScore := -1
	for _, e := range g.In(kind, RelIsA) {
		sub := e.From
		if sub == kind || !g.IsA(sub, "program") {
			continue
		}
		fits, ways := false, 0
		for _, ce := range g.Out(sub, RelDoneBy) {
			cmd := ce.MetaString("cmd")
			if cmd == "" || ce.MetaBool("delegate") {
				continue
			}
			req := strings.ToLower(ce.MetaString("requires"))
			if req == "" || req == "none" || (de != "" && req == de) || r.onScreen(req) {
				fits = true
			}
			if ce.MetaString("action") == "act.install" || strings.Contains(cmd, "{installer}") {
				ways++
			}
		}
		if !fits {
			continue
		}
		score := ways
		if r.anyCommandInstalled(sub) {
			score += 100
		}
		if score > bestScore {
			bestScore, best = score, sub
		} else if score == bestScore && best != "" {
			if a, okA := g.Get(sub); okA {
				if b, okB := g.Get(best); okB && a.Prior > b.Prior {
					best = sub
				}
			}
		}
	}
	return best
}

// installProgram puts a program on the computer with the package manager
// when it is not there, and confirms that its command exists afterwards.
func (r *Runner) installProgram(ctx context.Context, res *Resolution, actOn string) error {
	defer r.closeVisibleTerminal(ctx)
	if r.anyCommandInstalled(actOn) {
		cmd := launchPackage(r, actOn)
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s is installed already (%s)", res.ConceptName, cmd))
	}
	// The request names a kind, not a program ("install a web browser",
	// "open a browser" on a computer with none): the kind is realized by
	// one of the programs that are it — installed first, then the one with
	// the most known ways to put it on this computer that fits this desktop.
	if sub := r.realizeKind(actOn); sub != "" && sub != actOn {
		if c, ok := r.s.graph.Get(sub); ok {
			r.event("resolve", actOn, "", fmt.Sprintf("a %s is a kind: the %s is the one to put on this computer (%s)", res.ConceptName, c.Name, sub))
			subRes := *res
			subRes.ConceptID, subRes.ActOn, subRes.ConceptName = sub, sub, c.Name
			subRes.Confidence = 1
			return r.installProgram(ctx, &subRes, sub)
		}
	}
	ways, notes := r.installWays(actOn, res)
	// A program the concept space has no install way of its own for is not
	// guessed by its name ("apt install docker"/"apt install container"):
	// the web is searched for its official site and its documented install
	// steps are followed instead.
	specific := ways[:0]
	for _, w := range ways {
		if genericInstallGuess(w) {
			r.event("plan", actOn, "", fmt.Sprintf("skipped the generic package guess %q: the program's own documented install way is looked up instead", w))
			continue
		}
		specific = append(specific, w)
	}
	ways = specific
	if len(ways) == 0 {
		return r.installFromDocs(ctx, res, actOn, notes)
	}
	for _, raw := range ways {
		cmd, err := r.fillCommand(res, raw)
		if err != nil {
			notes = append(notes, err.Error())
			continue
		}
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		// A machine that has never refreshed its package index knows no
		// package at all ("Unable to locate package"): the index is refreshed
		// first, in the same command and the same terminal — one install path,
		// never a second terminal opened for the refresh.
		if pre := r.indexRefreshPrefix(); pre != "" {
			cmd = pre + " && " + cmd
			r.event("plan", actOn, "", "the package index is empty: refreshing it first, in the same command ("+pre+")")
		}
		r.event("act", actOn, "", fmt.Sprintf("install with: %s", cmd))
		r.s.Memory().RecordAction(actOn, res.ConceptName, "install: "+cmd)
		r.subtask(3, fmt.Sprintf("Installing %s: %s", res.ConceptName, cmd), true, nil)
		installed := func() bool { return r.anyCommandInstalled(actOn) }
		err = r.runInstall(ctx, cmd, "installing "+res.ConceptName, installed)
		// A fresh container ships with an empty package index: every package
		// is "not available" until the index is refreshed — the person's
		// way is to update the packages first (the concept space's own
		// act.update), then try the install once more. Only when the failure
		// is about the index (or the index is still empty): a full disk, a
		// held lock or a broken package is not made better by refreshing the
		// list, and the refresh would only cost another minute.
		if err != nil && (looksLikeMissingIndex(err.Error()) || r.packageIndexStale()) && r.updatePackageIndex(ctx) {
			r.event("act", actOn, "", "the package index was refreshed: retrying the install once more")
			err = r.runInstall(ctx, cmd, "installing "+res.ConceptName, installed)
		}
		if err != nil {
			notes = append(notes, fmt.Sprintf("%s: %v", cmd, err))
			continue
		}
		sleepCtx(ctx, 500*time.Millisecond)
		if r.anyCommandInstalled(actOn) {
			// A freshly installed program that sends data home is hardened
			// before it is ever opened — here, while the install's terminal
			// is still open at its prompt, so the policy command is typed
			// in the same terminal: one install path, one terminal (the open
			// path's protectPrivacy then finds it done and opens no other).
			r.protectPrivacy(ctx, actOn)
			// A program that refuses to run as root (VLC) is made runnable
			// here too, while the install's terminal is still open — the
			// open path would otherwise try every way of opening a program
			// that exits at once. When the fix does not take, the request
			// fails here with the reason.
			if why := r.allowRootLaunch(ctx, res, actOn); why != "" {
				return r.fail(ctx, why)
			}
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s installed (%s)", res.ConceptName, cmd))
		}
		notes = append(notes, fmt.Sprintf("%s ran but %s is still not installed", cmd, res.ConceptName))
	}
	if len(notes) == 0 {
		notes = append(notes, "no way to install it is known for this computer")
	}
	return r.fail(ctx, fmt.Sprintf("%s was not installed: %s", res.ConceptName, strings.Join(notes, "; ")))
}

// installWays lists the ways that install a program: the program's own
// release archive first, then the distribution's package. The package of a
// program distributed as a snap (Ubuntu's firefox) is only a wrapper — apt
// installs the snap and provides no program of its own — so the archive is
// preferred outright rather than found out the hard way (an apt run that
// downloads snapd and installs nothing usable, then the archive on top).
// Between the two, the distribution package is only a fallback; when it is
// known to be a snap wrapper it is not tried at all.
func (r *Runner) installWays(actOn string, res *Resolution) (ways []string, notes []string) {
	cmds := r.commandsFor(&Resolution{ConceptID: actOn, ActOn: actOn, ActionID: "act.install", ConceptName: res.ConceptName}, Plan{Command: true})
	var installs []string
	for _, raw := range cmds {
		if strings.Contains(raw, "{installer}") {
			installs = append(installs, raw)
		}
	}
	installs = preferArchiveInstalls(installs)
	ways, skipped := filterSnapStubInstalls(installs, launchPackage(r, actOn), snapStubPackage)
	for _, raw := range skipped {
		msg := fmt.Sprintf("the distribution's package (\"%s\") is only a snap wrapper: skipped — the program's own archive installs it", raw)
		r.event("plan", actOn, "", msg)
		r.s.Memory().RecordEvent("plan", actOn, res.ConceptName, msg, 0)
		notes = append(notes, "the distribution's package is only a snap wrapper")
	}
	return ways, notes
}

// preferArchiveInstalls puts a program's own release archive before the
// distribution's package of it: the archive is the program's own way (its
// runtime libraries come from the package manager in the same command), while
// the distribution's package may be only a snap wrapper that takes minutes to
// install nothing. The order within each kind is kept.
func preferArchiveInstalls(ways []string) []string {
	var archive, packages []string
	for _, w := range ways {
		if installCommandForPackage(w) {
			packages = append(packages, w)
		} else {
			archive = append(archive, w)
		}
	}
	return append(archive, packages...)
}

// filterSnapStubInstalls leaves out the package manager's install of a
// program's distribution package when that package is only a snap wrapper
// (isStub reports it): installing the wrapper is wasted work — in a container
// no snapd runs — and the program's own release archive is the install.
func filterSnapStubInstalls(ways []string, pkg string, isStub func(string) bool) (kept, skipped []string) {
	for _, w := range ways {
		if pkg != "" && isStub != nil && installCommandForPackage(w) && isStub(pkg) {
			skipped = append(skipped, w)
			continue
		}
		kept = append(kept, w)
	}
	return kept, skipped
}

// installCommandForPackage reports whether an install way is the package
// manager installing the program's own package by name ("{installer} install
// -y {name}") — as opposed to the program's own release archive, which names
// its download and unpack steps instead.
func installCommandForPackage(raw string) bool {
	return strings.Contains(raw, "{installer}") && strings.Contains(raw, "{name}")
}

// snapStubPackage reports whether the distribution's package named pkg is
// only a wrapper that installs a snap: Ubuntu's "firefox" package is a
// transitional package that installs the Firefox snap (it Pre-Depends on
// snapd, its version is 1:1snap1-…, its description says it installs the
// snap) and provides no program of its own. In a container no snapd runs, so
// installing the package with apt is wasted work that is immediately
// followed by installing the program's own release archive.
func snapStubPackage(pkg string) bool {
	if pkg == "" || !toolAvailable("apt-cache") {
		return false
	}
	out, err := exec.Command("apt-cache", "show", pkg).Output()
	if err == nil && len(out) > 0 {
		return aptShowIsSnapStub(string(out))
	}
	// The package name may be provided by a snap wrapper under another name
	// (Ubuntu: "chromium" is provided by chromium-browser, the snap stub):
	// the candidate policy names that package.
	pol, perr := exec.Command("apt-cache", "policy", pkg).Output()
	if perr != nil || len(pol) == 0 {
		return false
	}
	return strings.Contains(strings.ToLower(string(pol)), "snap")
}

// aptShowIsSnapStub reads `apt-cache show` output for a package and reports
// whether it is a snap wrapper: it depends on snapd (Pre-Depends/Depends), its
// version carries "snap" (1:1snap1-0ubuntu2), or its description says it
// installs a snap.
func aptShowIsSnapStub(show string) bool {
	for _, para := range strings.Split(show, "\n\n") {
		low := strings.ToLower(para)
		if !strings.Contains(low, "package:") {
			continue
		}
		for _, line := range strings.Split(low, "\n") {
			line = strings.TrimSpace(line)
			switch {
			case strings.HasPrefix(line, "pre-depends:"), strings.HasPrefix(line, "depends:"):
				if strings.Contains(line, "snapd") {
					return true
				}
			case strings.HasPrefix(line, "version:"):
				if strings.Contains(line, "snap") {
					return true
				}
			case strings.HasPrefix(line, "description"):
				if strings.Contains(line, "snap") && (strings.Contains(line, "install") || strings.Contains(line, "transitional")) {
					return true
				}
			}
		}
	}
	return false
}

// behindTheScenes reports whether the request explicitly asks to work without
// showing it: the human-observer filter (do it the way a person would — a
// terminal opened, the command typed in it, the terminal closed after) is
// skipped then, and the command runs on the host directly.
func behindTheScenes(request string) bool {
	l := strings.ToLower(request)
	for _, s := range []string{
		"in the background", "in background", "behind the scenes", "without a terminal", "no terminal",
		"without showing", "without opening", "silently", "no windows", "no gui", "headless",
		"directly", "as fast as possible", "efficiently", "without any ui",
		"maximally effective", "maximally effectively", "most effective", "most effectively",
		"as effectively as possible", "as efficiently as possible", "most efficient", "most efficiently",
	} {
		if strings.Contains(l, s) {
			return true
		}
	}
	return false
}

// visibleTerminal is a terminal window on screen now (a light look: the
// window manager's list is enough).
func (r *Runner) visibleTerminal(ctx context.Context) *x11Window {
	obs := r.observe(ctx, false)
	if obs == nil {
		return nil
	}
	return r.visibleTerminalIn(obs)
}

// openTerminal starts a terminal program (its own command) and waits for its
// window: a person opens a terminal first.
func (r *Runner) openTerminal(ctx context.Context) bool {
	// The terminals already on screen are not the one this opens: they are
	// left as they are (a terminal running a program is never typed into,
	// and stepping between two terminals would only shuffle the stacking).
	before := map[uint32]bool{}
	for _, w := range r.terminalWindows(ctx) {
		before[w.ID] = true
	}
	cmds := r.commandsFor(&Resolution{ConceptID: "desktop.terminal", ActOn: "desktop.terminal", ActionID: "act.open"}, Plan{Command: true})
	for _, c := range cmds {
		if strings.Contains(c, "{") {
			continue
		}
		r.event("act", "desktop.terminal", "", "open a terminal for the command: "+c)
		if err := r.deps.Actuator.Run(ctx, c); err != nil {
			continue
		}
		// Wait for a terminal at a shell prompt (a window that appeared but
		// still shows its banner, or another terminal running a program, is
		// not a shell yet). A new window that lands behind another is brought
		// to the front once: its pixels would otherwise be the covering
		// window's, and a prompt read there would be the wrong window's.
		raised := map[uint32]bool{}
		deadline := scaledDeadline(10 * time.Second)
		for time.Now().Before(deadline) {
			if t := r.shellTerminal(ctx); t != nil {
				return true
			}
			for _, w := range r.terminalWindows(ctx) {
				if before[w.ID] || raised[w.ID] {
					continue
				}
				raised[w.ID] = true
				ww := w
				r.raiseTerminal(ctx, &ww)
			}
			sleepCtx(ctx, 300*time.Millisecond)
		}
	}
	return false
}

// regionDiffRatio is the share of sampled pixels of a rect that differ
// between two frames — a deterministic grid, so a blinking cursor (a few
// pixels) is nearly nothing and a screen of new text is a lot.
func regionDiffRatio(a, b *Observation, r Rect) float64 {
	if a == nil || b == nil || a.W != b.W || a.H != b.H {
		return 0
	}
	r = r.Clamp(a.W, a.H)
	if r.Area() == 0 {
		return 0
	}
	step := max(2, min(r.W(), r.H())/40)
	changed, n := 0, 0
	for y := r.Y0; y < r.Y1; y += step {
		for x := r.X0; x < r.X1; x += step {
			n++
			if dist(a.Pix[y*a.W+x], b.Pix[y*b.W+x]) > 40 {
				changed++
			}
		}
	}
	if n == 0 {
		return 0
	}
	return float64(changed) / float64(n)
}

// readTerminalSaid reads the text a terminal shows (its lines, with the
// geometric letter reader): what a command printed is on the screen.
func readTerminalSaid(obs *Observation, r Rect) string {
	if obs == nil {
		return ""
	}
	r = r.Clamp(obs.W, obs.H)
	if r.W() < 40 || r.H() < 20 {
		return ""
	}
	px := &Pixels{obs: obs, prober: "desktop.output"}
	bg := lineBackground(px, r)
	bands := textBands(px, r, bg)
	if len(bands) == 0 {
		return ""
	}
	if len(bands) > 6 {
		bands = bands[len(bands)-6:] // the last lines: the result is at the bottom
	}
	var lines []string
	for _, b := range bands {
		if rd := readLine(px, b, nil); strings.TrimSpace(rd.Text) != "" {
			lines = append(lines, strings.TrimSpace(rd.Text))
		}
	}
	return strings.Join(lines, " ")
}

// widenTerminal makes the terminal wide enough that a command line fits
// without wrapping — what a person does before typing a long command: pull
// the window wider and maximize it (a double-click on its title bar does
// that on xfwm4 and kwin; nothing else is clicked, so a window button is
// never hit by mistake). It returns the terminal's window afterwards.
func (r *Runner) widenTerminal(ctx context.Context) *x11Window {
	term := r.shellTerminal(ctx)
	if term == nil || r.deps.Actuator == nil {
		return term
	}
	obs := r.recogRef
	if obs == nil || obs.W == 0 {
		obs = r.observe(ctx, false)
	}
	if obs == nil {
		return term
	}
	tr := term.rect()
	if term.Maximized || tr.W() >= obs.W*9/10 {
		return term // already wide: most command lines fit
	}
	// The title bar is the top band of the frame (the window manager's own
	// frame, which the window list already includes), clear of the buttons
	// at the right and the icon at the left.
	ty := tr.Y0 + max(8, min(14, tr.H()/24))
	if ty >= tr.Y1-4 {
		return term
	}
	cx := tr.X0 + tr.W()/2
	r.event("act", "desktop.terminal", "", fmt.Sprintf("widen the terminal (double-click its title bar at (%d,%d)) so a command fits on one line", cx, ty))
	_ = r.deps.Actuator.DoubleClick(ctx, cx, ty)
	sleepCtx(ctx, 500*time.Millisecond)
	if cur := r.terminalByID(ctx, term.ID); cur != nil {
		return cur
	}
	return term
}

// visibleCommandTimeout bounds how long a command typed in the terminal may
// run. A package install on a slow connection (index update, dependencies,
// a browser tarball) is a long job a person waits on: the screen shows the
// elapsed seconds while it runs, and the limit is only for a command that is
// truly stuck.
const visibleCommandTimeout = 20 * time.Minute

// tempSeq numbers the small files a typed command line names (its exit
// marker, its output), so two commands never share one.
var tempSeq atomic.Uint64

// tempPath is a short path under /tmp for a file a typed command line names:
// the whole line is typed into the terminal, and every character is a key
// that can land twice — shorter names are fewer keys to get wrong.
func tempPath(prefix string) string {
	return filepath.Join(os.TempDir(), fmt.Sprintf("%s%d-%d", prefix, os.Getpid(), tempSeq.Add(1)))
}

// exitMarkerPath is where the visible terminal's shell writes the exit code
// of the command it just ran: the screen alone cannot tell "still working"
// from "waiting silently", and a quiet terminal is no proof a command ended.
func exitMarkerPath() string {
	return tempPath(".te-")
}

// readExitMarker reads the exit code the shell wrote when the command ended.
func readExitMarker(path string) (int, bool) {
	b, err := os.ReadFile(path)
	if err != nil {
		return 0, false
	}
	s := strings.TrimSpace(string(b))
	if s == "" {
		return 0, false
	}
	n, err := strconv.Atoi(s)
	if err != nil {
		return 0, false
	}
	return n, true
}

// saidSuffix appends what the terminal shows after a colon, when it shows
// anything readable at all.
func saidSuffix(s string) string {
	s = strings.TrimSpace(s)
	if s == "" {
		return ""
	}
	return ": " + s
}

// runVisible runs a command the way a person would: in a terminal window on
// the desktop (opening one if there is none), typed at its prompt and watched
// on the screen — not as a hidden subprocess. The shell writes the command's
// exit code to a small file when it ends: that is what says the command
// finished (a quiet screen is not proof — a long install waits silently
// between downloads). done, when given, is what says the thing asked for
// actually happened; a command that ends with success but leaves it undone is
// reported as a failure with what the terminal showed. A terminal this runner
// opened stays open for the next visible command and is closed (typing exit)
// by closeVisibleTerminal. It reports whether the command ran this way; false
// means there is no terminal to use and the caller runs it on the host.
func (r *Runner) runVisible(ctx context.Context, cmd, what string, done func() bool) (bool, error) {
	return r.runVisibleAttempt(ctx, cmd, what, done, true)
}

// deadTerminalGrace is how long a command typed in a terminal may take to
// show: a shell echoes it at once. A terminal whose child never started (no
// shell behind it) leaves the screen as it was, so after this long the
// terminal is treated as dead and replaced by a fresh one instead of waiting
// out the command timeout.
const deadTerminalGrace = 6 * time.Second

// terminalTookTyping reports whether the screen of the terminal changed since
// before the command was typed (the command echoed, output drawn): a shell
// echoes it at once, a dead terminal stays as it was (a blinking cursor moves
// too few sampled pixels to count).
func (r *Runner) terminalTookTyping(ctx context.Context, term *x11Window, before *Observation, grace time.Duration) bool {
	if term == nil || before == nil {
		return true
	}
	deadline := scaledDeadline(grace)
	for time.Now().Before(deadline) {
		if ctx.Err() != nil {
			return true
		}
		sleepCtx(ctx, 250*time.Millisecond)
		cur := r.observe(ctx, false)
		if cur == nil {
			return true
		}
		if regionDiffRatio(cur, before, term.rect()) > 0.001 {
			return true
		}
	}
	return false
}

// replaceDeadTerminal clears the terminal that did not take the command (its
// dialog dismissed, its dead window closed) so the next attempt opens a fresh
// terminal in its place.
func (r *Runner) replaceDeadTerminal(ctx context.Context, what string) {
	r.event("recover", "desktop.terminal", "x11.windows", fmt.Sprintf("%s: the terminal did not take the command (no shell behind it): replacing it with a fresh terminal", what))
	r.recoverDeadTerminals(ctx)
}

// runVisibleAttempt is runVisible; mayReplace allows one retry in a fresh
// terminal when the terminal it typed in turns out to have no working shell.
func (r *Runner) runVisibleAttempt(ctx context.Context, cmd, what string, done func() bool, mayReplace bool) (bool, error) {
	if r.deps.Windows == nil || r.deps.Actuator == nil {
		return false, nil
	}
	// The command goes into a shell at its prompt. A terminal running a
	// program (a Python REPL) is not a shell — a shell line typed there runs
	// in the wrong program — so a fresh terminal is opened; when none can be
	// had the caller runs the command on the host.
	term := r.shellTerminal(ctx)
	if term == nil {
		// A terminal may be covered by another window (its pixels are then
		// that window's): bring each visible terminal to the front and look
		// again before deciding none is a shell.
		for _, w := range r.terminalWindows(ctx) {
			ww := w
			r.raiseTerminal(ctx, &ww)
			if t := r.shellTerminal(ctx); t != nil {
				term = t
				break
			}
		}
	}
	if term == nil {
		if other := r.visibleTerminal(ctx); other != nil {
			r.event("explore", "desktop.terminal", "", fmt.Sprintf("the terminal %q is not at a shell prompt (a program is running in it, or its child failed to start): a fresh terminal is opened instead", other.Title))
		}
		// A terminal whose child failed to execute (the "Failed to execute
		// child process" error dialog, or the empty window left after it) is
		// cleared away — dialog dismissed, dead window closed — before a fresh
		// terminal is opened in its place.
		r.recoverDeadTerminals(ctx)
		if !r.openTerminal(ctx) {
			return false, nil
		}
		term = r.shellTerminal(ctx)
		if term == nil {
			return false, nil
		}
		r.termOwned = true
	}
	// A covered terminal would take no typing: it is brought to the front.
	if cur := r.raiseTerminal(ctx, term); cur != nil {
		term = cur
	}
	// A person about to type a long command makes the terminal wider first:
	// the command then sits on one line instead of wrapping.
	if wide := r.widenTerminal(ctx); wide != nil && wide.ID == term.ID {
		term = wide
	}
	r.event("act", "desktop.terminal", "x11.windows", fmt.Sprintf("%s in the terminal: %s", what, cmd))
	r.subtask(3, fmt.Sprintf("%s: %s (typed in the terminal)", what, cmd), true, nil)
	// The command's output is the engine's own doing: while it runs (and
	// for a moment after), a screen that keeps changing is not a dialog
	// that appeared — the dialog guard must leave the terminal alone.
	r.lastActionAt = time.Now()
	defer func() { r.lastActionAt = time.Now() }()
	tr := term.rect()
	tx, ty := tr.X0+tr.W()/2, tr.Y1-max(24, tr.H()/10)
	_ = r.deps.Actuator.Click(ctx, tx, ty)
	sleepCtx(ctx, 200*time.Millisecond)
	// Keys go to whatever has the keyboard focus: without the focus the
	// typing would land elsewhere — on the desktop it opens KDE's run dialog
	// (KRunner), which is not a shell. The terminal's header is clicked once
	// to focus it; if it still has no focus nothing is typed.
	if !r.terminalFocused(ctx, tr) {
		if pt, ok := r.safeFocusPoint(tr); ok {
			_ = r.deps.Actuator.Click(ctx, pt.X, pt.Y)
			sleepCtx(ctx, 200*time.Millisecond)
		}
	}
	if !r.terminalFocused(ctx, tr) {
		r.event("explore", "desktop.terminal", "x11.windows", "the terminal did not take the keyboard focus: the command is not typed (the host runs it instead)")
		return false, nil
	}
	before := r.observe(ctx, false)
	marker := exitMarkerPath()
	_ = os.Remove(marker)
	defer os.Remove(marker)
	// The person sees the command typed at the prompt; the small echo of its
	// exit status on the same line is what the wait reads. A space goes
	// first: the first key after the click can be lost while the window is
	// still taking the focus, and a lost space does no harm.
	sleepCtx(ctx, 150*time.Millisecond)
	if strings.Contains(cmd, "\n") {
		// A documented multi-line step (a here-document writing a repository
		// file: "tee file <<EOF … EOF"): each line is typed and entered in
		// turn at the prompt — the shell reads the here-document line by line
		// — and the exit status is echoed once the last line has run (the
		// marker must come after the here-document's terminator, never on its
		// line: "EOF; echo …" would not end the here-document).
		for _, ln := range strings.Split(cmd, "\n") {
			if err := r.deps.Actuator.TypeText(ctx, " "+ln); err != nil {
				return true, err
			}
			if err := r.deps.Actuator.TapKey(ctx, "enter", nil); err != nil {
				return true, err
			}
			sleepCtx(ctx, 80*time.Millisecond)
		}
		sleepCtx(ctx, 120*time.Millisecond)
		if err := r.deps.Actuator.TypeText(ctx, " echo $? > "+marker); err != nil {
			return true, err
		}
		if err := r.deps.Actuator.TapKey(ctx, "enter", nil); err != nil {
			return true, err
		}
	} else {
		line := fmt.Sprintf("%s; echo $? > %s", cmd, marker)
		if err := r.deps.Actuator.TypeText(ctx, " "+line); err != nil {
			return true, err
		}
		if err := r.deps.Actuator.TapKey(ctx, "enter", nil); err != nil {
			return true, err
		}
	}
	// A shell echoes the command at once. A terminal whose screen has not
	// changed at all after a few seconds has no working shell behind it (its
	// child failed to start): it is replaced and the command typed in a fresh
	// terminal instead of waiting out the command timeout on a dead window.
	if mayReplace && !r.terminalTookTyping(ctx, term, before, deadTerminalGrace) {
		r.replaceDeadTerminal(ctx, what)
		return r.runVisibleAttempt(ctx, cmd, what, done, false)
	}
	start := time.Now()
	lastTick := start
	for {
		if ctx.Err() != nil {
			r.abortTerminalCommand(ctx)
			return true, ctx.Err()
		}
		if code, ok := readExitMarker(marker); ok {
			if code == 0 {
				// The command just changed what the computer has (an install
				// put a new binary on PATH): the remembered command probes are
				// dropped before checking that it worked — the check would
				// otherwise read a "not installed" answer cached seconds
				// before the install.
				forgetCommandWorks()
				if done == nil || done() {
					return true, nil
				}
				// The command succeeded but what was asked for is not there
				// yet: give the system a moment, then check once more.
				sleepCtx(ctx, 1500*time.Millisecond)
				if done() {
					return true, nil
				}
				said := ""
				if cur := r.observe(ctx, false); cur != nil {
					said = readTerminalSaid(cur, term.rect())
				}
				return true, fmt.Errorf("%s finished without doing it%s", what, saidSuffix(said))
			}
			said := ""
			if cur := r.observe(ctx, false); cur != nil {
				said = readTerminalSaid(cur, term.rect())
			}
			return true, fmt.Errorf("%s failed (exit %d)%s", what, code, saidSuffix(said))
		}
		now := time.Now()
		r.lastActionAt = now // the terminal's output is this command's own
		if now.Sub(lastTick) >= 5*time.Second {
			lastTick = now
			el := int(now.Sub(start).Seconds())
			r.event("act", "desktop.terminal", "", fmt.Sprintf("%s: still running (%ds)…", what, el))
			r.subtask(3, fmt.Sprintf("%s (%ds)…", what, el), true, nil)
			r.emit(false)
		}
		if now.Sub(start) > visibleCommandTimeout {
			// It may have finished just as the limit hit (a download that
			// ended between two reads of the exit marker): check the thing
			// asked for before giving up on it.
			if done != nil && done() {
				return true, nil
			}
			r.abortTerminalCommand(ctx)
			return true, fmt.Errorf("%s did not finish within %d minutes", what, int(visibleCommandTimeout/time.Minute))
		}
		// A command that takes minutes is fine; keys that never reached the
		// terminal are not. A screen that did not change at all 15 s after
		// typing means the command never appeared: stop instead of waiting
		// out the whole timeout. A terminal with no shell behind it (its
		// child failed to start) is replaced once and the command typed in a
		// fresh terminal.
		if now.Sub(start) > 15*time.Second && before != nil && now.Sub(lastTick) < 2*time.Second {
			if cur := r.observe(ctx, false); cur != nil && regionDiffRatio(cur, before, term.rect()) < 0.005 {
				if mayReplace {
					r.replaceDeadTerminal(ctx, what)
					return r.runVisibleAttempt(ctx, cmd, what, done, false)
				}
				return true, fmt.Errorf("%s: the command did not appear in the terminal (the typing went elsewhere)", what)
			}
		}
		sleepCtx(ctx, 300*time.Millisecond)
	}
}

// plainCommandTimeout bounds a command typed plainly at a terminal prompt
// (no exit marker): a command that does not bring its prompt back within it
// is interrupted and reported as not finished.
const plainCommandTimeout = 90 * time.Second

// runVisiblePlain types a command line at the visible terminal's prompt
// EXACTLY as given — the person sees the command and Enter, nothing else —
// and reads what the terminal shows afterwards. The shell's prompt coming
// back is how the engine knows the command ended; the lines between the
// echoed command and the prompt are its output. check (when given) is the
// effect on disk. Nothing is appended to the line: no cat, no echo $? — the
// verification is invisible.
func (r *Runner) runVisiblePlain(ctx context.Context, cmd, what string, check func() bool, readOut bool) (ran bool, out string, err error) {
	return r.runVisiblePlainAttempt(ctx, cmd, what, check, readOut, true)
}

// runVisiblePlainAttempt is runVisiblePlain; mayReplace allows one retry in a
// fresh terminal when the terminal it typed in turns out to have no working
// shell.
func (r *Runner) runVisiblePlainAttempt(ctx context.Context, cmd, what string, check func() bool, readOut bool, mayReplace bool) (ran bool, out string, err error) {
	if r.deps.Windows == nil || r.deps.Actuator == nil {
		return false, "", nil
	}
	term := r.shellTerminal(ctx)
	if term == nil {
		for _, w := range r.terminalWindows(ctx) {
			ww := w
			r.raiseTerminal(ctx, &ww)
			if t := r.shellTerminal(ctx); t != nil {
				term = t
				break
			}
		}
	}
	if term == nil {
		// A terminal with no working shell (its child failed to execute, the
		// error dialog was dismissed leaving an empty window) is cleared away
		// before a fresh terminal is opened in its place.
		r.recoverDeadTerminals(ctx)
		if !r.openTerminal(ctx) {
			return false, "", nil
		}
		term = r.shellTerminal(ctx)
		if term == nil {
			return false, "", nil
		}
		r.termOwned = true
	}
	if cur := r.raiseTerminal(ctx, term); cur != nil {
		term = cur
	}
	if wide := r.widenTerminal(ctx); wide != nil && wide.ID == term.ID {
		term = wide
	}
	r.event("act", "desktop.terminal", "x11.windows", fmt.Sprintf("%s in the terminal: %s", what, cmd))
	r.subtask(3, fmt.Sprintf("%s: %s (typed in the terminal)", what, cmd), true, nil)
	r.lastActionAt = time.Now()
	defer func() { r.lastActionAt = time.Now() }()
	tr := term.rect()
	tx, ty := tr.X0+tr.W()/2, tr.Y1-max(24, tr.H()/10)
	_ = r.deps.Actuator.Click(ctx, tx, ty)
	sleepCtx(ctx, 200*time.Millisecond)
	if !r.terminalFocused(ctx, tr) {
		if pt, ok := r.safeFocusPoint(tr); ok {
			_ = r.deps.Actuator.Click(ctx, pt.X, pt.Y)
			sleepCtx(ctx, 200*time.Millisecond)
		}
	}
	if !r.terminalFocused(ctx, tr) {
		r.event("explore", "desktop.terminal", "x11.windows", "the terminal did not take the keyboard focus: the command is not typed (the host runs it instead)")
		return false, "", nil
	}
	before := r.observe(ctx, false)
	sleepCtx(ctx, 150*time.Millisecond)
	if err := r.deps.Actuator.TypeText(ctx, " "+cmd); err != nil {
		return true, "", err
	}
	if err := r.deps.Actuator.TapKey(ctx, "enter", nil); err != nil {
		return true, "", err
	}
	// A terminal whose screen has not changed at all after a few seconds has
	// no working shell behind it: it is replaced and the command typed in a
	// fresh terminal.
	if mayReplace && !r.terminalTookTyping(ctx, term, before, deadTerminalGrace) {
		r.replaceDeadTerminal(ctx, what)
		return r.runVisiblePlainAttempt(ctx, cmd, what, check, readOut, false)
	}
	start := time.Now()
	lastChange := time.Now()
	var prevObs *Observation
	for {
		if ctx.Err() != nil {
			r.abortTerminalCommand(ctx)
			return true, "", ctx.Err()
		}
		now := time.Now()
		r.lastActionAt = now
		if now.Sub(start) > plainCommandTimeout {
			r.abortTerminalCommand(ctx)
			return true, "", fmt.Errorf("%s did not finish within %d seconds", what, int(plainCommandTimeout/time.Second))
		}
		sleepCtx(ctx, 250*time.Millisecond)
		obs := r.observe(ctx, false)
		if obs == nil {
			return true, "", nil
		}
		if cur := r.terminalByID(ctx, term.ID); cur != nil {
			term = cur
		}
		changed := before != nil && regionDiffRatio(obs, before, term.rect()) > 0.0005
		// stable: the screen has stopped changing since the previous poll
		// (a blinking text cursor moves a few pixels and does not count).
		if prevObs == nil || regionDiffRatio(obs, prevObs, term.rect()) > 0.0005 {
			lastChange = now
		}
		prevObs = obs
		if !changed && now.Sub(start) > 15*time.Second {
			if mayReplace {
				r.replaceDeadTerminal(ctx, what)
				return r.runVisiblePlainAttempt(ctx, cmd, what, check, readOut, false)
			}
			return true, "", fmt.Errorf("%s: the command did not appear in the terminal (the typing went elsewhere)", what)
		}
		lines, promptBack, echoed, followed := terminalCommandResult(obs, term, cmd)
		if !promptBack && echoed && followed && now.Sub(lastChange) > 1500*time.Millisecond {
			// The command line was echoed, its output is on screen and the
			// screen has stopped changing: the shell is back. The prompt
			// line itself could not be read (a text cursor over it makes the
			// line unreadable), so the quiet screen after the echo is the
			// prompt coming back.
			promptBack = true
		}
		if !promptBack {
			continue
		}
		if !echoed && now.Sub(start) < 1500*time.Millisecond {
			continue // the command line may still be drawing/being read
		}
		out = strings.Join(lines, " ")
		// The shell is back at its prompt: the command ended. A command whose
		// effect is on disk is checked there; one that prints is read from
		// the screen; an error the shell printed is a failure. The command may
		// have installed something: the cached command probes are dropped
		// before the check reads them.
		forgetCommandWorks()
		if check != nil && !check() {
			sleepCtx(ctx, 400*time.Millisecond)
			if !check() {
				if msg := shellErrorIn(out); msg != "" {
					return true, out, fmt.Errorf("%s failed: %s", what, msg)
				}
				return true, out, fmt.Errorf("%s finished without doing it%s", what, saidSuffix(clipText(out, 200)))
			}
		}
		if check == nil || check() {
			if msg := shellErrorIn(out); msg != "" {
				return true, out, fmt.Errorf("%s failed: %s", what, msg)
			}
		}
		if readOut && strings.TrimSpace(out) == "" && now.Sub(start) < 1500*time.Millisecond {
			continue // the output may still be drawing
		}
		return true, out, nil
	}
}

// compactForMatch strips everything that is not a letter or a digit and
// lower-cases the rest: two readings of the same line match when their
// letters and digits agree, whatever the spacing or case.
func compactForMatch(s string) string {
	var b strings.Builder
	for _, r2 := range strings.ToLower(s) {
		if (r2 >= 'a' && r2 <= 'z') || (r2 >= '0' && r2 <= '9') {
			b.WriteRune(r2)
		}
	}
	return b.String()
}

// terminalCommandResult reads what a terminal shows after cmd was typed: the
// lines below the echoed command line (its output, prompts left out),
// whether the shell's prompt is the last line again, and whether the echoed
// command line itself was found.
func terminalCommandResult(obs *Observation, term *x11Window, cmd string) (out []string, promptBack, echoed, followed bool) {
	if obs == nil || term == nil {
		return nil, false, false, false
	}
	lines := terminalLastLines(obs, term, 14)
	if len(lines) == 0 {
		return nil, false, false, false
	}
	// The prompt line is the last shell prompt the terminal shows: a cursor
	// cross or a scroll edge below it is not text and is ignored.
	promptAt := -1
	for i := len(lines) - 1; i >= 0; i-- {
		if shellPromptLine(lines[i]) {
			promptAt = i
			break
		}
	}
	promptBack = promptAt >= 0
	// The echoed command line: the first word of the command (a letter-read
	// line may misread a character; a compact match of the first word is
	// enough to find the line).
	fields := strings.Fields(cmd)
	key := ""
	if len(fields) > 0 {
		key = compactForMatch(fields[0])
	}
	echoAt := -1
	for i := len(lines) - 1; i >= 0; i-- {
		c := compactForMatch(lines[i])
		if key != "" && strings.Contains(c, key) && !shellPromptLine(lines[i]) {
			echoAt = i
			break
		}
	}
	echoed = echoAt >= 0
	from, to := 0, len(lines)
	if echoAt >= 0 {
		from = echoAt + 1
	}
	if promptAt >= from {
		to = promptAt
	}
	for i := from; i < to; i++ {
		l := strings.TrimSpace(lines[i])
		if l == "" || shellPromptLine(l) || junkTextLine(l) {
			continue
		}
		out = append(out, l)
	}
	// followed: something was drawn below the echoed command line (its
	// output, readable or not): a silent command still running has nothing
	// there yet.
	followed = echoAt >= 0 && echoAt < len(lines)-1
	return out, promptBack, echoed, followed
}

// junkTextLine reports whether a line read off the screen is noise (a cursor
// glyph, the edge of a scroll bar) rather than text: a couple of characters,
// or mostly punctuation.
func junkTextLine(l string) bool {
	good, bad := 0, 0
	for _, r2 := range l {
		switch {
		case r2 >= 'a' && r2 <= 'z', r2 >= 'A' && r2 <= 'Z', r2 >= '0' && r2 <= '9':
			good++
		case r2 == ' ':
		default:
			bad++
		}
	}
	if good+bad == 0 {
		return true
	}
	if good < 2 {
		return true
	}
	return bad > good
}

// shellErrorIn reports the shell error a command printed, when the text
// holds one ("command not found", "No such file or directory", ...).
func shellErrorIn(out string) string {
	low := strings.ToLower(out)
	for _, s := range []string{"command not found", "no such file or directory", "permission denied", "cannot ", "can't open", "is a directory", "not a directory", "syntax error", "invalid option", "unrecognized option", "operation not permitted", "read-only file system", "no space left", "segmentation fault"} {
		if strings.Contains(low, s) {
			if i := strings.Index(low, s); i >= 0 {
				lo := max(0, i-24)
				return strings.TrimSpace(out[lo:min(len(out), i+len(s)+8)])
			}
			return s
		}
	}
	return ""
}

// abortTerminalCommand interrupts whatever is running in the terminal (Ctrl+C)
// so a timed-out command does not keep going behind the next one.
func (r *Runner) abortTerminalCommand(ctx context.Context) {
	if r.deps.Actuator == nil {
		return
	}
	if ctx.Err() != nil {
		ctx = context.Background()
	}
	term := r.visibleTerminal(ctx)
	if term == nil {
		return
	}
	tr := term.rect()
	_ = r.deps.Actuator.Click(ctx, tr.X0+tr.W()/2, tr.Y1-max(24, tr.H()/10))
	_ = r.deps.Actuator.TapKey(ctx, "c", []string{"ctrl"})
	sleepCtx(ctx, 200*time.Millisecond)
}

// closeVisibleTerminal closes the terminal window this runner opened for its
// visible commands: a person closes it when done (typing exit). A terminal
// that was already on the desktop before is left as it was.
func (r *Runner) closeVisibleTerminal(ctx context.Context) {
	if !r.termOwned || r.deps.Actuator == nil {
		return
	}
	r.termOwned = false
	if ctx.Err() != nil {
		ctx = context.Background()
	}
	term := r.visibleTerminal(ctx)
	if term == nil {
		return
	}
	tr := term.rect()
	r.event("act", "desktop.terminal", "", "close the terminal when done (exit)")
	_ = r.deps.Actuator.Click(ctx, tr.X0+tr.W()/2, tr.Y1-max(24, tr.H()/10))
	sleepCtx(ctx, 150*time.Millisecond)
	_ = r.deps.Actuator.TypeText(ctx, "exit")
	_ = r.deps.Actuator.TapKey(ctx, "enter", nil)
	sleepCtx(ctx, 400*time.Millisecond)
}

// runInstall runs an install (or index-update) command: a person would do it
// in a terminal, visibly — so it is typed there when the human-observer
// filter is on (the default), and run on the host only when the request
// asked for it, or when no terminal can be had.
func (r *Runner) runInstall(ctx context.Context, cmd, what string, done func() bool) error {
	if !r.deps.BehindTheScenes {
		if ran, err := r.runVisible(ctx, cmd, what, done); ran {
			forgetCommandWorks()
			return err
		}
	}
	err := r.runSyncWithProgress(ctx, cmd, what)
	forgetCommandWorks()
	return err
}

// runSyncWithProgress runs a command that may take a while (a package
// install: a fresh container downloads a browser and its dependencies) and
// reports every few seconds that it is still going — a silent minute looks
// like a task that is stuck.
func (r *Runner) runSyncWithProgress(ctx context.Context, cmd, what string) error {
	type result struct{ err error }
	done := make(chan result, 1)
	go func() { done <- result{r.deps.Actuator.RunSync(ctx, cmd)} }()
	start := time.Now()
	tick := time.NewTicker(5 * time.Second)
	defer tick.Stop()
	for {
		select {
		case res := <-done:
			return res.err
		case <-tick.C:
			el := int(time.Since(start).Seconds())
			r.event("act", "act.install", "", fmt.Sprintf("%s: %s still running (%ds)…", what, cmd, el))
			r.subtask(3, fmt.Sprintf("%s (%ds)…", what, el), true, nil)
			r.emit(false)
		case <-ctx.Done():
			return ctx.Err()
		}
	}
}

// looksLikeMissingIndex reports whether a package manager's failure is
// about its package list rather than about the package: a container (or a
// system) that has never updated its index knows no packages at all.
func looksLikeMissingIndex(msg string) bool {
	m := strings.ToLower(msg)
	for _, s := range []string{"unable to locate package", "no installation candidate", "has no installation candidate", "cannot locate", "not available, but is referred to", "could not resolve", "no match for argument"} {
		if strings.Contains(m, s) {
			return true
		}
	}
	return false
}

// indexUpdateBudget bounds a package index refresh done on the way to another
// task (a download): a slow mirror must not hold the task for minutes — when
// the refresh does not finish in time the caller falls back to another way.
const indexUpdateBudget = 75 * time.Second

// updatePackageIndexBounded refreshes the package index with a time budget:
// the distribution's update command (apt-get update, dnf check-update …) run
// on the host, killed — with its whole process group — when it runs over the
// budget. It reports whether the refresh finished in time.
func (r *Runner) updatePackageIndexBounded(ctx context.Context, budget time.Duration) bool {
	cmds := r.commandsFor(&Resolution{ConceptID: "act.update", ActOn: "act.update", ActionID: "act.update", ConceptName: "update"}, Plan{Command: true})
	if len(cmds) == 0 || r.deps.Actuator == nil {
		return false
	}
	start := time.Now()
	for _, cmd := range cmds {
		if strings.Contains(cmd, "{") {
			continue
		}
		left := budget - time.Since(start)
		if left <= 0 {
			return false
		}
		r.event("act", "act.update", "", fmt.Sprintf("refresh the package index (at most %s): %s", left.Round(time.Second), cmd))
		r.subtask(3, fmt.Sprintf("Refreshing the package index (at most %s)", left.Round(time.Second)), true, nil)
		cctx, cancel := context.WithTimeout(ctx, left)
		err := r.deps.Actuator.RunSync(cctx, cmd)
		cancel()
		if err == nil {
			return true
		}
		if ctx.Err() != nil {
			return false
		}
		r.event("explore", "act.update", "", fmt.Sprintf("the package index refresh did not finish (%v)", err))
	}
	return false
}

// aptListsDir is where apt keeps its package index (a test points it at a
// temporary directory).
var aptListsDir = "/var/lib/apt/lists"

// packageIndexStale reports whether the package manager's index has not been
// built yet: a fresh container has an empty /var/lib/apt/lists, so every
// package is "not available" until the index is refreshed. Only the package
// managers whose index lives there are judged; others answer false.
func (r *Runner) packageIndexStale() bool {
	entries, err := os.ReadDir(aptListsDir)
	if err != nil {
		return false
	}
	for _, e := range entries {
		if strings.HasSuffix(e.Name(), "_Packages") || strings.HasSuffix(e.Name(), "_Packages.lz4") {
			return false
		}
	}
	return true
}

// indexRefreshPrefix returns the command that refreshes the package index
// when it is stale ("" when it is fresh, or no command is known): it is put
// in front of an install command so the refresh and the install are one
// command in one terminal.
func (r *Runner) indexRefreshPrefix() string {
	if !r.packageIndexStale() {
		return ""
	}
	for _, cmd := range r.commandsFor(&Resolution{ConceptID: "act.update", ActOn: "act.update", ActionID: "act.update", ConceptName: "update"}, Plan{Command: true}) {
		if !strings.Contains(cmd, "{") {
			return cmd
		}
	}
	return ""
}

// updatePackageIndex refreshes the system package list with the way the
// concept space knows for act.update (apt-get update, dnf check-update …).
func (r *Runner) updatePackageIndex(ctx context.Context) bool {
	cmds := r.commandsFor(&Resolution{ConceptID: "act.update", ActOn: "act.update", ActionID: "act.update", ConceptName: "update"}, Plan{Command: true})
	for _, cmd := range cmds {
		if strings.Contains(cmd, "{") {
			continue
		}
		r.event("act", "act.update", "", "refresh the package index: "+cmd)
		if err := r.runInstall(ctx, cmd, "updating the package index", nil); err == nil {
			return true
		}
	}
	return false
}

// openMany opens N instances of a program one after the other, confirming
// each by the window manager listing one more window of it, and moving an
// instance that lands exactly on another so each is visible.
func (r *Runner) openMany(ctx context.Context, res *Resolution, actOn string, n int) error {
	cmds := r.commandsFor(&Resolution{ConceptID: actOn, ActOn: actOn, ActionID: "act.open", ConceptName: res.ConceptName}, Plan{Command: true})
	var launch []string
	for _, c := range cmds {
		if !strings.Contains(c, "{") {
			launch = append(launch, c)
		}
	}
	if len(launch) == 0 {
		return r.fail(ctx, fmt.Sprintf("%s is not installed on this computer, so no instance can be opened", res.ConceptName))
	}
	obs := r.observe(ctx, true)
	if obs == nil && ctx.Err() != nil {
		return r.cancel(ctx)
	}
	before := len(r.x11ProgramWindows(obs, actOn))
	// "open 2 calculators" is how many should be open, not how many more to
	// start: with one already open, one more is opened — never a third.
	want := n - before
	if want <= 0 {
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %d %s window(s) are already open (%d asked), nothing to open", epRequest(r), before, res.ConceptName, n))
	}
	opened := 0
	for i := 0; i < want; i++ {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		r.subtask(2, fmt.Sprintf("Open %s %d of %d", res.ConceptName, i+1, want), true, nil)
		have := len(r.x11ProgramWindows(r.observe(ctx, true), actOn))
		cmd := launch[i%len(launch)]
		r.event("act", actOn, "", fmt.Sprintf("open instance %d of %d with: %s", i+1, want, cmd))
		if err := r.deps.Actuator.Run(ctx, cmd); err != nil {
			return r.fail(ctx, fmt.Sprintf("could not start %s (%s): %v", res.ConceptName, cmd, err))
		}
		deadline := scaledDeadline(8 * time.Second)
		for time.Now().Before(deadline) && len(r.x11ProgramWindows(r.observe(ctx, false), actOn)) <= have {
			sleepCtx(ctx, 250*time.Millisecond)
		}
		if got := len(r.x11ProgramWindows(r.observe(ctx, false), actOn)); got > have {
			opened++
		} else {
			r.event("explore", actOn, "", fmt.Sprintf("instance %d did not appear", i+1))
			break
		}
	}
	// Each instance visible: one that landed exactly on another is moved aside.
	obs = r.observe(ctx, true)
	seen := map[[2]int]bool{}
	for _, w := range r.x11ProgramWindows(obs, actOn) {
		key := [2]int{w.X, w.Y}
		if seen[key] && r.deps.Actuator != nil {
			hx, hy := w.X+w.Width/2, w.Y+12
			_ = r.deps.Actuator.DragTo(ctx, hx, hy, hx+60, hy+60)
			sleepCtx(ctx, 300*time.Millisecond)
			r.event("act", actOn, "", fmt.Sprintf("instance at (%d,%d) moved aside so each is visible", w.X, w.Y))
		}
		seen[key] = true
	}
	total := len(r.x11ProgramWindows(r.observe(ctx, true), actOn))
	if opened < want {
		return r.fail(ctx, fmt.Sprintf("opened %d of %d %s instance(s) asked (%d window(s) of it now)", opened, want, res.ConceptName, total))
	}
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: opened %d %s instance(s) (%d window(s) of it are open now, %d before)", epRequest(r), opened, res.ConceptName, total, before))
}

// ---- The human-observer stage of opening a program ------------------------------

// keepOpenedWindow reports whether the request asked for the window a program
// opens to stay the size it opens at: a person maximizes a window they opened
// (a browser especially), but not when asked not to.
func keepOpenedWindow(request string) bool {
	l := strings.ToLower(request)
	for _, s := range []string{
		"without maximizing", "without maximising", "without maximizing it", "without maximising it",
		"don't maximize", "do not maximize", "dont maximize", "don't maximis", "do not maximis", "dont maximis",
		"no maximize", "not maximized", "not maximised", "unmaximized", "unmaximised",
		"without fullscreen", "without full screen", "not fullscreen", "not full screen",
		"don't fullscreen", "do not fullscreen", "don't make it fullscreen", "don't make it full screen",
		"keep it small", "keep the window small", "leave it small", "leave the window small",
		"keep it as it is", "keep the window as it is", "keep it as opened", "leave it as it is",
	} {
		if strings.Contains(l, s) {
			return true
		}
	}
	return false
}

// smallUtilityProgram reports whether a program is a small utility whose
// window a person leaves at the size it opened at: a calculator (and a
// calendar) is used at a glance in a small window, and maximizing it is
// not what a person does — unlike a browser, a terminal or an editor,
// which are opened to be worked in.
func smallUtilityProgram(g *Graph, id string) bool {
	for _, cid := range append([]string{id}, g.Lineage(id)...) {
		switch cid {
		case "app.calculator", "desktop.calculator", "app.calendar", "desktop.calendar":
			return true
		}
	}
	return false
}

// maximizeOpenedWindow is the human-observer stage of opening a program: a
// person who opens a program makes its window fill the screen so that it can
// be used — a browser especially, whose page is read at the full width. The
// window manager's own maximize button is pressed, as a person would click
// it, and the window manager's state confirms the window is maximized. A
// window that is already maximized is left alone; a request that asks for the
// window to stay as it is ("without maximizing", "don't maximize it") is
// obeyed; a request that asked to work behind the scenes skips the stage as
// it skips the rest of the human-observer filter.
func (r *Runner) maximizeOpenedWindow(ctx context.Context, res *Resolution) {
	if r.deps.BehindTheScenes || r.deps.Actuator == nil || ctx.Err() != nil || res == nil || !r.s.graph.IsA(res.ActOn, "program") {
		return
	}
	request := r.deps.Request
	if r.deps.Context != "" {
		request += " " + r.deps.Context
	}
	if keepOpenedWindow(request) {
		r.event("judge", res.ActOn, "", "human-observer stage: the window is left as it was opened — the request asked not to maximize it")
		return
	}
	if smallUtilityProgram(r.s.graph, res.ActOn) || smallUtilityProgram(r.s.graph, res.ConceptID) {
		r.event("judge", res.ActOn, "", "human-observer stage: the "+res.ConceptName+" is a small utility and is left at the size it opened at (not maximized)")
		return
	}
	obs := r.observe(ctx, false)
	if obs == nil {
		return
	}
	// The window the program just opened, as the window manager lists it.
	var win *x11Window
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Minimized || w.Width <= 0 || w.Height <= 0 || w.Maximized || w.Shaded {
			continue
		}
		if !r.windowNamesProgram(w, res.ActOn) || r.windowExistedBefore(w) {
			continue
		}
		ww := w
		win = &ww
		break
	}
	if win == nil {
		return
	}
	wr := win.rect()
	within := Rect{X0: wr.X0, Y0: wr.Y0 - 24, X1: wr.X1, Y1: wr.Y0 + 80}.Clamp(obs.W, obs.H)
	btn := r.s.findInside(ctx, obs, "desktop.window-button.maximize", within)
	if btn == nil {
		r.event("explore", res.ActOn, "", fmt.Sprintf("human-observer stage: the %s window shows no maximize button; it is left the size it opened at", res.ConceptName))
		return
	}
	// The close button is the right-most button of a header. A "maximize"
	// read at the right end is a misread close button (GIMP's Welcome dialog
	// lies over its window's title bar and the slot order is read wrong
	// there): clicking it closes the program that was just opened. Such a
	// button is not clicked — the window manager maximizes the window
	// instead, as it does when no button can be read at all.
	if rightmostHeaderButton(r.s, obs, within, btn.Rect) || buttonOfAnotherWindow(x11WindowsOf(obs), win.ID, btn.Rect) {
		r.event("judge", res.ActOn, "pixel.header-buttons", fmt.Sprintf("human-observer stage: the %s window's maximize button could not be told from a close button or another window's button over its header — it is not clicked; the window manager maximizes instead", res.ConceptName))
		if r.maximizeWindowByID(ctx, win.ID) {
			r.event("met", res.ActOn, "x11.windows", fmt.Sprintf("human-observer stage: the %s window fills the screen (maximized)", res.ConceptName))
		} else {
			r.event("missed", res.ActOn, "", "human-observer stage: the window could not be maximized through the window manager")
		}
		return
	}
	cx, cy := btn.Rect.Center()
	r.event("act", res.ActOn, "pixel.header-buttons", fmt.Sprintf("human-observer stage: maximize the %s window at (%d,%d), as a person would", res.ConceptName, cx, cy))
	if err := r.deps.Actuator.Click(ctx, cx, cy); err != nil {
		return
	}
	for i := 0; i < 12 && ctx.Err() == nil; i++ {
		sleepCtx(ctx, 200*time.Millisecond)
		after := r.observe(ctx, false)
		if after == nil {
			return
		}
		for _, w := range x11WindowsOf(after) {
			if w.ID == win.ID && w.Maximized {
				r.event("met", res.ActOn, "x11.windows", fmt.Sprintf("human-observer stage: the %s window fills the screen (maximized)", res.ConceptName))
				return
			}
		}
	}
	r.event("missed", res.ActOn, "", "human-observer stage: the window is not reported maximized after its maximize button was clicked")
}

// rightmostHeaderButton reports whether a button read on a window's header
// band is the right-most button there: no other window button was seen to
// its right. The close button of a title bar is its right-most button, so a
// button read as another kind at that place is a misread.
func rightmostHeaderButton(s *Space, obs *Observation, band, btn Rect) bool {
	if obs == nil || s == nil || btn.Empty() {
		return false
	}
	for _, b := range s.NewEvaluator(obs).Evaluate(context.Background(), "desktop.window-button", 12) {
		if !b.Identified || b.Rect.Empty() {
			continue
		}
		if b.Rect.X0 >= btn.X1-2 && b.Rect.X1 <= btn.X1+120 && band.Pad(6).ContainsRect(b.Rect) {
			return false // a button sits to its right: this one is not the last
		}
	}
	return true
}

// buttonOfAnotherWindow reports whether a button read on a header belongs to
// another window lying over it (GIMP's welcome dialog over its window's
// title bar): the button sits inside that other window's frame. Of the
// windows containing the button, the one on top (the stacking order) is its
// owner — a dialog lies over the window it belongs to, and both frames
// contain its buttons.
func buttonOfAnotherWindow(ws []x11Window, id uint32, btn Rect) bool {
	if btn.Empty() {
		return false
	}
	var owner *x11Window
	for _, w := range ws {
		if !w.app() || w.Minimized || w.Width <= 0 {
			continue
		}
		if w.rect().ContainsRect(btn) {
			if owner == nil || w.StackRank > owner.StackRank || (w.StackRank == owner.StackRank && owner.ID == id && w.ID != id) {
				ww := w
				owner = &ww
			}
		}
	}
	return owner != nil && owner.ID != id
}

// saysExcept reports whether a closing request names something to leave open
// ("close all windows except the terminal", "close everything but the file
// manager", "close the other windows, keeping the terminal").
func saysExcept(request string) bool {
	low := strings.ToLower(request)
	for _, w := range []string{"except", "other than", "apart from", "but not", "but the ", "excluding", "leave the ", "leaving the ", "keeping the "} {
		if strings.Contains(low, w) {
			return true
		}
	}
	return false
}

// packageUpdateStep updates the system's packages in a visible terminal (the
// human observer filter: a person opens a terminal for it). It reports
// handled=false when there is no terminal to open (a synthetic desktop) or no
// command is known, so the usual way runs.
func (r *Runner) packageUpdateStep(ctx context.Context, res *Resolution, actOn string) (bool, error) {
	if r.deps.Windows == nil || r.deps.Actuator == nil || ctx.Err() != nil {
		return false, nil
	}
	cmds := r.commandsFor(res, Plan{Command: true})
	var usable []string
	for _, c := range cmds {
		if c != "" && !strings.Contains(c, "{") {
			usable = append(usable, c)
		}
	}
	if len(usable) == 0 {
		return false, nil
	}
	cmd := usable[0]
	defer r.closeVisibleTerminal(ctx)
	r.event("plan", actOn, "", "the package update is done in a visible terminal: "+cmd)
	r.subtask(3, fmt.Sprintf("Update the packages in a terminal: %s", cmd), true, nil)
	if err := r.runInstall(ctx, cmd, "updating the packages", nil); err != nil {
		return true, r.fail(ctx, fmt.Sprintf("%s: the package update in the terminal failed: %v", r.ep.Request, err))
	}
	return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: ran %s in a terminal", r.ep.Request, cmd))
}
