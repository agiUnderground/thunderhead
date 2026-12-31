package conceptspace

import (
	"context"
	"image"
	"image/color"
	"os"
	"strings"
	"testing"

	"golang.org/x/image/font"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"
)

// drawPageWord paints a word on the page with the bold sans font in the
// colour given and returns the box the glyphs occupy.
func drawPageWord(t *testing.T, img *image.RGBA, px int, text string, x, y int, c color.RGBA) Rect {
	t.Helper()
	for _, p := range []string{"/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf"} {
		raw, err := os.ReadFile(p)
		if err != nil || len(raw) == 0 {
			continue
		}
		f, err := opentype.Parse(raw)
		if err != nil {
			t.Fatal(err)
		}
		face, err := opentype.NewFace(f, &opentype.FaceOptions{Size: float64(px), DPI: 72, Hinting: font.HintingNone})
		if err != nil {
			t.Fatal(err)
		}
		defer face.Close()
		d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(c)}
		d.Dot = fixed.P(x, y+face.Metrics().Ascent.Ceil())
		d.DrawString(text)
		w := d.MeasureString(text).Ceil()
		h := face.Metrics().Ascent.Ceil()
		return Rect{X0: x, Y0: y, X1: x + w, Y1: y + h}
	}
	t.Skip("no bold sans font installed to paint the page")
	return Rect{}
}

