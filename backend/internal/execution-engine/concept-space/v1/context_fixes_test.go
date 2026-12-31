package conceptspace

import (
	"strings"
	"testing"
)

// A correction follow-up ("i mean ...", "I said ...", "no, ...") replaces the
// previous place: the rest of the message is the request to do instead, never
// the word "mean" read as the average or the old place kept.
func TestCorrectionPrefixReadsTheMeantRequest(t *testing.T) {
	g := SeedGraph()
	for _, tc := range []struct {
		msg, want string
	}{
		{"i mean go to /home/root", "go to /home/root"},
		{"I said go to /root/ctxcorr", "go to /root/ctxcorr"},
		{"i meant open the Downloads folder", "open the Downloads folder"},
		{"no, go to /tmp", "go to /tmp"},
		{"sorry, go to /root/Desktop", "go to /root/Desktop"},
		{"actually, open a terminal", "open a terminal"},
	} {
		rest, ok := CorrectionRest(tc.msg)
		if !ok || rest != tc.want {
			t.Fatalf("CorrectionRest(%q) = %q, %v; want %q", tc.msg, rest, ok, tc.want)
		}
		res := ResolveLocalCtx(g, rest, ResolveContext{})
		if res == nil {
			t.Fatalf("the correction %q (from %q) does not resolve", rest, tc.msg)
		}
		if res.ConceptID == "average" {
			t.Fatalf("%q was read as the average: the correction words leaked into the request", tc.msg)
		}
	}
	// Not a correction: an ordinary request, or a bare "no" with nothing after.
	for _, msg := range []string{"open a terminal", "no", "i mean", "remember that I prefer dark mode", "yes"} {
		if rest, ok := CorrectionRest(msg); ok {
			t.Fatalf("CorrectionRest(%q) = %q, want no correction", msg, rest)
		}
	}
}

func TestCorrectionReplacesThePreviousPlace(t *testing.T) {
	g := SeedGraph()
	rest, ok := CorrectionRest("i mean go to /home/root")
	if !ok {
		t.Fatal("no correction read")
	}
	res := ResolveLocalCtx(g, rest, ResolveContext{})
	if res == nil || res.ConceptID != "desktop.file-manager" {
		t.Fatalf("correction resolved to %+v, want the file manager", res)
	}
	if p, _ := res.Params["path"].(string); p != "/home/root" {
		t.Fatalf("path = %q, want /home/root", p)
	}
	// The old place is not kept alongside the new one.
	if strings.Contains(res.Reason, "/usr/local/bin") {
		t.Fatalf("the old place leaked into the correction: %s", res.Reason)
	}
	// "i mean the left one": the previous request done differently.
	if eff, ok := CompleteCorrection(g, "the left one", "close the right terminal window"); !ok || !strings.Contains(eff, "left") {
		t.Fatalf("CompleteCorrection(the left one) = %q, %v", eff, ok)
	}
}

// A window takes half of the screen: the tile action, side chosen from where
// the window is (never the wallpaper/napping settings the word "screen"
// used to match).
func TestHalfScreenResolvesToAutoTile(t *testing.T) {
	g := SeedGraph()
	for _, text := range []string{
		"make so the window takes exactly half of the screen",
		"the window takes exactly half of the screen",
		"make the terminal take half of the screen",
		"make the window take half of the screen",
	} {
		res := ResolveLocalCtx(g, text, ResolveContext{})
		if res == nil {
			t.Fatalf("%q did not resolve", text)
		}
		if res.ActionID != "act.tile" {
			t.Fatalf("%q resolved to %s (%s), want act.tile", text, res.ActionID, res.ConceptID)
		}
		if side, _ := res.Params["side"].(string); side != "auto" {
			t.Fatalf("%q side = %q, want auto (chosen from where the window is)", text, side)
		}
		if res.ConceptID != CWindow && res.ConceptID != "desktop.terminal" {
			t.Fatalf("%q target = %s", text, res.ConceptID)
		}
	}
	// The half is the one the window is mostly on.
	work := Rect{X0: 0, Y0: 0, X1: 1000, Y1: 500}
	for _, tc := range []struct {
		win  Rect
		want string
	}{
		{Rect{X0: 0, Y0: 0, X1: 400, Y1: 500}, "left"},
		{Rect{X0: 700, Y0: 0, X1: 1000, Y1: 500}, "right"},
		{Rect{X0: 200, Y0: 0, X1: 900, Y1: 500}, "right"}, // mostly right
		{Rect{X0: 100, Y0: 0, X1: 800, Y1: 500}, "left"},  // mostly left
	} {
		if got := halfSideFor(tc.win, work); got != tc.want {
			t.Fatalf("halfSideFor(%v) = %s, want %s", tc.win, got, tc.want)
		}
	}
}

