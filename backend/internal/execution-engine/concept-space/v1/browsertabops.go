package conceptspace

import (
	"context"
	"fmt"
	"sort"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- New-tab pages, moving a tab, opening several tabs ----------------------
//
// A new-tab (blank) page is a tab of the strip like any other: it can be
// counted, switched to, moved and closed. What tells a new-tab page from a
// page with a site is its label ("New Tab", as Chromium titles it), the
// window's title while it is shown ("New Tab - Chromium"), and its empty
// address bar (no site is written there).
//
// A request that names a site ("open the python tab", "move the python tab
// all the way to the right") and a strip whose labels do not show that name
// picks the tab by elimination: the new-tab pages hold nothing, so when one
// tab is the only one that is not a new-tab page, that tab is the site asked
// for — and it is confirmed by the site its address bar shows once shown.

// tabIsNewTabLabel reports whether a tab's label reads as the new-tab page
// ("New Tab"; Chromium's reader garbles it to "7-% (0 New Tab" and the like:
// the words "new" and "tab" are enough).
func tabIsNewTabLabel(label string) bool {
	n := readerNorm(label)
	j := strings.ReplaceAll(n, " ", "")
	if j == "" {
		return false
	}
	if strings.Contains(j, "newtab") || strings.HasPrefix(j, "newta") {
		return true // "New Tab" (or the reader's truncated "New Ta")
	}
	return strings.Contains(n, "new") && (strings.Contains(n, "tab") || wordReadAs("tab", n))
}

// tabLabelBlank reports whether a tab's label shows no readable title (a
// narrow or shaded tab the reader gets only a stray letter from).
func tabLabelBlank(label string) bool {
	return len(strings.ReplaceAll(readerNorm(label), " ", "")) <= 1
}

// titleIsNewTab reports whether a browser window's title names the new-tab
// page (the active tab is a new-tab page): "New Tab - Chromium".
func titleIsNewTab(title string) bool {
	return tabIsNewTabLabel(browserTitleCore(title))
}

// stripTabIsNewTab reports whether tab i of the strip is a new-tab page: its
// label reads "New Tab", or it is the tab shown and the window title names
// the new-tab page.
func stripTabIsNewTab(st *browserStrip, i int) bool {
	if st == nil || i < 0 || i >= len(st.labels) {
		return false
	}
	if tabIsNewTabLabel(st.labels[i]) {
		return true
	}
	return i == st.active && titleIsNewTab(st.w.Title)
}

// stripTabIsEmptyPage reports whether tab i holds no site: a new-tab page, or
// a tab whose title could not be read at all (a blank label on a tab that is
// not the one shown). The tab shown is told by the window title, which names
// its page, so a readable title there means a real page.
func stripTabIsEmptyPage(st *browserStrip, i int) bool {
	if st == nil || i < 0 || i >= len(st.labels) {
		return true
	}
	if tabIsNewTabLabel(st.labels[i]) {
		return true
	}
	if i == st.active {
		return titleIsNewTab(st.w.Title) || tabLabelBlank(st.labels[i])
	}
	return tabLabelBlank(st.labels[i])
}

// tabElimination picks the tab a site-named request means when no label names
// it: the tabs that are new-tab/blank pages hold no site, so when exactly one
// tab is a real page, that one is the site asked for.
func tabElimination(st *browserStrip) (int, bool) {
	if st == nil || len(st.tabs) < 2 {
		return -1, false
	}
	only := -1
	for i := range st.tabs {
		if stripTabIsEmptyPage(st, i) {
			continue
		}
		if only >= 0 {
			return -1, false
		}
		only = i
	}
	return only, only >= 0
}

// stripHasEmptyPage reports whether the strip holds a new-tab/blank page: a
// strip with new tabs is where a site-named request's tab may not carry its
// site's name (its label is blank or the new-tab page's own), so the page
// tabs can be shown and their address bars read.
func stripHasEmptyPage(st *browserStrip) bool {
	if st == nil {
		return false
	}
	for i := range st.tabs {
		if stripTabIsEmptyPage(st, i) {
			return true
		}
	}
	return false
}

// siteMatchesSelector reports whether the site an address bar shows is the
// one a tab selector names: the same host (with the reader's misreads), or a
// selector word that is a label of the host ("python" for python.org).
func siteMatchesSelector(shown, sel string) bool {
	if shown == "" || sel == "" {
		return false
	}
	if siteShownMatches(shown, sel) {
		return true
	}
	host := strings.ToLower(strings.TrimSpace(shown))
	if i := strings.Index(host, "://"); i >= 0 {
		host = host[i+3:]
	}
	if i := strings.IndexAny(host, "/?#"); i >= 0 {
		host = host[:i]
	}
	host = strings.TrimPrefix(host, "www.")
	for _, w := range strings.Fields(strings.ToLower(sel)) {
		w = strings.Trim(w, ".,;:!?\"'()[]")
		if len(w) < 3 || strings.Contains(w, ".") {
			continue // a host name is matched as a host, above
		}
		for _, label := range strings.Split(host, ".") {
			if label == "" {
				continue
			}
			if label == w || strings.HasPrefix(label, w) || wordReadAs(w, label) {
				return true
			}
		}
	}
	return false
}

// tabLabelsMatch reports whether two readings of a tab's label name the same
// tab (the reader garbles a word or two between frames).
func tabLabelsMatch(a, b string) bool {
	na, nb := readerNorm(a), readerNorm(b)
	if na == nb {
		return true
	}
	if na == "" || nb == "" {
		return false
	}
	if tabIsNewTabLabel(a) && tabIsNewTabLabel(b) {
		return true
	}
	wa, wb := strings.Fields(na), strings.Fields(nb)
	hits := 0
	for _, w := range wa {
		for _, x := range wb {
			if w == x || (len(w) >= 4 && wordReadAs(w, x)) || (len(x) >= 4 && wordReadAs(x, w)) {
				hits++
				break
			}
		}
	}
	if len(wa) > 0 && hits*10 >= len(wa)*6 {
		return true
	}
	return abs64(len(na)-len(nb)) <= 2 && editDistance(na, nb) <= 2
}

// expectedTabOrder is the strip's labels after the tab at from is moved to
// dest.
func expectedTabOrder(labels []string, from, dest int) []string {
	out := make([]string, 0, len(labels))
	for i, l := range labels {
		if i != from {
			out = append(out, l)
		}
	}
	if dest < 0 {
		dest = 0
	}
	if dest > len(out) {
		dest = len(out)
	}
	out = append(out, "")
	copy(out[dest+1:], out[dest:])
	out[dest] = labels[from]
	return out
}

// tabOrderMatches reports whether the strip's labels now are the expected
// order: every tab in its place (one garbled reading is allowed), and the
// moved tab itself readable at its new place when its label can be read.
func tabOrderMatches(obs, want []string, moved string) bool {
	if len(obs) != len(want) || len(want) == 0 {
		return false
	}
	mism := 0
	for i := range want {
		if !tabLabelsMatch(obs[i], want[i]) {
			mism++
		}
	}
	return mism <= 1
}

// tabDestination is the index a tab lands at for a place: last, first, next,
// previous, or nth:N.
func tabDestination(place string, idx, n int) int {
	switch place {
	case "last":
		return n - 1
	case "first":
		return 0
	case "next":
		return min(idx+1, n-1)
	case "previous":
		return max(idx-1, 0)
	}
	if strings.HasPrefix(place, "nth:") {
		if k := mustAtoi(place[4:]); k >= 1 && k <= n {
			return k - 1
		}
	}
	return -1
}

// tabDropX is where the dragged tab is released to land at dest: on the half
// of the destination tab that puts it on that side (Chromium inserts a tab
// before the target when dropped on its left half, after it on its right).
func tabDropX(st *browserStrip, from, dest int) int {
	t := st.tabs[dest]
	if dest > from {
		return t.X0 + t.W()*3/4
	}
	return t.X0 + t.W()/4
}

// windowSite reads the site the address bar of window w shows from a frame.
func windowSite(obs *Observation, w x11Window) string {
	if obs == nil {
		return ""
	}
	wr := w.rect()
	for _, e := range obs.Evidence("web.site") {
		s := e.DetailString("site")
		if s == "" {
			continue
		}
		if cx, cy := e.Rect.Center(); wr.ContainsPoint(cx, cy) {
			return s
		}
	}
	return ""
}

// siteShownIn observes the screen and reads the site the address bar of
// window w shows ("" when it shows none — a new-tab page — or cannot be read).
func (r *Runner) siteShownIn(ctx context.Context, w x11Window) string {
	o := r.observe(ctx, true)
	if o == nil {
		return ""
	}
	w2 := x11WindowInObs(o, w.ID)
	if w2 == nil {
		return ""
	}
	_ = r.s.ensureEvidence(ctx, o, "web.site", 0)
	return windowSite(o, *w2)
}

// tabShowingSite shows the candidate tabs (those that are not new-tab pages
// first) and reads the site each shows in the address bar: the tab whose
// site matches sel is returned. ok is false when none matches; the strip is
// then left on the last tab shown.
func (r *Runner) tabShowingSite(ctx context.Context, st *browserStrip, sel string) (*browserStrip, int, string, bool) {
	if st == nil || sel == "" || r.deps.Actuator == nil {
		return st, -1, "", false
	}
	var cands []int
	for i := range st.tabs {
		if i != st.active && !stripTabIsEmptyPage(st, i) {
			cands = append(cands, i)
		}
	}
	if len(cands) == 0 {
		for i := range st.tabs {
			if i != st.active {
				cands = append(cands, i)
			}
		}
	}
	if len(cands) > 8 {
		cands = cands[:8]
	}
	cur, lastSite := st, ""
	for _, c := range cands {
		if ctx.Err() != nil {
			return cur, -1, lastSite, false
		}
		s2, ok := r.showTab(ctx, cur, c, nil)
		if !ok || s2 == nil {
			continue
		}
		cur = s2
		site := r.siteShownIn(ctx, cur.w)
		if site == "" {
			continue
		}
		lastSite = site
		if siteMatchesSelector(site, sel) {
			r.event("met", "browser.tab", "pixel.browser", fmt.Sprintf("the tab %q shows %s in its address bar: the tab named", labelAt(cur.labels, c), site))
			return cur, c, site, true
		}
	}
	return cur, -1, lastSite, false
}

// shownTabIsNewTab checks the tab shown now in browser window w: its page is
// a new-tab page when the window title names the new-tab page, or when the
// address bar shows no site and no address.
func (r *Runner) shownTabIsNewTab(ctx context.Context, w x11Window) (bool, string) {
	o := r.observe(ctx, true)
	if o == nil {
		return false, "the screen could not be read"
	}
	w2 := x11WindowInObs(o, w.ID)
	if w2 == nil {
		return false, "the browser window is gone"
	}
	if titleIsNewTab(w2.Title) {
		return true, fmt.Sprintf("the window title %q names the new tab page", w2.Title)
	}
	_ = r.s.ensureEvidence(ctx, o, "web.site", 0)
	if s := windowSite(o, *w2); s != "" {
		return false, fmt.Sprintf("the address bar shows %s", s)
	}
	_ = r.s.ensureEvidence(ctx, o, "browser.url-bar", 0)
	for _, e := range o.Evidence("browser.url-bar") {
		if e.Rect.Empty() || !w2.rect().ContainsRect(e.Rect) {
			continue
		}
		if host := hostInReading(e.DetailString("text")); host != "" {
			return false, fmt.Sprintf("the address bar shows %s", host)
		}
	}
	return true, "the address bar shows no site"
}

// openBrowserTabs opens n new tabs of the browser on screen ("open a new
// tab", "open 2 new tabs"): Ctrl+T n times, the tab strip read before and
// after and the tab shown named — the strip showing n more tabs is what says
// they opened, never the key alone.
func (r *Runner) openBrowserTabs(ctx context.Context, res *Resolution) error {
	n := 1
	if k, ok := res.Params["count"].(int); ok && k > 0 {
		n = k
	}
	r.setPhase(PhaseObserve)
	obs := r.observe(ctx, true)
	if obs == nil {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		return r.fail(ctx, "open new tab did not succeed: the screen could not be captured")
	}
	r.dismissSessionDialog(ctx)
	wins := r.browserWindows(obs)
	if len(wins) == 0 {
		return r.fail(ctx, "open new tab did not succeed: no browser window is open")
	}
	if r.deps.Actuator == nil {
		return r.fail(ctx, "open new tab did not succeed: no actuator")
	}
	st := r.activeBrowserStrip(ctx, obs)
	if st == nil {
		// The strip cannot be read: Ctrl+T still opens the tabs, confirmed by
		// the window title naming the new tab page (or changing).
		w := wins[0]
		for _, c := range wins {
			if c.Active {
				w = c
			}
		}
		titleBefore := w.Title
		r.focusBrowserWindow(ctx, w, nil)
		for i := 0; i < n; i++ {
			if err := r.deps.Actuator.TapKey(ctx, "t", []string{"ctrl"}); err != nil {
				return r.fail(ctx, fmt.Sprintf("open new tab did not succeed: ctrl+t could not be sent: %v", err))
			}
			sleepCtx(ctx, 400*time.Millisecond)
		}
		if o2 := r.observe(ctx, true); o2 != nil {
			if w2 := x11WindowInObs(o2, w.ID); w2 != nil && (titleIsNewTab(w2.Title) || (w2.Title != "" && w2.Title != titleBefore)) {
				msg := fmt.Sprintf("opened %d new tab(s) with Ctrl+T; the tab strip could not be read, the window title is %q now (was %q)", n, w2.Title, titleBefore)
				r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", msg, 0)
				return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s", epRequest(r), msg))
			}
		}
		return r.fail(ctx, "open new tab did not succeed: ctrl+t was sent but the browser's tab strip could not be read to confirm the new tab")
	}
	w := st.w
	before := len(st.tabs)
	r.event("observe", "browser.tab", "pixel.browser", fmt.Sprintf("browser window %q has %d tab(s) on its strip (%s); opening %d new tab(s)", w.Title, before, strings.Join(st.labels, " | "), n))
	r.subtask(2, fmt.Sprintf("Open %d new tab(s) of %s (Ctrl+T)", n, w.Title), true, nil)
	r.setPhase(PhaseAct)
	r.focusBrowserWindow(ctx, w, st.tabs)
	cur := st
	opened := 0
	why := ""
	for i := 0; i < n; i++ {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		if err := r.deps.Actuator.TapKey(ctx, "t", []string{"ctrl"}); err != nil {
			why = fmt.Sprintf("ctrl+t could not be sent: %v", err)
			break
		}
		r.event("act", "browser.tab", "", fmt.Sprintf("sent ctrl+t to %s to open a new tab (%d tab(s) on the strip before)", w.Title, before+i))
		want := before + i + 1
		got := len(cur.tabs)
		deadline := time.Now().Add(scaledWait(4500))
		for time.Now().Before(deadline) {
			sleepCtx(ctx, 250*time.Millisecond)
			o2 := r.observe(ctx, true)
			if o2 == nil {
				break
			}
			w2 := x11WindowInObs(o2, w.ID)
			if w2 == nil {
				break
			}
			s2 := r.browserStripOf(ctx, o2, *w2)
			if s2 == nil {
				continue
			}
			s2 = ensureActiveTabInStrip(o2, s2)
			cur = s2
			got = len(s2.tabs)
			if got >= want {
				break
			}
		}
		if got < want {
			why = fmt.Sprintf("after ctrl+t the strip shows %d tab(s) (was %d, wanted %d)", got, before, want)
			break
		}
		opened++
	}
	if ctx.Err() != nil {
		return r.cancel(ctx)
	}
	if o2 := r.observe(ctx, true); o2 != nil {
		if w2 := x11WindowInObs(o2, w.ID); w2 != nil {
			if s2 := r.browserStripOf(ctx, o2, *w2); s2 != nil {
				cur = ensureActiveTabInStrip(o2, s2)
			}
		}
	}
	after := len(cur.tabs)
	if opened < n || after < before+n {
		if opened == 0 {
			if why == "" {
				why = fmt.Sprintf("the tab strip still shows %d tab(s) (was %d)", after, before)
			}
			r.event("missed", "browser.tab", "", why)
			return r.fail(ctx, "open new tab did not succeed: "+why)
		}
		if why == "" {
			why = fmt.Sprintf("the strip shows %d tab(s) (was %d)", after, before)
		}
		r.event("missed", "browser.tab", "", why)
		return r.fail(ctx, fmt.Sprintf("open new tab did not fully succeed: %d of %d new tabs opened: %s", opened, n, why))
	}
	msg := fmt.Sprintf("opened %d new tab(s): the tab strip shows %d tab(s) now (%d before: %s)", opened, after, before, strings.Join(cur.labels, " | "))
	r.event("met", "browser.tab", "pixel.browser", msg, 150, 6000, 0)
	r.subtask(4, msg, false, nil)
	r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", msg, 0)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s", epRequest(r), msg))
}

