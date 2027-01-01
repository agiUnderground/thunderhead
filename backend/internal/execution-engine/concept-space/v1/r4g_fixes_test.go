package conceptspace

import (
	"strings"
	"testing"
)

// r4gBrowserOnScreen is the browser context a request about an open browser page
// is read in (site or not).
var r4gBrowserOnScreen = ResolveContext{OnScreen: func(id string) bool {
	switch id {
	case "browser.tab", "browser.tab-bar", "browser.tab-new-button", "desktop.web-browser", "browser.window",
		"web.page", "web.site", "browser.url-bar", "browser.viewport":
		return true
	}
	return false
}}

// "open a new window" in the browser is the browser's own new window
// (act.open-in-new-window), never the file manager (Thunar).
func TestR4gNewWindowResolvesToBrowser(t *testing.T) {
	g := SeedGraph()
	withThunar := ResolveContext{OnScreen: func(id string) bool {
		switch id {
		case "browser.tab", "browser.tab-bar", "desktop.web-browser", "browser.window", "web.page", "web.site",
			"desktop.file-manager", "fm.window", "desktop.window", "window":
			return true
		}
		return false
	}}
	for _, rc := range []ResolveContext{{}, r4gBrowserOnScreen, withThunar} {
		for _, req := range []string{"open a new window", "open new window", "open a new window in the browser"} {
			res := ResolveLocalCtx(g, req, rc)
			if res == nil || res.ActionID != "act.open-in-new-window" {
				t.Errorf("%q -> %+v, want act.open-in-new-window", req, res)
				continue
			}
			if g.IsA(res.ConceptID, "desktop.file-manager") || g.IsA(res.ActOn, "desktop.file-manager") {
				t.Errorf("%q -> target %s (the file manager), want the browser's window", req, res.ConceptID)
			}
		}
	}
}

// "open a new window" after the file manager was opened is still the browser's
// new window: the follow-up never appends the previous subject ("... file
// manager"), so a live desktop with Thunar on screen opens the browser's own
// window (Ctrl+N) and never a Thunar one.
func TestR4gNewWindowIsNotTurnedIntoFileManagerFollowup(t *testing.T) {
	g := SeedGraph()
	for _, prev := range []string{"open file manager", "show the Downloads folder", "go to example.org", "open a browser"} {
		if eff, ok := CompleteFollowup(g, "open a new window", prev); ok {
			t.Errorf("after %q: CompleteFollowup(%q) = %q (ok), want the request unchanged", prev, "open a new window", eff)
		}
	}
	if eff, ok := CompleteFollowup(g, "open a new tab", "open file manager"); ok {
		t.Errorf("open a new tab after the file manager was rewritten as %q", eff)
	}
}

// "type example.org in the address bar and press enter": the address-bar way
// already pressed Enter; the trailing "press enter" clause is reported done,
// never pressed again or reported broken.
func TestR4gBareEnterAfterAddressBarIsDone(t *testing.T) {
	g := SeedGraph()
	for _, c := range []string{"press enter", "hit enter", "then press enter"} {
		if !clauseIsBareEnter(g, c) {
			t.Errorf("%q is not read as a bare Enter press", c)
		}
	}
	for _, c := range []string{"press escape", "type example.org", "click the link hello"} {
		if clauseIsBareEnter(g, c) {
			t.Errorf("%q was read as a bare Enter press", c)
		}
	}
	if !stepSubmittedWithEnter(g, &Resolution{ActionID: "act.open", ConceptID: "web.site"}) {
		t.Error("opening a site in the address bar did not press Enter")
	}
	for _, last := range []*Resolution{
		{ActionID: "act.click", ConceptID: "web.page.link"},
		{ActionID: "act.open", ConceptID: "desktop.file-manager"},
		{ActionID: "act.key", ConceptID: "display"},
		nil,
	} {
		if stepSubmittedWithEnter(g, last) {
			t.Errorf("%+v was taken as a step that already pressed Enter", last)
		}
	}
	// Every clause of the compound request still resolves on its own.
	clauses := Clauses("type example.org in the address bar and press enter")
	if len(clauses) != 2 {
		t.Fatalf("clauses = %q, want 2", clauses)
	}
	if res := ResolveLocalCtx(g, clauses[0], r4gBrowserOnScreen); res == nil || res.ConceptID != "web.site" || res.ActionID != "act.open" {
		t.Fatalf("clause %q -> %+v, want the site opened in the browser", clauses[0], res)
	}
	if !clauseIsBareEnter(g, clauses[1]) {
		t.Fatalf("clause %q is not a bare Enter press", clauses[1])
	}
}

