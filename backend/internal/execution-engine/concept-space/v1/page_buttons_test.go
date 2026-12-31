package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"testing"
	"time"
)

// A browser page on screen is the context of a request about the page's
// elements even when the site is not known — the address bar shows a long
// address whose host the letter reader cannot read. "click on the button
// amd64" is then a button of that page (picked by its label), never the
// desktop's generic button, which clicked whichever button came first.
func TestPageElementResolutionWithABrowserOnly(t *testing.T) {
	g := SeedGraph()
	ctx := ResolveContext{OnScreen: func(id string) bool {
		return id == "desktop.web-browser" || id == "web.page" || id == "browser.viewport" || id == "app.chromium"
	}}
	for _, c := range []struct{ text, concept, sel string }{
		{"click on the button amd64", "web.page.button", "amd64"},
		{"press on the orange button amd64", "web.page.button", "amd64"},
		{"click the link amd64", "web.page.link", "amd64"},
	} {
		res := ResolveLocalCtx(g, c.text, ctx)
		if res == nil {
			t.Errorf("%q resolved to nothing", c.text)
			continue
		}
		if res.ConceptID != c.concept || res.ActionID != "act.click" {
			t.Errorf("%q -> %s/%s, want %s/act.click", c.text, res.ConceptID, res.ActionID, c.concept)
			continue
		}
		if sel, _ := res.Params["select"].(string); sel != c.sel {
			t.Errorf("%q select = %q, want %q", c.text, sel, c.sel)
		}
	}
	// The browser's own interface, or another program's, is not a page element.
	for _, req := range []string{"click the browser's menu button", "click the button in the terminal", "press the calculator's button"} {
		res := ResolveLocalCtx(g, req, ctx)
		if res != nil && res.ConceptID == "web.page.button" {
			t.Errorf("%q resolved to a page button (%+v)", req, res)
		}
	}
	// Without a browser on screen the words are the desktop's button.
	if res := ResolveLocal(g, "click on the button amd64"); res == nil || res.ConceptID != "desktop.button" {
		t.Fatalf("no browser: click on the button amd64 -> %+v, want desktop.button", res)
	}
}

// goldButtonPage paints a browser window whose page shows a row of three gold
// buttons with red labels, as freebsd.org does, and returns the image and the
// buttons' boxes.
func goldButtonPage(t *testing.T) (*image.RGBA, []Rect) {
	t.Helper()
	raw := widePageFont(t)
	img, _ := paintBrowserScreen(t, raw, []string{"The FreeBSD Project"}, "The FreeBSD Project - Chromium", "download.freebsd.org/releases/arm64/aarch64/ISO-IMAGES/15.2/")
	gold := color.RGBA{250, 204, 46, 255}
	label := color.RGBA{153, 0, 0, 255}
	var boxes []Rect
	x := 480
	for _, b := range []struct {
		text string
		w    int
	}{{"amd64", 62}, {"aarch64", 74}, {"other", 56}} {
		fill(img, Rect{x, 420, x + b.w, 446}, gold)
		drawPageText(t, raw, img, 14, label, b.text, x+8, 424)
		boxes = append(boxes, Rect{x, 420, x + b.w, 446})
		x += b.w + 6
	}
	return img, boxes
}

func pageButtonRunner(t *testing.T, img image.Image, request string) *Runner {
	t.Helper()
	s := newTestSpace(t)
	return NewRunner(RunnerDeps{Space: s, TaskID: "amd64", Request: request, Reporter: &fakeReporter{}, Actuator: &fakeActuator{}, NoSentinel: true,
		Capture: func(ctx context.Context) (image.Image, error) { return img, nil },
		Windows: func(ctx context.Context) (string, error) {
			return browserX11JSON(7, "The FreeBSD Project - Chromium", "Chromium-browser", true, Rect{200, 100, 1700, 900}), nil
		},
		PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond})
}

// The words of the request pick the page button whose label reads as they do:
// "the button amd64" is the amd64 button, never the first button of the row.
func TestRecognizePicksTheNamedPageButton(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	img, boxes := goldButtonPage(t)
	r := pageButtonRunner(t, img, "click on the button amd64")
	res := ResolveLocalCtx(r.s.graph, "click on the button amd64", ResolveContext{OnScreen: func(id string) bool { return id == "desktop.web-browser" || id == "web.page" }})
	if res == nil || res.ConceptID != "web.page.button" {
		t.Fatalf("resolution = %+v, want web.page.button", res)
	}
	r.ep.Target = res
	inst := r.recognize(context.Background(), "web.page.button")
	if inst == nil {
		t.Fatal("no page button recognized")
	}
	cx, cy := inst.Rect.Center()
	if !boxes[0].Pad(2).ContainsPoint(cx, cy) {
		t.Fatalf("the click would land at (%d,%d), want the amd64 button %v (read %q)", cx, cy, boxes[0], inst.Anchor.DetailString("text"))
	}
	if got := inst.Anchor.DetailString("text"); !strings.Contains(strings.ToLower(got), "amd64") {
		t.Errorf("button label = %q, want amd64", got)
	}
}

