package conceptspace

import (
	"strings"
	"testing"
)

// The browser and the web are in the concept space as a connected hierarchy:
// parts, kinds, what acts on what, and what each action brings about.
func TestBrowserAndWebConcepts(t *testing.T) {
	g := SeedGraph()
	for _, id := range []string{
		"browser.window", "browser.chrome", "browser.viewport", "browser.tab-bar", "browser.tab",
		"browser.tab-close", "browser.tab-new-button", "browser.tab-loading", "browser.tab-crashed",
		"browser.crash-page", "browser.crash-reload-button", "browser.tab-unresponsive",
		"browser.nav-toolbar", "browser.back-button", "browser.forward-button", "browser.reload-button",
		"browser.url-bar", "browser.url-field", "browser.url-security-indicator", "browser.url-star",
		"browser.url-suggestions", "browser.search-bar", "browser.menu-button", "browser.app-menu",
		"browser.tab-menu", "browser.page-menu", "browser.bookmarks-bar", "browser.find-bar",
		"browser.settings", "browser.settings.privacy", "browser.setting.default-search",
		"browser.internal-page", "browser.page.preferences", "browser.error-page",
		"browser.certificate-warning", "browser.devtools", "browser.scroll", "browser.scrollbar",
		"web.url", "web.domain", "web.tld", "web.url-path", "web.url-query", "web.url-fragment",
		"web.page", "web.page.header", "web.page.nav", "web.page.content", "web.page.link",
		"web.page.html", "web.error-page", "web.error.not-found", "web.error.connection-failed",
		"web.state.loading", "web.state.loaded", "web.state.failed", "web.state.crashed",
		"net.scheme", "net.scheme.https", "net.scheme.http", "net.scheme.about", "net.scheme.chrome",
		"net.http-method", "net.method.get", "net.method.post", "net.header", "net.body",
		"net.status.200", "net.status.404", "net.status.500", "net.redirect", "net.tls",
		"net.tls-handshake", "net.dns-query", "net.tcp-connection", "net.port.443",
		"net.user-agent", "net.session", "net.origin", "net.exchange",
	} {
		if _, ok := g.Get(id); !ok {
			t.Errorf("concept %q missing", id)
		}
	}

	has := func(from, rel, to string) bool {
		for _, e := range g.Out(from, rel) {
			if e.To == to {
				return true
			}
		}
		return false
	}
	for _, w := range []struct{ from, rel, to string }{
		{"browser.window", RelIsA, CWindow},
		{"browser.tab", RelIsA, "desktop.tab"},
		{"browser.url-bar", RelIsA, "desktop.address-bar"},
		{"browser.url-bar", RelHasPart, "browser.url-field"},
		{"browser.url-bar", RelShows, "net.url"},
		{"browser.viewport", RelShows, "web-page"},
		{"browser.tab-bar", RelHasPart, "browser.tab"},
		{"browser.tab", RelHasPart, "browser.tab-close"},
		{"browser.tab-crashed", RelIsA, "web.state.failed"},
		{"browser.crash-page", RelHasPart, "browser.crash-reload-button"},
		{"browser.menu-button", RelExpect, "browser.app-menu"},
		{"browser.app-menu", RelIsA, CMenu},
		{"browser.url-bar", RelExpect, "web-page"},
		{"browser.scroll", RelIsA, "act.scroll"},
		{"browser.viewport", RelAffords, "browser.scroll"},
		{"desktop.web-browser", RelIsA, "net.client"},
		{"desktop.web-browser", RelShows, "web-page"},
		{"web.url", RelIsA, "net.url"},
		{"web.url", RelHasPart, "net.scheme"},
		{"web.url", RelHasPart, "web.domain"},
		{"web.page", RelIsA, "web.document"},
		{"web.page", RelHasPart, "web.page.content"},
		{"web.page.link", RelAffords, "act.click"},
		{"web.error.not-found", RelRequires, "net.status.404"},
		{"net.scheme.https", RelRequires, "net.tls"},
		{"net.https", RelRequires, "net.tls"},
		{"net.http", RelRequires, "net.tcp-connection"},
		{"net.request", RelHasPart, "net.http-method"},
		{"net.response", RelHasPart, "net.status-code"},
		{"net.client", RelCauses, "net.request"},
		{"net.server", RelCauses, "net.response"},
		{"net.exchange", RelHasPart, "net.request"},
		{"net.exchange", RelHasPart, "net.response"},
	} {
		if !has(w.from, w.rel, w.to) {
			t.Errorf("missing edge %s -%s-> %s", w.from, w.rel, w.to)
		}
	}

	// Browser requests resolve to the browser concepts.
	for _, c := range []struct{ text, concept, action string }{
		{"open browser settings", "browser.settings", "act.open"},
		{"open browser", "desktop.web-browser", "act.open"},
		{"type in the url bar", "desktop.address-bar", "act.type"},
	} {
		res := ResolveLocal(g, c.text)
		if res == nil || res.ConceptID != c.concept || res.ActionID != c.action {
			t.Errorf("%q → %+v, want %s/%s", c.text, res, c.concept, c.action)
		}
	}

	// Requirements of a visual browser concept are ordered by probability.
	reqs := g.Requirements("browser.url-bar")
	if len(reqs) == 0 {
		t.Fatal("browser.url-bar has no requirements")
	}
	for i := 1; i < len(reqs); i++ {
		if reqs[i].P > reqs[i-1].P {
			t.Fatalf("requirements not ordered by probability")
		}
	}
}

