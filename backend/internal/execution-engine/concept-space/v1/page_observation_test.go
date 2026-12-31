package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"testing"
	"time"
)

// maxBrowserPageScreen paints a maximised Chromium-style browser window
// showing the wide FreeBSD-like page (a coloured nav bar, a heading, a row of
// gold buttons and a three-column paragraph), with the browser's own tab
// strip and toolbar above the page.
func maxBrowserPageScreen(t *testing.T) (*image.RGBA, []Rect) {
	t.Helper()
	img, boxes := widePageScreen(t)
	raw := widePageFont(t)
	// The browser's chrome over the top of the page: tab strip and toolbar.
	fill(img, Rect{0, 27, 1920, 61}, color.RGBA{211, 227, 253, 255})
	fill(img, Rect{0, 61, 1920, 105}, color.RGBA{240, 240, 240, 255})
	fill(img, Rect{100, 70, 1400, 98}, color.RGBA{255, 255, 255, 255})
	drawPageText(t, raw, img, 12, color.RGBA{40, 40, 40, 255}, "New Tab", 72, 42)
	drawPageText(t, raw, img, 12, color.RGBA{40, 40, 40, 255}, "freebsd.org", 150, 78)
	return img, boxes
}

// A browser page's text is read by the page text prober, not a second time by
// the letter reader: reading every line of a text-heavy page as a desktop
// label took tens of seconds on a maximised page. The page's own evidence —
// its buttons, its links and its text rows — is still read, once.
func TestPageTextIsReadOnceAndNotByTheLetterReader(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	img, boxes := maxBrowserPageScreen(t)
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, TaskID: "page", Request: "show me where you see FreeBSD text",
		Reporter: &fakeReporter{}, Actuator: &fakeActuator{}, NoSentinel: true,
		Capture: func(ctx context.Context) (image.Image, error) { return img, nil },
		Windows: func(ctx context.Context) (string, error) {
			return browserX11JSON(7, "The FreeBSD Project - Chromium", "Chromium-browser", true, Rect{0, 27, 1920, 1080}), nil
		}})
	started := time.Now()
	obs := r.observe(context.Background(), true)
	if obs == nil {
		t.Fatal("no observation")
	}
	elapsed := time.Since(started)
	t.Logf("full observation of the maximised page: %v", elapsed)
	// Generous (the box is shared by other agents' containers): a return to
	// reading every paragraph line with the letter reader took tens of
	// seconds on a maximised page.
	if elapsed > 60*time.Second {
		t.Errorf("a full observation of the page took %v", elapsed)
	}

	// The page is known (the browser chrome prober found it), and its text
	// was read by the page text prober.
	pages := obs.Evidence("web.page")
	if len(pages) == 0 {
		t.Fatal("no web.page evidence: the page was not found")
	}
	page := pages[0].Rect
	var buttons, links, blocks []string
	for _, e := range obs.Evidence("web.page.button") {
		buttons = append(buttons, strings.ToLower(e.DetailString("text")))
	}
	for _, e := range obs.Evidence("web.page.link") {
		links = append(links, strings.ToLower(e.DetailString("text")))
	}
	for _, e := range obs.Evidence("web.page.text-block") {
		blocks = append(blocks, strings.ToLower(e.DetailString("text")))
	}
	joined := strings.Join(buttons, " ")
	for _, want := range []string{"amd64", "aarch64", "other"} {
		if !strings.Contains(joined, want) {
			t.Errorf("page button %q not read (buttons: %v)", want, buttons)
		}
	}
	if !strings.Contains(strings.Join(links, " "), "documentation") {
		t.Errorf("the nav bar link was not read (links: %v)", links)
	}
	if !strings.Contains(strings.Join(blocks, " "), "freebsd") {
		t.Errorf("the page's text was not read (blocks: %v)", blocks)
	}
	// The button boxes are the buttons the page draws.
	hit := 0
	for _, e := range obs.Evidence("web.page.button") {
		for _, b := range boxes {
			if b.Pad(2).ContainsRect(e.Rect.Intersection(b)) && e.Rect.Intersection(b).Area()*100 >= b.Area()*80 {
				hit++
			}
		}
	}
	if hit != len(boxes) {
		t.Errorf("%d of %d gold buttons were found on the page", hit, len(boxes))
	}

	// The page's labels were left to the page text prober: the letter
	// reader did not run on a single label inside the page, and none of them
	// was given a reading by it.
	labelID := map[string]bool{}
	for _, e := range obs.Evidence("desktop.label") {
		labelID[e.ID] = true
		if rectInAreas(e.Rect, []Rect{page}) {
			if txt := e.DetailString("text"); txt != "" {
				t.Errorf("a page label was read by the letter reader: %v %q", e.Rect, txt)
			}
		}
	}
	pageLabelRuns := 0
	for _, run := range obs.Runs() {
		if run.ProberID != "pixel.letters" || !labelID[run.Scope] {
			continue
		}
		for _, e := range obs.Evidence("desktop.label") {
			if e.ID == run.Scope && rectInAreas(e.Rect, []Rect{page}) {
				pageLabelRuns++
			}
		}
	}
	if pageLabelRuns != 0 {
		t.Errorf("the letter reader ran on %d page label(s); the page text prober reads them", pageLabelRuns)
	}
	// The browser's own chrome (its tab label) is still read as a label.
	tabRead := false
	for _, e := range obs.Evidence("desktop.label") {
		if !rectInAreas(e.Rect, []Rect{page}) && strings.TrimSpace(e.DetailString("text")) != "" {
			tabRead = true
		}
	}
	if !tabRead {
		t.Error("the browser's tab label was not read by the letter reader")
	}
}

