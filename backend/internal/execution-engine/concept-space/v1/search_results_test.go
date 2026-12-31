package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"testing"
)

// browserPageCtx is a browser showing a page on screen: the context of a
// request about the page's own content.
func browserPageCtx() ResolveContext {
	return ResolveContext{
		Site: "duckduckgo.com",
		OnScreen: func(id string) bool {
			switch id {
			case "desktop.web-browser", "browser.tab", "browser.tab-bar", "browser.chrome", "web.page", "web.site", "browser.viewport":
				return true
			}
			return false
		},
	}
}

// "open the first result" / "click the second result" on a search results
// page: the links of the page, picked by reading order — never the terminal's
// output (whose alias is "result").
func TestResultOrdinalResolvesToThePagesLinks(t *testing.T) {
	g := SeedGraph()
	rc := browserPageCtx()
	for _, c := range []struct {
		text string
		nth  int
	}{
		{"open the first result", 1},
		{"click the first result", 1},
		{"open the second result", 2},
		{"click the second result", 2},
		{"open the third result", 3},
		{"open result 2", 2},
		{"open the first link", 1},
		{"open the last result", -1},
	} {
		res := ResolveLocalCtx(g, c.text, rc)
		if res == nil {
			t.Fatalf("%q resolved to nothing", c.text)
		}
		if res.ActionID != "act.click" || res.ActOn != "web.page.link" {
			t.Fatalf("%q -> %s on %s, want act.click on web.page.link", c.text, res.ActionID, res.ActOn)
		}
		if n := intParam(res.Params, "nth"); n != c.nth {
			t.Fatalf("%q -> nth %d, want %d", c.text, n, c.nth)
		}
	}
	// A tab is the browser's own strip, not a page row.
	if res := ResolveLocalCtx(g, "open the first tab", rc); res == nil || res.ActOn == "web.page.link" {
		t.Fatalf("open the first tab -> %+v, want the browser's tab", res)
	}
	// Without a browser on screen nothing is a page link.
	if res := ResolveLocalCtx(g, "open the first result", ResolveContext{}); res != nil && res.ActOn == "web.page.link" {
		t.Fatalf("open the first result outside a browser -> %+v", res)
	}
}

// "click on vlc media player" while a browser shows a page: the program is
// not on screen, so the words are page content (a result title), not the
// program. With the program's window on screen the program itself is meant.
func TestClickOnProgramNameOffScreenTargetsPageText(t *testing.T) {
	g := SeedGraph()
	rc := browserPageCtx()
	res := ResolveLocalCtx(g, "click on vlc media player", rc)
	if res == nil || res.ActionID != "act.click" || res.ActOn != "web.page.link" {
		t.Fatalf("click on vlc media player -> %+v, want act.click on web.page.link", res)
	}
	if sel, _ := res.Params["select"].(string); !strings.Contains(sel, "vlc") || !strings.Contains(sel, "player") {
		t.Fatalf("select = %q, want the result title's words", sel)
	}
	// VLC itself on screen: its own window is what is clicked.
	rc2 := rc
	rc2.OnScreen = func(id string) bool {
		return id == "app.vlc" || id == "desktop.web-browser" || id == "web.page" || id == "browser.viewport"
	}
	if res2 := ResolveLocalCtx(g, "click on vlc media player", rc2); res2 == nil || res2.ActOn != "app.vlc" {
		t.Fatalf("click on vlc media player with VLC open -> %+v, want app.vlc", res2)
	}
}

