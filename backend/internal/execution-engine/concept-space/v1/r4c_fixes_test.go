package conceptspace

import (
	"context"
	"encoding/json"
	"image"
	"image/color"
	"strings"
	"testing"
	"time"

	"golang.org/x/image/font"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"
	executionengine "thunderhead/internal/execution-engine"
)

// drawTextAt writes text with DejaVu at a size and baseline; the font is
// skipped when it is not installed.
func drawTextAt(t *testing.T, img *image.RGBA, text string, size float64, x, baseline int, src color.Color) {
	t.Helper()
	raw := fontFile(t, "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")
	f, err := opentype.Parse(raw)
	if err != nil {
		t.Fatal(err)
	}
	face, err := opentype.NewFace(f, &opentype.FaceOptions{Size: size, DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		t.Fatal(err)
	}
	defer face.Close()
	d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(src)}
	w := d.MeasureString(text).Ceil()
	if x < 0 {
		x = -x - w
	}
	d.Dot = fixed.P(x, baseline)
	d.DrawString(text)
}

// ---- 1. the calculator's display vs its menu bar row ------------------------

// The galculator window: the menu bar row ("File Edit View Calculator Help")
// sits right under the header and the display box with the number is below
// it. A display box that reaches up over the menu row (or a parts prober that
// placed the box on the menu row) must read the number, never the menu names:
// a menu-row reading never overrides the number the display shows.
func TestCalcDisplayIgnoresMenuRowOverNumber(t *testing.T) {
	win := Rect{700, 300, 1100, 700}
	img := newSynthScreen(1920, 1080).withPanel().withWindow(win).img
	fill := func(r Rect, c color.RGBA) {
		for y := max(0, r.Y0); y < min(img.Bounds().Dy(), r.Y1); y++ {
			for x := max(0, r.X0); x < min(img.Bounds().Dx(), r.X1); x++ {
				img.SetRGBA(x, y, c)
			}
		}
	}
	// The window's light body, the menu row text, the white display box and
	// the number 96 in it.
	fill(Rect{win.X0 + 2, win.Y0 + 30, win.X1 - 2, win.Y1 - 2}, color.RGBA{0xf6, 0xf5, 0xf4, 255})
	menuRow := Rect{win.X0 + 8, win.Y0 + 34, win.X1 - 8, win.Y0 + 56}
	drawTextAt(t, img, "File Edit View Calculator Help", 12, win.X0+13, win.Y0+50, color.RGBA{20, 20, 20, 255})
	disp := Rect{win.X0 + 10, win.Y0 + 60, win.X1 - 10, win.Y0 + 110}
	fill(disp, color.RGBA{255, 255, 255, 255})
	drawTextAt(t, img, "96", 30, disp.X1-70, disp.Y0+38, color.Black)
	// Keys below so the parts prober sees the number pad.
	for row := 0; row < 4; row++ {
		for col := 0; col < 4; col++ {
			x0 := win.X0 + 12 + col*95
			y0 := win.Y0 + 140 + row*70
			fill(Rect{x0, y0, x0 + 84, y0 + 60}, color.RGBA{0xe9, 0xe9, 0xe9, 255})
		}
	}
	s := newTestSpace(t)
	wins := `{"windows":[{"id":42,"title":"galculator","class":"Galculator","instance":"galculator","type":"normal","state":[],"x":` +
		itoa(win.X0) + `,"y":` + itoa(win.Y0) + `,"width":` + itoa(win.W()) + `,"height":` + itoa(win.H()) + `}]}`
	obs := s.NewObservation(img, wins, image.Point{}, false, 0)
	obs.ReadText = true
	// The parts prober placed the display box on the menu row (the menu was
	// not read as a label); the letter reader's own display area read 96.
	box := Rect{menuRow.X0, menuRow.Y0, menuRow.X1, menuRow.Y1 + 60}
	_ = obs.Add(&Evidence{ConceptID: "calc.display", ProberID: "test", Conf: 0.7, Rect: menuRow,
		Details: map[string]any{"static": true, "shape": "rectangle"}})
	_ = obs.Add(&Evidence{ConceptID: "desktop.display-area", ProberID: "pixel.letters", Conf: 0.9, Rect: disp,
		Details: map[string]any{"text": "96", "static": true}})

	// A box spanning the menu row and the display reads the number, not the
	// menu names.
	if got := ReadDigitsIn(obs, box); got != "96" {
		t.Fatalf("ReadDigitsIn over menu row + display = %q, want 96", got)
	}
	// A box over the menu row alone never gives the menu names as a reading.
	if got := ReadDigitsIn(obs, menuRow); got != "" && !isNumericReading(got) && strings.Contains(strings.ToLower(got), "file") {
		t.Fatalf("ReadDigitsIn on the menu row = %q, want no menu-row reading", got)
	}
	r := NewRunner(RunnerDeps{Space: s})
	got := r.calcDisplay(obs)
	if got.Y0 < disp.Y0-6 {
		t.Fatalf("calcDisplay = %v, still the menu row (display box is %v)", got, disp)
	}
	display, val, ok := r.readResult(obs, 96)
	if !ok || display != "96" || val != 96 {
		t.Fatalf("readResult = %q, %v, %v; want 96", display, val, ok)
	}
}