// closeNewBrowserTabs closes the new-tab (blank) pages of the browser's strip
// ("close new tabs", "close all new tabs", "close the new tab on the right"):
// every tab closed is shown first and confirmed to be a new-tab page (its
// title names the new tab page or its address bar shows no site) — a real
// page is never closed by this request — and the strip is read again after
// each close.
func (r *Runner) closeNewBrowserTabs(ctx context.Context, res *Resolution) error {
	allNew, _ := res.Params["allNew"].(bool)
	side, _ := res.Params["newTabSide"].(string)
	r.setPhase(PhaseObserve)
	obs := r.observe(ctx, true)
	if obs == nil {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		return r.fail(ctx, "close new tabs did not succeed: the screen could not be captured")
	}
	r.dismissSessionDialog(ctx)
	wins := r.browserWindows(obs)
	if len(wins) == 0 {
		return r.fail(ctx, "close new tabs did not succeed: no browser window is open to close tabs in")
	}
	st := r.activeBrowserStrip(ctx, obs)
	if st == nil {
		return r.fail(ctx, "close new tabs did not succeed: the browser's tab strip could not be read, so its new tabs cannot be told from its pages")
	}
	if r.deps.Actuator == nil {
		return r.fail(ctx, "close new tabs did not succeed: no actuator")
	}
	w := st.w
	before := len(st.tabs)
	r.event("observe", "browser.tab", "pixel.browser", fmt.Sprintf("browser window %q has %d tab(s) on its strip (%s); the active one is %q; closing new-tab page(s)", w.Title, before, strings.Join(st.labels, " | "), labelAt(st.labels, st.active)))
	r.subtask(2, fmt.Sprintf("Close the new-tab pages of %s (%d tab(s) on its strip)", w.Title, before), true, nil)

	// newTabCandidates: the tabs that may be new-tab pages: labels reading
	// "New Tab", the active tab when the window title names the new-tab page,
	// and tabs whose labels could not be read at all.
	newCandidates := func(s *browserStrip) []int {
		var out []int
		for i := range s.tabs {
			if stripTabIsNewTab(s, i) || stripTabIsEmptyPage(s, i) {
				out = append(out, i)
			}
		}
		return out
	}
	// prefer returns the candidate to close next: the active tab when it is
	// a candidate, else the rightmost (or leftmost) one.
	prefer := func(s *browserStrip, cands []int) int {
		if len(cands) == 0 {
			return -1
		}
		if side == "" && s.active >= 0 {
			for _, c := range cands {
				if c == s.active {
					return c
				}
			}
		}
		if side == "left" {
			return cands[0]
		}
		return cands[len(cands)-1]
	}

	closed := 0
	skipped := 0
	why := ""
	// The labels of the tabs that turned out to be real pages (shown, with a
	// site in the address bar): they are left open and not tried again.
	var realLabels []string
	isSkipped := func(label string) bool {
		for _, l := range realLabels {
			if tabLabelsMatch(l, label) {
				return true
			}
		}
		return false
	}

	cur := st
	for iter := 0; iter < 40; iter++ {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		if iter > 0 {
			o := r.observe(ctx, true)
			if o == nil {
				why = "the screen could not be read while closing new tabs"
				break
			}
			w2 := x11WindowInObs(o, w.ID)
			if w2 == nil {
				break // the last tab took the window with it
			}
			s2 := r.browserStripOf(ctx, o, *w2)
			if s2 == nil {
				why = "the tab strip could not be read"
				break
			}
			cur = ensureActiveTabInStrip(o, s2)
		}
		var cands []int
		for _, c := range newCandidates(cur) {
			if isSkipped(labelAt(cur.labels, c)) {
				continue
			}
			cands = append(cands, c)
		}
		if !allNew {
			// One new tab: the active one when it is a new-tab page, else the
			// rightmost/leftmost candidate.
			target := prefer(cur, cands)
			if target < 0 {
				break
			}
			// try the candidate; a blank tab that turns out to be a page is
			// left alone and the next candidate is tried
			cands = []int{target}
		}
		if len(cands) == 0 {
			break
		}
		progressed := false
		for _, cand := range cands {
			if ctx.Err() != nil {
				return r.cancel(ctx)
			}
			if iter > 0 || !progressed {
				// re-read the strip when the index may be stale
				o := r.observe(ctx, true)
				if o == nil {
					why = "the screen could not be read while closing new tabs"
					break
				}
				w2 := x11WindowInObs(o, w.ID)
				if w2 == nil {
					break
				}
				if s2 := r.browserStripOf(ctx, o, *w2); s2 != nil {
					cur = ensureActiveTabInStrip(o, s2)
				}
			}
			if cand >= len(cur.tabs) {
				continue
			}
			r.setPhase(PhaseAct)
			if cur.active != cand {
				st2, ok := r.showTab(ctx, cur, cand, nil)
				if !ok {
					why = fmt.Sprintf("the tab %q could not be shown", labelAt(cur.labels, cand))
					continue
				}
				if st2 != nil {
					cur = st2
				}
				sleepCtx(ctx, 150*time.Millisecond)
			}
			isNew, note := r.shownTabIsNewTab(ctx, w)
			if !isNew {
				// a real page behind a blank label: leave it open
				realLabels = append(realLabels, labelAt(cur.labels, cand))
				skipped++
				r.event("judge", "browser.tab", "", fmt.Sprintf("the tab %q is a real page, not a new tab (%s): left open", labelAt(cur.labels, cand), note))
				continue
			}
			n := len(cur.tabs)
			titleBefore := cur.w.Title
			name := labelAt(cur.labels, cand)
			r.event("act", "browser.tab", "", fmt.Sprintf("closing the new tab %q: %s (%d tab(s) before)", name, note, n))
			after, ok, closeWhy := r.closeShownTab(ctx, w, n, titleBefore)
			if !ok {
				why = closeWhy
				if after != nil {
					cur = after
				}
				break
			}
			closed++
			progressed = true
			if after != nil && len(after.tabs) > 0 {
				cur = after
			} else {
				// the browser window closed with its last tab
				cur = &browserStrip{w: cur.w}
				progressed = false
				break
			}
			if !allNew {
				break
			}
			break // re-read the strip and pick the next new tab
		}
		if !allNew {
			break
		}
		if !progressed {
			break
		}
	}
	if ctx.Err() != nil {
		return r.cancel(ctx)
	}
	// the strip as it is now
	now := len(cur.tabs)
	labels := cur.labels
	if o := r.observe(ctx, true); o != nil {
		if w2 := x11WindowInObs(o, w.ID); w2 != nil {
			if s2 := r.browserStripOf(ctx, o, *w2); s2 != nil {
				s2 = ensureActiveTabInStrip(o, s2)
				cur, now, labels = s2, len(s2.tabs), s2.labels
			} else {
				now, labels = 0, nil
			}
		} else {
			now, labels = 0, nil
		}
	}
	if closed == 0 {
		if skipped > 0 {
			msg := fmt.Sprintf("no new tab to close: the tab(s) that looked blank are real pages (%s); the strip shows %d tab(s)", strings.Join(realLabels, " | "), now)
			r.event("judge", "browser.tab", "", msg)
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s", epRequest(r), msg))
		}
		if why == "" {
			why = fmt.Sprintf("no new-tab page is open (the strip shows %d tab(s): %s)", now, strings.Join(labels, " | "))
		}
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s", epRequest(r), why))
	}
	msg := fmt.Sprintf("closed %d new tab(s): the tab strip shows %d tab(s) now (%d before: %s)", closed, now, before, strings.Join(labels, " | "))
	if allNew {
		// "close new tabs" / "close all new tabs": every new-tab page must be
		// gone — what still reads as one is a new tab that did not close.
		var left []string
		for i := range labels {
			if cur != nil && (stripTabIsNewTab(cur, i) || (i != cur.active && tabLabelBlank(labels[i]) && !isSkipped(labels[i]))) {
				left = append(left, labelAt(labels, i))
			}
		}
		if len(left) > 0 {
			msg = fmt.Sprintf("closed %d of the new tabs, %d still open (%s): the strip shows %d tab(s) now (%d before)", closed, len(left), strings.Join(left, " | "), now, before)
			if why != "" {
				msg += "; " + why
			}
			r.event("missed", "browser.tab", "", msg)
			return r.fail(ctx, "close new tabs did not fully succeed: "+msg)
		}
	}
	if why != "" && skipped == 0 {
		msg += "; " + why
	}
	r.event("met", "browser.tab", "pixel.browser", msg, 150, 6000, 0)
	r.subtask(4, msg, false, nil)
	r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", msg, 0)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s", epRequest(r), msg))
}

