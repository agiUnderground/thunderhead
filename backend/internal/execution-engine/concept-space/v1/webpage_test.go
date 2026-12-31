package conceptspace

import (
	"context"
	"image"
	"image/color"
	"testing"
)

// A request about an element of the page the browser shows is about that
// element of the page — a button, a link, a field — not the desktop's concept
// of the same word; the look a request describes (a colour) is not part of
// the label picked.
func TestPageElementResolution(t *testing.T) {
	g := SeedGraph()
	ctx := ResolveContext{Site: "freebsd.org", OnScreen: func(id string) bool {
		return id == "web.page" || id == "desktop.web-browser" || id == "browser.window"
	}}
	cases := []struct{ text, concept, action, selectWord string }{
		{"click on the button amd64", "web.page.button", "act.click", "amd64"},
		{"press on the orange button amd64", "web.page.button", "act.click", "amd64"},
		{"click the link amd64", "web.page.link", "act.click", "amd64"},
		{"download the freebsd tarball", "web.page.link", "act.download", "tarball"},
	}
	for _, c := range cases {
		res := ResolveLocalCtx(g, c.text, ctx)
		if res == nil {
			t.Errorf("%q resolved to nothing", c.text)
			continue
		}
		if res.ConceptID != c.concept || res.ActionID != c.action {
			t.Errorf("%q -> %s/%s, want %s/%s", c.text, res.ConceptID, res.ActionID, c.concept, c.action)
			continue
		}
		if sel, _ := res.Params["select"].(string); sel != c.selectWord {
			t.Errorf("%q select = %q, want %q", c.text, sel, c.selectWord)
		}
	}
	// Without a page in the browser the same words are the desktop's button.
	if res := ResolveLocal(g, "click on the button amd64"); res == nil || res.ConceptID != "desktop.button" {
		t.Fatalf("no page: click on the button amd64 -> %+v, want desktop.button", res)
	}
	// A browser request about its chrome is not a page element.
	for _, req := range []string{"open a new tab", "go back", "close the tab", "scroll down"} {
		res := ResolveLocalCtx(g, req, ctx)
		if res != nil && res.ConceptID == "web.page.button" {
			t.Errorf("%q resolved to a page button", req)
		}
	}
}

// The words the letter reader gets wrong on a tiny address bar still name the
// site: a dropped letter on a long host is a misread, another site is not.
func TestSiteShownMatchesReaderLosses(t *testing.T) {
	for _, c := range []struct {
		shown, want string
		ok          bool
	}{
		{"fmebsd.org", "freebsd.org", true},
		{"fmebsd.om", "freebsd.org", false},
		{"freebsd.com", "freebsd.org", false},
		{"example.org", "example.com", false},
		{"notexample.com", "example.com", false},
	} {
		if got := siteShownMatches(c.shown, c.want); got != c.ok {
			t.Errorf("siteShownMatches(%q, %q) = %v, want %v", c.shown, c.want, got, c.ok)
		}
	}
}

// A filled box of one colour with a word on it is a page button; the same
// word on the page's paper is not.
func TestButtonAroundFindsAFilledButton(t *testing.T) {
	img := image.NewRGBA(image.Rect(0, 0, 800, 600))
	fill(img, Rect{0, 0, 800, 600}, color.RGBA{255, 255, 255, 255})
	fill(img, Rect{200, 200, 300, 230}, color.RGBA{250, 204, 46, 255}) // gold button
	fill(img, Rect{220, 208, 280, 222}, color.RGBA{160, 30, 30, 255})  // its red label
	obs := NewObservation(0, img, nil)
	px := &Pixels{obs: obs, prober: "test"}
	page := Rect{0, 0, 800, 600}
	bg := rgb{255, 255, 255}
	box, _, ok := buttonAround(px, Rect{220, 208, 280, 222}, bg, page)
	if !ok {
		t.Fatal("the filled box around the word was not recognized as a button")
	}
	if abs64(box.X0-200) > 2 || abs64(box.X1-300) > 2 || abs64(box.Y0-200) > 2 || abs64(box.Y1-230) > 2 {
		t.Fatalf("button box = %v, want about {200 200 300 230}", box)
	}
	if _, _, ok := buttonAround(px, Rect{100, 100, 160, 120}, bg, page); ok {
		t.Fatal("a word on the page's paper was taken for a button")
	}
}

// The colour staircase finds the small buttons of a described colour family
// (orange takes yellow and gold) with sparse probes, re-randomised and
// densified; a colour outside the family is not found, and the area is the
// limit (a page-scoped look never leaves the page).
func TestColourStaircaseFindsOrangeButtons(t *testing.T) {
	img := image.NewRGBA(image.Rect(0, 0, 1200, 800))
	fill(img, Rect{0, 0, 1200, 800}, color.RGBA{255, 255, 255, 255})
	gold := color.RGBA{250, 204, 46, 255}
	orange := color.RGBA{240, 150, 30, 255}
	yellow := color.RGBA{245, 220, 60, 255}
	fill(img, Rect{300, 300, 360, 322}, gold)
	fill(img, Rect{380, 300, 440, 322}, orange)
	fill(img, Rect{460, 300, 520, 322}, yellow)
	fill(img, Rect{300, 500, 360, 522}, color.RGBA{60, 180, 70, 255}) // green
	obs := NewObservation(0, img, nil)
	px := &Pixels{obs: obs, prober: "test"}
	hint := VisualColorHint{Family: "orange", Word: "orange", Approx: true}
	boxes := colourStaircase(context.Background(), px, Rect{0, 100, 1200, 800}, hint, nil)
	if len(boxes) != 3 {
		t.Fatalf("found %d boxes (%v), want the 3 buttons", len(boxes), boxes)
	}
	found := map[int]bool{}
	for _, b := range boxes {
		found[b.X0] = true
		if b.H() < 18 || b.H() > 26 {
			t.Errorf("box %v is not a button of the row", b)
		}
	}
	for _, x := range []int{300, 380, 460} {
		if !found[x] {
			t.Errorf("button at x=%d was not found (boxes %v)", x, boxes)
		}
	}
	// The area bounds the look: a slice of the page without the buttons.
	if got := colourStaircase(context.Background(), px, Rect{0, 560, 1200, 800}, hint, nil); len(got) != 0 {
		t.Errorf("the look left its area: %v", got)
	}
	// Another family does not find them (a blue look sees no orange button).
	blue := VisualColorHint{Family: "blue", Word: "blue", Approx: true}
	if got := colourStaircase(context.Background(), px, Rect{0, 100, 1200, 800}, blue, nil); len(got) != 0 {
		t.Errorf("blue look = %v, want nothing", got)
	}
}

