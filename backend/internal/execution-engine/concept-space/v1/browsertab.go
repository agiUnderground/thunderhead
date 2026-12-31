package conceptspace

import (
	"context"
	"fmt"
	"sort"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- Closing a browser tab ---------------------------------------------------
//
// A browser tab is closed the way a person does it: the browser window is
// brought forward, its tab strip is picked, and the tab is closed with its
// key (Ctrl+W) or its close button. The tab strip is read again from the
// pixels afterwards: the tab is gone only when the strip shows fewer tabs
// (or the last tab took the window with it). A click that changed nothing,
// or a key that did nothing, is never reported as success.

// closingBrowserTab reports whether the request closes a browser tab: the
// tab concept of a browser (not a window's tab control and not the window
// itself), by "close tab" (act.close-tab) or "close" on the browser tab.
func (r *Runner) closingBrowserTab(res *Resolution, actOn string) bool {
	if res == nil {
		return false
	}
	if res.ActionID != "act.close" && res.ActionID != "act.close-tab" {
		return false
	}
	return actOn == "browser.tab" || actOn == "net.browser-tab" || r.s.graph.IsA(actOn, "browser.tab")
}

// browserWindows returns the visible browser windows of a frame: the windows
// the window manager names as a browser (Firefox, Falkon, Chromium…).
func (r *Runner) browserWindows(obs *Observation) []x11Window {
	var out []x11Window
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Minimized || w.Width < 400 || w.Height < 240 {
			continue
		}
		name := programNamedBy(r.s.graph, w)
		if name == "" || !r.s.graph.IsA(name, "desktop.web-browser") {
			continue
		}
		out = append(out, w)
	}
	return out
}

// browserTabRects reads the tab labels of one browser window from a frame's
// pixels: the browser chrome prober runs on this observation and the tabs
// found inside the window are returned.
func (r *Runner) browserTabRects(ctx context.Context, obs *Observation, wr Rect) []Rect {
	if obs == nil || wr.Empty() {
		return nil
	}
	_ = r.s.ensureEvidence(ctx, obs, "browser.tab", 0)
	// The tab strip row, when the prober found it: only labels inside it
	// count as tabs (a stray label elsewhere in the window is not a tab).
	var bars []Rect
	for _, b := range obs.Evidence("browser.tab-bar") {
		if b.Conf >= 0.4 && !b.Rect.Empty() {
			cx, cy := b.Rect.Center()
			if wr.ContainsPoint(cx, cy) && b.Rect.Overlaps(wr) {
				bars = append(bars, b.Rect)
			}
		}
	}
	inBars := func(r Rect) bool {
		if len(bars) == 0 {
			return true
		}
		cx, cy := r.Center()
		for _, b := range bars {
			if b.Pad(4).ContainsPoint(cx, cy) {
				return true
			}
		}
		return false
	}
	// The browser chrome prober reads the tab strip itself (one label per
	// tab); a text label that merely names "tab" (another prober's reading) is
	// only used when the strip itself was not read.
	ev := obs.Evidence("browser.tab")
	own := make([]*Evidence, 0, len(ev))
	for _, e := range ev {
		if e.ProberID == "pixel.browser" {
			own = append(own, e)
		}
	}
	if len(own) > 0 {
		ev = own
	}
	var rects []Rect
	seen := map[Rect]bool{}
	for _, e := range ev {
		if e.Conf < 0.4 || e.Rect.Empty() || seen[e.Rect] {
			continue
		}
		cx, cy := e.Rect.Center()
		if !wr.ContainsPoint(cx, cy) || !wr.ContainsRect(e.Rect) || !inBars(e.Rect) {
			continue
		}
		// A reading wider than half the window or taller than a tab is the
		// whole tab row merged into one line (or the window's title bar),
		// not one tab.
		if e.Rect.W() > wr.W()/2 || e.Rect.H() > 40 {
			continue
		}
		seen[e.Rect] = true
		rects = append(rects, e.Rect)
	}
	// Two readings of the same tab (the browser prober's tab label and a text
	// label that merely names "tab") overlap: they are one tab. Pieces of one
	// title a few pixels apart ("Search - Wikipedia" read in two) are one tab
	// too — a tab is separated from the next by its close mark and the next
	// tab's favicon.
	sort.SliceStable(rects, func(i, j int) bool { return rects[i].X0 < rects[j].X0 })
	var out []Rect
	for _, r := range rects {
		if n := len(out); n > 0 && r.Y0 < out[n-1].Y1 && r.Y1 > out[n-1].Y0 && r.X0-out[n-1].X1 <= 24 {
			out[n-1] = Rect{X0: min(out[n-1].X0, r.X0), Y0: min(out[n-1].Y0, r.Y0), X1: max(out[n-1].X1, r.X1), Y1: max(out[n-1].Y1, r.Y1)}
			continue
		}
		out = append(out, r)
	}
	return out
}