// Neovim is its own program, not Vim; a short alias ("vi") is not matched
// inside another word, so a browser is never taken for Vim ("already so").
func TestNeovimIsItsOwnProgram(t *testing.T) {
	g := SeedGraph()
	res := ResolveLocalCtx(g, "open neovim", ResolveContext{})
	if res == nil || res.ConceptID != "app.neovim" {
		t.Fatalf("open neovim resolved to %+v, want app.neovim", res)
	}
	if res := ResolveLocalCtx(g, "open vim", ResolveContext{}); res == nil || res.ConceptID != "app.vim" {
		t.Fatalf("open vim resolved to %+v, want app.vim", res)
	}
	if nameMatchesWindow("vi", "vivaldi vivaldi") {
		t.Fatal(`"vi" matched inside "vivaldi"`)
	}
	if nameMatchesWindow("vim", "example.com - chromium") {
		t.Fatal("vim matched a chromium window")
	}
	if !nameMatchesWindow("vi", "vi") || !nameMatchesWindow("nvim", "nvim") {
		t.Fatal("a whole-word short name did not match")
	}
}

// "open vlc" is VLC itself, not the generic video-player kind (which would
// install whichever player happened to come first); "open a video player"
// stays the kind.
func TestVlcResolvesToItsOwnProgram(t *testing.T) {
	g := SeedGraph()
	if res := ResolveLocalCtx(g, "open vlc", ResolveContext{}); res == nil || res.ConceptID != "app.vlc" {
		t.Fatalf("open vlc resolved to %+v, want app.vlc", res)
	}
	if res := ResolveLocalCtx(g, "open a video player", ResolveContext{}); res == nil || res.ConceptID != "desktop.video-player" {
		t.Fatalf("open a video player resolved to %+v, want desktop.video-player", res)
	}
}

// GIMP knowledge: a new canvas is a new image (Ctrl+N), and drawing a
// rectangle is the rectangle select tool then a drag on the canvas.
func TestGimpNewCanvasAndRectangle(t *testing.T) {
	g := SeedGraph()
	clauses := Clauses("create new canvas and draw rectangle")
	if len(clauses) != 2 {
		t.Fatalf("clauses = %q, want two", clauses)
	}
	res := ResolveLocalCtx(g, clauses[0], ResolveContext{})
	if res == nil || res.ActionID != "act.create" || res.ConceptID != "media.image-document" {
		t.Fatalf("create new canvas resolved to %+v", res)
	}
	// The way: Ctrl+N on GIMP's window.
	ways := 0
	for _, e := range g.Out("act.create", RelMeans) {
		if e.MetaString("scope") == "media.image-document" && strings.TrimPrefix(e.MetaString("key"), "+") == "ctrl+n" {
			ways++
		}
	}
	if ways == 0 {
		t.Fatal("no Ctrl+N way for creating a new image in GIMP")
	}
	res = ResolveLocalCtx(g, clauses[1], ResolveContext{})
	if res == nil || res.ActionID != "act.draw" || res.ConceptID != "geo.rectangle" {
		t.Fatalf("draw rectangle resolved to %+v", res)
	}
	tool := 0
	for _, e := range g.Out("act.draw", RelMeans) {
		if e.MetaString("scope") == "geo.rectangle" && e.To == "act.key" && strings.TrimPrefix(e.MetaString("key"), "+") == "r" {
			tool++
		}
	}
	if tool == 0 {
		t.Fatal("no R (rectangle select tool) way for drawing a rectangle")
	}
	if c, ok := g.Get("app.gimp"); !ok || c.Name != "GIMP" {
		t.Fatal("GIMP is not seeded")
	}
}

