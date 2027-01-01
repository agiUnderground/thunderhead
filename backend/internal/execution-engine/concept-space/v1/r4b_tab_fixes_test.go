package conceptspace

import (
	"image"
	"image/color"
	"strings"
	"testing"
	"time"
)

// Round 4 (r4b): new-tab pages are tabs like any other. "open 2 new tabs"
// carries the count (Ctrl+T twice, verified on the strip); "close new tabs" /
// "close all new tabs" / "close the new tab on the right" close the new-tab
// pages (never open one); "move the python tab all the way to the right" is a
// drag of the tab in the strip; "close the tab on the left" is the tab before
// the active one.
func TestR4bTabRequestsResolve(t *testing.T) {
	g := SeedGraph()
	rc := browserOnScreenTabs
	type want struct {
		concept, action string
		params          map[string]any
		unset           []string
	}
	cases := []struct {
		req  string
		want want
	}{
		{"open 2 new tabs", want{"desktop.web-browser", "act.new-tab", map[string]any{"count": 2}, nil}},
		{"open two new tabs", want{"desktop.web-browser", "act.new-tab", map[string]any{"count": 2}, nil}},
		{"open a new tab", want{"desktop.web-browser", "act.new-tab", map[string]any{}, []string{"count"}}},
		{"move python tab all the way to the right", want{"browser.tab", "act.move", map[string]any{"select": "python", "tabPlace": "last"}, []string{"corner", "dx", "dy"}}},
		{"move the python tab to the far right", want{"browser.tab", "act.move", map[string]any{"select": "python", "tabPlace": "last"}, nil}},
		{"move the python tab to the left end", want{"browser.tab", "act.move", map[string]any{"select": "python", "tabPlace": "first"}, nil}},
		{"move the python tab one position to the right", want{"browser.tab", "act.move", map[string]any{"select": "python", "tabPlace": "next"}, nil}},
		{"open python tab", want{"browser.tab", "act.click", map[string]any{"select": "python"}, nil}},
		{"show me the python tab", want{"browser.tab", "act.click", map[string]any{"select": "python"}, nil}},
		{"close new tabs", want{"browser.tab", "act.close-tab", map[string]any{"newTab": true, "allNew": true}, []string{"select", "tabPos"}}},
		{"close all new tabs", want{"browser.tab", "act.close-tab", map[string]any{"newTab": true, "allNew": true}, nil}},
		{"close the new tab on the right", want{"browser.tab", "act.close-tab", map[string]any{"newTab": true, "newTabSide": "right"}, []string{"allNew"}}},
		{"close the new tab", want{"browser.tab", "act.close-tab", map[string]any{"newTab": true}, []string{"allNew", "newTabSide"}}},
		{"close the previous tab", want{"browser.tab", "act.close-tab", map[string]any{"tabPos": "previous"}, nil}},
		{"close the tab on the left", want{"browser.tab", "act.close-tab", map[string]any{"tabPos": "previous"}, []string{"where"}}},
		{"close the tab on the right", want{"browser.tab", "act.close-tab", map[string]any{"tabPos": "next"}, []string{"where"}}},
		{"close all tabs except the active one", want{"browser.tab", "act.close-tab", map[string]any{"others": true}, nil}},
		{"right click on the tab with wikipedia", want{"browser.tab", "act.right-click", map[string]any{"select": "wikipedia"}, nil}},
		{"switch to the tab with python.org", want{"browser.tab", "act.click", map[string]any{"select": "python.org"}, nil}},
	}
	for _, c := range cases {
		res := ResolveLocalCtx(g, c.req, rc)
		if res == nil {
			t.Fatalf("%q -> nil", c.req)
		}
		if res.ActionID != c.want.action {
			t.Errorf("%q -> action %s, want %s (%s)", c.req, res.ActionID, c.want.action, res.Reason)
			continue
		}
		if res.ConceptID != c.want.concept {
			t.Errorf("%q -> concept %s, want %s (%s)", c.req, res.ConceptID, c.want.concept, res.Reason)
		}
		for k, v := range c.want.params {
			if got := res.Params[k]; got != v {
				t.Errorf("%q -> params[%s] = %v, want %v (all: %v)", c.req, k, got, v, res.Params)
			}
		}
		for _, k := range c.want.unset {
			if got, has := res.Params[k]; has {
				t.Errorf("%q -> params[%s] = %v, want it unset (all: %v)", c.req, k, got, res.Params)
			}
		}
	}
	// "how many new tabs are open?" is a tabs question counting new-tab pages.
	q := parseQuestion("how many new tabs are open?", "display", "")
	if q == nil || q.Kind != "tabs" || !q.Count || !q.NewTabs {
		t.Fatalf("how many new tabs are open? -> %+v, want a tabs count with NewTabs", q)
	}
	if q2 := parseQuestion("how many tabs are open?", "browser.state", "browser state"); q2 == nil || q2.NewTabs {
		t.Fatalf("how many tabs are open? -> %+v, want a tabs count of all tabs", q2)
	}
}