// "download the link X" on a page is the page's link named X — whether the
// site is known or not, whether X is written plain, quoted or after "named",
// and whether X is a file name like "download-me.txt" (masked out of the
// concept matching) or an archive name carrying a program word ("tar").
func TestR4gDownloadLinkSelectsTheNamedLink(t *testing.T) {
	g := SeedGraph()
	cases := []struct {
		req  string
		sel  string
		act  string
		site string
	}{
		{"download the link hello-2.12.tar.gz", "download hello 2 12 tar gz", "act.download", "ftp.gnu.org"},
		{"download the link hello-2.12.tar.gz", "download hello 2 12 tar gz", "act.download", ""},
		{"download link hello-2.12.tar.gz", "download hello 2 12 tar gz", "act.download", ""},
		{"download the link named hello-2.12.tar.gz", "hello 2 12 tar gz", "act.download", ""},
		{"download the link 'hello-2.12.tar.gz'", "hello 2 12 tar gz", "act.download", ""},
		{"download the link `hello-2.12.tar.gz`", "download hello 2 12 tar gz", "act.download", ""},
		{"download the hello-2.12.tar.gz link", "download hello 2 12 tar gz", "act.download", "ftp.gnu.org"},
		{"click the link hello-2.12.tar.gz", "hello 2 12 tar gz", "act.click", ""},
		{"download the link hello-2.12", "download hello 2 12", "act.download", ""},
		{"download the link download-me.txt", "download me txt", "act.download", "ftp.gnu.org"},
		{"download the link download-me.txt", "download me txt", "act.download", ""},
	}
	for _, c := range cases {
		rc := r4gBrowserOnScreen
		rc.Site = c.site
		res := ResolveLocalCtx(g, c.req, rc)
		if res == nil {
			t.Errorf("[%q] %q -> nil", c.site, c.req)
			continue
		}
		if res.ActionID != c.act {
			t.Errorf("[%q] %q -> action %s, want %s", c.site, c.req, res.ActionID, c.act)
		}
		if res.ConceptID != "web.page.link" {
			t.Errorf("[%q] %q -> target %s, want the page link (not the connection/archive)", c.site, c.req, res.ConceptID)
		}
		if got, _ := res.Params["select"].(string); got != c.sel {
			t.Errorf("[%q] %q -> select %q, want %q", c.site, c.req, got, c.sel)
		}
	}
	// "download the link" with no name at all is still the page's link when
	// the page is shown.
	rc := r4gBrowserOnScreen
	rc.Site = "ftp.gnu.org"
	if res := ResolveLocalCtx(g, "download the link", rc); res == nil || res.ConceptID != "web.page.link" || res.ActionID != "act.download" {
		t.Errorf("download the link -> %+v, want act.download on the page link", res)
	}
}

