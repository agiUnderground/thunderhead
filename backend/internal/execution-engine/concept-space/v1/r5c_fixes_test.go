package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"testing"
	"time"
)

// ---- Round 5c: IP hosts and host:port as sites -------------------------------

// An address whose host is an IP address or that carries a port is a website
// address: "http://127.0.0.1:8001/" is the site 127.0.0.1:8001 opened in the
// browser, never the localhost concept and never "open localhost".
func TestR5cSiteDomainIPAndHostPort(t *testing.T) {
	for _, c := range []struct {
		text, domain, url string
		ok                bool
	}{
		{"go to http://127.0.0.1:8001/", "127.0.0.1:8001", "http://127.0.0.1:8001/", true},
		{"go to http://192.168.1.10:8080/x", "192.168.1.10:8080", "http://192.168.1.10:8080/x", true},
		{"open http://127.0.0.1:8001/page.html", "127.0.0.1:8001", "http://127.0.0.1:8001/page.html", true},
		{"go to 127.0.0.1:8001", "127.0.0.1:8001", "127.0.0.1:8001", true},
		{"go to 192.168.1.10", "192.168.1.10", "192.168.1.10", true},
		{"go to localhost:8001", "localhost:8001", "localhost:8001", true},
		{"go to example.com:8080/x", "example.com:8080", "example.com:8080/x", true},
		{"go to http://r4a.test:8001/", "r4a.test:8001", "http://r4a.test:8001/", true},
		{"go to kernel.org", "kernel.org", "kernel.org", true},
		// Not addresses: a time, a version, a file name, a three-part version.
		{"meet at 10:30", "", "", false},
		{"version 6.1.197", "", "", false},
		{"version 1.2.3", "", "", false},
		{"save notes.md", "", "", false},
	} {
		d, u, ok := siteDomainIn(c.text)
		if ok != c.ok || d != c.domain || u != c.url {
			t.Errorf("%q -> (%q, %q, %v), want (%q, %q, %v)", c.text, d, u, ok, c.domain, c.url, c.ok)
		}
	}

	g := SeedGraph()
	res := ResolveLocal(g, "go to http://127.0.0.1:8001/")
	if res == nil || res.ConceptID != "web.site" || res.ActionID != "act.open" || res.ActOn != "web.site" {
		t.Fatalf(`"go to http://127.0.0.1:8001/" -> %+v, want web.site / act.open`, res)
	}
	if res.Params["domain"] != "127.0.0.1:8001" || res.Params["url"] != "http://127.0.0.1:8001/" {
		t.Fatalf("params = %v, want domain 127.0.0.1:8001 and the address as written", res.Params)
	}
	if res.ConceptID == "net.localhost" || res.ActOn == "net.localhost" {
		t.Fatalf("the address was read as the localhost concept: %+v", res)
	}
	res = ResolveLocal(g, "go to http://192.168.1.10:8080/x")
	if res == nil || res.ConceptID != "web.site" || res.Params["domain"] != "192.168.1.10:8080" {
		t.Fatalf(`"go to http://192.168.1.10:8080/x" -> %+v`, res)
	}
	res = ResolveLocal(g, "go to localhost:8001")
	if res == nil || res.ConceptID != "web.site" || res.Params["domain"] != "localhost:8001" {
		t.Fatalf(`"go to localhost:8001" -> %+v`, res)
	}

	// The semantic frame carries the IP/port host as the domain role, and the
	// address is one token of its own (its numbers are no words).
	f := ParseSemantics(g, "go to http://127.0.0.1:8001/")
	if f.Roles.Domain != "127.0.0.1:8001" {
		t.Errorf("roles.domain = %q, want 127.0.0.1:8001", f.Roles.Domain)
	}
	found := ""
	for _, tok := range semTokens(g, "go to http://127.0.0.1:8001/") {
		if tok.Kind == TokDomain {
			found = tok.Text
		}
		if tok.Text == "8001" {
			t.Errorf("the address was split into words: %+v", tok)
		}
	}
	if found == "" || !strings.Contains(found, "127.0.0.1:8001") {
		t.Errorf("no domain token for the IP address (got %q)", found)
	}

	// A local page or a host with a port is opened over plain HTTP (a bare
	// host:port is no TLS site); a domain without a port stays HTTPS.
	for _, c := range []struct {
		u    string
		http bool
	}{
		{"127.0.0.1:8001", true},
		{"192.168.1.10", true},
		{"localhost:8001", true},
		{"example.com:8080/x", true},
		{"localhost", true},
		{"kernel.org", false},
		{"https://kernel.org", false},
	} {
		if got := siteIsLocalOrPort(c.u); got != c.http {
			t.Errorf("siteIsLocalOrPort(%q) = %v, want %v", c.u, got, c.http)
		}
	}
	r := NewRunner(RunnerDeps{Space: newTestSpace(t)})
	cmd, err := r.fillCommand(res2port(t, g, "go to 127.0.0.1:8001"), "{url}")
	if err != nil {
		t.Fatal(err)
	}
	if cmd != "http://127.0.0.1:8001" {
		t.Errorf("a bare host:port opened as %q, want http://127.0.0.1:8001", cmd)
	}
}