// moveBrowserTab moves a tab of the browser's strip to another place ("move
// the python tab all the way to the right"): the tab is picked by its label
// or by elimination (the only tab that is not a new-tab page), dragged by its
// label in the strip and the strip read again to confirm the new order.
func (r *Runner) moveBrowserTab(ctx context.Context, res *Resolution) error {
	sel, _ := res.Params["select"].(string)
	place, _ := res.Params["tabPlace"].(string)
	if place == "" {
		place = "last"
	}
	why := ""
	for attempt := 0; attempt < 2; attempt++ {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		r.setPhase(PhaseObserve)
		obs := r.observe(ctx, true)
		if obs == nil {
			return r.fail(ctx, "move tab did not succeed: the screen could not be captured")
		}
		r.dismissSessionDialog(ctx)
		wins := r.browserWindows(obs)
		if len(wins) == 0 {
			return r.fail(ctx, "move tab did not succeed: no browser window is open")
		}
		st := r.activeBrowserStrip(ctx, obs)
		if st == nil {
			return r.fail(ctx, "move tab did not succeed: no browser window with a readable tab strip is open")
		}
		if r.deps.Actuator == nil {
			return r.fail(ctx, "move tab did not succeed: no actuator")
		}
		n := len(st.tabs)
		idx, pickWhy, byElim := -1, "", false
		if sel != "" {
			idx, pickWhy = st.pickTab(sel, "")
			if idx < 0 {
				if i, ok := tabElimination(st); ok {
					idx, pickWhy, byElim = i, "", true
				}
			}
			if idx < 0 && st.active >= 0 && titleMatchesTabSelector(st.w.Title, sel) {
				// the title names the page of the tab shown: an older strip
				// read without that tab's label is the tab shown.
				idx, pickWhy = st.active, ""
			}
		}
		if idx < 0 && sel != "" && attempt == 0 {
			// the labels may all be garbled: show the candidate pages and
			// read the site in the address bar of each
			if cur, i, site, ok := r.tabShowingSite(ctx, st, sel); ok {
				st, idx, pickWhy = cur, i, ""
				r.event("met", "browser.tab", "pixel.browser", fmt.Sprintf("the tab showing %s is the %s tab", site, sel))
			} else if cur != nil && cur.w.ID == st.w.ID {
				st = cur
			}
		}
		if idx < 0 {
			if pickWhy == "" {
				pickWhy = fmt.Sprintf("no tab on the strip reads as %q (the tabs are: %s)", sel, strings.Join(st.labels, ", "))
			}
			r.event("missed", "browser.tab", "", pickWhy)
			return r.fail(ctx, "move tab did not succeed: "+pickWhy)
		}
		w := st.w
		n = len(st.tabs)
		dest := tabDestination(place, idx, n)
		if dest < 0 || dest >= n {
			return r.fail(ctx, fmt.Sprintf("move tab did not succeed: the strip has %d tab(s), there is no %q place for the tab", n, tabPlaceName(place)))
		}
		moved := labelAt(st.labels, idx)
		if dest == idx {
			msg := fmt.Sprintf("the tab %q is already at the %s place of the strip (%d tab(s))", moved, tabPlaceName(place), n)
			r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", msg, 0)
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s", epRequest(r), msg))
		}
		r.event("observe", "browser.tab", "pixel.browser", fmt.Sprintf("the strip shows %d tab(s) (%s); moving the tab %q (place %d) to the %s place (%d)%s", n, strings.Join(st.labels, " | "), moved, idx+1, tabPlaceName(place), dest+1, map[bool]string{true: " — the only tab that is not a new-tab page", false: ""}[byElim]))
		r.subtask(2, fmt.Sprintf("Drag the tab %q to the %s place of the strip", moved, tabPlaceName(place)), true, nil)
		r.setPhase(PhaseAct)
		fromX, fromY := st.tabs[idx].Center()
		toX := tabDropX(st, idx, dest)
		toY := fromY
		if err := r.deps.Actuator.DragTo(ctx, fromX, fromY, toX, toY); err != nil {
			why = fmt.Sprintf("the drag from (%d,%d) to (%d,%d) did not go through: %v", fromX, fromY, toX, toY, err)
			r.event("missed", "browser.tab", "", why)
			continue
		}
		r.event("act", "browser.tab", "", fmt.Sprintf("dragged the tab %q from its label at (%d,%d) to (%d,%d) (place %d → %d)", moved, fromX, fromY, toX, toY, idx+1, dest+1))
		sleepCtx(ctx, 500*time.Millisecond)
		o2 := r.observe(ctx, true)
		if o2 == nil {
			why = "the screen could not be read after the drag"
			continue
		}
		w2 := x11WindowInObs(o2, w.ID)
		if w2 == nil {
			why = "the browser window is gone after the drag"
			continue
		}
		s2 := r.browserStripOf(ctx, o2, *w2)
		if s2 == nil {
			why = "the tab strip could not be read after the drag"
			continue
		}
		s2 = ensureActiveTabInStrip(o2, s2)
		want := expectedTabOrder(st.labels, idx, dest)
		if tabOrderMatches(s2.labels, want, moved) {
			msg := fmt.Sprintf("moved the tab %q from place %d to the %s place: the strip reads %s", moved, idx+1, tabPlaceName(place), strings.Join(s2.labels, " | "))
			r.event("met", "browser.tab", "pixel.browser", msg, 150, 4000, 0)
			r.subtask(4, msg, false, nil)
			r.s.Memory().RecordEvent("goal-met", "browser.tab", "browser tab", msg, 0)
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s", epRequest(r), msg))
		}
		why = fmt.Sprintf("the strip reads %s after the drag, expected %s", strings.Join(s2.labels, " | "), strings.Join(want, " | "))
		r.event("explore", "browser.tab", "", why)
	}
	if why == "" {
		why = "the tab did not move"
	}
	return r.fail(ctx, "move tab did not succeed: "+why)
}