// A described look on a browser page is looked for on the page's content
// only, never over the whole screen.
func TestLookAreaIsThePageWhenABrowserPageIsShown(t *testing.T) {
	s := newTestSpace(t)
	img := image.NewRGBA(image.Rect(0, 0, 1920, 1080))
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	page := Rect{100, 200, 900, 1000}
	obs.Add(&Evidence{ConceptID: "web.page", ProberID: "pixel.browser", Conf: 0.75, Rect: page, At: obs.At})
	got := lookArea(context.Background(), obs, Scope{Space: s})
	if abs64(got.X0-page.X0) > 4 || abs64(got.X1-page.X1) > 4 || abs64(got.Y0-page.Y0) > 4 || abs64(got.Y1-page.Y1) > 4 {
		t.Fatalf("look area = %v, want the page %v", got, page)
	}
	// No page on screen: the whole screen is looked at.
	s2 := newTestSpace(t)
	obs2 := s2.NewObservation(img, "", image.Point{}, false, 0)
	if got := lookArea(context.Background(), obs2, Scope{Space: s2}); got.W() != 1920 || got.H() != 1080 {
		t.Fatalf("look area without a page = %v, want the screen", got)
	}
}

// "Show me where you see freeBSD text on the screen" is a request to show
// something on the screen (not a command to open the display); "show me the
// terminal" is still a command.
func TestShowQuestionParse(t *testing.T) {
	q := parseQuestion("show me where you see freeBSD text on the screen", "", "")
	if q == nil || q.Kind != "show" {
		t.Fatalf("question = %+v, want a show question", q)
	}
	if q.Query != "freebsd" {
		t.Fatalf("query = %q, want freebsd", q.Query)
	}
	if q := parseQuestion("show me the terminal", "", ""); q != nil {
		t.Fatalf("'show me the terminal' became a question: %+v", q)
	}
	if q := parseQuestion("show the file manager", "", ""); q != nil {
		t.Fatalf("'show the file manager' became a question: %+v", q)
	}
	if q := parseQuestion("show me the contents of /root/a.txt", "", ""); q == nil || q.Kind != "file" {
		t.Fatalf("reading a file became %+v", q)
	}
}

// The word read off the screen is the one asked for, allowing for the letter
// reader's misreads.
func TestTextWordMatches(t *testing.T) {
	for _, c := range []struct {
		w, q string
		ok   bool
	}{
		{"freebsd", "freebsd", true},
		{"freel3sd", "freebsd", true},
		{"freeb", "freebsd", true},
		{"terminal", "freebsd", false},
		{"fire", "freebsd", false},
	} {
		if got := textWordMatches(c.w, c.q); got != c.ok {
			t.Errorf("textWordMatches(%q, %q) = %v, want %v", c.w, c.q, got, c.ok)
		}
	}
}

// A page told about by the seed knows the elements a page can have, and they
// are page elements that afford a click.
func TestSeedKnowsPageElements(t *testing.T) {
	g := SeedGraph()
	for _, id := range []string{"web.page.element", "web.page.button", "web.page.input", "web.page.text-block", "web.page.link", "web.page.image"} {
		if _, ok := g.Get(id); !ok {
			t.Fatalf("concept %q missing", id)
		}
	}
	for _, id := range []string{"web.page.button", "web.page.input", "web.page.text-block", "web.page.link"} {
		if !g.IsA(id, "web.page.element") {
			t.Errorf("%q is not a page element", id)
		}
		if len(g.Out(id, RelAffords)) == 0 {
			t.Errorf("%q affords nothing", id)
		}
	}
	if !g.IsA("web.page.button", "desktop.button") {
		t.Error("a page button is not a button")
	}
}

// An address bar read with one letter wrong in its TLD ("fmebsd.ofg") still
// names the site when what was read is no TLD anyone uses; another site is
// not matched.
func TestSiteShownForgivesAGarbledTLD(t *testing.T) {
	for _, c := range []struct {
		shown, want string
		ok          bool
	}{
		{"fmebsd.ofg", "freebsd.org", true},
		{"exampie.orh", "example.org", true},
		{"example.com", "example.org", false},
		{"exampie.ofg", "example.com", false},
		{"gmail.ofg", "freebsd.org", false},
	} {
		if got := siteShownMatches(c.shown, c.want); got != c.ok {
			t.Errorf("siteShownMatches(%q, %q) = %v, want %v", c.shown, c.want, got, c.ok)
		}
	}
}
