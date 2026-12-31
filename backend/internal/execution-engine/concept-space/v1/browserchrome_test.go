package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"testing"
	"time"
)

// labelEv is a text label box as the text prober reports it.
func labelEv(r Rect, text string) *Evidence {
	return &Evidence{ConceptID: CLabel, ProberID: "pixel.text", Conf: 0.9, Rect: r, At: time.Now(), Details: map[string]any{"text": text}}
}

// A Chromium-style browser window: the tab strip is at the very top of the
// window (there is no title bar of its own), a tab label may sit near the
// middle of the window, and the toolbar row below holds the address bar's
// text. Only the tab strip row is the tabs: the toolbar label, a page
// heading, a row of another window merged across the screen and the window's
// own controls must not be counted as tabs.
func TestBrowserChromeRowsReadsTheTabStripRowOnly(t *testing.T) {
	wr := Rect{0, 27, 1920, 1080}
	labels := []*Evidence{
		labelEv(Rect{72, 41, 128, 53}, "New Tab"),
		labelEv(Rect{228, 39, 398, 55}, "x Example Domain"),
		labelEv(Rect{800, 41, 920, 53}, "Wikipedia"),     // near the centre: not a window title
		labelEv(Rect{940, 43, 948, 51}, "x"),             // the tab's close mark
		labelEv(Rect{1000, 41, 1016, 55}, "+"),           // the new-tab button
		labelEv(Rect{1831, 39, 1907, 55}, ""),            // the window's own buttons (right of +)
		labelEv(Rect{16, 82, 252, 98}, "wikipedia.org"),  // the address bar's text in the toolbar
		labelEv(Rect{870, 168, 1051, 204}, "WIKIPEDIA"),  // a page heading
		labelEv(Rect{0, 33, 1920, 55}, "4-% (;!) New Tab"), // another window's row merged across the screen
	}
	headers := []*Evidence{{ConceptID: "desktop.window-header", ProberID: "x11.windows", Conf: 0.9, Rect: Rect{0, 27, 1920, 61}}}
	own := func(r Rect) bool { return wr.ContainsRect(r) }
	readText := func(r Rect) string {
		for _, l := range labels {
			if l.Rect == r {
				if s, _ := l.Details["text"].(string); s != "" {
					return s
				}
			}
		}
		return ""
	}
	_, tabs, marks, newTab := browserChromeRows(labels, headers, wr, own, readText)
	if newTab.Empty() || newTab.X0 < 900 {
		t.Fatalf("the new-tab button was not read: %v", newTab)
	}
	if len(tabs) != 3 {
		for _, tb := range tabs {
			t.Logf("tab %v", tb.Rect)
		}
		t.Fatalf("tabs = %d, want 3 (the tab labels, without the toolbar, page heading or window controls)", len(tabs))
	}
	for _, tb := range tabs {
		if tb.Rect == (Rect{16, 82, 252, 98}) {
			t.Fatalf("the address bar's text was counted as a tab: %v", tb.Rect)
		}
		if tb.Rect == (Rect{870, 168, 1051, 204}) {
			t.Fatalf("a page heading was counted as a tab: %v", tb.Rect)
		}
		if tb.Rect.X0 >= newTab.X0 {
			t.Fatalf("the window's controls (%v) lie right of the new-tab + (%v): not a tab", tb.Rect, newTab)
		}
	}
	if len(marks) == 0 {
		t.Fatal("no small marks (a tab's close x, the new-tab +) were reported")
	}
}

