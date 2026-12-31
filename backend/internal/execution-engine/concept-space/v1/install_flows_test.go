package conceptspace

import (
	"image"
	"strings"
	"testing"
)

// "go to VLC's official website" is the program's website, never the program
// itself ("open the official website of vlc" used to resolve to opening VLC).
func TestOfficialWebsiteOfProgramResolvesToSite(t *testing.T) {
	s := newTestSpace(t)
	for _, text := range []string{
		"go to VLC's official website",
		"open the official website of vlc",
		"visit the vlc website",
		"show me the official website of gimp",
		"go to VLC official site",
	} {
		res := ResolveLocal(s.graph, text)
		if res == nil || res.ConceptID != "web.site" || res.ActionID != "act.open" {
			t.Fatalf("%q -> %+v, want web.site / act.open", text, res)
		}
		prog, _ := res.Params["officialOf"].(string)
		want := "app.vlc"
		if strings.Contains(strings.ToLower(text), "gimp") {
			want = "app.gimp"
		}
		if prog != want {
			t.Fatalf("%q -> officialOf %q, want %s", text, prog, want)
		}
		if name, _ := res.Params["name"].(string); name == "" {
			t.Fatalf("%q names no program name", text)
		}
	}
	// Not a program's site: the usual resolutions.
	if res := ResolveLocal(s.graph, "go to videolan.org"); res == nil || res.Params["domain"] == nil {
		t.Fatalf("a site address must still resolve to the site: %+v", res)
	}
	if res := ResolveLocal(s.graph, "open vlc"); res == nil || res.ActOn != "app.vlc" || res.ActionID != "act.open" || res.Params["officialOf"] != nil {
		t.Fatalf("opening the program itself must be unchanged: %+v", res)
	}
	if res := ResolveLocal(s.graph, "download vlc"); res == nil || res.ActOn != "app.vlc" || res.ActionID != "act.download" {
		t.Fatalf("downloading the program must be unchanged: %+v", res)
	}
}

// A web search's query is the words after the verb: "search the web for vlc"
// searches for "vlc", not for "web for vlc".
func TestWebSearchQueryDropsTheWebWords(t *testing.T) {
	s := newTestSpace(t)
	for text, want := range map[string]string{
		"search the web for vlc":   "vlc",
		"search online for gimp":   "gimp",
		"search what is vlc":       "what is vlc",
		"google what is thunar":    "what is thunar",
		"search the web for slack": "slack",
	} {
		res := ResolveLocal(s.graph, text)
		if res == nil || res.Params["web"] != true {
			t.Fatalf("%q -> %+v, want a web search", text, res)
		}
		if q, _ := res.Params["query"].(string); q != want {
			t.Fatalf("%q -> query %q, want %q", text, q, want)
		}
	}
	// A disk search is still a disk search.
	if res := ResolveLocal(s.graph, "find config.json in file system"); res == nil || res.Params["web"] == true {
		t.Fatalf("a file search became a web search: %+v", res)
	}
}