func res2port(t *testing.T, g *Graph, req string) *Resolution {
	t.Helper()
	res := ResolveLocal(g, req)
	if res == nil || res.ConceptID != "web.site" {
		t.Fatalf("%q -> %+v, want web.site", req, res)
	}
	return res
}

// The site an address bar shows is confirmed on its host (or host:port): an
// IP address is compared as a whole, its port is part of the site, and the
// address bar's reading of it is a host with a port.
func TestR5cSiteShownMatchesIPAndPort(t *testing.T) {
	for _, c := range []struct {
		shown, want string
		match       bool
	}{
		{"127.0.0.1:8001", "127.0.0.1:8001", true},
		{"127.0.0.1", "127.0.0.1:8001", true}, // the bar may show the host alone
		{"127.0.0.1:8001", "http://127.0.0.1:8001/", true},
		{"127.0.0.1:8001", "127.0.0.1", true},
		{"127.0.0.1:8002", "127.0.0.1:8001", false}, // another port is another site
		{"192.168.1.1", "192.168.1.10", false},      // an IP is no fuzzy domain match
		{"127.0.0.i:8001", "127.0.0.1:8001", true},  // the reader's l/I for 1
		{"192.168.1.10:8080", "192.168.1.10:8080", true},
		{"localhost:8001", "localhost:8001", true},
		{"localhost:8002", "localhost:8001", false},
		{"r4a.test:8001", "r4a.test:8001", true},
		{"python.org", "python.org", true},
		{"example.org", "example.com", false},
	} {
		if got := siteShownMatches(c.shown, c.want); got != c.match {
			t.Errorf("siteShownMatches(%q, %q) = %v, want %v", c.shown, c.want, got, c.match)
		}
	}
	// The address bar reads an IP host or a host:port as the site.
	for _, c := range []struct{ text, want string }{
		{"127.0.0.1:8001", "127.0.0.1:8001"},
		{"127.0.0.1:8001/", "127.0.0.1:8001"},
		{"http://127.0.0.1:8001/", "127.0.0.1:8001"},
		{"http://192.168.1.10:8080/x", "192.168.1.10:8080"},
		{"localhost:8001", "localhost:8001"},
		{"127.0.0.1", "127.0.0.1"},
		{"kernel.org", "kernel.org"},
	} {
		if got := hostInReading(c.text); got != c.want {
			t.Errorf("hostInReading(%q) = %q, want %q", c.text, got, c.want)
		}
	}
}

// ---- Round 5c: a hero band's button ------------------------------------------