// New-tab pages are told from pages by their label ("New Tab", garbled by the
// reader to "7-% (0 New Tab"), by the window title while shown ("New Tab -
// Chromium"), and by a blank label; a page whose title is a site is not a
// new tab.
func TestR4bNewTabDetectionAndElimination(t *testing.T) {
	for _, l := range []string{"New Tab", "7-% (0 New Tab", "new tab", "New Ta"} {
		if !tabIsNewTabLabel(l) {
			t.Errorf("tabIsNewTabLabel(%q) = false, want true", l)
		}
	}
	for _, l := range []string{"Vvelcome to Python", "Example Domain", "ml-i leeml .l l l", "New York Times"} {
		if tabIsNewTabLabel(l) {
			t.Errorf("tabIsNewTabLabel(%q) = true, want false", l)
		}
	}
	for _, l := range []string{"", "m, \" ~.'~", "x"} {
		if !tabLabelBlank(l) {
			t.Errorf("tabLabelBlank(%q) = false, want true", l)
		}
	}
	if tabLabelBlank("Vvelcome to Python") {
		t.Error("a readable title was taken for a blank one")
	}
	if !titleIsNewTab("New Tab - Chromium") || titleIsNewTab("Welcome to Python.org - Chromium") {
		t.Error("titleIsNewTab: the new-tab page title was not told from a site's")
	}

	// one python.org tab + three new tabs: the python.org tab is the only
	// tab that is not a new-tab page (its label does not read "python").
	st := &browserStrip{
		w:      x11Window{ID: 7, Title: "New Tab - Chromium"},
		labels: []string{"Python", "New Tab", "New Tab", "New Tab"},
		active: 3,
	}
	st.tabs = make([]Rect, len(st.labels))
	if i, ok := tabElimination(st); !ok || i != 0 {
		t.Errorf("tabElimination = (%d, %v), want (0, true)", i, ok)
	}
	// the label is garbled and python.org is the active tab: still found.
	st2 := &browserStrip{
		w:      x11Window{ID: 7, Title: "Welcome to Python.org - Chromium"},
		labels: []string{"ml-i leeml .l l l", "New Tab", "New Tab", "New Tab"},
		tabs:   make([]Rect, 4),
		active: 0,
	}
	if i, ok := tabElimination(st2); !ok || i != 0 {
		t.Errorf("tabElimination (active real page) = (%d, %v), want (0, true)", i, ok)
	}
	// two real pages: no elimination.
	st3 := &browserStrip{
		w:      x11Window{ID: 7, Title: "Example Domain - Chromium"},
		labels: []string{"Example Domain", "Wikipedia", "New Tab", "New Tab"},
		tabs:   make([]Rect, 4),
		active: 0,
	}
	if i, ok := tabElimination(st3); ok {
		t.Errorf("tabElimination with two real pages = (%d, true), want none", i)
	}
	// the active new tab has a garbled label: the window title tells it.
	st4 := &browserStrip{
		w:      x11Window{ID: 7, Title: "New Tab - Chromium"},
		labels: []string{"Vvelcome to Python", "New Tab", "New Tab", "m, \" ~.'~"},
		tabs:   make([]Rect, 4),
		active: 3,
	}
	if !stripTabIsNewTab(st4, 3) {
		t.Error("the active new tab (garbled label, New Tab title) was not told as a new tab")
	}
	if stripTabIsNewTab(st4, 0) {
		t.Error("the python tab was taken for a new tab")
	}
	if n, u := newTabCount(st4); n != 3 || u != 0 {
		t.Errorf("newTabCount = (%d, %d), want (3, 0)", n, u)
	}
}