// The subject of a web search is its topic: "go to its official website"
// after "search what is vlc" is VLC's website, and "download it" after that
// is VLC's download.
func TestSearchTopicCarriesToNextClause(t *testing.T) {
	s := newTestSpace(t)
	if got := searchTopic(s.graph, "what is vlc"); got != "VLC" {
		t.Fatalf("searchTopic(what is vlc) = %q, want VLC", got)
	}
	if got := searchTopic(s.graph, "how to install gimp"); got != "GIMP" {
		t.Fatalf("searchTopic(how to install gimp) = %q, want GIMP", got)
	}
	if got := searchTopic(nil, "what is the united nations"); got != "united nations" {
		t.Fatalf("searchTopic without a graph = %q", got)
	}
	eff, ok := possessiveRequest("go to its official website", "VLC")
	if !ok || eff != "go to VLC's official website" {
		t.Fatalf("possessiveRequest = %q %v", eff, ok)
	}
	if _, ok := possessiveRequest("go to its window", "VLC"); ok {
		t.Fatal("its window is not a website request")
	}
	// A web search resolution is about its topic; a program's website about
	// the program; anything else about its concept.
	search := ResolveLocal(s.graph, "search what is vlc")
	if got := resolutionSubject(s.graph, search); got != "VLC" {
		t.Fatalf("subject of the web search = %q, want VLC", got)
	}
	site := ResolveLocal(s.graph, "go to VLC's official website")
	if got := resolutionSubject(nil, site); got != "VLC" {
		t.Fatalf("subject of the website request = %q, want VLC", got)
	}
	term := ResolveLocal(s.graph, "open the terminal")
	if got := resolutionSubject(s.graph, term); got != term.ConceptName {
		t.Fatalf("subject of a program request = %q, want %q", got, term.ConceptName)
	}
	// As a follow-up message: "go to its official website" after the search.
	if eff, ok := CompleteFollowup(s.graph, "go to its official website", "search what is vlc"); !ok || eff != "go to VLC's official website" {
		t.Fatalf("CompleteFollowup = %q %v, want go to VLC's official website", eff, ok)
	}
	eff2, ok2 := CompleteFollowup(s.graph, "download it", "go to VLC's official website")
	if !ok2 || eff2 != "download VLC" {
		t.Fatalf("download it after the website request = %q %v, want download VLC", eff2, ok2)
	}
	if res := ResolveLocal(s.graph, eff2); res == nil || res.ActOn != "app.vlc" || res.ActionID != "act.download" {
		t.Fatalf("%q -> %+v, want act.download on app.vlc", eff2, res)
	}
	// The whole chain splits into its three steps.
	clauses := Clauses("search what is vlc, go to its official website and download it")
	if len(clauses) != 3 || clauses[1] != "go to its official website" || clauses[2] != "download it" {
		t.Fatalf("clauses = %#v", clauses)
	}
}

// The address bar's reading of a search address is lossy (small text): the
// query is recognised whatever its spacing.
func TestAddressCarriesSearchQuery(t *testing.T) {
	cases := []struct {
		addr, query string
		want        bool
	}{
		{"https://duckduckgo.com/?q=what+is+vlc", "what is vlc", true},
		{"duckduckgo.com/?q=what%20is%20vlc&ia=web", "what is vlc", true},
		{"duckduckgo.com/?q=what is vlc", "what is vlc", true},
		{"duckduckgo.com/?q=vlc", "what is vlc", false},
		{"https://www.videolan.org/vlc/", "what is vlc", false},
		{"https://duckduckgo.com/?q=vls+media+player&t=hl_kenak", "vlc media player", false},
	}
	for _, c := range cases {
		if got := addressHasQuery(c.addr, c.query); got != c.want {
			t.Fatalf("addressHasQuery(%q, %q) = %v, want %v", c.addr, c.query, got, c.want)
		}
	}
}

// A maximised browser's New Tab page (a white page with a search field in
// its middle) is not a lock screen: an application window the window manager
// lists covering a good part of the screen rules the lock screen out.
func TestAppWindowRulesOutLockScreen(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).img
	firefox := `{"windows":[{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"firefox","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":true,"state":[]}]}`
	obs := s.NewObservation(img, firefox, image.Point{}, true, 0)
	// A centred text field and no pixel window: what the lock-screen prober
	// reads on a sparse white page.
	obs.Add(&Evidence{ConceptID: "desktop.text-field", ProberID: "pixel.text-field", Conf: 0.8, Rect: Rect{534, 478, 1384, 522}})
	if evs := probe(t, &lockScreenProber{}, obs, Scope{Space: s, ConceptID: "de.lock-screen"}); len(evs) != 0 {
		t.Fatalf("a browser window was taken for a lock screen: %+v", evs)
	}
	// A small window does not rule it out: a lock screen with a small window
	// listed over it is still a lock screen.
	small := `{"windows":[{"id":7,"title":"galculator","class":"galculator","instance":"galculator","type":"normal","x":800,"y":400,"width":300,"height":200,"active":true,"state":[]}]}`
	obs2 := s.NewObservation(lockedScreenImage(), small, image.Point{}, true, 0)
	obs2.Add(&Evidence{ConceptID: "desktop.text-field", ProberID: "pixel.text-field", Conf: 0.8, Rect: Rect{534, 478, 1384, 522}})
	if evs := probe(t, &lockScreenProber{}, obs2, Scope{Space: s, ConceptID: "de.lock-screen"}); len(evs) == 0 {
		t.Fatal("a centred text field over the bare desktop with only a small window listed was not taken for a lock screen")
	}
}