// focusBrowserWindow gives the browser window keyboard focus before the key
// is sent: by clicking a tab of its strip (a tab label is safe — the close
// "x" is a small mark of its own) or its title bar, never a window button.
func (r *Runner) focusBrowserWindow(ctx context.Context, w x11Window, tabs []Rect) {
	if w.Active || r.deps.Actuator == nil {
		return
	}
	wr := w.rect()
	cx, cy := wr.X0+wr.W()/3, wr.Y0+min(14, max(6, wr.H()/16))
	// The empty strip right of the new-tab "+" focuses the window without
	// switching to whichever tab lies under the pointer.
	if bx, by, ok := r.browserFocusSpot(ctx, wr); ok {
		cx, cy = bx, by
	} else if len(tabs) > 0 {
		cx, cy = tabs[len(tabs)-1].Center()
	}
	// The cursor goes into the window first; a click lands where the pointer is.
	_ = r.deps.Actuator.MoveTo(ctx, cx, cy)
	sleepCtx(ctx, 80*time.Millisecond)
	if err := r.deps.Actuator.Click(ctx, cx, cy); err == nil {
		r.event("act", "browser.window", "x11.windows", fmt.Sprintf("focused the browser window at (%d,%d)", cx, cy))
		sleepCtx(ctx, 120*time.Millisecond)
	}
}