// The named link's text selects the right one on a listing: the version's
// digits must match ("hello-2.12.tar.gz" is not "hello-2.10.tar.gz"), and the
// pick is the phrase match, so a visible other version never wins.
func TestR4gVersionedLinkPick(t *testing.T) {
	s := newTestSpace(t)
	r := &Runner{s: s}
	r.ep = &Episode{Target: &Resolution{ConceptID: "web.page.link", ActOn: "web.page.link", ActionID: "act.download",
		Params: map[string]any{"select": "hello 2 12 tar gz"}}}
	link := func(text string) *Instance {
		return &Instance{ConceptID: "web.page.link", Identified: true,
			Anchor: &Evidence{Details: map[string]any{"text": text, "word": text, "line": text, "file": true}}}
	}
	want := link("hello-2.12.tar.gz")
	other := link("hello-2.10.tar.gz")
	// A selector that keeps the request's verb word ("download hello 2 12
	// tar gz") still finds its link by the phrase after the verb.
	r.ep.Target.Params["select"] = "download hello 2 12 tar gz"
	if !r.phraseMatch(want) || r.phraseMatch(other) {
		t.Errorf("verb-worded selector: phraseMatch(want)=%v phraseMatch(other)=%v", r.phraseMatch(want), r.phraseMatch(other))
	}
	r.ep.Target.Params["select"] = "hello 2 12 tar gz"
	if !r.phraseMatch(want) {
		t.Error("the named link hello-2.12.tar.gz is not a phrase match")
	}
	if r.phraseMatch(other) {
		t.Error("hello-2.10.tar.gz was taken for the named hello-2.12.tar.gz")
	}
	sw, so := r.instanceTextMatch(want), r.instanceTextMatch(other)
	if sw <= so {
		t.Errorf("instanceTextMatch: named %d, other version %d — the named link must win", sw, so)
	}
	// A selector without a version still matches by its words.
	r.ep.Target.Params["select"] = "hello tar gz"
	if n := r.instanceTextMatch(other); n == 0 {
		t.Error("hello-2.10.tar.gz does not match the words hello tar gz")
	}
	// A version the page does not have is an anchor: another version is not
	// clicked in its place (the selector miss is reported honestly).
	if !containsPageAnchor(strings.Fields("hello 2 12 tar gz")) {
		t.Error("a versioned selector is not recognized as anchored")
	}
}

// A browser bubble inside the window (Chromium's "Restore pages?" notice) is
// not an open menu: "open the python tab" picks the strip's tab and is never
// hijacked as a menu-entry click.
func TestR4gTabRequestIsNeverAMenuEntry(t *testing.T) {
	g := SeedGraph()
	tab := &Resolution{ConceptID: "browser.tab", ActOn: "browser.tab", ActionID: "act.click",
		Tokens: []string{"open", "python", "tab"}, Params: map[string]any{"select": "python"}}
	if !tabSearchIsNotAMenuEntry(g, tab) {
		t.Error("click on the python tab was taken for a menu entry")
	}
	next := &Resolution{ConceptID: "browser.tab", ActOn: "browser.tab", ActionID: "act.click",
		Tokens: []string{"go", "next", "tab"}, Params: map[string]any{"tabPos": "next"}}
	if !tabSearchIsNotAMenuEntry(g, next) {
		t.Error("go to the next tab was taken for a menu entry")
	}
	// A tab-menu entry ("click on Close other tabs") is still a menu entry.
	closeOthers := &Resolution{ConceptID: "browser.tab", ActOn: "browser.tab", ActionID: "act.close-tab",
		Tokens: []string{"click", "close", "other", "tabs"}, Params: map[string]any{"others": true}}
	if tabSearchIsNotAMenuEntry(g, closeOthers) {
		t.Error("Click other tabs (a tab-menu entry) was refused as a menu entry")
	}
	// An entry of the open menu ("settings submenu") is unaffected.
	entry := &Resolution{ConceptID: "desktop.menu-entry", ConceptName: "menu entry", ActionID: "act.click",
		Tokens: []string{"settings"}, Params: map[string]any{"menuEntry": true}}
	if tabSearchIsNotAMenuEntry(g, entry) {
		t.Error("a named menu entry was refused as a menu entry")
	}
}