// Fixes for the bugs the corpus exposed: an action alias must not steal the
// start of an object's name, a wait has a duration and not a digit key, and
// a shift named with pixels is not a side to jump to.
func TestResolverFixesFromTheCorpus(t *testing.T) {
	g := SeedGraph()
	if res := ResolveLocal(g, "change the desktop background to red"); res == nil || res.ConceptID != "desktop.wallpaper" || res.ActionID != "act.set" || res.Params["value"] != "color.red" {
		t.Errorf("desktop background change → %+v", res)
	}
	if res := ResolveLocal(g, "wait for 5 minutes"); res == nil || res.ActionID != "act.wait" || res.ConceptID != "display" || res.Params["ms"] != 300000 {
		t.Errorf("wait 5 minutes → %+v", res)
	}
	if res := ResolveLocal(g, "move the window to the left on 300 pixels"); res == nil || res.ActionID != "act.move" || res.Params["dx"] != -300 {
		t.Errorf("move 300 pixels → %+v", res)
	}
	// A bare side is a place, not a shift.
	if res := ResolveLocal(g, "move the terminal window to the left"); res == nil || res.Params["corner"] != "left-center" || res.Params["dx"] != nil {
		t.Errorf("move to the left → %+v", res)
	}
	// A misspelling one slip away from a known word is read as that word.
	for _, c := range []struct{ text, concept, action string }{
		{"open a mneu", CMenu, "act.open"},
		{"close temirnal window", "desktop.terminal", "act.close"},
		{"open file manger", "desktop.file-manager", "act.open"},
		{"chnage workspace", "fn.switch-workspace", "act.switch-workspace"},
	} {
		res := ResolveLocal(g, c.text)
		if res == nil || res.ActionID != c.action {
			t.Errorf("typo %q → %+v, want %s", c.text, res, c.action)
		}
	}
	// Unknown words are not turned into something else.
	if res := ResolveLocal(g, "open the blah"); res == nil || res.ConceptID != "display" {
		t.Errorf("unknown word mangled: %+v", res)
	}
	if res := ResolveLocal(g, "change workspace"); res == nil || res.ActionID != "act.switch-workspace" {
		t.Errorf("change workspace → %+v", res)
	}
	if res := ResolveLocal(g, "open a menu"); res == nil || res.ConceptID != CMenu || res.ActionID != "act.open" {
		t.Errorf("open a menu → %+v", res)
	}
	_ = strings.TrimSpace
}