// A box in the body of a browser page — a site's picture (the FreeBSD daemon
// logo was taken for one) or a paragraph — is not a window: neither the
// titlebar prober nor the header prober places a window there. The browser
// window the window manager lists stays a window, and a real dialog over the
// page is still a window of its own.
func TestNoWindowIsPlacedInsideTheBrowserPage(t *testing.T) {
	img, _ := maxBrowserPageScreen(t)
	s := newTestSpace(t)
	wj := browserX11JSON(7, "The FreeBSD Project - Chromium", "Chromium-browser", true, Rect{0, 27, 1920, 1080})
	obs := s.NewObservation(img, wj, image.Point{}, false, 0)
	obs.HostX11 = true
	// The picture on the page, proposed as a covered patch by another prober.
	picture := Rect{696, 236, 826, 407}
	obs.Add(&Evidence{ConceptID: CWindow, ProberID: "pixel.cover", Conf: 0.7, Rect: picture})
	px := &Pixels{obs: obs, prober: "pixel.titlebar"}
	if _, err := (titlebarProber{}).Probe(context.Background(), obs, px, Scope{Space: s, ConceptID: CWindow}); err != nil {
		t.Fatal(err)
	}
	for _, e := range obs.AllEvidence() {
		if e.ProberID == "pixel.cover" && e.ConceptID == CWindow {
			t.Errorf("the page picture stayed a window candidate: %v", e.Rect)
		}
		if e.ProberID == "pixel.titlebar" && e.ConceptID == CWindow {
			t.Errorf("the titlebar prober placed a window at %v inside the browser page", e.Rect)
		}
		if e.ProberID == "pixel.titlebar" && e.ConceptID == "desktop.window-header" {
			t.Errorf("the titlebar prober placed a window header at %v inside the browser page", e.Rect)
		}
	}
	// The header prober does not make a header of the picture either.
	obs2 := s.NewObservation(img, wj, image.Point{}, false, 0)
	obs2.HostX11 = true
	px2 := &Pixels{obs: obs2, prober: "pixel.header"}
	hevs, err := (headerProber{}).Probe(context.Background(), obs2, px2, Scope{Space: s, Rect: picture, ConceptID: "desktop.window-header"})
	if err != nil {
		t.Fatal(err)
	}
	if len(hevs) != 0 {
		t.Errorf("the header prober found a window header in the page: %v", rectsOf(hevs))
	}
}

// A dialog the window manager lists, shown over the page, is still a window:
// the page check rejects only boxes that are not windows of their own.
func TestAWindowOverThePageIsStillAWindow(t *testing.T) {
	img, _ := maxBrowserPageScreen(t)
	s := newTestSpace(t)
	// The browser window and a dialog over its page.
	wj := `{"windows":[` +
		`{"id":7,"title":"The FreeBSD Project - Chromium","class":"Chromium-browser","instance":"Chromium-browser","type":"normal","x":0,"y":27,"width":1920,"height":1080,"active":false,"state":[]},` +
		`{"id":9,"title":"Confirm","class":"Xfce4-terminal","instance":"xfce4-terminal","type":"dialog","x":700,"y":300,"width":400,"height":200,"active":true,"state":[]}]}`
	obs := s.NewObservation(img, wj, image.Point{}, false, 0)
	obs.HostX11 = true
	dialog := Rect{700, 300, 1100, 500}
	if !listedWindow(obs, dialog) {
		t.Fatal("a dialog the window manager lists was taken for page content")
	}
	if pageBodyBox(obs, s.graph, dialog) {
		t.Error("the dialog window was rejected as lying in the browser page")
	}
}

// "Show me where you see <word>" still works on a browser page without the
// letter reader reading the page on every look: the page text prober's rows
// supply the words (a navigation item, a paragraph line).
func TestShowMeFindsTextOnThePageWithoutTheLetterReader(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	img, _ := maxBrowserPageScreen(t)
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, TaskID: "show", Request: "show me where you see FreeBSD text on the screen",
		Reporter: &fakeReporter{}, Actuator: &fakeActuator{}, NoSentinel: true,
		Capture: func(ctx context.Context) (image.Image, error) { return img, nil },
		Windows: func(ctx context.Context) (string, error) {
			return browserX11JSON(7, "The FreeBSD Project - Chromium", "Chromium-browser", true, Rect{0, 27, 1920, 1080}), nil
		}})
	obs := r.observe(context.Background(), true)
	if obs == nil {
		t.Fatal("no observation")
	}
	// A word of the navigation bar (read on the bar's own colour).
	box, read := r.findTextOnScreen(context.Background(), obs, "documentation")
	if box.Empty() {
		t.Fatal("show me did not find the nav-bar word on the page")
	}
	if box.Y1 > 200 || box.X0 < 250 || box.X1 > 700 {
		t.Errorf("show me boxed %v (%q), want the Documentation link in the nav bar", box, read)
	}
	// A word of the paragraph on the page's paper.
	box2, read2 := r.findTextOnScreen(context.Background(), obs, "hypervisor")
	if box2.Empty() {
		t.Fatal("show me did not find the paragraph word on the page")
	}
	if box2.Y0 < 480 || box2.Y1 > 640 {
		t.Errorf("show me boxed %v (%q), want the hypervisor paragraph line", box2, read2)
	}
}
