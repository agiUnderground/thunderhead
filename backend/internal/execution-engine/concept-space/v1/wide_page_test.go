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

// drawPageText writes a line of text in a colour on a frame with a real font
// and returns the box the text occupies.
func drawPageText(t *testing.T, raw []byte, img *image.RGBA, px int, col color.RGBA, text string, x, y int) Rect {
	t.Helper()
	f, err := opentype.Parse(raw)
	if err != nil {
		t.Fatal(err)
	}
	face, err := opentype.NewFace(f, &opentype.FaceOptions{Size: float64(px), DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		t.Fatal(err)
	}
	defer face.Close()
	adv := face.Metrics().Ascent.Ceil()
	d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(col)}
	d.Dot = fixed.P(x, y+adv)
	d.DrawString(text)
	m := d.MeasureString(text)
	return Rect{X0: x, Y0: y, X1: x + m.Ceil(), Y1: y + adv + 4}
}

// widePageScreen paints a maximised browser page (1920 wide) the way a real
// site lays out a wide window: a coloured navigation bar with white text, a
// centred heading, a row of three filled buttons side by side and a
// three-column paragraph row. Nothing is centred on a narrow column: every
// row spans the window.
func widePageFont(t *testing.T) []byte {
	t.Helper()
	for _, p := range []string{
		"/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
		"/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
	} {
		if raw, err := os.ReadFile(p); err == nil && len(raw) > 0 {
			return raw
		}
	}
	return crashPageTestFont(t)
}