// A named text on the page a browser shows ("click on About") targets the
// page content (web.page.link with the words to pick), never a browser tab.
func TestNamedPageTextTargetsPageContent(t *testing.T) {
	g := SeedGraph()
	rc := ResolveContext{
		Site: "example.com",
		OnScreen: func(id string) bool {
			switch id {
			case "desktop.web-browser", "browser.tab", "browser.tab-bar", "browser.chrome", "web.page", "web.site":
				return true
			}
			return false
		},
	}
	res := ResolveLocalCtx(g, "click on About", rc)
	if res == nil {
		t.Fatal("click on About did not resolve")
	}
	if res.ActOn != "web.page.link" || res.ActionID != "act.click" {
		t.Fatalf("click on About resolved to %s %s (actOn %s), want act.click on web.page.link", res.ActionID, res.ConceptID, res.ActOn)
	}
	if sel, _ := res.Params["select"].(string); !strings.Contains(sel, "about") {
		t.Fatalf("select = %q, want the words naming the page text", sel)
	}
	// Without a browser on screen the same words are not a page click.
	rc2 := ResolveContext{}
	if res := ResolveLocalCtx(g, "click on About", rc2); res != nil && res.ActOn == "web.page.link" {
		t.Fatalf("click on About outside a browser resolved to page content: %+v", res)
	}
}

// Several tabs ("close previous three tabs") are tabs of the browser strip,
// counted and closed one by one: never a count of windows.
func TestClosePreviousTabsResolvesToTabStrip(t *testing.T) {
	g := SeedGraph()
	rc := ResolveContext{
		Site: "example.com",
		OnScreen: func(id string) bool {
			switch id {
			case "desktop.web-browser", "browser.tab", "browser.tab-bar", "web.page", "web.site":
				return true
			}
			return false
		},
	}
	res := ResolveLocalCtx(g, "close previous three tabs", rc)
	if res == nil {
		t.Fatal("close previous three tabs did not resolve")
	}
	if res.ActionID != "act.close-tab" || res.ConceptID != "browser.tab" {
		t.Fatalf("resolved to %s %s, want act.close-tab browser.tab", res.ActionID, res.ConceptID)
	}
	if n, _ := res.Params["count"].(int); n != 3 {
		t.Fatalf("count = %v, want 3", res.Params["count"])
	}
	if prev, _ := res.Params["previous"].(bool); !prev {
		t.Fatal(`"previous" was not kept: the tabs before the active one are meant`)
	}
	res = ResolveLocalCtx(g, "close two tabs", rc)
	if res == nil || res.ActionID != "act.close-tab" || res.ConceptID != "browser.tab" {
		t.Fatalf("close two tabs resolved to %+v", res)
	}
	if n, _ := res.Params["count"].(int); n != 2 {
		t.Fatalf("count = %v, want 2", res.Params["count"])
	}
}

// A question or a "search on the web" is a web search in the browser; a file
// or folder name is still searched on this computer's disk.
func TestSearchQuestionIsAWebSearch(t *testing.T) {
	g := SeedGraph()
	for _, text := range []string{"search what is vlc", "search the web for gimp", "google what is thunar"} {
		res := ResolveLocalCtx(g, text, ResolveContext{})
		if res == nil {
			t.Fatalf("%q did not resolve", text)
		}
		if web, _ := res.Params["web"].(bool); !web {
			t.Fatalf("%q is not read as a web search: %+v", text, res)
		}
		if res.ConceptID != "desktop.web-browser" {
			t.Fatalf("%q target = %s, want the browser", text, res.ConceptID)
		}
	}
	for _, text := range []string{"find config.json in file system", "search for notes.txt", "locate *.go in /tmp"} {
		res := ResolveLocalCtx(g, text, ResolveContext{})
		if res == nil {
			t.Fatalf("%q did not resolve", text)
		}
		if web, _ := res.Params["web"].(bool); web {
			t.Fatalf("%q is a filesystem search, not a web search: %+v", text, res)
		}
	}
}
