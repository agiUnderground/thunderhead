package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

var (
	lookBlue   = color.RGBA{40, 100, 220, 255}
	lookGreen  = color.RGBA{50, 170, 70, 255}
	lookRed    = color.RGBA{220, 50, 50, 255}
	lookYellow = color.RGBA{240, 215, 60, 255}
)

func fillCircle(img *image.RGBA, cx, cy, r int, c color.RGBA) {
	for y := cy - r; y <= cy+r; y++ {
		for x := cx - r; x <= cx+r; x++ {
			dx, dy := x-cx, y-cy
			if dx*dx+dy*dy <= r*r {
				img.SetRGBA(x, y, c)
			}
		}
	}
}

// fillX draws an X (two diagonal strokes) filling a square box.
func fillX(img *image.RGBA, box Rect, thick int, c color.RGBA) {
	w := box.W()
	for y := box.Y0; y < box.Y1; y++ {
		for x := box.X0; x < box.X1; x++ {
			dx, dy := x-box.X0, y-box.Y0
			if abs64(dx-dy) < thick || abs64(w-1-dx-dy) < thick {
				img.SetRGBA(x, y, c)
			}
		}
	}
}

// lookImage is a desktop screen (a panel along the top over a dark
// background) the colours of the described looks are drawn on.
func lookImage(w, h int) *image.RGBA {
	return newSynthScreen(w, h).withPanel().img
}

// A described look resolves to the thing it describes in any context: a
// page element when a browser page is shown, a clickable thing of the window
// when a window is named, else the desktop's — with the colour, shape, size
// and scope as params.
func TestLookResolutionDescribedLooks(t *testing.T) {
	g := SeedGraph()
	page := ResolveContext{Site: "example.com"}
	screen := ResolveContext{}
	cases := []struct {
		text            string
		rc              ResolveContext
		concept, action string
		params          map[string]string
	}{
		{"click the little blue rectangle", screen, "desktop.button", "act.click",
			map[string]string{"color": "blue", "shape": "rectangle", "size": "small", "scope": "screen"}},
		{"click the little blue rectangle", page, "web.page.button", "act.click",
			map[string]string{"color": "blue", "shape": "rectangle", "size": "small", "scope": "page"}},
		{"press the orange button", screen, "desktop.button", "act.click",
			map[string]string{"color": "orange", "kind": "button", "scope": "screen"}},
		{"click the green round button", screen, "desktop.actionable", "act.click",
			map[string]string{"color": "green", "shape": "circle", "scope": "screen"}},
		{"click the green round button", page, "web.page.element", "act.click",
			map[string]string{"color": "green", "shape": "circle", "scope": "page"}},
		{"click the small yellow icon", screen, "desktop.icon", "act.click",
			map[string]string{"color": "yellow", "kind": "icon", "size": "small", "scope": "screen"}},
		{"click the red X", screen, "desktop.actionable", "act.click",
			map[string]string{"color": "red", "shape": "x", "scope": "screen"}},
		{"open the blue square", screen, "desktop.button", "act.open",
			map[string]string{"color": "blue", "shape": "square", "scope": "screen"}},
		{"click the blue button in the terminal window", screen, "desktop.button", "act.click",
			map[string]string{"color": "blue", "kind": "button", "scope": "window", "window": "terminal"}},
	}
	for _, c := range cases {
		res := ResolveLocalCtx(g, c.text, c.rc)
		if res == nil {
			t.Errorf("%q -> nil", c.text)
			continue
		}
		if res.ConceptID != c.concept || res.ActionID != c.action {
			t.Errorf("%q -> %s/%s, want %s/%s", c.text, res.ConceptID, res.ActionID, c.concept, c.action)
		}
		for k, want := range c.params {
			if got, _ := res.Params[k].(string); got != want {
				t.Errorf("%q param %s = %q, want %q (params %v)", c.text, k, got, want, res.Params)
			}
		}
		if res.ActOn != c.concept {
			t.Errorf("%q actOn = %q, want %q", c.text, res.ActOn, c.concept)
		}
	}
	// "show me where you see the yellow circle" is a show question about the
	// described look.
	res := ResolveLocalCtx(g, "show me where you see the yellow circle", screen)
	if res == nil || res.Question == nil || res.Question.Kind != "show" {
		t.Fatalf("show question = %+v", res)
	}
	if got, _ := res.Params["color"].(string); got != "yellow" {
		t.Errorf("show color = %q, want yellow", got)
	}
	if got, _ := res.Params["shape"].(string); got != "circle" {
		t.Errorf("show shape = %q, want circle", got)
	}
	// A colour that is only a property value, a named program and a bare key
	// are not described looks.
	for _, c := range []struct{ text, concept string }{
		{"change the background to blue", "background"},
		{"click the orange calculator", "app.calculator"},
		{"press x", "desktop.button-op-multiply"},
		{"open terminal", "desktop.terminal"},
	} {
		r := ResolveLocal(g, c.text)
		if r == nil || r.ConceptID != c.concept {
			t.Errorf("%q -> %+v, want %s", c.text, r, c.concept)
		}
		if r != nil {
			if _, isLook := r.Params["look"]; isLook {
				t.Errorf("%q was taken for a described look: %v", c.text, r.Params)
			}
		}
	}
}