// A display box that is on the menu bar and whose band only reads the menu
// words ("File Edit View Calculator Help") still yields the number the letters
// read on the display area: the menu-row reading never overrides it.
func TestMenuRowReadingNeverOverridesNumericDisplayArea(t *testing.T) {
	if !menuRowReading("FileEditVewCalculatorHelp") && !menuRowReading("FileEditVew") {
		t.Fatalf("menuRowReading did not recognize a menu-row reading")
	}
	if menuRowReading("96") || menuRowReading("-3.5") {
		t.Fatalf("menuRowReading took a number for the menu row")
	}
	s := newTestSpace(t)
	obs := s.NewObservation(newSynthScreen(1920, 1080).withPanel().img, "", image.Point{}, false, 0)
	_ = obs.Add(&Evidence{ConceptID: "calc.display", ProberID: "test", Conf: 0.8, Rect: Rect{700, 340, 1100, 360}})
	_ = obs.Add(&Evidence{ConceptID: "desktop.display-area", ProberID: "pixel.letters", Conf: 0.85, Rect: Rect{710, 360, 1090, 410},
		Details: map[string]any{"text": "96", "static": true}})
	r := NewRunner(RunnerDeps{Space: s})
	display, val, ok := r.readResult(obs, 96)
	if !ok || display != "96" || val != 96 {
		t.Fatalf("readResult = %q, %v, %v; want the display area's 96", display, val, ok)
	}
}

// ---- 2. calculators side by side are tiled, never maximized ----------------

// "move calculators side by side" with two already-open, maximized calculators:
// both are unmaximized and tiled to un-maximized halves (the human-observer
// stage never maximizes a calculator).
func TestMoveCalculatorsSideBySideUnmaximizes(t *testing.T) {
	d := &fakeDesktop{wins: []*closeWin{
		{id: 1, title: "galculator", class: "Galculator", instance: "galculator", rect: Rect{0, 27, 1920, 1080}},
		{id: 2, title: "galculator", class: "Galculator", instance: "galculator", rect: Rect{0, 27, 1920, 1080}},
	}}
	act := &geomActuator{calcActuator: *calcLaunchActuator(d)}
	act.d = d
	s := newTestSpace(t)
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "tile-moved", Request: "move calculators side by side", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond,
		MaxTime: 30 * time.Second,
	})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("move calculators side by side: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q), want completed", rep.status, rep.detail)
	}
	if !strings.Contains(rep.detail, "left half") || !strings.Contains(rep.detail, "right half") {
		t.Fatalf("detail = %q, want both halves reported", rep.detail)
	}
	var left, right *closeWin
	for _, w := range d.wins {
		if w.rect.X0 == 0 && w.rect.W() == 960 {
			left = w
		}
		if w.rect.X0 == 960 && w.rect.W() == 960 {
			right = w
		}
	}
	if left == nil || right == nil {
		t.Fatalf("windows not tiled left/right: %+v", d.wins)
	}
	for _, ev := range r.Episode().Timeline {
		if strings.Contains(strings.ToLower(ev.Note), "human-observer") && strings.Contains(strings.ToLower(ev.Note), "maximiz") {
			t.Fatalf("a calculator was maximized: %+v", ev)
		}
	}
}