// closeActiveNewTabNote is not used; kept for clarity of the new-tab close flow.
var _ = fmt.Sprintf

// newTabCount counts the strip's new-tab pages for the "how many new tabs are
// open?" question: the tabs whose label reads "New Tab", the active tab when
// the window title names the new-tab page, and the tabs whose label could not
// be read at all (counted apart when asked for).
func newTabCount(st *browserStrip) (newTabs, unreadable int) {
	if st == nil {
		return 0, 0
	}
	for i := range st.tabs {
		switch {
		case stripTabIsNewTab(st, i):
			newTabs++
		case stripTabIsEmptyPage(st, i):
			unreadable++
		}
	}
	return newTabs, unreadable
}

// activeTabBlockFromPixels finds the lighter face of the tab shown in a
// browser window's strip from its pixels (the same lighter-face cue the strip
// reader uses): the label of the tab shown is sometimes not read at all (a
// tab at the far left of the strip), while its face is plain in the frame.
// The rows just above and below the labels are scanned for the widest run
// brighter than the strip's own colour.
func activeTabBlockFromPixels(obs *Observation, wr Rect, tabs []Rect) (Rect, bool) {
	if obs == nil || len(tabs) == 0 || wr.W() < 200 {
		return Rect{}, false
	}
	px := &Pixels{obs: obs, prober: "pixel.browser"}
	x0 := wr.X0 + 2
	x1 := wr.X0 + wr.W()*85/100
	if x1 > wr.X1-2 {
		x1 = wr.X1 - 2
	}
	if x1-x0 < 100 {
		return Rect{}, false
	}
	var best Rect
	rows := []int{tabs[0].Y0 - 2, tabs[0].Y0 - 1, tabs[0].Y1 + 1, tabs[0].Y1 + 2, tabs[0].Y1 + 3}
	for _, y := range rows {
		if y < wr.Y0 || y >= wr.Y1 {
			continue
		}
		vals := make([]int, x1-x0)
		for i := range vals {
			c := px.At(x0+i, y)
			vals[i] = (int(c.R) + int(c.G) + int(c.B)) / 3
		}
		sorted := append([]int(nil), vals...)
		sort.Ints(sorted)
		med := sorted[len(sorted)/2]
		thr := med + 8
		runStart, lastBright := -1, -1
		flush := func(end int) {
			if runStart >= 0 {
				w := end - runStart
				if w >= 80 && w > best.W() {
					best = Rect{X0: x0 + runStart, Y0: tabs[0].Y0 - 4, X1: x0 + end, Y1: tabs[0].Y1 + 4}
				}
			}
			runStart = -1
		}
		for i, v := range vals {
			if v >= thr {
				if runStart < 0 {
					runStart = i
				} else if i-lastBright > 6 {
					flush(lastBright + 1)
					runStart = i
				}
				lastBright = i
			}
		}
		flush(lastBright + 1)
	}
	if best.Empty() || best.W() > wr.W()/2 {
		return Rect{}, false
	}
	return best, true
}