// The site a tab shows confirms a tab picked by elimination: "python" matches
// python.org (a label of the host), a different site never does.
func TestR4bSiteMatchesTabSelector(t *testing.T) {
	cases := []struct {
		shown, sel string
		want       bool
	}{
		{"python.org", "python", true},
		{"python.org", "python.org", true},
		{"python.ofg", "python", true}, // the reader misreads the TLD
		{"www.python.org", "python", true},
		{"example.com", "python", false},
		{"example.org", "example.com", false},
		{"wikipedia.org", "wikipedia", true},
	}
	for _, c := range cases {
		if got := siteMatchesSelector(c.shown, c.sel); got != c.want {
			t.Errorf("siteMatchesSelector(%q, %q) = %v, want %v", c.shown, c.sel, got, c.want)
		}
	}
}

// Moving a tab: the destination index and the expected order after the drag,
// and the order check that confirms it (one garbled reading allowed).
func TestR4bTabMoveOrderAndDestination(t *testing.T) {
	if d := tabDestination("last", 0, 4); d != 3 {
		t.Errorf("tabDestination(last, 0, 4) = %d, want 3", d)
	}
	if d := tabDestination("first", 3, 4); d != 0 {
		t.Errorf("tabDestination(first, 3, 4) = %d, want 0", d)
	}
	if d := tabDestination("next", 3, 4); d != 3 {
		t.Errorf("tabDestination(next, 3, 4) = %d, want 3 (clamped)", d)
	}
	if d := tabDestination("previous", 0, 4); d != 0 {
		t.Errorf("tabDestination(previous, 0, 4) = %d, want 0 (clamped)", d)
	}
	if d := tabDestination("nth:2", 3, 4); d != 1 {
		t.Errorf("tabDestination(nth:2, 3, 4) = %d, want 1", d)
	}
	got := expectedTabOrder([]string{"Python", "New Tab", "New Tab", "New Tab"}, 0, 3)
	want := []string{"New Tab", "New Tab", "New Tab", "Python"}
	for i := range want {
		if got[i] != want[i] {
			t.Fatalf("expectedTabOrder = %v, want %v", got, want)
		}
	}
	if !tabOrderMatches([]string{"New Tab", "New Tab", "New Tab", "Vvelcome to Python"}, want, "Python") {
		t.Error("the moved tab at the far right (garbled label) did not match")
	}
	if tabOrderMatches([]string{"New Tab", "New Tab", "Vvelcome to Python", "New Tab"}, want, "Python") {
		t.Error("the strip before the move was accepted as the expected order")
	}
	if tabOrderMatches([]string{"New Tab", "Py", "New Tab", "New Tab"}, want, "Python") {
		t.Error("a tab in the wrong place was accepted")
	}
	// the new-tab labels read the same before and after
	if !tabLabelsMatch("7-% (0 New Tab", "New Tab") {
		t.Error("two readings of the New Tab label did not match")
	}
	// the drop point: right half of the destination when moving right, left
	// half when moving left
	st := &browserStrip{tabs: []Rect{{0, 30, 100, 50}, {120, 30, 220, 50}, {240, 30, 340, 50}, {360, 30, 460, 50}}}
	if x := tabDropX(st, 0, 3); x <= 410 {
		t.Errorf("tabDropX(0→3) = %d, want the right half of the last tab (> %d)", x, 410)
	}
	if x := tabDropX(st, 3, 0); x >= 50 {
		t.Errorf("tabDropX(3→0) = %d, want the left half of the first tab (< 50)", x)
	}
}

// A follow-up is never completed with the previous subject when it is about
// the browser's tabs ("close the new tab on the right" then "close new tabs"
// must not become "close new tabs Linux on the right").
func TestR4bFollowupKeepsTabRequestsWhole(t *testing.T) {
	g := SeedGraph()
	for _, req := range []string{"close new tabs", "close all new tabs", "open python tab"} {
		if out, ok := CompleteFollowup(g, req, "close the new tab on the right"); ok || out != req {
			t.Errorf("CompleteFollowup(%q) = (%q, %v), want it unchanged", req, out, ok)
		}
	}
}