// heroPageScreen paints a browser window whose page opens with a big blue
// hero band (taller than a navigation bar) holding a heading, a yellow
// "Download Python 3.15.3" button, a short paragraph and a picture beside
// them, as python.org's downloads page does.
func heroPageScreen(t *testing.T) (*image.RGBA, Rect) {
	t.Helper()
	raw := widePageFont(t)
	img := newSynthScreen(1920, 1080).withPanel().img
	fill(img, Rect{0, 27, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	// The browser's chrome: tab strip and toolbar with the address.
	fill(img, Rect{0, 27, 1920, 61}, color.RGBA{211, 227, 253, 255})
	fill(img, Rect{0, 61, 1920, 105}, color.RGBA{240, 240, 240, 255})
	fill(img, Rect{100, 70, 1400, 98}, color.RGBA{255, 255, 255, 255})
	drawPageText(t, raw, img, 12, color.RGBA{40, 40, 40, 255}, "Download Python | Python.org", 72, 36)
	drawPageText(t, raw, img, 12, color.RGBA{40, 40, 40, 255}, "python.org/downloads/", 150, 78)
	// The hero band: a big blue block, 400 px tall.
	blue := color.RGBA{28, 66, 98, 255}
	fill(img, Rect{0, 110, 1920, 510}, blue)
	// A picture beside the text: several coloured blocks (a photo).
	fill(img, Rect{1150, 150, 1650, 470}, color.RGBA{240, 200, 60, 255})
	fill(img, Rect{1200, 180, 1500, 300}, color.RGBA{180, 190, 200, 255})
	fill(img, Rect{1300, 260, 1620, 440}, color.RGBA{90, 130, 70, 255})
	// The heading, the prominent button, the paragraph.
	yellow := color.RGBA{255, 220, 100, 255}
	drawPageText(t, raw, img, 22, yellow, "Download the latest source release", 490, 180)
	btn := Rect{490, 240, 690, 284}
	fill(img, btn, yellow)
	drawPageText(t, raw, img, 14, color.RGBA{25, 30, 40, 255}, "Download Python 3.15.3", 500, 249)
	drawPageText(t, raw, img, 14, color.RGBA{235, 240, 245, 255}, "Looking for Python with a different OS? Python for", 490, 310)
	drawPageText(t, raw, img, 14, yellow, "Windows, Linux/Unix, macOS, Android, iOS", 490, 336)
	// The white page under the hero.
	drawPageText(t, raw, img, 14, color.RGBA{34, 34, 34, 255}, "Active Python releases", 490, 560)
	return img, btn
}

func heroPageRunner(t *testing.T, img image.Image, request string) *Runner {
	t.Helper()
	s := newTestSpace(t)
	return NewRunner(RunnerDeps{Space: s, TaskID: "hero", Request: request, Reporter: &fakeReporter{}, Actuator: &fakeActuator{}, NoSentinel: true,
		Capture: func(ctx context.Context) (image.Image, error) { return img, nil },
		Windows: func(ctx context.Context) (string, error) {
			return browserX11JSON(7, "Download Python | Python.org - Chromium", "Chromium-browser", true, Rect{0, 27, 1920, 1080}), nil
		},
		PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond})
}

// The hero band is read by the page text prober: the big coloured block is
// no bar and its picture no wall for the reader — the button drawn inside it
// is a page button whose label is read against the button's own fill, and
// "click the Download Python button" clicks it (its box, not the first
// button of the page).
func TestR5cHeroBandButtonReadAndPickedByWords(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	img, btn := heroPageScreen(t)
	r := heroPageRunner(t, img, "click the Download Python button")
	obs := r.observe(context.Background(), true)
	if obs == nil {
		t.Fatal("no observation")
	}
	var found *Evidence
	for _, e := range obs.Evidence("web.page.button") {
		if strings.Contains(strings.ToLower(e.DetailString("text")), "download python") {
			found = e
		}
	}
	if found == nil {
		var labels []string
		for _, e := range obs.Evidence("web.page.button") {
			labels = append(labels, e.DetailString("text"))
		}
		t.Fatalf("the hero's Download Python button was not read (page buttons: %v)", labels)
	}
	cx, cy := found.Rect.Center()
	if !btn.Pad(3).ContainsPoint(cx, cy) {
		t.Fatalf("the read button is %v (center %d,%d), want the painted button %v", found.Rect, cx, cy, btn)
	}

	// The request picks it by its words: the page button named "Download
	// Python", clicked at the button's own box.
	res := ResolveLocalCtx(r.s.graph, "click the Download Python button", ResolveContext{Site: "python.org", OnScreen: func(id string) bool {
		return id == "desktop.web-browser" || id == "web.page" || id == "browser.viewport"
	}})
	if res == nil || res.ConceptID != "web.page.button" || res.ActionID != "act.click" {
		t.Fatalf("resolution = %+v, want web.page.button / act.click", res)
	}
	if sel, _ := res.Params["select"].(string); sel != "download python" {
		t.Fatalf("select = %q, want download python", sel)
	}
	r.ep.Target = res
	inst := r.recognize(context.Background(), "web.page.button")
	if inst == nil {
		t.Fatal("no page button recognized for click the Download Python button")
	}
	x, y := inst.Rect.Center()
	if !btn.Pad(4).ContainsPoint(x, y) {
		t.Fatalf("the click would land at (%d,%d), want the hero button %v (read %q)", x, y, btn, inst.Anchor.DetailString("text"))
	}
	if got := strings.ToLower(inst.Anchor.DetailString("text")); !strings.Contains(got, "download python") {
		t.Errorf("button label = %q, want Download Python 3.15.3", got)
	}
}

// ---- Round 5c: a cookie banner is part of the page, not a dialog --------------

// cookieBannerScreen paints a browser window showing a page with (or
// without) a cookie consent banner inside its page area: a panel with a
// notice and a "Reject all" and "Accept all" button.
func cookieBannerScreen(t *testing.T, withBanner bool) (img *image.RGBA, reject, accept, panel Rect) {
	t.Helper()
	raw := widePageFont(t)
	img = newSynthScreen(1920, 1080).withPanel().img
	fill(img, Rect{0, 27, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	fill(img, Rect{0, 27, 1920, 61}, color.RGBA{211, 227, 253, 255})
	fill(img, Rect{0, 61, 1920, 105}, color.RGBA{240, 240, 240, 255})
	fill(img, Rect{100, 70, 1400, 98}, color.RGBA{255, 255, 255, 255})
	drawPageText(t, raw, img, 12, color.RGBA{40, 40, 40, 255}, "Welcome to Python.org", 72, 36)
	drawPageText(t, raw, img, 12, color.RGBA{40, 40, 40, 255}, "python.org", 150, 78)
	drawPageText(t, raw, img, 16, color.RGBA{34, 34, 34, 255}, "Python is a programming language", 300, 160)
	if !withBanner {
		return img, Rect{}, Rect{}, Rect{}
	}
	panel = Rect{480, 760, 1440, 920}
	fill(img, panel, color.RGBA{48, 52, 60, 255})
	drawPageText(t, raw, img, 14, color.RGBA{240, 240, 240, 255}, "We use cookies to improve your experience on this site.", 510, 790)
	reject = Rect{700, 850, 860, 894}
	fill(img, reject, color.RGBA{225, 225, 225, 255})
	drawPageText(t, raw, img, 14, color.RGBA{30, 30, 30, 255}, "Reject all", 720, 859)
	accept = Rect{900, 850, 1060, 894}
	fill(img, accept, color.RGBA{40, 110, 200, 255})
	drawPageText(t, raw, img, 14, color.RGBA{255, 255, 255, 255}, "Accept all", 920, 859)
	return img, reject, accept, panel
}

func cookieGuardRunner(t *testing.T, s *Space, img image.Image) (*Runner, *fakeActuator) {
	t.Helper()
	act := &fakeActuator{}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "cookie", Request: "click the Download Python button", Reporter: &fakeReporter{}, Actuator: act,
		Capture: func(ctx context.Context) (image.Image, error) { return img, nil },
		Windows: func(ctx context.Context) (string, error) {
			return browserX11JSON(7, "Welcome to Python.org - Chromium", "Chromium-browser", true, Rect{0, 27, 1920, 1080}), nil
		},
		PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond})
	r.ctx = context.Background()
	r.lastActionAt = time.Now().Add(-10 * time.Second)
	return r, act
}

// The cookie banner a site shows on first load is part of the page: the
// dialog guard clicks its own Reject button ("Reject all") instead of
// pressing Escape and stopping the task; a page change that is no cookie
// banner still goes through the guard's Escape.
func TestR5cCookieBannerIsNotADialogGuardFailure(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	clean, _, _, _ := cookieBannerScreen(t, false)
	banner, reject, _, _ := cookieBannerScreen(t, true)

	s := newTestSpace(t)
	s.NewObservation(clean, browserX11JSON(7, "Welcome to Python.org - Chromium", "Chromium-browser", true, Rect{0, 27, 1920, 1080}), image.Point{}, false, 0)

	r, act := cookieGuardRunner(t, s, banner)
	if err := r.guardDialog(); err != nil {
		t.Fatalf("the cookie banner of the page was judged a dialog: %v", err)
	}
	if len(act.clicks) != 1 {
		t.Fatalf("clicks = %v (keys %v), want one click on the banner's Reject all button", act.clicks, act.keys)
	}
	cx, cy := act.clicks[0][0], act.clicks[0][1]
	if !reject.Pad(4).ContainsPoint(cx, cy) {
		t.Fatalf("the banner click was at (%d,%d), want the Reject all button %v", cx, cy, reject)
	}
	for _, k := range act.keys {
		if k == "esc" {
			t.Fatalf("the guard pressed Escape on the page's cookie banner (keys %v)", act.keys)
		}
	}

	// The banner is recognised on the changed box of its own: the notice
	// mentions cookies and the rejecting button is picked over the accepting
	// one.
	obs := r.observe(r.ctx, false)
	btn, ok := r.cookieBannerAt(r.ctx, obs, Rect{480, 720, 1440, 960})
	if !ok || btn == nil {
		t.Fatalf("cookieBannerAt = (%v, %v), want the Reject all button", btn, ok)
	}
	if got := strings.ToLower(btn.DetailString("text")); !strings.Contains(got, "reject") {
		t.Fatalf("picked %q, want the Reject all button", got)
	}
	if cx, cy := btn.Rect.Center(); !reject.Pad(4).ContainsPoint(cx, cy) {
		t.Fatalf("picked button at (%d,%d), want %v", cx, cy, reject)
	}

	// A change on the page that says nothing of cookies is still a stranger
	// to the guard: it presses Escape and does not click anything.
	s2 := newTestSpace(t)
	s2.NewObservation(clean, browserX11JSON(7, "Welcome to Python.org - Chromium", "Chromium-browser", true, Rect{0, 27, 1920, 1080}), image.Point{}, false, 0)
	img2, _, _, _ := cookieBannerScreen(t, false)
	// Paint a stranger box on the page that is no cookie notice (big enough
	// for the sentinel grid to see it appear).
	raw := widePageFont(t)
	fill(img2, Rect{500, 700, 1100, 850}, color.RGBA{210, 210, 210, 255})
	drawPageText(t, raw, img2, 14, color.RGBA{30, 30, 30, 255}, "A stranger appeared here", 540, 760)
	r2, act2 := cookieGuardRunner(t, s2, img2)
	_ = r2.guardDialog()
	if len(act2.clicks) != 0 {
		t.Fatalf("a non-cookie page change was clicked: %v", act2.clicks)
	}
	if len(act2.keys) == 0 {
		t.Fatal("a non-cookie page change did not go through the guard's Escape")
	}
}

// The pointer parked between actions never rests on the browser's own
// toolbar or tab strip: an icon there opens the browser's menus and notices
// on a hover alone (Chromium's Lens icon opens its image-search notice over
// the page, which no task asked for).
func TestR5cParkCursorNeverOnBrowserChrome(t *testing.T) {
	raw := widePageFont(t)
	img := newSynthScreen(1920, 1080).withPanel().img
	fill(img, Rect{0, 27, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	// The browser's chrome: a uniform tab strip and toolbar with the icons.
	fill(img, Rect{0, 27, 1920, 61}, color.RGBA{211, 227, 253, 255})
	fill(img, Rect{0, 61, 1920, 107}, color.RGBA{240, 240, 240, 255})
	fill(img, Rect{100, 70, 1400, 98}, color.RGBA{255, 255, 255, 255})
	// The Lens icon in the toolbar, a bare circle: tempting for a quiet spot.
	fill(img, Rect{1814, 74, 1844, 102}, color.RGBA{120, 120, 120, 255})
	drawPageText(t, raw, img, 12, color.RGBA{40, 40, 40, 255}, "python.org", 150, 78)
	// The page: a uniform blue band (the quietest thing on screen).
	fill(img, Rect{0, 107, 1920, 400}, color.RGBA{28, 66, 98, 255})
	s := newTestSpace(t)
	obs := s.NewObservation(img, browserX11JSON(7, "Python.org - Chromium", "Chromium-browser", true, Rect{0, 27, 1920, 1080}), image.Point{}, false, 0)
	r := NewRunner(RunnerDeps{Space: s, Reporter: &fakeReporter{}, Actuator: &fakeActuator{},
		Capture: func(ctx context.Context) (image.Image, error) { return img, nil },
		Windows: func(ctx context.Context) (string, error) {
			return browserX11JSON(7, "Python.org - Chromium", "Chromium-browser", true, Rect{0, 27, 1920, 1080}), nil
		}})
	chrome := browserChromeAreas(obs, s.graph)
	if len(chrome) == 0 {
		t.Fatal("no browser chrome found on the screen")
	}
	// A link near the top of the page: the nearest quiet spot would be on
	// the toolbar, which must not be chosen.
	link := Rect{640, 130, 740, 150}
	for i := 0; i < 40; i++ {
		x, y, ok := r.quietSpotNear(link, 24, 24)
		if !ok {
			break
		}
		if y < 140 {
			t.Fatalf("quietSpotNear parked the pointer at (%d,%d), inside the browser chrome %v", x, y, chrome)
		}
		break
	}
	// The desktop-wide quiet spot: every cell that overlaps the chrome is
	// costly, so the pointer is not parked there either.
	x, y := r.quietSpot(24, 24)
	spot := Rect{X0: x, Y0: y, X1: x + 24, Y1: y + 24}
	for _, c := range chrome {
		if c.Overlaps(spot) {
			t.Fatalf("quietSpot chose (%d,%d), inside the browser chrome %v", x, y, chrome)
		}
	}
	// The chrome areas cover the tab strip and toolbar, not the page.
	chromeBox := chrome[0]
	if chromeBox.Y0 > 30 || chromeBox.Y1 < 105 {
		t.Fatalf("chrome area %v, want the tab strip and toolbar (y 27..107)", chromeBox)
	}
	if chromeBox.Y1 > 200 {
		t.Fatalf("chrome area %v reaches into the page", chromeBox)
	}
}