// A window with a title bar of its own (Firefox on a window manager): the
// centered title is the title and the tab strip sits under it.
func TestBrowserChromeRowsTitleBarAndTabs(t *testing.T) {
	wr := Rect{200, 100, 1700, 900}
	labels := []*Evidence{
		labelEv(Rect{880, 105, 1020, 121}, "Wikipedia - Falkon"),
		labelEv(Rect{224, 136, 340, 152}, "Example Domain"),
		labelEv(Rect{400, 136, 510, 152}, "Wikipedia"),
		labelEv(Rect{360, 140, 368, 148}, "x"),
	}
	own := func(r Rect) bool { return wr.ContainsRect(r) }
	readText := func(r Rect) string { return "" }
	titleBottom, tabs, _, _ := browserChromeRows(labels, nil, wr, own, readText)
	if titleBottom < 120 || titleBottom > 130 {
		t.Fatalf("titleBottom = %d, want the title bar's bottom (~125)", titleBottom)
	}
	if len(tabs) != 2 {
		t.Fatalf("tabs = %d, want 2", len(tabs))
	}
}

// A window title is a centered line alone in its row: in a browser whose
// tabs are drawn at the very top, the tab label that happens to be near the
// middle is a tab, not the window title.
func TestBrowserChromeRowsNoFalseTitleFromBaseTab(t *testing.T) {
	wr := Rect{0, 27, 1920, 1080}
	labels := []*Evidence{
		labelEv(Rect{100, 41, 200, 53}, "New Tab"),
		labelEv(Rect{860, 41, 980, 53}, "Wikipedia"),
	}
	own := func(r Rect) bool { return wr.ContainsRect(r) }
	titleBottom, tabs, _, _ := browserChromeRows(labels, nil, wr, own, func(Rect) string { return "" })
	if len(tabs) != 2 {
		t.Fatalf("tabs = %d, want 2 (no label is a window title here)", len(tabs))
	}
	if titleBottom > wr.Y0+30 {
		t.Fatalf("a title bar was invented (titleBottom=%d) from a tab label in the middle", titleBottom)
	}
}