// The colour staircase finds a described colour family, and the size and
// shape kinds filter what it finds: two blue rectangles, one big and one
// small, and the description picks the one it described.
func TestLookPicksTheDescribedSize(t *testing.T) {
	s := newTestSpace(t)
	img := lookImage(800, 600)
	big := Rect{60, 60, 380, 200}     // 320x140
	small := Rect{420, 420, 490, 452} // 70x32
	fill(img, big, lookBlue)
	fill(img, small, lookBlue)
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	px := &Pixels{obs: obs, prober: "pixel.look"}
	area := Rect{0, 0, 800, 600}

	boxes := findLooks(context.Background(), px, area, parseVisualHints("click the little blue rectangle"))
	if len(boxes) != 1 || boxes[0].Rect.IoU(small) < 0.9 {
		t.Fatalf("little blue rectangle = %+v, want only %v", boxes, small)
	}
	boxes = findLooks(context.Background(), px, area, parseVisualHints("click the big blue rectangle"))
	if len(boxes) != 1 || boxes[0].Rect.IoU(big) < 0.9 {
		t.Fatalf("big blue rectangle = %+v, want only %v", boxes, big)
	}
	// The family: orange accepts orange, gold and yellow tones, and no other
	// colour.
	for _, c := range []color.RGBA{{0xf0, 0xa0, 0x00, 255}, {250, 204, 46, 255}, {245, 220, 60, 255}} {
		oimg := lookImage(600, 400)
		fill(oimg, Rect{200, 150, 320, 190}, c)
		oobs := s.NewObservation(oimg, "", image.Point{}, false, 0)
		opx := &Pixels{obs: oobs, prober: "pixel.look"}
		got := findLooks(context.Background(), opx, Rect{0, 0, 600, 400}, parseVisualHints("press the orange button"))
		if len(got) != 1 {
			t.Errorf("orange look for %v found %+v, want the button", c, got)
		}
	}
	// A blue look does not find an orange button.
	oimg := lookImage(600, 400)
	fill(oimg, Rect{200, 150, 320, 190}, color.RGBA{0xd0, 0x70, 0x10, 255})
	oobs := s.NewObservation(oimg, "", image.Point{}, false, 0)
	opx := &Pixels{obs: oobs, prober: "pixel.look"}
	if got := findLooks(context.Background(), opx, Rect{0, 0, 600, 400}, parseVisualHints("press the blue button")); len(got) != 0 {
		t.Errorf("blue look = %+v, want nothing on orange", got)
	}
}

// The colour family of orange accepts yellow (gold) tones, but the orange
// button fits "the orange button" better than a yellow icon or circle: the
// best-fitting thing comes first.
func TestLookOrangeButtonBeatsYellowIcon(t *testing.T) {
	s := newTestSpace(t)
	img := lookImage(1920, 1080)
	button := Rect{60, 330, 280, 386}
	fill(img, button, color.RGBA{0xf0, 0xa0, 0x00, 255})
	fill(img, Rect{700, 500, 748, 548}, lookYellow)
	fillCircle(img, 1000, 540, 40, lookYellow)
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	px := &Pixels{obs: obs, prober: "pixel.look"}
	boxes := findLooks(context.Background(), px, Rect{0, 0, 1920, 1080}, parseVisualHints("press the orange button"))
	if len(boxes) < 2 {
		t.Fatalf("boxes = %+v, want the orange button and the yellow shapes", boxes)
	}
	if boxes[0].Rect.IoU(button) < 0.9 {
		t.Fatalf("best box = %+v, want the orange button %v", boxes[0], button)
	}
}