func widePageScreen(t *testing.T) (*image.RGBA, []Rect) {
	t.Helper()
	raw := widePageFont(t)
	img := newSynthScreen(1920, 1080).img
	fill(img, Rect{0, 0, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	// The navigation bar: a filled strip of its own colour with white text.
	fill(img, Rect{0, 110, 1920, 142}, color.RGBA{171, 43, 40, 255})
	drawPageText(t, raw, img, 14, color.RGBA{255, 255, 255, 255}, "Documentation", 300, 116)
	// A white search field and button at the right end of the bar (as a
	// site's header draws them): the bar is not a solid rule across the page.
	fill(img, Rect{1300, 114, 1440, 138}, color.RGBA{255, 255, 255, 255})
	drawPageText(t, raw, img, 14, color.RGBA{90, 90, 90, 255}, "Search", 1312, 117)
	fill(img, Rect{1450, 114, 1560, 138}, color.RGBA{255, 255, 255, 255})
	drawPageText(t, raw, img, 14, color.RGBA{171, 43, 40, 255}, "Donate", 1462, 117)
	// A heading on the page's paper.
	drawPageText(t, raw, img, 14, color.RGBA{34, 34, 34, 255}, "Download FreeBSD 15.2", 830, 300)
	// Three buttons side by side, 4 px apart (a row of buttons in a wide
	// window): a filled box of gold with a dark label written on it.
	gold := color.RGBA{250, 204, 46, 255}
	label := color.RGBA{153, 0, 0, 255}
	btn := []struct {
		x    int
		text string
	}{{840, "amd64"}, {930, "aarch64"}, {1025, "other"}}
	var boxes []Rect
	for _, b := range btn {
		w := 58
		if b.text == "aarch64" {
			w = 70
		}
		fill(img, Rect{b.x, 360, b.x + w, 386}, gold)
		drawPageText(t, raw, img, 14, label, b.text, b.x+8, 365)
		boxes = append(boxes, Rect{b.x, 360, b.x + w, 386})
	}
	// A three-column paragraph at the same rows: the columns are far apart,
	// the lines of each column are close together.
	for i, colX := range []int{300, 840, 1380} {
		lines := []string{"FreeBSD is widely recognized", "for its network performance", "and stability at scale"}
		if i == 1 {
			lines = []string{"bhvve is FreeBSD's modern", "hypervisor with support for", "virtio and PCI passthrough"}
		}
		if i == 2 {
			lines = []string{"FreeBSD jails provide isolation", "for services and applications", "each jail with its own filesystem"}
		}
		for j, ln := range lines {
			drawPageText(t, raw, img, 14, color.RGBA{34, 34, 34, 255}, ln, colX, 520+j*24)
		}
	}
	return img, boxes
}

// A row of a maximised page (1920 wide) is cut into its pieces: each filled
// button of the row is its own page button with the label read against the
// button's own fill colour, and the page's text is read row by row — the
// white text of a coloured navigation bar against the bar's colour, the
// columns of a paragraph each on their own — never as one screen-wide band.
func TestWidePageRowsReadButtonsAndText(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	img, boxes := widePageScreen(t)
	s := newTestSpace(t)
	obs := s.NewObservation(img, "", image.Pt(0, 0), false, 0)
	px := &Pixels{obs: obs, prober: "pixel.page-text"}
	page := Rect{0, 100, 1920, 1080}
	evs, err := pageTextProber{}.Probe(context.Background(), obs, px, Scope{Space: s, Rect: page, ConceptID: "web.page.button"})
	if err != nil {
		t.Fatal(err)
	}
	buttons := map[string]Rect{}
	var blocks []string
	for _, e := range evs {
		switch e.ConceptID {
		case "web.page.button":
			buttons[strings.ToLower(e.DetailString("text"))] = e.Rect
		case "web.page.text-block":
			blocks = append(blocks, strings.ToLower(e.DetailString("text")))
		}
	}
	for i, want := range []string{"amd64", "aarch64", "other"} {
		r, ok := buttons[want]
		if !ok {
			t.Errorf("no page button %q (buttons: %v)", want, buttons)
			continue
		}
		if abs64(r.X0-boxes[i].X0) > 4 || abs64(r.X1-boxes[i].X1) > 4 || abs64(r.Y0-boxes[i].Y0) > 4 {
			t.Errorf("button %q rect = %v, want about %v", want, r, boxes[i])
		}
	}
	all := strings.Join(blocks, " | ")
	if !strings.Contains(all, "freebsd") || !strings.Contains(all, "download") {
		t.Errorf("the heading on the page was not read: %q", all)
	}
	if !strings.Contains(all, "documentation") {
		t.Errorf("the white text on the coloured navigation bar was not read: %q", all)
	}
	if !strings.Contains(all, "hypervisor") || !strings.Contains(all, "filesystem") {
		t.Errorf("the columns of the paragraph were not read: %q", all)
	}
}

// A single line of text across a wide window is cut at its word gaps into
// word-sized rows: no row is wider than a small multiple of its text height.
func TestWidePageLineIsCutIntoWordSizedRows(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	raw := crashPageTestFont(t)
	img := newSynthScreen(1920, 1080).img
	fill(img, Rect{0, 0, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	line := "the quick brown fox jumps over the lazy dog and runs away into the woods"
	drawPageText(t, raw, img, 14, color.RGBA{34, 34, 34, 255}, line, 100, 400)
	s := newTestSpace(t)
	obs := s.NewObservation(img, "", image.Pt(0, 0), false, 0)
	px := &Pixels{obs: obs, prober: "pixel.page-text"}
	page := Rect{0, 380, 1920, 440}
	bg := regionColor(px, page)
	bands := textBands(px, page, bg)
	if len(bands) == 0 {
		t.Fatal("no text band found")
	}
	rows := pageBandRows(px, bands[0], bg, s.words())
	if len(rows) < 2 {
		t.Fatalf("a screen-wide line became %d row(s): %v", len(rows), rows)
	}
	vocab := s.words()
	var parts []string
	for _, r := range rows {
		if r.Box {
			t.Errorf("a word of a text line became a button: %v", r)
			continue
		}
		if r.Rect.W() > 14*r.Rect.H() && r.Rect.W() > 200 {
			t.Errorf("row %v is wider than the cap for its line height", r.Rect)
		}
		parts = append(parts, strings.ToLower(strings.TrimSpace(readLine(px, r.Rect, vocab).Text)))
	}
	got := strings.Join(parts, " ")
	for _, w := range []string{"quick", "fox", "lazy", "dog", "runs", "woods"} {
		if !strings.Contains(got, w) {
			t.Errorf("the line was not read across its chunks: %q (missing %q)", got, w)
		}
	}
}

// A label of a wide page row spans a line of several words: reading it
// trims to its ink run without cutting the line at its word spaces.
func TestInkSpansReadAWholeLineOfWords(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	raw := widePageFont(t)
	img := newSynthScreen(1920, 1080).img
	fill(img, Rect{0, 0, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	drawPageText(t, raw, img, 14, color.RGBA{34, 34, 34, 255}, "Download FreeBSD 15.2", 860, 500)
	s := newTestSpace(t)
	obs := s.NewObservation(img, "", image.Pt(0, 0), false, 0)
	px := &Pixels{obs: obs, prober: "qa"}
	// The label as a text prober hands it over: the whole row band.
	label := Rect{852, 496, 1070, 522}
	spans := readInkSpans(obs, px, label, s.words())
	var words []string
	for _, sp := range spans {
		words = append(words, sp.Text)
	}
	joined := strings.ToLower(strings.Join(words, " "))
	if !strings.Contains(joined, "freebsd") {
		t.Fatalf("the wide label was read as %v, want a word FreeBSD in it", words)
	}
}

// Evidence read from a stacked window belongs to the window on top, not to
// whichever window of the stack the layer list happens to name first: a page
// button of a maximised browser over the terminals it covers is the
// browser's, and nothing covers it.
func TestStackedWindowEvidenceBelongsToTheTopWindow(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).withPanel().img
	bottom := x11Window{ID: 10, Title: "Terminal - root@x: /app", Class: "Xfce4-terminal", Instance: "xfce4-terminal", Type: "normal", Active: false, X: 0, Y: 27, Width: 1920, Height: 1053, StackRank: 1}
	top := x11Window{ID: 11, Title: "The FreeBSD Project - Chromium", Class: "Chromium-browser", Instance: "chromium", Type: "normal", Active: true, X: 0, Y: 27, Width: 1920, Height: 1053, StackRank: 2}
	obs := s.NewObservation(img, layerTestX11(bottom, top), image.Pt(0, 0), true, 0)
	btn := obs.Add(&Evidence{ConceptID: "web.page.button", ProberID: "pixel.page-text", Conf: 0.84,
		Rect: Rect{863, 546, 926, 572}, At: obs.At, Details: map[string]any{"text": "amd64"}})
	lm := obs.RefreshLayers(s)
	if lm == nil {
		t.Fatal("no layer model")
	}
	topLayer := layerByWindow(t, lm, 11)
	if lid := btn.DetailString("layerId"); lid != topLayer.ID {
		t.Fatalf("the page button was annotated with layer %q, want the top window %q (layers %v)", lid, topLayer.ID, layerSummary(lm))
	}
	inst := &Instance{ConceptID: "web.page.button", Rect: btn.Rect, Anchor: btn}
	owner := lm.OwnerOfInstance(inst)
	if owner == nil || owner.ID != topLayer.ID {
		t.Fatalf("owner of the page button = %v, want %s", owner, topLayer.ID)
	}
	if occ := lm.Occluders(btn.Rect, owner); len(occ) != 0 {
		t.Fatalf("the page button of the top window is covered by %d layer(s)", len(occ))
	}
	if _, ok := lm.ClickPointFor(btn.Rect, owner, image.Pt(894, 559), true); !ok {
		t.Fatal("no click point on the page button of the top window")
	}
}
