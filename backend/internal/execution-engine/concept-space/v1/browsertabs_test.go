package conceptspace

import (
	"fmt"
	"strings"
	"testing"
	"time"
)

var browserOnScreenTabs = ResolveContext{OnScreen: func(id string) bool {
	switch id {
	case "browser.tab", "browser.tab-bar", "browser.tab-new-button", "desktop.web-browser", "browser.window", "web.page", "web.site":
		return true
	}
	return false
}}

// Requests about the browser's tabs resolve to the browser's tab strip with
// the tab named kept as the selector (its title or its place), the other
// tabs as "others", the closed tab's reopening and the new window as the
// browser's own ways — and a request that says "tab" is never a page link.
func TestTabRequestsResolveToTheStrip(t *testing.T) {
	g := SeedGraph()
	cases := []struct {
		req, action, target string
		params              map[string]any
	}{
		{"switch to the tab with wikipedia", "act.click", "browser.tab", map[string]any{"select": "wikipedia"}},
		{"switch to the wikipedia tab", "act.click", "browser.tab", map[string]any{"select": "wikipedia"}},
		{"show the python.org tab", "act.click", "browser.tab", map[string]any{"select": "python.org"}},
		{"go to the next tab", "act.click", "browser.tab", map[string]any{"tabPos": "next"}},
		{"go to the previous tab", "act.click", "browser.tab", map[string]any{"tabPos": "previous"}},
		{"click on the tab with wikipedia", "act.click", "browser.tab", map[string]any{"select": "wikipedia"}},
		{"right click on the tab with wikipedia", "act.right-click", "browser.tab", map[string]any{"select": "wikipedia"}},
		{"close the tab with kernel", "act.close-tab", "browser.tab", map[string]any{"select": "kernel"}},
		{"close the wikipedia tab", "act.close-tab", "browser.tab", map[string]any{"select": "wikipedia"}},
		{"close the active tab", "act.close-tab", "browser.tab", map[string]any{"tabPos": "active"}},
		{"close the last tab", "act.close-tab", "browser.tab", map[string]any{"tabPos": "last"}},
		{"close the first tab", "act.close-tab", "browser.tab", map[string]any{"tabPos": "first"}},
		{"close the second tab", "act.close-tab", "browser.tab", map[string]any{"tabPos": "nth:2"}},
		{"reopen the closed tab", "act.reopen-closed-tab", "browser.tab", map[string]any{}},
		{"close all tabs except the active one", "act.close-tab", "browser.tab", map[string]any{"others": true}},
		{"close other tabs", "act.close-tab", "browser.tab", map[string]any{"others": true}},
		{"close the other tabs but keep this one", "act.close-tab", "browser.tab", map[string]any{"others": true}},
		{"close the previous three tabs", "act.close-tab", "browser.tab", map[string]any{"count": 3, "previous": true}},
		{"close three tabs", "act.close-tab", "browser.tab", map[string]any{"count": 3}},
	}
	for _, c := range cases {
		res := ResolveLocalCtx(g, c.req, browserOnScreenTabs)
		if res == nil {
			t.Fatalf("%q -> nil", c.req)
		}
		if res.ActionID != c.action {
			t.Errorf("%q -> action %s, want %s (%s)", c.req, res.ActionID, c.action, res.Reason)
			continue
		}
		if res.ConceptID != c.target && !g.IsA(res.ConceptID, c.target) {
			t.Errorf("%q -> target %s, want %s", c.req, res.ConceptID, c.target)
		}
		for k, v := range c.params {
			if got := res.Params[k]; got != v {
				t.Errorf("%q -> params[%s] = %v, want %v (all: %v)", c.req, k, got, v, res.Params)
			}
		}
		for _, k := range []string{"select", "tabPos", "others", "count", "previous"} {
			if _, want := c.params[k]; !want {
				if got, has := res.Params[k]; has {
					t.Errorf("%q -> params[%s] = %v, want it unset (all: %v)", c.req, k, got, res.Params)
				}
			}
		}
	}
	// "click About" (no "tab" in it) is still the page's link.
	if res := ResolveLocalCtx(g, "click About", browserOnScreenTabs); res == nil || !strings.Contains(res.ConceptID, "link") || res.Params["select"] != "about" {
		t.Fatalf("click About -> %+v, want the page link picked by its word", res)
	}
	// "open a new tab" stays the browser's new-tab way.
	if res := ResolveLocalCtx(g, "open a new tab", browserOnScreenTabs); res == nil || res.ActionID != "act.new-tab" {
		t.Fatalf("open a new tab -> %+v, want act.new-tab", res)
	}
	// "open a new tab and go to example.com" opens the site (the new tab is
	// part of that way).
	if res := ResolveLocalCtx(g, "open a new tab and go to example.com", browserOnScreenTabs); res == nil || res.ConceptID != "web.site" {
		t.Fatalf("open a new tab and go to example.com -> %+v, want the website", res)
	}
	// Without a browser on screen, "close the tab" is the generic tab and
	// "switch to the tab with wikipedia" does not become a browser tab.
	if res := ResolveLocalCtx(g, "switch to the tab with wikipedia", ResolveContext{}); res != nil && res.ActionID == "act.click" && res.Params["select"] == "wikipedia" && res.ConceptID == "browser.tab" {
		t.Fatalf("no browser on screen: %+v", res)
	}
}

