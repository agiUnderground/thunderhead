package conceptspace

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// Follow-up completion keeps a click that names its own words ("click on
// About" after "go to freebsd.org") as written: the previous request's
// subject ("website") is not appended, and the words become the page link to
// click.
func TestClickOnNamedTextIsNotCompletedWithThePreviousSubject(t *testing.T) {
	g := SeedGraph()
	if eff, ok := CompleteFollowup(g, "click on About", "go to freebsd.org"); ok {
		t.Fatalf("click on About was completed as %q, want it kept as written", eff)
	}
	if eff, ok := CompleteFollowup(g, "click on it", "go to freebsd.org"); !ok || !strings.Contains(eff, "website") {
		t.Fatalf("click on it = %q (ok=%v), want the previous subject appended", eff, ok)
	}
	// The words still pick the page content, never a browser tab.
	rc := ResolveContext{
		Site: "freebsd.org",
		OnScreen: func(id string) bool {
			switch id {
			case "desktop.web-browser", "browser.tab", "browser.tab-bar", "browser.chrome", "web.page", "web.site":
				return true
			}
			return false
		},
	}
	res := ResolveLocalCtx(g, "click on About website", rc)
	if res == nil || res.ActOn != "web.page.link" || res.ActionID != "act.click" {
		t.Fatalf("click on About website -> %+v, want act.click on web.page.link", res)
	}
	if sel, _ := res.Params["select"].(string); strings.TrimSpace(sel) != "about" {
		t.Fatalf("select = %q, want just the named words (about)", sel)
	}
}

// A browser window on screen shows a web page: the page (and its links) are
// facts of the current state even when the frame carries no evidence of them
// (an unchanged screen is not re-read), so a request about the page's content
// ("click on About") is executed directly instead of planning steps to bring
// a page there.
func TestPlanFactsBrowserWindowShowsAPage(t *testing.T) {
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s})
	wj := layerTestX11(x11Window{ID: 30, Title: "The FreeBSD Project - Chromium", Class: "Chromium-browser", Instance: "chromium", Type: "normal", X: 0, Y: 27, Width: 1920, Height: 1053, StackRank: 1})
	f := r.planFacts(&Observation{Windows: wj, W: 1920, H: 1080})
	if !f.has("web.page.link") {
		t.Fatal("a browser window on screen does not put the page's links in the current state")
	}
	// Without a browser window the page facts are not assumed.
	empty := r.planFacts(&Observation{Windows: `{"windows":[]}`, W: 1920, H: 1080})
	if empty.has("web.page.link") {
		t.Fatal("page links claimed on screen with no browser window open")
	}
}

// An empty package index (a fresh container: /var/lib/apt/lists has no
// Packages file) is refreshed first, in the same command as the install —
// never by opening a second terminal for the refresh.
func TestInstallRefreshesAStalePackageIndexInTheSameCommand(t *testing.T) {
	dir := t.TempDir()
	old := aptListsDir
	aptListsDir = dir
	t.Cleanup(func() { aptListsDir = old })
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, Request: "install firefox"})
	if !r.packageIndexStale() {
		t.Fatal("a directory with no package lists is not reported stale")
	}
	pre := r.indexRefreshPrefix()
	if !strings.HasPrefix(pre, "apt-get update") {
		t.Fatalf("indexRefreshPrefix = %q, want the apt index refresh", pre)
	}
	if err := os.WriteFile(filepath.Join(dir, "archive.ubuntu.com_ubuntu_dists_Packages.lz4"), []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}
	if r.packageIndexStale() {
		t.Fatal("a built package index is reported stale")
	}
	if pre := r.indexRefreshPrefix(); pre != "" {
		t.Fatalf("indexRefreshPrefix = %q with a built index, want none", pre)
	}
}