// ---- 3. placement where entropy is low ---------------------------------------

// "move the left calculator window to the right side, where entropy is low":
// the condition is part of the same request, and the window goes to the free,
// quiet part of the right side — not on top of the calculator already there.
func TestPlacementWhereEntropyLowPicksFreeRightSide(t *testing.T) {
	text := "move the left calculator window to the right side, where entropy is low"
	clauses := Clauses(text)
	if len(clauses) != 1 {
		t.Fatalf("Clauses(%q) = %q, want one clause with its placement condition", text, clauses)
	}
	g := SeedGraph()
	res := ResolveLocal(g, text)
	if res == nil {
		t.Fatalf("%q did not resolve", text)
	}
	if res.Params["free"] != true {
		t.Fatalf("resolve params = %v, want free=true for the entropy-low condition", res.Params)
	}
	if res.Params["where"] != "left" {
		t.Fatalf("resolve params = %v, want where=left (the left calculator window is the one picked; the right side is the destination)", res.Params)
	}
	if res.ActionID != "act.move" || (res.ActOn != "desktop.calculator" && res.ConceptID != "desktop.calculator") {
		t.Fatalf("resolved to %s on %s/%s, want the calculator moved (the condition's words must not name the object)", res.ActionID, res.ConceptID, res.ActOn)
	}
	// Two calculators on the desktop: the right one fills the top of the right
	// half, the rest of the right half (and the desktop) is empty.
	right := Rect{960, 27, 1920, 500}
	left := Rect{10, 85, 950, 1035}
	img := newSynthScreen(1920, 1080).withPanel().withWindow(right).withWindow(left).img
	s := newTestSpace(t)
	wins := `{"windows":[` +
		`{"id":1,"title":"galculator","class":"Galculator","instance":"galculator","type":"normal","state":[],"x":960,"y":27,"width":960,"height":473},` +
		`{"id":2,"title":"galculator","class":"Galculator","instance":"galculator","type":"normal","state":[],"x":10,"y":85,"width":940,"height":950}]}`
	obs := s.NewObservation(img, wins, image.Point{}, false, 0)
	work := desktopWorkArea(obs)
	plan := Plan{Goal: "act.move", Primitive: "act.drag"}
	cur := Rect{10, 85, 260, 385} // the left calculator, moved right
	got, err := placeTargetFree(res, plan, cur, work, obs, 2)
	if err != nil {
		t.Fatalf("placeTargetFree: %v", err)
	}
	if got.X0 < work.X0+work.W()/2 {
		t.Fatalf("placed at %v, not in the right side of the work area %v", got, work)
	}
	if got.Overlaps(right) {
		t.Fatalf("placed %v on top of the right calculator %v (entropy-low placement must pick the free part)", got, right)
	}
	// The same placement without the condition still puts it at the right
	// edge (the plain destination), which is where the other window is.
	if got.Overlaps(left) && got.X0 < 960 {
		t.Fatalf("placed %v over the left calculator", got)
	}
}

// ---- 4. a failed close investigates an obstruction and retries ---------------

// menuDesktop is a desktop with a context menu open over a calculator: while
// the menu is open a click only dismisses it (the menu grabs the pointer), so
// the close button never sees the click. Once the menu is dismissed the close
// works. The engine must notice the obstruction, dismiss it and try again.
type menuDesktop struct {
	d    *fakeDesktop
	menu Rect
	open bool
}

func (m *menuDesktop) screen() image.Image {
	sc := newSynthScreen(1920, 1080).withPanel()
	for _, w := range m.d.wins {
		if !w.minimized {
			sc.withWindow(w.rect)
		}
	}
	if m.open {
		for y := m.menu.Y0; y < m.menu.Y1; y++ {
			for x := m.menu.X0; x < m.menu.X1; x++ {
				sc.img.SetRGBA(x, y, color.RGBA{250, 250, 250, 255})
			}
		}
	}
	return sc.img
}