// The nth result: the heading-sized link rows (result titles) in reading
// order are the pool when the page has them; the navigation links above the
// results are not results, and the words of one title are one row.
func TestPickNthInstanceReadingOrder(t *testing.T) {
	link := func(x, y int, line string, heading bool) *Instance {
		return &Instance{
			ConceptID: "web.page.link", Identified: true,
			Rect:   Rect{x, y, x + 80, y + 16},
			Anchor: &Evidence{ConceptID: "web.page.link", Details: map[string]any{"heading": heading, "line": line}},
		}
	}
	cands := []*Instance{
		link(180, 190, "All Images Videos News", false),      // the navigation row
		link(900, 940, "VLC media player - Wikipedia", true), // the second result's title
		link(170, 580, "VLC media player download", true),    // the first result's title
		link(570, 500, "Read more on Wikipedia", false),      // a small sidebar link
		link(280, 580, "VLC media player download", true),    // another word of the first title
	}
	first := pickNthInstance(cands, 1)
	if first == nil || first.Rect.Y0 != 580 || first.Rect.X0 != 170 {
		t.Fatalf("first = %+v, want the first result's title at (170,580)", first)
	}
	second := pickNthInstance(cands, 2)
	if second == nil || second.Rect.Y0 != 940 {
		t.Fatalf("second = %+v, want the second result's title at (940)", second)
	}
	if last := pickNthInstance(cands, -1); last == nil || last.Rect.Y0 != 940 {
		t.Fatalf("last = %+v, want the second result's title", last)
	}
	// No heading-sized link: the link rows in reading order.
	plain := []*Instance{link(300, 400, "about", false), link(100, 200, "contact", false)}
	if got := pickNthInstance(plain, 1); got == nil || got.Rect.Y0 != 200 {
		t.Fatalf("first plain link = %+v, want the top one", got)
	}
	if got := pickNthInstance(cands, 9); got != nil {
		t.Fatalf("nth past the end = %+v, want nil", got)
	}
}

// "search for linux kernel and open the official website": the search is a
// web search (the other clause names a website), and the bare "the official
// website" is the website of the search's subject; the topic is looked up by
// name even when it is not a program the space knows.
func TestSearchForTopicAndOpenOfficialWebsite(t *testing.T) {
	g := SeedGraph()
	whole := "search for linux kernel and open the official website"
	rc := browserPageCtx()
	search := ResolveLocalCtx(g, "search for linux kernel", ResolveContext{Whole: whole, OnScreen: rc.OnScreen})
	if search == nil || search.Params["web"] != true {
		t.Fatalf("search for linux kernel -> %+v, want a web search", search)
	}
	if q, _ := search.Params["query"].(string); q != "linux kernel" {
		t.Fatalf("query = %q, want linux kernel", q)
	}
	if subj := resolutionSubject(g, search); subj != "linux kernel" {
		t.Fatalf("subject = %q, want linux kernel", subj)
	}
	clause := withOfficialSiteOf("open the official website", resolutionSubject(g, search))
	if clause != "open linux kernel's official website" {
		t.Fatalf("clause = %q, want open linux kernel's official website", clause)
	}
	site := ResolveLocalCtx(g, clause, rc)
	if site == nil || site.ActOn != "web.site" || site.ActionID != "act.open" {
		t.Fatalf("%q -> %+v, want opening the official website", clause, site)
	}
	if name, _ := site.Params["name"].(string); name != "linux kernel" {
		t.Fatalf("name = %q, want linux kernel", name)
	}
	if site.Params["officialOf"] == nil {
		t.Fatal("the official website request carries no subject")
	}
	// "search what is gimp, open the official website" (no "its"): the same.
	search2 := ResolveLocalCtx(g, "search what is gimp", ResolveContext{Whole: "search what is gimp, open the official website", OnScreen: rc.OnScreen})
	clause2 := withOfficialSiteOf("open the official website", resolutionSubject(g, search2))
	site2 := ResolveLocalCtx(g, clause2, rc)
	if site2 == nil || site2.Params["officialOf"] != "app.gimp" {
		t.Fatalf("%q -> %+v, want the official website of GIMP", clause2, site2)
	}
	// A disk search stays a disk search: nothing in the request speaks of a
	// website.
	if res := ResolveLocal(g, "search for notes.txt"); res != nil && res.Params["web"] == true {
		t.Fatalf("search for notes.txt resolved to a web search: %+v", res)
	}
	if res := ResolveLocal(g, "find config.json in file system"); res == nil || res.Params["web"] == true {
		t.Fatalf("find config.json in file system -> %+v, want a disk search", res)
	}
	// A topic that is not a program is only an official website request when
	// "official" is said: "go to my website" is not looked up.
	if res := ResolveLocal(g, "go to my website"); res != nil && res.Params["officialOf"] != nil {
		t.Fatalf("go to my website -> %+v, want a plain site request", res)
	}
}

