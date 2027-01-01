package conceptspace

import (
	"fmt"
	"strings"
	"testing"
)

// r4aBrowserCtx is the resolution context of a browser page on screen at the
// given site.
func r4aBrowserCtx(site string) ResolveContext {
	return ResolveContext{Site: site, OnScreen: func(id string) bool {
		return id == "desktop.web-browser" || id == "web.page" || id == "browser.viewport" || id == "browser.tab"
	}}
}

// A page has its own Download button and Downloads link beside the browser's
// own downloads button: what the request says is clicked on the page is the
// page's element, and "download(s)" is its label — act.click with the label
// as the selector, never the browser's download action.
func TestR4aPageDownloadElementIsClicked(t *testing.T) {
	g := SeedGraph()
	for _, c := range []struct{ site, text, concept, action, sel string }{
		{"python.org", "click on downloads button", "web.page.button", "act.click", "download"},
		{"python.org", "click on the download button", "web.page.button", "act.click", "download"},
		{"python.org", "open the download page", "web.page.link", "act.click", "download"},
		{"python.org", "open download page", "web.page.link", "act.click", "download"},
		{"python.org", "open downloads", "web.page.link", "act.click", "download"},
		{"python.org", "open the docs page", "web.page.link", "act.click", "doc"},
		{"download.freebsd.org", "click on checksum link, sha512 one", "web.page.link", "act.click", "checksum sha512"},
		{"download.freebsd.org", "open download page", "web.page.link", "act.click", "download"},
		{"kernel.org", "download version 6.1.197", "web.page.link", "act.download", "version 6 1 197"},
		{"kernel.org", "download the link hello-2.12.1.tar.gz", "web.page.link", "act.download", "download hello 2 12 1 tar gz"},
		{"python.org", "click the sha512 link", "web.page.link", "act.click", "sha512"},
		{"python.org", "checksum sha512 link", "web.page.link", "act.click", "checksum sha512"},
	} {
		res := ResolveLocalCtx(g, c.text, r4aBrowserCtx(c.site))
		if res == nil {
			t.Errorf("%q (%s) resolved to nothing", c.text, c.site)
			continue
		}
		if res.ConceptID != c.concept || res.ActionID != c.action {
			t.Errorf("%q -> %s/%s, want %s/%s", c.text, res.ConceptID, res.ActionID, c.concept, c.action)
			continue
		}
		if sel, _ := res.Params["select"].(string); sel != c.sel {
			t.Errorf("%q select = %q, want %q", c.text, sel, c.sel)
		}
	}
	// The browser's own interface and other programs are not page elements.
	for _, req := range []string{"click the address bar", "click the browser's menu button", "open terminal"} {
		res := ResolveLocalCtx(g, req, r4aBrowserCtx("python.org"))
		if res != nil && res.ConceptID == "web.page.element" {
			t.Errorf("%q resolved to a page element (%+v)", req, res)
		}
	}
	// A site address stays a site even with a browser page open.
	if res := ResolveLocalCtx(g, "open python.org", r4aBrowserCtx("example.com")); res == nil || res.ConceptID != "web.site" {
		t.Errorf("open python.org -> %+v, want web.site", res)
	}
}

// "click 'Dismiss for 7 days'" finds the banner button on the page quoted or
// unquoted: the quoted phrase (or the words after the verb) is the selector
// and the element is a page element whose own reading names it.
func TestR4aQuotedAndUnquotedBannerText(t *testing.T) {
	g := SeedGraph()
	for _, text := range []string{"click 'Dismiss for 7 days'", `click "Dismiss for 7 days"`, "click Dismiss for 7 days"} {
		res := ResolveLocalCtx(g, text, r4aBrowserCtx("python.org"))
		if res == nil || res.ConceptID != "web.page.element" || res.ActionID != "act.click" {
			t.Fatalf("%q -> %+v, want web.page.element/act.click", text, res)
		}
		sel, _ := res.Params["select"].(string)
		if !strings.Contains(sel, "dismiss") || !strings.Contains(sel, "7") {
			t.Errorf("%q select = %q, want the banner's words (dismiss … 7)", text, sel)
		}
	}
}