// navBarPage paints a page like a site's home page: a dark navigation bar
// with white items and a white Donate button on it, a search field, and text
// on the white paper below. It returns the image and the boxes of the words
// painted on the bar.
func navBarPage(t *testing.T) (*image.RGBA, map[string]Rect) {
	t.Helper()
	img := image.NewRGBA(image.Rect(0, 0, 1920, 1080))
	fill(img, Rect{0, 0, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	red := color.RGBA{171, 43, 40, 255}
	fill(img, Rect{0, 115, 1920, 185}, red)
	white := color.RGBA{255, 255, 255, 255}
	boxes := map[string]Rect{}
	x := 285
	// the logo: a white blob and the site's name
	fill(img, Rect{x, 128, x + 48, 172}, white)
	x += 60
	drawPageWord(t, img, 20, "FreeBSD", x, 139, white) // the wordmark beside the logo
	x = 460
	for _, item := range []string{"About", "Get FreeBSD", "Documentation", "Community", "Developers", "Support"} {
		boxes[strings.ToLower(item)] = drawPageWord(t, img, 14, item, x, 143, white)
		if item == "Get FreeBSD" {
			boxes["freebsd"] = Rect{X0: x + boxes["get"].W() + 6, Y0: 143, X1: boxes["get freebsd"].X1, Y1: 160}
		}
		x += boxes[strings.ToLower(item)].W() + 30
		drawPageWord(t, img, 10, "v", x-22, 146, white) // the dropdown mark after the item
	}
	// the search field: a white box with a grey placeholder at its left
	fill(img, Rect{1346, 137, 1497, 163}, white)
	boxes["search"] = drawPageWord(t, img, 11, "Search", 1354, 144, color.RGBA{110, 110, 110, 255})
	// the Donate button: a white box with its red label centred in it
	fill(img, Rect{1540, 128, 1634, 172}, white)
	boxes["donate"] = drawPageWord(t, img, 14, "Donate", 1556, 143, red)
	// the page's own text, on the paper
	drawPageWord(t, img, 26, "The Power to Serve", 825, 430, color.RGBA{40, 40, 40, 255})
	drawPageWord(t, img, 15, "Download FreeBSD 15.2", 860, 517, color.RGBA{40, 40, 40, 255})
	return img, boxes
}

// The page's text is read against the background it is written on: the white
// items of a dark navigation bar (any colour, not only link blue on paper)
// are links of the page with their labels, the white button on the bar is a
// page button, and the page's own bands do not read the bar as garbage.
func TestNavBarWhiteTextOnDarkBarIsRead(t *testing.T) {
	s := newTestSpace(t)
	img, boxes := navBarPage(t)
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	evs := probe(t, pageTextProber{}, obs, Scope{Space: s, Rect: Rect{0, 109, 1920, 1080}})
	links := map[string]*Evidence{}
	var donate *Evidence
	for _, e := range evs {
		if e.ConceptID == "web.page.link" {
			links[readerNorm(e.DetailString("word"))] = e
		}
		if e.ConceptID == "web.page.button" && strings.Contains(strings.ToLower(e.DetailString("text")), "donate") {
			donate = e
		}
	}
	// A word read with a letter or two wrong is still the item ("deveiopem"
	// for "developers"): the bar is what is tested, not the letter reader.
	find := func(w string) *Evidence {
		if e, ok := links[w]; ok {
			return e
		}
		for k, e := range links {
			if len(k) >= 4 && abs64(len(k)-len(w)) <= 2 && editDistance(k, w) <= min(3, len(w)/3) {
				return e
			}
		}
		return nil
	}
	for _, w := range []string{"about", "get", "freebsd", "documentation", "community", "developers", "support"} {
		e := find(w)
		if e == nil {
			for k := range links {
				t.Logf("link read: %q at %v", k, links[k].Rect)
			}
			t.Fatalf("the navigation item %q was not read off the dark bar", w)
		}
		want, drawn := boxes[w]
		if !drawn {
			continue
		}
		cx, cy := e.Rect.Center()
		if !want.Pad(4).ContainsPoint(cx, cy) {
			t.Errorf("%q link at %v, its centre is not on the painted word %v", w, e.Rect, want)
		}
		if e.DetailString("line") == "" {
			t.Errorf("%q link carries no line text", w)
		}
	}
	if donate == nil {
		t.Fatal("the white Donate button on the bar was not found")
	}
	if dcx, dcy := donate.Rect.Center(); dcx < 1540 || dcx > 1634 || dcy < 128 || dcy > 172 {
		t.Errorf("Donate button at %v, want the white box {1540 128 1634 172}", donate.Rect)
	}
	// A field's placeholder is not a button (its label is not centred in the box).
	if _, ok := links["search"]; ok {
		t.Errorf("the search field's placeholder became a link: %v", links["search"].Rect)
	}
	// The page's own bands skip the bar: what is read inside it is the bar's
	// text, never the bar's gaps.
	for _, e := range evs {
		if e.ConceptID != "web.page.text-block" || e.Rect.Y0 >= 185 {
			continue
		}
		if !strings.Contains(readerNorm(e.DetailString("text")), "about") {
			t.Errorf("a text block of the bar reads %q, want the bar's words", e.DetailString("text"))
		}
	}
	// The text on the paper below is still read.
	paper := false
	for _, e := range evs {
		if e.ConceptID == "web.page.text-block" && strings.Contains(readerNorm(e.DetailString("text")), "serve") {
			paper = true
		}
	}
	if !paper {
		t.Error("the page's own text below the bar is no longer read")
	}
}

// "click on About" on the page shown resolves to a page link selected by the
// word, and the link read off the dark bar is the instance the word picks.
func TestClickOnNavBarItemPicksTheBarLink(t *testing.T) {
	s := newTestSpace(t)
	img, _ := navBarPage(t)
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	obs.Add(&Evidence{ConceptID: "web.page", ProberID: "pixel.browser", Conf: 0.75, Rect: Rect{0, 109, 1920, 1080}, At: obs.At})
	for _, e := range probe(t, pageTextProber{}, obs, Scope{Space: s, Rect: Rect{0, 109, 1920, 1080}}) {
		obs.Add(e)
	}
	g := s.graph
	res := ResolveLocalCtx(g, "click on About", ResolveContext{Site: "freebsd.org", OnScreen: func(id string) bool { return id == "web.page" || id == "desktop.web-browser" }})
	if res == nil || res.ActOn != "web.page.link" || res.ActionID != "act.click" {
		t.Fatalf("click on About -> %+v, want act.click on web.page.link", res)
	}
	if sel, _ := res.Params["select"].(string); strings.TrimSpace(sel) != "about" {
		t.Fatalf("select = %q, want about", sel)
	}
	r := NewRunner(RunnerDeps{Space: s})
	r.ep = &Episode{Target: res}
	var about *Instance
	for _, inst := range s.NewEvaluator(obs).Evaluate(context.Background(), "web.page.link", 64) {
		if !inst.Identified {
			continue
		}
		if r.instanceTextMatch(inst) > 0 {
			about = inst
		}
	}
	if about == nil {
		t.Fatal("no link instance on the page matches the selector 'about'")
	}
	cx, cy := about.Rect.Center()
	if cx < 460 || cx > 520 || cy < 140 || cy > 165 {
		t.Errorf("the 'about' link is at %v, want the About item of the bar", about.Rect)
	}
}

// The words of a request and the words read off a page are compared as the
// letter reader may have written them.
func TestReaderNorm(t *testing.T) {
	for _, c := range []struct {
		a, b string
		same bool
	}{
		{"DocumentatI-on", "documentation", true},
		{"DeveIopers", "developers", true},
		{"kemel", "kernel", true},
		{"Ab'but", "about", true},
		{"About", "about", true},
		{"documentation", "community", false},
		{"Get FreeBSD 'w", "freebsd", true},
	} {
		if got := wordReadAs(readerNorm(c.b), readerNorm(c.a)); got != c.same {
			t.Errorf("wordReadAs(%q, %q) = %v, want %v", c.b, c.a, got, c.same)
		}
	}
	if readerNorm("The Po1A/er, to Serve") != "the poia er to serve" {
		t.Errorf("readerNorm = %q", readerNorm("The Po1A/er, to Serve"))
	}
}