// A page whose top is rows of plain text (a search box, tabs, a banner) and
// whose links (a result's title) lie below: the links are read beyond the
// plain text budget and the title link is marked heading-sized.
func TestPageLinksAreReadBelowThePlainTextHeader(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	raw := widePageFont(t)
	img := newSynthScreen(1920, 1080).img
	fill(img, Rect{0, 100, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	// The header: more rows of plain text than the plain-row budget.
	for i := 0; i < pageRowBudget+4; i++ {
		drawPageText(t, raw, img, 11, color.RGBA{32, 33, 36, 255}, "search box tab banner", 170, 120+i*20)
	}
	// Far below it, a result's title written in the link colour.
	titleRect := drawPageText(t, raw, img, 24, color.RGBA{26, 13, 171, 255}, "VLC media player", 170, 750)
	// And a paragraph of body text below the title (not a link row).
	for i := 0; i < 3; i++ {
		drawPageText(t, raw, img, 12, color.RGBA{60, 60, 60, 255}, "a paragraph of the page about the player", 170, 800+i*18)
	}
	s := newTestSpace(t)
	obs := s.NewObservation(img, "", image.Pt(0, 0), false, 0)
	px := &Pixels{obs: obs, prober: "pixel.page-text"}
	page := Rect{0, 100, 1920, 1080}
	evs, err := pageTextProber{}.Probe(context.Background(), obs, px, Scope{Space: s, Rect: page, ConceptID: "web.page.link"})
	if err != nil {
		t.Fatal(err)
	}
	found := false
	for _, e := range evs {
		if e.ConceptID != "web.page.link" {
			continue
		}
		if strings.Contains(strings.ToLower(e.DetailString("line")), "vlc") {
			found = true
			if !e.DetailBool("heading") {
				t.Fatalf("the title link %q is not heading-sized: %v", e.DetailString("word"), e.Rect)
			}
			if abs64(e.Rect.Y0-titleRect.Y0) > 12 {
				t.Fatalf("link at %v, want it at the title %v", e.Rect, titleRect)
			}
		}
	}
	if !found {
		t.Fatalf("no link read from the result title below the header (%d evidence)", len(evs))
	}
	// The paragraph below the title is not a link row.
	for _, e := range evs {
		if e.ConceptID == "web.page.link" && e.Rect.Y0 > titleRect.Y1+6 {
			t.Fatalf("a body-text row was read as a link: %q at %v", e.DetailString("word"), e.Rect)
		}
	}
}

// A focused address bar is a filled pill of its own colour on the toolbar:
// its URL is read from the pill's interior (the pill's own fill is the paper
// the address is written on), so the site shown is known while the bar has
// the focus after a site is typed.
func TestFocusedAddressPillReadsTheSite(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	raw := widePageFont(t)
	img := newSynthScreen(1920, 1080).img
	fill(img, Rect{0, 0, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	fill(img, Rect{0, 27, 1920, 61}, color.RGBA{211, 227, 253, 255}) // the tab strip
	drawPageText(t, raw, img, 12, color.RGBA{40, 40, 40, 255}, "what is vlc at DuckDuckGo", 72, 39)
	drawPageText(t, raw, img, 12, color.RGBA{40, 40, 40, 255}, "New Tab", 420, 39)
	fill(img, Rect{135, 73, 1821, 108}, color.RGBA{237, 242, 250, 255}) // the focused pill
	drawPageText(t, raw, img, 12, color.RGBA{32, 33, 36, 255}, "duckduckgo.com", 170, 78)
	s := newTestSpace(t)
	wr := Rect{0, 27, 1920, 1080}
	wj := browserX11JSON(3, "what is vlc at DuckDuckGo - Chromium", "Chromium-browser", true, wr)
	obs := s.NewObservation(img, wj, image.Pt(960, 540), true, 0)
	ctx := context.Background()
	if err := s.ensureEvidence(ctx, obs, "web.site", 0); err != nil {
		t.Fatal(err)
	}
	found := ""
	for _, e := range obs.Evidence("web.site") {
		if siteShownMatches(e.DetailString("site"), "duckduckgo.com") {
			found = e.DetailString("site")
		}
	}
	if found == "" {
		var got []string
		for _, e := range obs.Evidence("web.site") {
			got = append(got, e.DetailString("site")+" ("+e.DetailString("url")+")")
		}
		t.Fatalf("site read from the focused address pill = %v, want duckduckgo.com", got)
	}
	// The pill read on its own (the label a text prober gives for a focused
	// bar is the whole pill): its own fill is the paper, not the toolbar's.
	px := &Pixels{obs: obs, prober: "pixel.page-text"}
	txt := readAddressBarText(obs, px, Rect{135, 73, 1821, 108}, s.words())
	if host := hostInReading(txt); !siteShownMatches(host, "duckduckgo.com") {
		t.Fatalf("readAddressBarText(pill) = %q (host %q), want duckduckgo.com", txt, host)
	}
}

// The address bar's reading of a long URL is lossy: the host is still found
// when the path's "/" is misread for another character ("@"), the reading is
// surrounded by glyphs from the bar's icons, or a letter next to the address
// picked up punctuation.
func TestHostInReadingOfLongURLs(t *testing.T) {
	for _, c := range []struct{ text, want string }{
		{"53 duckduckgo.com@q=what+is+vlc&ia=web |- 1:7", "duckduckgo.com"},
		{"!t;; duckduckgo.corn/i!q=wrhat+is+vlci&ia=wreb", "duckduckgo.corn"},
		{"kemeI.org", "kemei.org"},
		{"v,ikipedia.org", "vikipedia.org"},
		{"https://www.videolan.org/vlc/", "www.videolan.org"},
		{"hello world", ""},
		{"a normal sentence of text", ""},
	} {
		if got := hostInReading(c.text); got != c.want {
			t.Errorf("hostInReading(%q) = %q, want %q", c.text, got, c.want)
		}
	}
}

// A program is on screen when its window is: a word of its name read in a
// web page's text is not the program (it is page content).
func TestProgramWindowOnScreen(t *testing.T) {
	g := SeedGraph()
	wj := browserX11JSON(5, "what is vlc at DuckDuckGo - Chromium", "Chromium-browser", true, Rect{0, 27, 1920, 1080})
	obs := &Observation{Windows: wj, W: 1920, H: 1080}
	if !programWindowOnScreen(g, obs, "app.chromium") {
		t.Fatal("the Chromium window is not its program on screen")
	}
	if !programWindowOnScreen(g, obs, "desktop.web-browser") {
		t.Fatal("the browser window is not a web browser on screen")
	}
	if programWindowOnScreen(g, obs, "app.vlc") {
		t.Fatal("VLC reported on screen with no VLC window")
	}
	if programWindowOnScreen(g, &Observation{Windows: `{"windows":[]}`, W: 1920, H: 1080}, "app.vlc") {
		t.Fatal("VLC reported on screen with no windows at all")
	}
}

// A compound follow-up that names its own subject ("search what is gimp,
// open its official website" after another request) is self-contained: its
// "its" is GIMP, not the subject of the previous request (the browser).
func TestCompoundFollowupKeepsItsOwnSubject(t *testing.T) {
	g := SeedGraph()
	prev := "search for linux kernel and open the official website"
	if eff, ok := CompleteFollowup(g, "search what is gimp, open its official website", prev); ok {
		t.Fatalf("compound follow-up completed as %q, want it kept as written", eff)
	}
	// A bare follow-up still takes the previous request's subject.
	eff, ok := CompleteFollowup(g, "go to its official website", "search what is vlc")
	if !ok || eff != "go to VLC's official website" {
		t.Fatalf("follow-up = %q (ok=%v), want go to VLC's official website", eff, ok)
	}
}

// A bubble (Chromium's "Restore pages?") covering the right end of the
// address bar's edge leaves the field's bottom edge shorter than its top:
// the two edges are still one field.
func TestBrowserAddressFieldWithACoveredEdge(t *testing.T) {
	img := newSynthScreen(1920, 1080).img
	fill(img, Rect{0, 27, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	fill(img, Rect{0, 27, 1920, 61}, color.RGBA{211, 227, 253, 255})
	fill(img, Rect{135, 73, 1821, 107}, color.RGBA{237, 242, 250, 255})
	fill(img, Rect{1600, 100, 1915, 240}, color.RGBA{255, 255, 255, 255}) // the bubble
	s := newTestSpace(t)
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	px := &Pixels{obs: obs, prober: "debug"}
	got := browserAddressField(px, Rect{0, 27, 1920, 1080}, 61)
	if got.Empty() {
		t.Fatal("the address field was not found with a bubble over one end of its edge")
	}
	if abs64(got.X0-135) > 16 || abs64(got.X1-1821) > 16 || abs64(got.Y0-73) > 6 || abs64(got.Y1-107) > 8 {
		t.Fatalf("field = %v, want about {135 73 1821 107}", got)
	}
}