// Shape hints filter the colour blobs: a green circle and a green square are
// told apart, and an X is told from a filled square.
func TestLookShapesCircleSquareAndX(t *testing.T) {
	s := newTestSpace(t)
	img := lookImage(900, 600)
	circleBox := Rect{100, 100, 180, 180}
	fillCircle(img, 140, 140, 40, lookGreen)
	squareBox := Rect{300, 100, 380, 180}
	fill(img, squareBox, lookGreen)
	xBox := Rect{500, 100, 580, 180}
	fillX(img, xBox, 8, lookRed)
	redSquare := Rect{500, 300, 580, 380}
	fill(img, redSquare, lookRed)
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	px := &Pixels{obs: obs, prober: "pixel.look"}
	area := Rect{0, 0, 900, 600}

	round := findLooks(context.Background(), px, area, parseVisualHints("click the green round button"))
	if len(round) != 1 || round[0].Rect.IoU(circleBox) < 0.9 {
		t.Fatalf("green round button = %+v, want only the circle %v", round, circleBox)
	}
	if round[0].Shape != "circle" {
		t.Errorf("green round button shape = %q", round[0].Shape)
	}
	sq := findLooks(context.Background(), px, area, parseVisualHints("click the green square"))
	if len(sq) != 1 || sq[0].Rect.IoU(squareBox) < 0.9 {
		t.Fatalf("green square = %+v, want only the square %v", sq, squareBox)
	}
	x := findLooks(context.Background(), px, area, parseVisualHints("click the red X"))
	if len(x) != 1 || x[0].Rect.IoU(xBox) < 0.85 {
		t.Fatalf("red X = %+v, want only the X %v", x, xBox)
	}
	if x[0].Shape != "x" {
		t.Errorf("red X shape = %q", x[0].Shape)
	}
}

// The look is scoped by its context: the page's content when a page is
// shown, the named window when the request names one, else the whole screen.
func TestLookScopePageWindowScreen(t *testing.T) {
	ctx := context.Background()
	s := newTestSpace(t)
	img := lookImage(1920, 1080)
	inPage := Rect{200, 300, 320, 380}
	page := Rect{100, 200, 1000, 1000}
	outside := Rect{1300, 300, 1420, 380}
	fill(img, inPage, lookBlue)
	fill(img, outside, lookBlue)
	hints := parseVisualHints("click the blue rectangle")
	px := &Pixels{obs: s.NewObservation(img, "", image.Point{}, false, 0), prober: "pixel.look"}

	// Page scope: the page's content is the area; the blue box outside it
	// is not looked at (even when the whole screen scope finds both).
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	obs.Add(&Evidence{ConceptID: "web.page", ProberID: "pixel.browser", Conf: 0.75, Rect: page, At: obs.At})
	s.SetLookScope("page", "")
	area := lookArea(ctx, obs, Scope{Space: s})
	if boxes := findLooks(ctx, px, area, hints); len(boxes) != 1 || boxes[0].Rect.IoU(inPage) < 0.9 {
		t.Fatalf("page-scoped look = %+v, want only the box on the page %v", boxes, inPage)
	}
	s.SetLookScope("screen", "")
	area = lookArea(ctx, obs, Scope{Space: s})
	if boxes := findLooks(ctx, px, area, hints); len(boxes) != 2 {
		t.Fatalf("screen-scoped look = %+v, want both blue boxes", boxes)
	}

	// Window scope: only the window the request named.
	wins := `{"windows":[{"id":1,"title":"Terminal","class":"Xfce4-terminal","instance":"xfce4-terminal","x":100,"y":100,"width":800,"height":600,"type":"normal","active":true}]}`
	wimg := lookImage(1920, 1080)
	inWin := Rect{200, 200, 320, 280}
	fill(wimg, inWin, lookBlue)
	fill(wimg, Rect{1300, 200, 1420, 280}, lookBlue)
	wobs := s.NewObservation(wimg, wins, image.Point{}, false, 0)
	wpx := &Pixels{obs: wobs, prober: "pixel.look"}
	s.SetLookScope("window", "terminal")
	area = lookArea(ctx, wobs, Scope{Space: s})
	if boxes := findLooks(ctx, wpx, area, hints); len(boxes) != 1 || boxes[0].Rect.IoU(inWin) < 0.9 {
		t.Fatalf("window-scoped look = %+v, want only the box in the window %v", boxes, inWin)
	}
	s.SetLookScope("", "")
}

// runLookRequest runs a described-look request on a synthetic before/after
// screen, where acting changes the screen.
func runLookRequest(t *testing.T, request string, before, after image.Image, windows string) (*fakeActuator, *fakeReporter, *Runner) {
	t.Helper()
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{before, after}}
	act.advance = src.advance
	r := NewRunner(RunnerDeps{Space: s, TaskID: "look1", Request: request, Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: func(ctx context.Context) (string, error) { return windows, nil },
		PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 10 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("%q: %v", request, err)
	}
	return act, rep, r
}