// The strip reading of the live Chromium run (labels as read from the pixels):
// three new tabs and a python.org tab are four tabs, the three new tabs are
// new-tab pages, and the python.org tab is found by elimination.
func TestR4bLiveStripLabelsNewTabsAndElimination(t *testing.T) {
	labels := []string{"New Tab", "New Tab", "Vvelcome to Python", "New Tab"}
	r := Rect{0, 39, 100, 55}
	st := &browserStrip{
		w:      x11Window{ID: 12, Title: "Welcome to Python.org - Chromium", Active: true, Width: 1920, Height: 1053},
		labels: labels,
		active: 2,
	}
	for i := range labels {
		st.tabs = append(st.tabs, Rect{r.X0 + i*240, r.Y0, r.X1 + i*240, r.Y1})
	}
	if n, u := newTabCount(st); n != 3 || u != 0 {
		t.Errorf("newTabCount = (%d, %d), want (3, 0)", n, u)
	}
	if i, ok := tabElimination(st); !ok || i != 2 {
		t.Errorf("tabElimination = (%d, %v), want (2, true)", i, ok)
	}
	// the same strip with the active tab garbled: the title still says it is
	// the python.org page, so the new tabs stay new tabs
	labels2 := []string{"New Tab", "New Tab", "ml-i leeml .l l l", "New Tab"}
	st2 := &browserStrip{w: st.w, labels: labels2, active: 2, tabs: st.tabs}
	if i, ok := tabElimination(st2); !ok || i != 2 {
		t.Errorf("tabElimination (garbled active label) = (%d, %v), want (2, true)", i, ok)
	}
	if !strings.Contains(strings.Join(st2.labels, " "), "New Tab") {
		t.Fatal("labels test fixture broken")
	}
	_ = time.Now()
}

// The tab shown whose label was not read (a tab at the far left: its title
// did not come through the reader) is put back from its lighter face in the
// pixels, with the window title as its page — so every tab action (count,
// switch, move, close) sees it. A tab whose label IS read inside the face is
// not added twice.
func TestR4bActiveTabMissingLabelPutBackFromItsFace(t *testing.T) {
	sc := newSynthScreen(1920, 1080)
	img := sc.img
	wr := Rect{0, 27, 1920, 1080}
	fill(img, wr, color.RGBA{245, 245, 245, 255})
	fill(img, Rect{0, 36, 1920, 60}, color.RGBA{200, 210, 230, 255})
	// the active tab (leftmost) is a lighter block of its own
	fill(img, Rect{40, 37, 260, 59}, color.RGBA{240, 244, 250, 255})
	w := x11Window{ID: 7, Title: "Welcome to Python.org - Chromium", X: 0, Y: 27, Width: 1920, Height: 1053, Active: true}
	s := newTestSpace(t)
	obs := s.NewObservation(img, "", image.Pt(960, 540), false, 0)

	st := &browserStrip{w: w, active: -1,
		tabs:   []Rect{{300, 40, 380, 54}, {540, 40, 620, 54}, {780, 40, 860, 54}},
		labels: []string{"New Tab", "New Tab", "New Tab"}}
	st2 := ensureActiveTabInStrip(obs, st)
	if len(st2.tabs) != 4 || st2.active != 0 {
		t.Fatalf("ensureActiveTabInStrip: %d tabs, active %d; want 4 tabs, active 0 (%v)", len(st2.tabs), st2.active, st2.labels)
	}
	if !strings.Contains(st2.labels[0], "Python") {
		t.Errorf("the active tab's label = %q, want the page from the window title", st2.labels[0])
	}
	if st2.tabs[0].X0 >= 200 || st2.tabs[0].X1 <= 100 {
		t.Errorf("the active tab's rect = %v, want the lighter block at ~40..260", st2.tabs[0])
	}
	// The label is read inside the face: the tab is already in the list.
	st3 := &browserStrip{w: w, active: 0,
		tabs:   []Rect{{60, 40, 160, 54}, {300, 40, 380, 54}, {540, 40, 620, 54}, {780, 40, 860, 54}},
		labels: []string{"Welcome to Python.org", "New Tab", "New Tab", "New Tab"}}
	st4 := ensureActiveTabInStrip(obs, st3)
	if len(st4.tabs) != 4 {
		t.Fatalf("a tab already read inside its face was added again: %v", st4.labels)
	}
}