func (m *menuDesktop) windowsJSON() string {
	raw := m.d.windowsJSON()
	if !m.open {
		return raw
	}
	var doc map[string]any
	_ = json.Unmarshal([]byte(raw), &doc)
	wins, _ := doc["windows"].([]any)
	wins = append(wins, map[string]any{
		"id": 99, "title": "Show menu bar", "class": "", "instance": "", "visible": true,
		"state": []string{}, "windowType": "POPUP", "overrideRedirect": true,
		"position": map[string]int{"x": m.menu.X0, "y": m.menu.Y0},
		"size":     map[string]int{"width": m.menu.W(), "height": m.menu.H()},
	})
	doc["windows"] = wins
	b, _ := json.Marshal(doc)
	return string(b)
}

type menuActuator struct {
	fakeActuator
	m *menuDesktop
}

func (a *menuActuator) Click(ctx context.Context, x, y int) error {
	_ = a.fakeActuator.Click(ctx, x, y)
	if a.m.open {
		// The open menu grabs the pointer: the click dismisses the menu and
		// never reaches the window's controls.
		a.m.open = false
		return nil
	}
	a.m.d.onClick(x, y)
	return nil
}

func (a *menuActuator) RunSync(ctx context.Context, command string) error {
	_ = a.fakeActuator.RunSync(ctx, command)
	a.m.d.onCommand(command)
	return nil
}

func (a *menuActuator) Run(ctx context.Context, command string) error {
	_ = a.fakeActuator.Run(ctx, command)
	a.m.d.onCommand(command)
	return nil
}

func TestCloseWindowDismissesOpenContextMenuAndRetries(t *testing.T) {
	calc := Rect{700, 300, 1100, 700}
	d := &fakeDesktop{wins: []*closeWin{
		{id: 1, title: "galculator", class: "Galculator", instance: "galculator", rect: calc},
	}}
	m := &menuDesktop{d: d, menu: Rect{850, 480, 1050, 520}, open: true}
	act := &menuActuator{m: m}
	s := newTestSpace(t)
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "close-menu", Request: "close the calculator", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return m.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return m.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond,
		MaxTime: 60 * time.Second,
	})
	_ = r.Run(context.Background())
	if m.open {
		t.Fatalf("the context menu was never dismissed (clicks %d)", len(act.clicks))
	}
	if d.has(1) {
		t.Fatalf("the calculator was not closed after the menu was dismissed (detail %q)", rep.detail)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q), want completed", rep.status, rep.detail)
	}
	sawJudge := false
	for _, ev := range r.Episode().Timeline {
		if strings.Contains(ev.Note, "investigating the screen") {
			sawJudge = true
		}
	}
	if !sawJudge {
		t.Fatalf("the engine did not say it investigated the obstruction: %+v", r.Episode().Timeline)
	}
}

// screenObstructions / dismissObstruction on a frame with an open menu: the
// obstruction is found, dismissed with a click outside it, and the frame is
// clean after.
func TestDismissObstructionClicksOutsideTheMenu(t *testing.T) {
	calc := Rect{700, 300, 1100, 700}
	d := &fakeDesktop{wins: []*closeWin{
		{id: 1, title: "galculator", class: "Galculator", instance: "galculator", rect: calc},
	}}
	m := &menuDesktop{d: d, menu: Rect{850, 480, 1050, 520}, open: true}
	act := &menuActuator{m: m}
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "obs", Request: "close the calculator", Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return m.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return m.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond,
	})
	ctx := context.Background()
	obs := r.observe(ctx, true)
	obsList := r.screenObstructions(obs, calc, 1)
	if len(obsList) == 0 {
		t.Fatal("the open context menu was not found as an obstruction")
	}
	cleared, note := r.dismissObstruction(ctx, obsList[0], calc)
	if !cleared || !strings.Contains(note, "dismissed") {
		t.Fatalf("dismissObstruction = %v, %q; want it dismissed", cleared, note)
	}
	if m.open {
		t.Fatal("the menu is still open after dismissObstruction")
	}
	if !d.has(1) {
		t.Fatal("dismissing the menu closed the window")
	}
}
