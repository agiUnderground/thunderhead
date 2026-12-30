package conceptspace

import (
	"image"
	"strings"
	"testing"
)

// Website addresses are values the parser reads as addresses, not as the
// words they are made of: "kernel.org" is the site kernel.org, not the Linux
// kernel ("kernel").
func TestSiteDomainValues(t *testing.T) {
	for _, c := range []struct {
		text, domain, url string
		ok                bool
	}{
		{"go to kernel.org", "kernel.org", "kernel.org", true},
		{"open https://kernel.org/releases", "kernel.org", "https://kernel.org/releases", true},
		{"check www.example.com/path now", "www.example.com", "www.example.com/path", true},
		{"look at the sub.domain.co.uk site", "sub.domain.co.uk", "sub.domain.co.uk", true},
		{"save notes.md", "", "", false},
		{"open config.json", "", "", false},
		{"download image.png from the folder", "", "", false},
		{"version 1.2", "", "", false},
		{"e.g. something", "", "", false},
	} {
		d, u, ok := siteDomainIn(c.text)
		if ok != c.ok || d != c.domain || u != c.url {
			t.Errorf("%q -> (%q, %q, %v), want (%q, %q, %v)", c.text, d, u, ok, c.domain, c.url, c.ok)
		}
	}

	g := SeedGraph()
	if _, ok := g.Get("web.site"); !ok {
		t.Fatal("concept web.site missing")
	}
	if !g.IsA("web.site", "information") {
		t.Fatal("a website is information")
	}
	res := ResolveLocal(g, "go to kernel.org")
	if res == nil || res.ConceptID != "web.site" || res.ActionID != "act.open" || res.ActOn != "web.site" {
		t.Fatalf(`"go to kernel.org" -> %+v, want web.site / act.open`, res)
	}
	if res.Params["domain"] != "kernel.org" || res.Params["url"] != "kernel.org" {
		t.Fatalf("params = %v, want the domain and the address", res.Params)
	}
	// The clause that names the address decides what is asked of the site.
	if res := ResolveLocal(g, "go to kernel.org and download latest LTS kernel"); res == nil || res.ActionID != "act.open" || res.ConceptID != "web.site" {
		t.Fatalf("the whole request should open the site first: %+v", res)
	}
	if res := ResolveLocal(g, "download from kernel.org"); res == nil || res.ActionID != "act.download" || res.ConceptID != "web.site" || res.Params["domain"] != "kernel.org" {
		t.Fatalf("download from kernel.org -> %+v", res)
	}
	// The address is not read as the words its name is made of.
	if res := ResolveLocal(g, "go to kernel.org"); res.ConceptID == "os.kernel" || res.ConceptID == "linux" || res.ConceptID == "term.kernel" {
		t.Fatalf("the domain was read as the Linux kernel: %+v", res)
	}
}

// The semantic frame carries the domain as a role and as one token of its
// own: the word "kernel" inside "kernel.org" is not a word of the request.
func TestSemanticDomainRoles(t *testing.T) {
	g := SeedGraph()
	f := ParseSemantics(g, "go to kernel.org and download latest LTS kernel")
	if f.Roles.Domain != "kernel.org" {
		t.Fatalf("roles.domain = %q, want kernel.org (roles=%+v)", f.Roles.Domain, f.Roles)
	}
	toks := semTokens(g, "go to kernel.org and download latest LTS kernel")
	found := false
	for _, tok := range toks {
		if tok.Kind == TokDomain && tok.Text == "kernel.org" {
			found = true
		}
		if tok.Text == "org" {
			t.Errorf("the domain was split into words: %+v", tok)
		}
	}
	if !found {
		t.Fatalf("no domain token in %+v", toks)
	}
}

// The open browser is the current context the request belongs to: "go to
// kernel.org" is connected to that browser — the resolution says so and the
// semantic frame is bound to it instead of reading the request as if a
// browser had to be started first.
func TestBrowserContextBinding(t *testing.T) {
	s := newTestSpace(t)
	firefox := `{"windows":[{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","x":100,"y":100,"width":1000,"height":700}]}`
	img := newSynthScreen(1920, 1080).withPanel().img
	s.NewObservation(img, firefox, image.Point{}, false, 0)

	// The resolver binds the site request to the open browser when it is
	// told what is on screen.
	res := ResolveLocalCtx(s.Graph(), "go to kernel.org", ResolveContext{OnScreen: func(id string) bool { return id == "desktop.web-browser" }})
	if res == nil || res.Params["context"] != "desktop.web-browser" {
		t.Fatalf("resolution = %+v, want the browser context bound", res)
	}
	if !strings.Contains(res.Reason, "browser open now") {
		t.Fatalf("reason = %q, want the current browser context", res.Reason)
	}
	// Without a browser on screen nothing is bound.
	res = ResolveLocalCtx(s.Graph(), "go to kernel.org", ResolveContext{})
	if res == nil || res.Params["context"] != nil {
		t.Fatalf("resolution = %+v, want no context", res)
	}

	// The semantic frame of the request is bound to the browser open now.
	r := NewRunner(RunnerDeps{Space: s, Request: "go to kernel.org"})
	f := ParseSemantics(s.Graph(), "go to kernel.org")
	if f.Context != nil {
		t.Fatalf("a frame parsed without a screen has no context: %+v", f.Context)
	}
	r.bindSemanticContext(f)
	if f.Context == nil || f.Context.ConceptID != "desktop.web-browser" || !f.Context.OnScreen {
		t.Fatalf("the request is not bound to the open browser: %+v", f.Context)
	}
	// A request that has nothing to do with the browser is not bound.
	r2 := NewRunner(RunnerDeps{Space: s, Request: "close the terminal"})
	f2 := ParseSemantics(s.Graph(), "close the terminal")
	r2.bindSemanticContext(f2)
	if f2.Context != nil {
		t.Fatalf("an unrelated request was bound to the browser: %+v", f2.Context)
	}
	// With no browser open, the request is not bound.
	s2 := newTestSpace(t)
	s2.NewObservation(img, `{"windows":[]}`, image.Point{}, false, 0)
	r3 := NewRunner(RunnerDeps{Space: s2, Request: "go to kernel.org"})
	f3 := ParseSemantics(s2.Graph(), "go to kernel.org")
	r3.bindSemanticContext(f3)
	if f3.Context != nil {
		t.Fatalf("nothing is open, yet the request was bound: %+v", f3.Context)
	}
}

// The site is opened by the browser's own command with the address
// ("firefox https://kernel.org", "xdg-open https://kernel.org").
func TestSiteOpenWayCommand(t *testing.T) {
	s := newTestSpace(t)
	plans := s.Plans("act.open", "web.site")
	run := false
	for _, p := range plans {
		if p.Primitive == "act.run" && p.Command {
			run = true
		}
	}
	if !run {
		t.Fatalf("no command way to open a site: %+v", plans)
	}
	r := NewRunner(RunnerDeps{Space: s, Request: "go to kernel.org"})
	res := ResolveLocal(s.Graph(), "go to kernel.org")
	cmd, err := r.fillCommand(res, "{browser} {url}")
	if err != nil {
		t.Fatalf("fillCommand: %v", err)
	}
	if !strings.Contains(cmd, "https://kernel.org") {
		t.Fatalf("command = %q, want the site's address", cmd)
	}
	cmd, err = r.fillCommand(res, "{browser} {domain}")
	if err != nil {
		t.Fatalf("fillCommand domain: %v", err)
	}
	if !strings.HasSuffix(strings.TrimSpace(cmd), "kernel.org") {
		t.Fatalf("command = %q, want the bare domain", cmd)
	}
}