// closeBrowserTab closes a tab of the browser on screen and confirms it: the
// browser window is focused, Ctrl+W is sent to it, and the tab strip is
// measured again from the pixels until it shows fewer tabs (or the last tab
// took the window away). The tab still being there is a failure.
func (r *Runner) closeBrowserTab(ctx context.Context, res *Resolution) error {
	r.setPhase(PhaseObserve)
	r.subtask(2, "Observe the browser's tab strip", true, nil)
	obs := r.observe(ctx, true)
	if obs == nil {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		return r.fail(ctx, "close browser tab did not succeed: the screen could not be captured")
	}
	r.dismissSessionDialog(ctx)
	wins := r.browserWindows(obs)
	if len(wins) == 0 {
		return r.fail(ctx, "close browser tab did not succeed: no browser window is open to close a tab in")
	}
	// The browser to act on: the active one (the browser the person is
	// looking at), else the one with the most tabs on its strip.
	type cand struct {
		w    x11Window
		tabs []Rect
	}
	var best *cand
	for _, w := range wins {
		c := cand{w: w, tabs: r.browserTabRects(ctx, obs, w.rect())}
		if best == nil {
			best = &c
			continue
		}
		switch {
		case c.w.Active && !best.w.Active:
			best = &c
		case c.w.Active == best.w.Active && len(c.tabs) > len(best.tabs):
			best = &c
		}
	}
	w := best.w
	tabsBefore := best.tabs
	titleBefore := w.Title
	r.event("observe", "browser.tab", "pixel.browser", fmt.Sprintf("browser window %q has %d tab(s) on its strip", w.Title, len(tabsBefore)))
	r.subtask(2, fmt.Sprintf("Close a tab of %s (%d tab(s) on its strip)", w.Title, len(tabsBefore)), true, nil)

	// The browser window gets the keyboard focus, then the tab is closed with
	// the key every browser binds to it.
	r.setPhase(PhaseAct)
	r.focusBrowserWindow(ctx, w, tabsBefore)
	actStart := time.Now()
	if err := r.deps.Actuator.TapKey(ctx, "w", []string{"ctrl"}); err != nil {
		return r.fail(ctx, fmt.Sprintf("close browser tab did not succeed: ctrl+w could not be sent: %v", err))
	}
	r.event("act", "browser.tab", "", fmt.Sprintf("sent ctrl+w to %s to close the current tab (%d tab(s) before)", w.Title, len(tabsBefore)))
	r.s.Memory().RecordAction("browser.tab", "browser tab", "ctrl+w to close the current tab")
	r.ep.Attempts = append(r.ep.Attempts, Attempt{Index: 1, Rect: w.rect(), ActionID: "act.key", At: actStart, PlanEdge: "human:ctrl+w", Goal: "act.close-tab", ConceptID: "browser.tab"})

	exp := &ExpectationState{ConceptID: "browser.tab", ConceptName: "browser tab closed", Relation: "tab-closed", MinMs: 150, MaxMs: 4000, Status: "waiting"}
	r.ep.Expectations = []*ExpectationState{exp}
	r.event("expect", "browser.tab", "", "browser tab closed (the tab strip shows fewer tabs) in 0.2–4.0s", exp.MinMs, exp.MaxMs, 0)
	r.setPhase(PhaseVerify)
	r.subtask(4, "Verify the browser tab closed (tab strip re-measured)", true, nil)

	deadline := time.Now().Add(time.Duration(exp.MaxMs) * time.Millisecond)
	lastCount, lastTitle := len(tabsBefore), titleBefore
	sleepCtx(ctx, 250*time.Millisecond)
	for ctx.Err() == nil {
		obs2 := r.observe(ctx, true)
		if obs2 == nil {
			break
		}
		var cur *x11Window
		for _, w2 := range x11WindowsOf(obs2) {
			if w2.ID == w.ID && !w2.Minimized {
				c2 := w2
				cur = &c2
				break
			}
		}
		if cur == nil {
			// The last tab closed the window with it: the tab is gone.
			exp.Status = "met"
			exp.ActualMs = time.Since(actStart).Milliseconds()
			r.event("met", "browser.tab", "x11.windows", fmt.Sprintf("the browser window closed with its last tab (%s): the tab is gone", w.Title), exp.MinMs, exp.MaxMs, exp.ActualMs)
			r.subtask(4, "The browser tab closed (the window closed with its last tab)", false, nil)
			r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", "the tab closed with the browser's last tab", exp.ActualMs)
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("close browser tab: ctrl+w closed the tab; the browser window closed with its last tab (%s) after %dms", w.Title, exp.ActualMs))
		}
		tabsAfter := r.browserTabRects(ctx, obs2, cur.rect())
		lastCount, lastTitle = len(tabsAfter), cur.Title
		switch {
		case len(tabsBefore) > 0 && len(tabsAfter) > 0 && len(tabsAfter) < len(tabsBefore):
			exp.Status = "met"
			exp.ActualMs = time.Since(actStart).Milliseconds()
			exp.Posterior = 0.95
			r.event("met", "browser.tab", "pixel.browser", fmt.Sprintf("the tab strip shows %d tab(s) now, %d before: the tab closed", len(tabsAfter), len(tabsBefore)), exp.MinMs, exp.MaxMs, exp.ActualMs)
			r.subtask(4, fmt.Sprintf("The browser tab closed (%d → %d tabs)", len(tabsBefore), len(tabsAfter)), false, nil)
			r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", fmt.Sprintf("tab closed: the tab strip shows %d tab(s) instead of %d", len(tabsAfter), len(tabsBefore)), exp.ActualMs)
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("close browser tab: ctrl+w closed the tab; the tab strip shows %d tab(s) instead of %d after %dms", len(tabsAfter), len(tabsBefore), exp.ActualMs))
		case cur.Title != "" && cur.Title != titleBefore:
			// The window title names another page now: the active tab closed
			// and the next one is shown (the strip's own count may miss the
			// active tab's label, which is drawn on the tab's white face).
			exp.Status = "met"
			exp.ActualMs = time.Since(actStart).Milliseconds()
			exp.Posterior = 0.85
			r.event("met", "browser.tab", "x11.windows", fmt.Sprintf("the browser window title changed to %q (was %q): the active tab closed", cur.Title, titleBefore), exp.MinMs, exp.MaxMs, exp.ActualMs)
			r.subtask(4, "The browser tab closed (the window title names another page)", false, nil)
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("close browser tab: ctrl+w closed the tab; the browser now shows %q after %dms", cur.Title, exp.ActualMs))
		}
		if time.Now().After(deadline) {
			break
		}
		sleepCtx(ctx, 250*time.Millisecond)
	}
	if ctx.Err() != nil {
		return r.cancel(ctx)
	}
	exp.Status = "missed"
	exp.ActualMs = time.Since(actStart).Milliseconds()
	why := fmt.Sprintf("the browser still shows %d tab(s) after ctrl+w (was %d): the tab did not close", lastCount, len(tabsBefore))
	if len(tabsBefore) == 0 && lastCount == 0 {
		why = fmt.Sprintf("the browser's tab strip could not be read before or after ctrl+w (window title %q): the tab close cannot be confirmed", lastTitle)
	}
	r.event("missed", "browser.tab", "", why, exp.MinMs, exp.MaxMs, exp.ActualMs)
	r.subtask(4, why, false, nil)
	r.event("judge", "browser.tab", "", whatDidNotHappen(why))
	return r.fail(ctx, "close browser tab did not succeed: "+why)
}