// When the page has buttons and none of them is the one named, the engine
// says so — it does not click another button.
func TestRecognizeSaysWhenNoPageButtonMatches(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	img, _ := goldButtonPage(t)
	r := pageButtonRunner(t, img, "click on the button arm")
	r.ep.Target = &Resolution{ConceptID: "web.page.button", ConceptName: "page button", ActionID: "act.click", ActOn: "web.page.button",
		Params: map[string]any{"select": "arm"}}
	if inst := r.recognize(context.Background(), "web.page.button"); inst != nil {
		t.Fatalf("recognized %v (%q) for the selector 'arm', want nothing", inst.Rect, inst.Anchor.DetailString("text"))
	}
	if !strings.Contains(r.selectorMiss, `no button matching "arm" on the page`) {
		t.Fatalf("selectorMiss = %q, want the honest answer", r.selectorMiss)
	}
	if !strings.Contains(r.selectorMiss, "3 buttons") {
		t.Errorf("selectorMiss = %q, want the count of the buttons seen", r.selectorMiss)
	}
}

// A described look finds the things of its own colour family first: on a page
// with gold buttons under a dark red bar, "the orange button" is a gold one
// and never a piece of the bar; the bar's red is taken only when nothing
// orange is there. The labels are read against each box's fill.
func TestLookTakesTheFamilyBeforeItsFlavours(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	img, boxes := goldButtonPage(t)
	// A dark red bar across the page, above the buttons (the site's nav bar).
	fill(img, Rect{210, 200, 1690, 250}, color.RGBA{171, 43, 40, 255})
	s := newTestSpace(t)
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	px := &Pixels{obs: obs, prober: "pixel.look"}
	s.SetVisualHints(parseVisualHints("press on the orange button amd64"))
	page := Rect{210, 200, 1690, 890}
	evs, err := lookProber{}.Probe(context.Background(), obs, px, Scope{Space: s, Rect: page, ConceptID: "web.page.button"})
	if err != nil {
		t.Fatal(err)
	}
	if len(evs) != 3 {
		t.Fatalf("the orange look found %d things (%v), want the 3 gold buttons", len(evs), rectsOf(evs))
	}
	// Each gold button is found, and each is labelled by its own text read
	// against its fill (the best-fitting first, so not left to right).
	labels := map[string]bool{}
	for _, e := range evs {
		hit := false
		for _, b := range boxes {
			if b.Pad(2).ContainsRect(e.Rect.Intersection(b)) && e.Rect.Intersection(b).Area()*100 >= b.Area()*80 {
				hit = true
			}
		}
		if !hit {
			t.Errorf("look at %v is not one of the gold buttons %v", e.Rect, boxes)
		}
		labels[e.DetailString("text")] = true
	}
	for _, want := range []string{"amd64", "aarch64", "other"} {
		if !labels[want] {
			t.Errorf("the button labels are %v, want %q among them", labels, want)
		}
	}
	// Only a red button on the page: the orange look takes red as its last
	// resort (a site's "orange" button may be painted a red-orange).
	img2, _ := goldButtonPage(t)
	fill(img2, Rect{210, 200, 1690, 250}, color.RGBA{171, 43, 40, 255})
	fill(img2, Rect{470, 410, 720, 456}, color.RGBA{250, 250, 250, 255}) // the gold row away
	fill(img2, Rect{560, 420, 660, 450}, color.RGBA{200, 60, 40, 255})     // a red-orange button
	obs2 := s.NewObservation(img2, "", image.Point{}, false, 0)
	px2 := &Pixels{obs: obs2, prober: "pixel.look"}
	evs2, _ := lookProber{}.Probe(context.Background(), obs2, px2, Scope{Space: s, Rect: page, ConceptID: "web.page.button"})
	found := false
	for _, e := range evs2 {
		if e.Rect.ContainsPoint(610, 435) {
			found = true
		}
	}
	if !found {
		t.Fatalf("with nothing orange, the red bar was not taken as a last resort: %v", rectsOf(evs2))
	}
}

// A described look ("the orange button amd64") finds the gold buttons on the
// page: the words of the request still pick which of them is acted on. The
// best-fitting box is not always the named one (the look scores the boxes by
// their shape, not their words), so the named one must be the one clicked.
func TestRecognizeLookPicksTheNamedGoldButton(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	img, boxes := goldButtonPage(t)
	req := "press on the orange button amd64"
	r := pageButtonRunner(t, img, req)
	r.s.SetVisualHints(parseVisualHints(req))
	r.s.SetLookTarget("web.page.button")
	r.ep.Target = &Resolution{ConceptID: "web.page.button", ConceptName: "page button", ActionID: "act.click", ActOn: "web.page.button",
		Params: map[string]any{"select": "amd64", "site": ""}}
	inst := r.recognize(context.Background(), "web.page.button")
	if inst == nil {
		t.Fatalf("no page button recognized (selectorMiss=%q)", r.selectorMiss)
	}
	cx, cy := inst.Rect.Center()
	if !boxes[0].Pad(2).ContainsPoint(cx, cy) {
		t.Fatalf("the click would land at (%d,%d), want the amd64 button %v (label %q)", cx, cy, boxes[0], inst.Anchor.DetailString("text"))
	}
}