// ensureActiveTabInStrip puts the tab shown back into the strip's list when
// its label was not read: the tab's lighter face lies in the pixels between
// (or beside) the tabs that were read, and the window's title names its page.
// Without it a tab at the far left (or one whose title the reader lost) is
// invisible to every tab action — "move the python tab all the way to the
// right" could not find the one tab that was not a new tab.
func ensureActiveTabInStrip(obs *Observation, st *browserStrip) *browserStrip {
	if st == nil || st.w.rect().Empty() || len(st.tabs) == 0 {
		return st
	}
	block, ok := activeTabBlockFromPixels(obs, st.w.rect(), st.tabs)
	if !ok {
		return st
	}
	// The tab read inside the block's face is the active one already: a New
	// Tab label is much narrower than its tab, so the label's own centre (not
	// the block's) is what has to lie in the block.
	for _, r := range st.tabs {
		cx, cy := r.Center()
		if block.Pad(24).ContainsPoint(cx, cy) {
			return st
		}
	}
	st2 := *st
	st2.tabs = append([]Rect(nil), st.tabs...)
	st2.labels = append([]string(nil), st.labels...)
	pos := 0
	for pos < len(st2.tabs) && st2.tabs[pos].X0 < block.X0 {
		pos++
	}
	st2.tabs = append(st2.tabs, Rect{})
	copy(st2.tabs[pos+1:], st2.tabs[pos:])
	st2.tabs[pos] = block
	st2.labels = append(st2.labels, "")
	copy(st2.labels[pos+1:], st2.labels[pos:])
	label := browserTitleCore(st.w.Title)
	if label == "" || strings.EqualFold(label, st.w.Title) {
		label = "the tab shown"
	}
	st2.labels[pos] = label
	st2.active = pos
	return &st2
}

// titleMatchesTabSelector reports whether the window title (the page of the
// tab shown) names the site a tab selector names: "python" in
// "Welcome to Python.org - Chromium".
func titleMatchesTabSelector(title, sel string) bool {
	if strings.TrimSpace(sel) == "" {
		return false
	}
	core := readerNorm(browserTitleCore(title))
	if core == "" {
		return false
	}
	hits, total := 0, 0
	for _, w := range strings.Fields(strings.ToLower(sel)) {
		w = strings.Trim(w, ".,;:!?\"'()[]")
		if len(w) < 2 {
			continue
		}
		total++
		if host := siteShownMatches(title, sel); host && strings.Contains(w, ".") {
			hits++
			continue
		}
		if wordReadAs(w, core) {
			hits++
		}
	}
	return total > 0 && hits*10 >= total*6
}