// Questions about the tabs are a "tabs" question read from the strip.
func TestTabQuestions(t *testing.T) {
	cases := []struct {
		text     string
		kind     string
		active   bool
		count    bool
		notATabQ bool
	}{
		{"which tab is active?", "tabs", true, false, false},
		{"what is the active tab?", "tabs", true, false, false},
		{"which tab is shown?", "tabs", true, false, false},
		{"what tabs are open?", "tabs", false, false, false},
		{"how many tabs are open?", "tabs", false, true, false},
		{"what's on the screen?", "what", false, false, true},
		{"what windows are open?", "count", false, false, true}, // the window list (openWindowsQuestion), not the tab strip
	}
	for _, c := range cases {
		q := parseQuestion(c.text, "browser.tab", "browser tab")
		if q == nil {
			t.Fatalf("%q -> nil", c.text)
		}
		if q.Kind != c.kind {
			t.Errorf("%q -> kind %s, want %s", c.text, q.Kind, c.kind)
		}
		if !c.notATabQ && (q.Active != c.active || q.Count != c.count) {
			t.Errorf("%q -> active=%v count=%v, want %v/%v", c.text, q.Active, q.Count, c.active, c.count)
		}
	}
}

// The tab a request names: its title words, and its place on the strip.
func TestTabSelector(t *testing.T) {
	cases := []struct {
		text, sel, pos string
	}{
		{"switch to the tab with wikipedia", "wikipedia", ""},
		{"close the tab with kernel", "kernel", ""},
		{"close the tab showing python.org", "python.org", ""},
		{"switch to the tab called Example Domain", "example domain", ""},
		{"close the last tab", "", "last"},
		{"close the first tab", "", "first"},
		{"close the third tab", "", "nth:3"},
		{"close the active tab", "", "active"},
		{"close the current tab", "", "active"},
		{"go to the next tab", "", "next"},
		{"go to the previous tab", "", "previous"},
		{"close the previous three tabs", "", "previous"}, // a count with the "previous" side (the strip's count logic), no title
		{"close three tabs", "", ""},
		{"close all tabs except the active one", "", "active"},
		{"close other tabs", "", ""},
	}
	for _, c := range cases {
		sel, pos := tabSelector(c.text)
		if sel != c.sel || pos != c.pos {
			t.Errorf("tabSelector(%q) = (%q, %q), want (%q, %q)", c.text, sel, pos, c.sel, c.pos)
		}
	}
}