// The anchored match: a digit is read reliably where letters may be misread,
// and the prompt's words keep their lengths on both sides of it.
func TestR4aAnchoredMatch(t *testing.T) {
	for _, c := range []struct {
		sel []string
		hay string
		min int
	}{
		{[]string{"dismiss", "7", "days"}, "Dismiss for 7 days", 3},
		// the letter reader misread "Dismiss" (7 letters, same length): the
		// anchor 7 and the word lengths (7, 3, 4) still find the row.
		{[]string{"dismiss", "7", "days"}, "Dlsniss for 7 days", 3},
		{[]string{"checksum", "sha512"}, "CHECKSUM.SHA512-FreeBSD-15.2-RELEASE-amd64", 2},
		{[]string{"checksum", "sha512"}, "CHECKSUM.SHA256-FreeBSD-15.2-RELEASE-amd64", 0},
		{[]string{"version", "6", "1", "197"}, "6.1.197", 1},
		{[]string{"version", "6", "1", "197"}, "6.6.100", 0},
	} {
		if got := len(anchoredTokens(c.sel, strings.Fields(readerNorm(c.hay)))); got < c.min {
			t.Errorf("anchoredTokens(%v, %q) = %d, want >= %d", c.sel, c.hay, got, c.min)
		}
	}
	// The anchored match never matches a row without the anchor: the sha256
	// row (read right or with the document's font misreads) is not sha512.
	for _, hay := range []string{
		"CHECKSUM.SHA256-FreeBSD-15.2-RELEASE-amd64",
		"CwHECKsuM.sHm56-Freel] ]:wsD-15.2-RELEAsE-amd6/:",
	} {
		if got := anchoredTokens([]string{"checksum", "sha512"}, strings.Fields(readerNorm(hay))); len(got) != 0 {
			t.Errorf("sha512 matched the sha256 row %q (%v)", hay, got)
		}
	}
	// The misread sha512 row ("SHA512" read as "sHm12") is still chosen: its
	// digits 12 are the selector's 512 in order, and its word has its length.
	if got := len(anchoredTokens([]string{"checksum", "sha512"}, strings.Fields(readerNorm("CwHECKsuM.sHm12-Freel] ]:wsD-15.2-RELEAsE-amd6/:")))); got < 1 {
		t.Errorf("the misread sha512 row was not matched (%d)", got)
	}
}

// The corrections after "click on checksum link, sha512 one" keep the page
// context of the previous request: "no, at the sha512 one" and "I mean
// checksum sha512 link" click the sha512 link, never the "digit 1 button".
func TestR4aChecksumCorrections(t *testing.T) {
	g := SeedGraph()
	prev := "click on checksum link, sha512 one"
	ctx := r4aBrowserCtx("download.freebsd.org")
	for _, c := range []struct {
		correction string
		eff        string
	}{
		{"at the sha512 one", "click on the link sha512"},
		{"checksum sha512 link", "click on the link checksum sha512"},
	} {
		eff, ok := CompleteCorrection(g, c.correction, prev)
		if !ok {
			t.Errorf("CompleteCorrection(%q) found nothing", c.correction)
			continue
		}
		if eff != c.eff {
			t.Errorf("CompleteCorrection(%q) = %q, want %q", c.correction, eff, c.eff)
		}
		res := ResolveLocalCtx(g, eff, ctx)
		if res == nil || res.ConceptID != "web.page.link" || res.ActionID != "act.click" {
			t.Errorf("%q -> %+v, want web.page.link/act.click", eff, res)
			continue
		}
		if sel, _ := res.Params["select"].(string); sel != "sha512" && sel != "checksum sha512" {
			t.Errorf("%q select = %q, want sha512", eff, sel)
		}
	}
	// The correction text as a request in the page's context is a page link.
	if res := ResolveLocalCtx(g, "checksum sha512 link", ctx); res == nil || res.ConceptID != "web.page.link" {
		t.Errorf("checksum sha512 link -> %+v, want web.page.link", res)
	}
}

// Scrolling speed: "slowly" and "very slowly" are small steps, "fast" big
// ones, and the speed is named in the resolution.
func TestR4aScrollSpeed(t *testing.T) {
	g := SeedGraph()
	for _, c := range []struct{ text, want string }{
		{"slowly scroll down", "slowly"},
		{"very slowly scroll down", "very slowly"},
		{"fast scroll down", "fast"},
		{"scroll down", ""},
	} {
		res := ResolveLocalCtx(g, c.text, ResolveContext{})
		if res == nil || res.ActionID != "act.scroll" {
			t.Fatalf("%q -> %+v, want act.scroll", c.text, res)
		}
		got, _ := res.Params["speed"].(string)
		if got != c.want {
			t.Errorf("%q speed = %q, want %q", c.text, got, c.want)
		}
		if dir, _ := res.Params["direction"].(string); dir != "down" {
			t.Errorf("%q direction = %q, want down", c.text, dir)
		}
	}
	// The detail names the speed (the plan describes itself with it).
	sp := &Space{graph: g, config: DefaultConfig()}
	r := &Runner{s: sp}
	for _, c := range []struct{ speed, dir, want string }{
		{"very slowly", "down", "scroll (down, very slowly)"},
		{"slowly", "down", "scroll (down, slowly)"},
		{"fast", "down", "scroll (down, fast)"},
	} {
		got := r.describePlan(Plan{Goal: "act.scroll", Primitive: "act.scroll", Params: map[string]any{"speed": c.speed, "direction": c.dir}})
		if got != c.want {
			t.Errorf("describePlan(%s) = %q, want %q", c.speed, got, c.want)
		}
	}
}