// closeBrowserTabs closes several tabs of the browser on screen ("close
// previous three tabs"): how many tabs the strip has is read from the
// pixels, then the tabs are closed one at a time and the strip is measured
// again after each close — a tab that does not disappear is a failure, never
// reported as closed. "previous" tabs are the ones before the active tab:
// the leftmost remaining tab is chosen and closed, keeping the last one.
func (r *Runner) closeBrowserTabs(ctx context.Context, res *Resolution, n int, previous bool) error {
	if n < 1 {
		n = 1
	}
	r.setPhase(PhaseObserve)
	obs := r.observe(ctx, true)
	if obs == nil {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		return r.fail(ctx, "close browser tabs did not succeed: the screen could not be captured")
	}
	r.dismissSessionDialog(ctx)
	wins := r.browserWindows(obs)
	if len(wins) == 0 {
		return r.fail(ctx, "close browser tabs did not succeed: no browser window is open to close tabs in")
	}
	best := wins[0]
	bestTabs := r.browserTabRects(ctx, obs, best.rect())
	for _, w := range wins[1:] {
		tabs := r.browserTabRects(ctx, obs, w.rect())
		if (w.Active && !best.Active) || (w.Active == best.Active && len(tabs) > len(bestTabs)) {
			best, bestTabs = w, tabs
		}
	}
	if len(bestTabs) == 0 {
		// The strip could not be read: one tab can still be closed by Ctrl+W.
		return r.closeBrowserTab(ctx, res)
	}
	w := best
	tabsBefore := len(bestTabs)
	want := n
	if previous && want > tabsBefore-1 {
		want = tabsBefore - 1 // the active tab is not one of the previous ones
	}
	if want > tabsBefore {
		want = tabsBefore
	}
	if want < 1 {
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: the browser has %d tab(s) on its strip and the active one is the first: no previous tab to close", epRequest(r), tabsBefore))
	}
	r.event("observe", "browser.tab", "pixel.browser", fmt.Sprintf("browser window %q has %d tab(s) on its strip; closing %d %s tab(s)", w.Title, tabsBefore, want, map[bool]string{true: "previous", false: "active"}[previous]))
	r.subtask(2, fmt.Sprintf("Close %d tab(s) of %s (%d tab(s) on its strip)", want, w.Title, tabsBefore), true, nil)
	closed := 0
	why := ""
	for i := 0; i < want; i++ {
		cur := r.observe(ctx, true)
		if cur == nil {
			if ctx.Err() != nil {
				return r.cancel(ctx)
			}
			why = "the screen could not be read while closing tabs"
			break
		}
		var win *x11Window
		for _, w2 := range x11WindowsOf(cur) {
			if w2.ID == w.ID && !w2.Minimized {
				c := w2
				win = &c
				break
			}
		}
		if win == nil {
			// The last tab took the window with it: the rest are gone too.
			closed = want
			break
		}
		tabsNow := r.browserTabRects(ctx, cur, win.rect())
		if previous && len(tabsNow) <= 1 {
			break // only the active tab is left
		}
		if previous && len(tabsNow) > 1 {
			// The tab before the active one: click its label to show it, then
			// close the tab shown (Ctrl+W never closes the last remaining one
			// when a previous tab was asked for). The click lands on the left
			// part of the label: a tab's own close mark ("x") sits at its right
			// end, and a click there closes that tab instead of showing it —
			// then Ctrl+W would close a second tab.
			t := tabsNow[0]
			cx, cy := t.X0+max(4, t.W()/3), t.Y0+t.H()/2
			_ = r.deps.Actuator.MoveTo(ctx, cx, cy)
			sleepCtx(ctx, 60*time.Millisecond)
			if err := r.deps.Actuator.Click(ctx, cx, cy); err != nil {
				why = fmt.Sprintf("the tab at (%d,%d) could not be clicked: %v", cx, cy, err)
				break
			}
			sleepCtx(ctx, 220*time.Millisecond)
		} else {
			r.focusBrowserWindow(ctx, *win, tabsNow)
		}
		titleBefore := win.Title
		if err := r.deps.Actuator.TapKey(ctx, "w", []string{"ctrl"}); err != nil {
			why = fmt.Sprintf("ctrl+w could not be sent: %v", err)
			break
		}
		r.event("act", "browser.tab", "", fmt.Sprintf("sent ctrl+w to %s to close a tab (%d tab(s) before)", w.Title, len(tabsNow)))
		// Confirm on the strip: fewer tabs, or the window gone, or the title
		// naming another page (the active tab closed).
		ok := false
		deadline := time.Now().Add(3500 * time.Millisecond)
		for time.Now().Before(deadline) {
			sleepCtx(ctx, 220*time.Millisecond)
			o2 := r.observe(ctx, true)
			if o2 == nil {
				break
			}
			var cw *x11Window
			for _, w2 := range x11WindowsOf(o2) {
				if w2.ID == w.ID && !w2.Minimized {
					c := w2
					cw = &c
					break
				}
			}
			if cw == nil {
				ok = true
				break
			}
			after := r.browserTabRects(ctx, o2, cw.rect())
			if len(after) < len(tabsNow) || (cw.Title != "" && cw.Title != titleBefore) {
				ok = true
				break
			}
		}
		if !ok {
			why = fmt.Sprintf("tab %d of %d did not close (the strip still shows %d tab(s))", i+1, want, len(tabsNow))
			break
		}
		closed++
	}
	if ctx.Err() != nil {
		return r.cancel(ctx)
	}
	if closed == 0 {
		if why == "" {
			why = "no tab closed"
		}
		r.event("missed", "browser.tab", "", why)
		return r.fail(ctx, "close browser tabs did not succeed: "+why)
	}
	// The strip as it is now, for the report.
	now := "the browser window closed with its last tab"
	if o := r.observe(ctx, true); o != nil {
		for _, w2 := range x11WindowsOf(o) {
			if w2.ID == w.ID && !w2.Minimized {
				if n := len(r.browserTabRects(ctx, o, w2.rect())); n > 0 {
					now = fmt.Sprintf("the tab strip shows %d tab(s) now (%d before)", n, tabsBefore)
				}
				break
			}
		}
	}
	if closed < want {
		msg := fmt.Sprintf("closed %d of %d tabs: %s; %s", closed, want, now, why)
		r.event("missed", "browser.tab", "", msg)
		return r.fail(ctx, "close browser tabs did not succeed: "+msg)
	}
	r.subtask(4, fmt.Sprintf("Closed %d browser tab(s): %s", closed, now), false, nil)
	r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", fmt.Sprintf("%d tab(s) closed: %s", closed, now), 0)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: closed %d tab(s), %s", epRequest(r), closed, now))
}

// whatDidNotHappen phrases a failed tab close: nothing is claimed to have
// closed when the tab strip still shows the tabs.
func whatDidNotHappen(why string) string {
	return "the tab is still there: " + why
}