// The empty address bar of a new tab (a field outlined in the toolbar) is
// read from the pixels: a Chromium-style rounded outline on the toolbar's own
// colour.
func TestBrowserAddressFieldFromOutline(t *testing.T) {
	img := newSynthScreen(1920, 1080).img
	fill(img, Rect{0, 27, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	fill(img, Rect{0, 27, 1920, 61}, color.RGBA{211, 227, 253, 255}) // the tab strip
	// The field outline: x 132..1824, y 72..107 (a 2 px blue border).
	blue := color.RGBA{21, 94, 210, 255}
	fill(img, Rect{132, 72, 1824, 74}, blue)
	fill(img, Rect{132, 105, 1824, 107}, blue)
	fill(img, Rect{132, 72, 134, 107}, blue)
	fill(img, Rect{1822, 72, 1824, 107}, blue)
	s := newTestSpace(t)
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	px := &Pixels{obs: obs, prober: "debug"}
	got := browserAddressField(px, Rect{0, 27, 1920, 1080}, 61)
	if got.Empty() {
		t.Fatal("the empty address bar was not found from its outline")
	}
	if abs64(got.X0-132) > 12 || abs64(got.X1-1824) > 12 || abs64(got.Y0-72) > 6 || abs64(got.Y1-107) > 6 {
		t.Fatalf("field = %v, want about {132 72 1824 107}", got)
	}
}

// A field drawn as a filled band of its own colour on the toolbar (Firefox)
// is read as well.
func TestBrowserAddressFieldFromFilledBand(t *testing.T) {
	img := newSynthScreen(1920, 1080).img
	fill(img, Rect{0, 27, 1920, 1080}, color.RGBA{240, 241, 244, 255}) // the toolbar's grey
	fill(img, Rect{200, 80, 1700, 112}, color.RGBA{255, 255, 255, 255}) // the white field
	s := newTestSpace(t)
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	px := &Pixels{obs: obs, prober: "debug"}
	got := browserAddressField(px, Rect{0, 27, 1920, 1080}, 61)
	if got.Empty() {
		t.Fatal("the filled address bar was not found")
	}
	if abs64(got.X0-200) > 16 || abs64(got.X1-1700) > 16 || abs64(got.Y0-80) > 6 || abs64(got.Y1-112) > 6 {
		t.Fatalf("field = %v, want about {200 80 1700 112}", got)
	}
}

// The site read off the address bar is compared to the one asked for: the
// same host (www. ignored), tolerating a single misread letter, never another
// site that merely starts the same way.
func TestSiteShownMatches(t *testing.T) {
	for _, c := range []struct {
		shown, want string
		ok          bool
	}{
		{"example.com", "example.com", true},
		{"exampIe.com", "example.com", true},
		{"vikipedia.org", "wikipedia.org", true},
		{"www.wikipedia.org", "wikipedia.org", true},
		{"https://example.com/", "example.com", true},
		{"example.org", "example.com", false},
		{"example.com", "example.org", false},
		{"", "example.com", false},
		{"notexample.com", "example.com", false},
	} {
		if got := siteShownMatches(c.shown, c.want); got != c.ok {
			t.Errorf("siteShownMatches(%q, %q) = %v, want %v", c.shown, c.want, got, c.ok)
		}
	}
}

// Only a request for a new tab opens one before the address is typed:
// "open example.com in a new tab" does, "go to example.com" does not (the
// page loads in the tab shown, so the browser's history keeps it).
func TestBrowserNewTabWanted(t *testing.T) {
	for _, c := range []struct {
		text string
		want bool
	}{
		{"open example.com in a new tab", true},
		{"open another tab", true},
		{"open a new browser tab", true},
		{"go to example.com", false},
		{"open example.com in the browser", false},
		{"open a browser and go to example.com", false},
	} {
		if got := browserNewTabWanted(c.text); got != c.want {
			t.Errorf("browserNewTabWanted(%q) = %v, want %v", c.text, got, c.want)
		}
	}
}

// "open a new tab", "go back", "go forward" and "reload the page" are the
// browser's own tab and history actions when a browser is on screen, with
// the browser's ways (Ctrl+T, Alt+←, Alt+→, F5).
func TestBrowserTabAndHistoryActionsResolve(t *testing.T) {
	g := SeedGraph()
	browser := ResolveContext{OnScreen: func(id string) bool {
		return id == "browser.tab-bar" || id == "browser.viewport"
	}}
	for _, c := range []struct {
		text   string
		action string
		actOn  string
	}{
		{"open a new tab", "act.new-tab", "desktop.web-browser"},
		{"new tab", "act.new-tab", "desktop.web-browser"},
		{"go back", "act.back", "desktop.web-browser"},
		{"go back a page", "act.back", "desktop.web-browser"},
		{"go forward", "act.forward", "desktop.web-browser"},
		{"reload the page", "act.refresh", "desktop.web-browser"},
	} {
		res := ResolveLocalCtx(g, c.text, browser)
		if res == nil {
			t.Fatalf("%q resolved to nothing", c.text)
		}
		if res.ActionID != c.action || res.ActOn != c.actOn {
			t.Errorf("%q -> action %s actOn %s, want %s on %s", c.text, res.ActionID, res.ActOn, c.action, c.actOn)
		}
	}
	// With no browser on screen "open a new tab" opens the browser (a new tab
	// is a browser's); a request naming a site is still opening the site.
	none := ResolveContext{}
	if res := ResolveLocalCtx(g, "open a new tab", none); res == nil || res.ActionID != "act.open" || res.ActOn != "desktop.web-browser" {
		t.Fatalf("open a new tab with no browser %+v, want opening the browser", res)
	}
	res := ResolveLocalCtx(g, "open example.com in a new tab", browser)
	if res == nil || res.ConceptID != "web.site" || res.ActionID != "act.open" {
		t.Fatalf("open example.com in a new tab -> %+v, want opening the site", res)
	}
	if dom, _ := res.Params["domain"].(string); dom != "example.com" {
		t.Fatalf("domain = %q", dom)
	}
}

// The tabs of the browser on screen: a tab's title split into two labels
// ("Search - Wikipedia") is one tab, and a text label that merely names "tab"
// is not a second reading when the browser chrome prober read the strip.
func TestBrowserTabRectsMergesSplitTitles(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).img
	wr := Rect{0, 27, 1920, 1080}
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	obs.Add(&Evidence{ConceptID: "browser.tab-bar", ProberID: "pixel.browser", Conf: 0.75, Rect: Rect{2, 35, 1918, 60}})
	for _, r := range []Rect{
		{72, 41, 128, 53},   // a tab
		{300, 39, 420, 55},  // a second tab
		{500, 41, 560, 53},  // "Search"
		{575, 41, 660, 53},  // "Wikipedia" — same tab, a few pixels apart
	} {
		obs.Add(&Evidence{ConceptID: "browser.tab", ProberID: "pixel.browser", Conf: 0.75, Rect: r})
	}
	// A text label naming "tab" from another prober: not used while the strip
	// itself was read.
	obs.Add(&Evidence{ConceptID: "browser.tab", ProberID: "pixel.letters", Conf: 0.9, Rect: Rect{0, 27, 1920, 61}})
	r := &Runner{s: s}
	tabs := r.browserTabRects(context.Background(), obs, wr)
	if len(tabs) != 3 {
		t.Fatalf("tabs = %v (%d), want 3 (two tabs and the split title as one)", tabs, len(tabs))
	}
}

// A browser window's chrome (a tab added, another address) or its page
// changing is what confirms a tab or history action; a frame that did not
// change is not confirmation.
func TestBrowserChanged(t *testing.T) {
	s := newTestSpace(t)
	base := newSynthScreen(1920, 1080).img
	fill(base, Rect{0, 27, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	fill(base, Rect{0, 27, 1920, 60}, color.RGBA{211, 227, 253, 255})
	fill(base, Rect{72, 40, 140, 54}, color.RGBA{40, 40, 40, 255})
	obs0 := s.NewObservation(base, "", image.Point{}, false, 0)

	same := image.NewRGBA(base.Bounds())
	copy(same.Pix, base.Pix)
	obsSame := s.NewObservation(same, "", image.Point{}, false, 0)
	if ok, why := browserChanged(obsSame, obs0, Rect{0, 27, 1920, 1080}); ok {
		t.Fatalf("an unchanged frame was reported as a change: %s", why)
	}

	// A tab added to the strip: the strip redrawn (the new tab is the active
	// one, so the whole strip changes) — the chrome band, not the page.
	tab := image.NewRGBA(base.Bounds())
	copy(tab.Pix, base.Pix)
	fill(tab, Rect{0, 27, 1920, 60}, color.RGBA{225, 235, 255, 255})
	fill(tab, Rect{200, 30, 420, 56}, color.RGBA{255, 255, 255, 255})
	fill(tab, Rect{210, 40, 320, 54}, color.RGBA{40, 40, 40, 255})
	obsTab := s.NewObservation(tab, "", image.Point{}, false, 0)
	if ok, why := browserChanged(obsTab, obs0, Rect{0, 27, 1920, 1080}); !ok {
		t.Fatal("a tab added to the strip was not seen as a change")
	} else if !strings.Contains(why, "chrome") {
		t.Logf("change reported as: %s", why)
	}

	// Another page shown (the page area only).
	page := image.NewRGBA(base.Bounds())
	copy(page.Pix, base.Pix)
	fill(page, Rect{200, 300, 1400, 800}, color.RGBA{30, 30, 30, 255})
	obsPage := s.NewObservation(page, "", image.Point{}, false, 0)
	if ok, why := browserChanged(obsPage, obs0, Rect{0, 27, 1920, 1080}); !ok {
		t.Fatal("another page shown was not seen as a change")
	} else if !strings.Contains(why, "page") {
		t.Logf("change reported as: %s", why)
	}
}