// The header band a maximized Chromium window has (the header probers find a
// band at the top of the window) is its tab strip, not a title bar: the tabs
// are read from it even when the toolbar row under it carries two labels of
// its own. The labels are the ones read off a live frame.
func TestBrowserChromeRowsKeepsTheStripInsideTheHeaderBand(t *testing.T) {
	wr := Rect{0, 27, 1920, 1080}
	labels := []*Evidence{
		labelEv(Rect{11, 39, 128, 55}, "7-% (0 New Tab"),
		labelEv(Rect{252, 39, 422, 55}, "x @) Example Domain"),
		labelEv(Rect{490, 39, 660, 55}, "x @) Example Domain"),
		labelEv(Rect{728, 39, 898, 55}, "x @) Example Domain"),
		labelEv(Rect{966, 39, 1136, 55}, "x @) Example Domain"),
		labelEv(Rect{1204, 39, 1374, 55}, "m, \" ~.'~"),
		labelEv(Rect{72, 41, 128, 53}, "New Tab"),
		labelEv(Rect{310, 41, 422, 56}, "Example Domain"),
		labelEv(Rect{1024, 41, 1136, 56}, "Example Domain"),
		labelEv(Rect{1262, 42, 1374, 54}, "Example Domain"), // read against the active tab's own fill
		labelEv(Rect{253, 43, 261, 51}, "×"),
		labelEv(Rect{1205, 43, 1213, 51}, "x"),
		labelEv(Rect{1478, 43, 1486, 51}, "+"),
		labelEv(Rect{16, 77, 246, 98}, ""),
		labelEv(Rect{1757, 77, 1900, 98}, ""),
	}
	headers := []*Evidence{
		{ConceptID: "desktop.window-header", ProberID: "pixel.header", Conf: 0.85, Rect: Rect{0, 27, 1920, 47}, At: time.Now()},
		{ConceptID: "desktop.window-header", ProberID: "x11.windows", Conf: 0.85, Rect: Rect{0, 27, 1920, 61}, At: time.Now()},
	}
	own := func(r Rect) bool { return wr.ContainsRect(r) }
	readText := func(r Rect) string {
		for _, l := range labels {
			if l.Rect == r {
				return l.DetailString("text")
			}
		}
		return ""
	}
	_, tabs, _, newTab := browserChromeRows(labels, headers, wr, own, readText)
	if len(tabs) != 6 {
		var got []string
		for _, tb := range tabs {
			got = append(got, fmt.Sprintf("%v %s", tb.Rect, tb.DetailString("text")))
		}
		t.Fatalf("tabs = %d (%s), want 6 (the strip inside the header band)", len(tabs), strings.Join(got, " ; "))
	}
	if newTab.Empty() || newTab.X0 < 1470 {
		t.Fatalf("new-tab button = %v, want the + at ~1478", newTab)
	}
	// The active tab's garbled line is replaced by the better reading of
	// the same extent.
	var active string
	for _, tb := range tabs {
		if tb.Rect.X0 >= 1200 && tb.Rect.X0 < 1300 {
			active = tb.DetailString("text")
		}
	}
	if !strings.EqualFold(active, "Example Domain") {
		t.Fatalf("the active tab reads %q, want the better reading", active)
	}
	// A window-manager title bar (a centered title alone) still gives the
	// strip to the row under it.
	labels2 := []*Evidence{
		labelEv(Rect{880, 105, 1020, 121}, "Wikipedia - Falkon"),
		labelEv(Rect{224, 136, 340, 152}, "Example Domain"),
		labelEv(Rect{400, 136, 510, 152}, "Wikipedia"),
		labelEv(Rect{360, 140, 368, 148}, "x"),
	}
	wr2 := Rect{200, 100, 1700, 900}
	headers2 := []*Evidence{{ConceptID: "desktop.window-header", ProberID: "x11.windows", Conf: 0.85, Rect: Rect{200, 100, 1700, 134}, At: time.Now()}}
	_, tabs2, _, _ := browserChromeRows(labels2, headers2, wr2, func(r Rect) bool { return wr2.ContainsRect(r) }, func(Rect) string { return "" })
	if len(tabs2) != 2 || tabs2[0].Rect.Y0 < 130 {
		t.Fatalf("under a title bar the strip is the row below it: %v", rectsOf(tabs2))
	}
}