// "add to favorite" is the browser's bookmark (Ctrl+D); "open devtools" is
// the browser's developer tools (Ctrl+Shift+I). Both are the browser open
// now, never the GNOME dash or a generic open.
func TestR4aBookmarkAndDevtools(t *testing.T) {
	g := SeedGraph()
	sp := &Space{graph: g, config: DefaultConfig()}
	ctx := r4aBrowserCtx("python.org")
	for _, c := range []struct{ text, act, prim, key string }{
		{"add to favorite", "act.bookmark", "act.key", "ctrl+d"},
		{"add to favourites", "act.bookmark", "act.key", "ctrl+d"},
		{"bookmark this page", "act.bookmark", "act.key", "ctrl+d"},
		{"open devtools", "act.devtools", "act.key", "ctrl+shift+i"},
		{"open developer tools", "act.devtools", "act.key", "ctrl+shift+i"},
	} {
		res := ResolveLocalCtx(g, c.text, ctx)
		if res == nil {
			t.Errorf("%q resolved to nothing", c.text)
			continue
		}
		if res.ActionID != c.act || res.ConceptID != "desktop.web-browser" {
			t.Errorf("%q -> %s/%s, want desktop.web-browser/%s", c.text, res.ConceptID, res.ActionID, c.act)
			continue
		}
		plans := sp.Plans(res.ActionID, res.ActOn)
		if len(plans) == 0 || plans[0].Primitive != c.prim {
			t.Errorf("%q plans = %+v, want %s", c.text, plans, c.prim)
			continue
		}
		if key, _ := plans[0].Params["key"].(string); key != c.key {
			t.Errorf("%q plan key = %q, want %q", c.text, key, c.key)
		}
	}
}

// A click on a page element that starts a download expects the file in
// Downloads (and the page loading as the other outcome) — not a page content
// change that never comes, which made the engine click the button again and
// again.
func TestR4aDownloadClickExpectation(t *testing.T) {
	s := newTestSpace(t)
	r := &Runner{s: s}
	r.ep = &Episode{Target: &Resolution{}}
	// A page Download button picked by its label.
	r.ep.Target = &Resolution{ActOn: "web.page.button", ConceptID: "web.page.button", ActionID: "act.click",
		Params: map[string]any{"select": "download"}}
	inst := &Instance{ConceptID: "web.page.button", Anchor: &Evidence{Details: map[string]any{"text": "Download", "word": "Download", "line": "Download"}}}
	if !r.isPageDownload(r.ep.Target, inst) {
		t.Fatal("click on the page's Download button is not recognized as a download")
	}
	exps := r.expectations(r.ep.Target, Plan{Goal: "act.click", Primitive: "act.click"}, inst)
	var hasDownloaded, hasPage bool
	for _, e := range exps {
		if e.Relation == "downloaded" {
			hasDownloaded = true
		}
		if e.Relation == "content-changed" {
			hasPage = true
		}
	}
	if !hasDownloaded || !hasPage {
		t.Fatalf("download click expectations = %v, want the downloaded file (and the page load)", exps)
	}
	// A file link (detail "file") on the page is a download too.
	r.ep.Target = &Resolution{ActOn: "web.page.link", ConceptID: "web.page.link", ActionID: "act.click", Params: map[string]any{"select": "hello"}}
	fileInst := &Instance{ConceptID: "web.page.link", Anchor: &Evidence{Details: map[string]any{"word": "hello-2.12.1.tar.gz", "file": true}}}
	if !r.isPageDownload(r.ep.Target, fileInst) {
		t.Fatal("click on a file link is not recognized as a download")
	}
	// A plain page link that changes the page is not a download.
	r.ep.Target = &Resolution{ActOn: "web.page.link", ConceptID: "web.page.link", ActionID: "act.click", Params: map[string]any{"select": "docs"}}
	plain := &Instance{ConceptID: "web.page.link", Anchor: &Evidence{Details: map[string]any{"text": "Docs", "line": "Docs"}}}
	if r.isPageDownload(r.ep.Target, plain) {
		t.Fatal("a plain page link was taken for a download")
	}
}

// newDownloadSince reports a browser download the moment it starts under its
// temporary name, as the finished file name.
func TestR4aNewDownloadDuringTransfer(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("HOME", dir)
	if err := writeFileForTest(dir+"/Downloads/hello-2.12.1.tar.gz.crdownload", 1024); err != nil {
		t.Fatal(err)
	}
	downloadWatch.mu.Lock()
	downloadWatch.size, downloadWatch.since = nil, nil
	downloadWatch.mu.Unlock()
	p, ok := newDownloadSince(timeNowMinus(5))
	if !ok {
		t.Fatal("a .crdownload file landing in Downloads was not reported")
	}
	if want := dir + "/Downloads/hello-2.12.1.tar.gz"; p != want {
		t.Errorf("newDownloadSince = %q, want %q", p, want)
	}
	_ = fmt.Sprint(p)
}