func changedCopy(img *image.RGBA) *image.RGBA {
	cp := image.NewRGBA(img.Bounds())
	copy(cp.Pix, img.Pix)
	// What a click on a thing does: the screen changes (a panel opens, a
	// page reloads its content) — a large area, as a dialog or a page is.
	fill(cp, Rect{0, 300, 1920, 1080}, color.RGBA{240, 240, 240, 255})
	return cp
}

// "click the little blue rectangle": the engine clicks the small blue
// rectangle, not the big one beside it, and waits for the screen to change.
func TestRunnerClicksTheLittleBlueRectangle(t *testing.T) {
	before := lookImage(1920, 1080)
	big := Rect{80, 80, 480, 300}
	small := Rect{1000, 700, 1070, 732}
	fill(before, big, lookBlue)
	fill(before, small, lookBlue)
	act, rep, r := runLookRequest(t, "click the little blue rectangle", before, changedCopy(before), "")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s), want completed", rep.status, rep.message)
	}
	if len(act.clicks) != 1 {
		t.Fatalf("clicks = %v, want one click", act.clicks)
	}
	cx, cy := act.clicks[0][0], act.clicks[0][1]
	if !small.ContainsPoint(cx, cy) {
		t.Fatalf("clicked (%d,%d), want the little blue rectangle %v", cx, cy, small)
	}
	if ep := r.Episode(); ep.Target == nil || ep.Target.Params["look"] != true {
		t.Fatalf("target = %+v, want the described look", ep.Target)
	}
}

// "click the green round button": the circle is clicked, not the square.
func TestRunnerClicksTheGreenRoundButton(t *testing.T) {
	before := lookImage(1920, 1080)
	circle := Rect{500, 300, 580, 380}
	fillCircle(before, 540, 340, 40, lookGreen)
	square := Rect{900, 300, 980, 380}
	fill(before, square, lookGreen)
	act, rep, _ := runLookRequest(t, "click the green round button", before, changedCopy(before), "")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s), want completed", rep.status, rep.message)
	}
	if len(act.clicks) != 1 {
		t.Fatalf("clicks = %v, want one click", act.clicks)
	}
	if cx, cy := act.clicks[0][0], act.clicks[0][1]; cx < circle.X0-4 || cx > circle.X1+4 || cy < circle.Y0-4 || cy > circle.Y1+4 {
		t.Fatalf("clicked (%d,%d), want the green circle %v (not the square %v)", cx, cy, circle, square)
	}
}

// "click the red X": the X is clicked, not the filled red square.
func TestRunnerClicksTheRedX(t *testing.T) {
	before := lookImage(1920, 1080)
	xBox := Rect{800, 400, 880, 480}
	fillX(before, xBox, 8, lookRed)
	fill(before, Rect{200, 400, 280, 480}, lookRed)
	act, rep, _ := runLookRequest(t, "click the red X", before, changedCopy(before), "")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s), want completed", rep.status, rep.message)
	}
	if len(act.clicks) != 1 {
		t.Fatalf("clicks = %v, want one click", act.clicks)
	}
	if cx, cy := act.clicks[0][0], act.clicks[0][1]; cx < xBox.X0 || cx > xBox.X1 || cy < xBox.Y0 || cy > xBox.Y1 {
		t.Fatalf("clicked (%d,%d), want the red X %v", cx, cy, xBox)
	}
}

// "show me where you see the yellow circle": the described look is found and
// its box reported (the highlight box marks it on the screen).
func TestShowDescribedLookFindsTheYellowCircle(t *testing.T) {
	s := newTestSpace(t)
	img := lookImage(1920, 1080)
	circle := Rect{1200, 500, 1280, 580}
	fillCircle(img, 1240, 540, 40, lookYellow)
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	s.SetVisualHints(parseVisualHints("show me where you see the yellow circle"))
	r := &Runner{deps: RunnerDeps{Space: s, TaskID: "show1"}, s: s}
	rect, what := r.lookOnScreen(context.Background(), obs, s.VisualHints())
	if rect.IoU(circle) < 0.9 {
		t.Fatalf("lookOnScreen = %v (%s), want the yellow circle %v", rect, what, circle)
	}
	if !strings.Contains(what, "circle") || !strings.Contains(what, "yellow") {
		t.Errorf("described = %q, want the yellow circle", what)
	}
	s.SetVisualHints(nil)
}
