package conceptspace

import (
	"testing"
	"time"
)

// A website address in a request about a tab ("right click on the tab with
// example.com", "switch to the tab with python.org", "close the tab with
// kernel.org") names that tab — the strip's tab, not a page to open. The
// address's own words are not other concepts either ("python" is not the
// Python app, "kernel" not the kernel).
func TestTabRequestWithDomainNamesTheTab(t *testing.T) {
	s := newTestSpace(t)
	g := s.Graph()
	rc := ResolveContext{
		Site:     "example.org",
		OnScreen: func(id string) bool { return id == "browser.tab" || id == "web.page" || id == "desktop.web-browser" },
	}
	cases := []struct {
		text   string
		action string
		sel    string
	}{
		{"right click on the tab with example.com", "act.right-click", "example.com"},
		{"right click on the tab with wikipedia", "act.right-click", "wikipedia"},
		{"switch to the tab with python.org", "act.click", "python.org"},
		{"close the tab with kernel.org", "act.close-tab", "kernel.org"},
		{"close the tab with example.com", "act.close-tab", "example.com"},
	}
	for _, c := range cases {
		res := ResolveLocalCtx(g, c.text, rc)
		if res == nil {
			t.Fatalf("%q resolved to nil", c.text)
		}
		if res.ConceptID != "browser.tab" {
			t.Errorf("%q -> concept %s, want browser.tab", c.text, res.ConceptID)
		}
		if res.ActionID != c.action {
			t.Errorf("%q -> action %s, want %s", c.text, res.ActionID, c.action)
		}
		if got, _ := res.Params["select"].(string); got != c.sel {
			t.Errorf("%q -> select %q, want %q", c.text, got, c.sel)
		}
	}
	// Navigation to a site is still navigation.
	for _, text := range []string{"go to example.com", "open a new tab and go to example.com", "open example.com in a new tab"} {
		res := ResolveLocalCtx(g, text, rc)
		if res == nil || res.ConceptID != "web.site" || res.Params["domain"] != "example.com" {
			t.Errorf("%q -> %+v, want the site to open", text, res)
		}
	}
}

// A page link that happens to share a tab's name is not what "click on the
// tab with wikipedia" wants: the words name a tab of the strip.
func TestPageLinkNeverTakesATabRequest(t *testing.T) {
	s := newTestSpace(t)
	g := s.Graph()
	rc := ResolveContext{Site: "en.wikipedia.org", OnScreen: func(string) bool { return true }}
	res := ResolveLocalCtx(g, "click on the tab with wikipedia", rc)
	if res == nil || res.ConceptID != "browser.tab" {
		t.Fatalf("click on the tab with wikipedia -> %+v, want browser.tab", res)
	}
}

// A tab-row label read whole (it swallowed two tab titles and ends a pixel
// above them: "Wikipedia, the free encyclopedia" on one row, "Example
// Domain" on the next) is not a tab of its own — the titles it swallowed are
// the tabs, so a strip of three tabs reads as three.
func TestMergedTabRowLabelDoesNotSwallowTheTitles(t *testing.T) {
	mk := func(r Rect, text string) *Evidence {
		return &Evidence{ConceptID: "desktop.label", ProberID: "pixel.text", Conf: 0.7, Rect: r,
			Details: map[string]any{"text": text}, At: time.Now()}
	}
	labels := []*Evidence{
		mk(Rect{72, 41, 137, 56}, "wikipedia"),
		mk(Rect{144, 41, 231, 56}, "the free encyclopedia"),
		mk(Rect{310, 41, 422, 56}, "Example Domain"),
		mk(Rect{550, 42, 716, 51}, "The Linux Kernel Archives"),
		// the whole row read as one label, one pixel shorter than the titles
		mk(Rect{11, 39, 422, 55}, "wikipedia. the free ency x ( Example Domain"),
	}
	readText := func(r Rect) string {
		for _, l := range labels {
			if l.Rect == r {
				return l.DetailString("text")
			}
		}
		return ""
	}
	_, tabs, _, _ := browserChromeRows(labels, nil, Rect{0, 27, 1920, 1080}, nil, readText)
	// "wikipedia" and "the free encyclopedia" sit next to each other and are
	// one tab's title read in two: three tabs, none of them the whole row.
	if len(tabs) != 3 {
		t.Fatalf("tabs = %d (%v), want 3", len(tabs), tabRectsTexts(tabs))
	}
	for _, tb := range tabs {
		if tb.Rect.W() > 200 {
			t.Errorf("a merged label stayed a tab: %v %q", tb.Rect, tb.DetailString("text"))
		}
	}
}

func tabRectsTexts(tabs []*Evidence) []string {
	var out []string
	for _, tb := range tabs {
		out = append(out, tb.DetailString("text"))
	}
	return out
}

// "click on Close other tabs" with the tab's menu open names that menu's
// entry; the entry's line is matched even when the letter reader dropped the
// spaces ("closeothertabs") or misread a letter.
func TestTabMenuEntryNamedAndMatched(t *testing.T) {
	kinds := map[string]string{
		"click on Close other tabs":    "close-others",
		"click on Close":               "close",
		"click on Reopen closed tab":   "reopen",
		"click on Close tabs to right": "close-right",
		"close the tab with kernel":    "", // no click: the strip's own tab
		"what tabs are open?":          "",
	}
	for text, want := range kinds {
		if got := tabMenuEntryKind(Tokenize(text)); got != want {
			t.Errorf("tabMenuEntryKind(%q) = %q, want %q", text, got, want)
		}
	}
	lines := map[string]string{
		"close other tabs":        "close-others",
		"closeothertabs":          "close-others",
		"Close other tabs":        "close-others",
		"close tabs to the right": "close-right",
		"close tabs to the r1ght": "close-right",
		"Close":                   "close",
		"clos":                    "close",
		"Reopen closed tab":       "reopen",
	}
	for txt, want := range lines {
		if got := tabMenuLineMatch(txt, want); !got {
			t.Errorf("tabMenuLineMatch(%q, %s) = false", txt, want)
		}
	}
	if tabMenuLineMatch("New tab to the right", "close") {
		t.Errorf("new tab to the right matched the close entry")
	}
}
