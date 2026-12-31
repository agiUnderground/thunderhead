package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"

	"golang.org/x/image/font"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"
)

// ---- Calculations: a bare number, a percentage, a signed number -----------------

func TestCalcExprBareNumberPercentAndNegative(t *testing.T) {
	yes := map[string]float64{
		"calculate 100":                      100,
		"compute 42":                         42,
		"what is 7":                          7,
		"calc 3.5":                           3.5,
		"calculate 15 percent of 200":        30,
		"what is 15% of 200":                 30,
		"how much is 10 percent of 50":       5,
		"calculate 25 percent":               0.25,
		"200 plus 15 percent":                230,
		"200 - 15%":                          170,
		"calculate -5 + 3":                   -2,
		"what is -5 + 3":                     -2,
		"calculate 3 * -2":                   -6,
		"compute 5 - -3":                     8,
		"calculate 2 + 2":                    4,
		"press 12 plus 34 on the calculator": 46,
		"how much is 12 / 3":                 4,
	}
	for in, want := range yes {
		expr, ok := calcExpr(in)
		if !ok {
			t.Errorf("calcExpr(%q) = false; want a calculation", in)
			continue
		}
		if got, ok := calcValue(expr); !ok || !almostEqual(got, want) {
			t.Errorf("calcExpr(%q) = %q → %v, %v; want %v", in, expr, got, ok, want)
		}
	}
	for _, in := range []string{
		"press 77832 on the calculator", "type 100 on the calc", "enter 42 on the calculator",
		"open 3 calculators", "how much does the calculator cost", "calculate 5 +",
		"press escape", "open the calculator", "calculate the area of 5 x 5",
	} {
		if got, ok := calcExpr(in); ok {
			t.Errorf("calcExpr(%q) = %q, true; want false", in, got)
		}
	}
	// A number pressed after a key lead is still pressed, not calculated.
	if got, ok := calcPressSequence("type 100 on the calc"); !ok || got != "100" {
		t.Errorf("calcPressSequence(%q) = %q, %v; want 100", "type 100 on the calc", got, ok)
	}
}

func TestCalcValueUnaryMinus(t *testing.T) {
	cases := map[string]float64{"-5+3": -2, "3*-2": -6, "5--3": 8, "-2.5*4": -10, "+7-2": 5, "-0.5": -0.5}
	for expr, want := range cases {
		if got, ok := calcValue(expr); !ok || !almostEqual(got, want) {
			t.Errorf("calcValue(%q) = %v, %v; want %v", expr, got, ok, want)
		}
	}
	for _, expr := range []string{"-", "5+", "3--", "*2"} {
		if got, ok := calcValue(expr); ok {
			t.Errorf("calcValue(%q) = %v, true; want false", expr, got)
		}
	}
}

// "divide by 4" after a calculation continues from its result; with no
// result remembered it is not a calculation at all.
func TestCalcFollowupBareOperation(t *testing.T) {
	mem := NewConceptMemory()
	mem.SetFact("last.calc", "calc.series", "100", 0.95, "action", 30*time.Minute)
	cases := map[string]string{
		"divide by 4":      "compute 100 / 4",
		"multiply by 3":    "compute 100 * 3",
		"add 6":            "compute 100 + 6",
		"subtract 1":       "compute 100 - 1",
		"minus 5":          "compute 100 - 5",
		"times 3":          "compute 100 * 3",
		"then divide by 2": "compute 100 / 2",
		"Divide by 4.":     "compute 100 / 4",
	}
	for in, want := range cases {
		if got, ok := calcFollowup(mem, in); !ok || got != want {
			t.Errorf("calcFollowup(%q) = %q, %v; want %q", in, got, ok, want)
		}
	}
	for _, in := range []string{"divide by 4 then open the calculator", "clear the calculator", "add 6 to the file", "open divide by 4", "add"} {
		if got, ok := calcFollowup(mem, in); ok {
			t.Errorf("calcFollowup(%q) = %q, true; want false", in, got)
		}
	}
	if _, ok := calcFollowup(nil, "divide by 4"); ok {
		t.Error("a bare operation continued with no memory of a result")
	}
	empty := NewConceptMemory()
	if _, ok := calcFollowup(empty, "divide by 4"); ok {
		t.Error("a bare operation continued with no result remembered")
	}
	// The old forms still work.
	mem.SetFact("last.calc", "calc.series", "12", 0.95, "action", 30*time.Minute)
	if got, ok := calcFollowup(mem, "then add 6 to the result"); !ok || got != "compute 12 + 6" {
		t.Errorf("calcFollowup(then add 6 to the result) = %q, %v", got, ok)
	}
}

// ---- The calculator's keys ---------------------------------------------------------

// "click the 4 button on the calculator" is about the 4 key, the calculator
// being where it is — not about the calculator (whose window centre is the
// MR key, and beside it the menu bar).
func TestKeyButtonOnProgramResolvesToTheKey(t *testing.T) {
	g := SeedGraph()
	cases := map[string]string{
		"click the 4 button on the calculator":    "desktop.button-digit-4",
		"press the sqrt button on the calculator": "desktop.button-op-sqrt",
		"press the 7 button on the calculator":    "desktop.button-digit-7",
		"press 5 on the calculator":               "desktop.button-digit-5",
	}
	for text, want := range cases {
		res := ResolveLocal(g, text)
		if res == nil {
			t.Fatalf("%q did not resolve", text)
		}
		if res.ActOn != want && res.ConceptID != want && !(strings.HasSuffix(want, "-") && strings.HasPrefix(res.ActOn, want)) {
			t.Errorf("%q resolved to %s (actOn %s); want the key %s", text, res.ConceptID, res.ActOn, want)
		}
	}
	// The program itself is still the program when no key is named.
	for text, want := range map[string]string{"open the calculator": "app.calculator", "close the calculator": "app.calculator", "maximize the calculator window": "desktop.calculator"} {
		if res := ResolveLocal(g, text); res == nil || res.ConceptID != want {
			t.Errorf("%q resolved to %+v; want %s", text, res, want)
		}
	}
}

// "take the square root", "press percent", "press plus minus on the
// calculator" name the calculator's keys that work on the number shown.
func TestUnaryKeyRequestsNameTheirKey(t *testing.T) {
	g := SeedGraph()
	cases := map[string]struct{ key, operand string }{
		"take the square root":               {"desktop.button-op-sqrt", ""},
		"square root of 16":                  {"desktop.button-op-sqrt", "16"},
		"what is the square root of 144":     {"desktop.button-op-sqrt", "144"},
		"calculate the square root of 2":     {"desktop.button-op-sqrt", "2"},
		"press percent":                      {"desktop.button-op-percent", ""},
		"press plus minus on the calculator": {"desktop.button-op-negate", ""},
		"negate the number":                  {"desktop.button-op-negate", ""},
		"compute sqrt of 81":                 {"desktop.button-op-sqrt", "81"},
		"take the square root of the result": {"desktop.button-op-sqrt", ""},
	}
	for text, want := range cases {
		got := calcUnaryKeyRequest(text)
		if got == "" {
			res := ResolveLocal(g, text)
			if res == nil {
				t.Errorf("%q neither resolves nor reads as a calculator key request", text)
				continue
			}
			got = calcUnaryKeyConcept(g, res.ActOn, res)
		}
		if got != want.key {
			t.Errorf("%q: key = %q; want %q", text, got, want.key)
		}
		if op := calcKeyOperand(text); op != want.operand {
			t.Errorf("calcKeyOperand(%q) = %q; want %q", text, op, want.operand)
		}
	}
	for _, text := range []string{"open the calculator", "calculate 5 + 5", "what is the square root of this"} {
		if got := calcUnaryKeyRequest(text); got != "" {
			t.Errorf("calcUnaryKeyRequest(%q) = %q; want none", text, got)
		}
	}
	// Not a calculator key: opening or closing the calculator.
	for _, text := range []string{"open the calculator", "close the calculator", "calculate 5 + 5", "press 77832 on the calculator"} {
		res := ResolveLocal(g, text)
		if res != nil && calcUnaryKeyConcept(g, res.ActOn, res) != "" {
			t.Errorf("%q read as a unary calculator key", text)
		}
	}
	// What the keys mean.
	if v, ok, _ := calcKeyEffect("desktop.button-op-sqrt", "16", 16); !ok || v != 4 {
		t.Errorf("sqrt(16) = %v, %v", v, ok)
	}
	if v, ok, _ := calcKeyEffect("desktop.button-op-negate", "7", 7); !ok || v != -7 {
		t.Errorf("negate(7) = %v, %v", v, ok)
	}
	if _, ok, why := calcKeyEffect("desktop.button-op-sqrt", "-4", -4); ok || why == "" {
		t.Error("the square root of a negative number must be refused")
	}
	if _, ok, _ := calcKeyEffect("desktop.button-op-percent", "200", 200); ok {
		t.Error("the percent key's meaning is the calculator's own: nothing fixed is expected")
	}
	if v, ok, _ := calcKeyEffect("desktop.button-op-backspace", "123", 123); !ok || v != 12 {
		t.Errorf("backspace(123) = %v, %v", v, ok)
	}
	if v, ok, _ := calcKeyEffect("desktop.button-op-backspace", "-5", -5); !ok || v != 0 {
		t.Errorf("backspace(-5) = %v, %v; want 0", v, ok)
	}
	if got := calcKeyKeyboard("desktop.button-op-sqrt", "16"); got != "r" {
		t.Errorf("sqrt by keyboard = %q", got)
	}
}

// ---- The taskbar button on the panel ------------------------------------------------

func TestTaskbarButtonRequest(t *testing.T) {
	g := SeedGraph()
	cases := map[string]string{
		"click the calculator button on the panel":               "app.calculator",
		"minimize the calculator by clicking its taskbar button": "app.calculator",
		"click the terminal's button in the taskbar":             "desktop.terminal",
		"press the firefox button on the panel":                  "app.firefox",
	}
	for text, want := range cases {
		pid, ok := taskbarButtonRequest(g, text, "")
		if !ok || pid != want {
			t.Errorf("taskbarButtonRequest(%q) = %q, %v; want %s", text, pid, ok, want)
		}
	}
	// "click it again" means the panel button of the program the previous
	// request named — but only when that request was about the panel.
	if pid, ok := taskbarButtonRequest(g, "click it again", "click the calculator button on the panel"); !ok || pid != "app.calculator" {
		t.Errorf("taskbarButtonRequest(click it again after the panel button) = %q, %v", pid, ok)
	}
	for _, prev := range []string{"open the calculator", "calculate 5 + 5"} {
		if _, ok := taskbarButtonRequest(g, "click it again", prev); ok {
			t.Errorf("taskbarButtonRequest(click it again after %q) = true; want false", prev)
		}
	}
	for _, text := range []string{"open the calculator", "close the calculator", "click the calculator window", "show the panel"} {
		if _, ok := taskbarButtonRequest(g, text, ""); ok {
			t.Errorf("taskbarButtonRequest(%q) = true; want false", text)
		}
	}
}

// The taskbar button of a window is the panel item holding its title, never
// the applications button beside it or the switcher at the other end.
func TestTaskbarButtonForFindsTheTitledItem(t *testing.T) {
	s := newTestSpace(t)
	obs := s.NewObservation(newSynthScreen(1920, 1080).withPanel().img, "", image.Point{}, false, 0)
	add := func(cid string, r Rect, conf float64, text string) *Evidence {
		d := map[string]any{}
		if text != "" {
			d["text"] = text
		}
		return obs.Add(&Evidence{ConceptID: cid, ProberID: "pixel.panel-items", Conf: conf, Rect: r, Details: d})
	}
	add(CApplicationsButton, Rect{0, 0, 111, 27}, 0.9, "")
	add(CPanelButton, Rect{0, 0, 111, 27}, 0.9, "")
	add(CPanelButton, Rect{113, 0, 310, 27}, 0.8, "")
	add("desktop.label", Rect{120, 4, 200, 22}, 0.9, "galculator")
	add("de.workspace-switcher", Rect{1612, 0, 1802, 27}, 0.92, "")
	add(CPanelButton, Rect{1612, 0, 1802, 27}, 0.65, "")
	r := NewRunner(RunnerDeps{Space: s, Request: "click the calculator button on the panel"})
	btn, how := r.taskbarButtonFor(obs, x11Window{Title: "galculator", Class: "Galculator"}, "calculator")
	if btn != (Rect{113, 0, 310, 27}) {
		t.Fatalf("taskbarButtonFor = %v (%s); want the item labelled galculator", btn, how)
	}
	// Nothing names the window: no button is guessed at the applications button.
	obs2 := s.NewObservation(newSynthScreen(1920, 1080).withPanel().img, "", image.Point{}, false, 0)
	_ = obs2.Add(&Evidence{ConceptID: CApplicationsButton, ProberID: "pixel.panel-items", Conf: 0.9, Rect: Rect{0, 0, 111, 27}})
	_ = obs2.Add(&Evidence{ConceptID: CPanelButton, ProberID: "pixel.panel-items", Conf: 0.9, Rect: Rect{0, 0, 111, 27}})
	if btn, _ := r.taskbarButtonFor(obs2, x11Window{Title: "galculator"}, "calculator"); !btn.Empty() && btn.X0 < 111 {
		t.Fatalf("an untitled panel: the applications button %v was taken for the window's button", btn)
	}
}

// ---- Questions: the date and the workspace -------------------------------------------

func TestDateAndWorkspaceQuestions(t *testing.T) {
	kinds := map[string]string{
		"what is the date?":              "date",
		"what's the date today?":         "date",
		"what day is it today?":          "date",
		"which day is it?":               "date",
		"what time is it?":               "time",
		"what does the clock show?":      "time",
		"what's the date and time?":      "time",
		"which workspace am I on?":       "workspace",
		"what workspace is this?":        "workspace",
		"which desktop am I on?":         "workspace",
		"what is the current workspace?": "workspace",
	}
	for text, want := range kinds {
		q := parseQuestion(text, "", "")
		if q == nil {
			t.Errorf("parseQuestion(%q) = nil", text)
			continue
		}
		if q.Kind != want {
			t.Errorf("parseQuestion(%q) = %s; want %s", text, q.Kind, want)
		}
	}
	for _, text := range []string{"switch to workspace 2", "move the calculator to workspace 2", "open the calculator"} {
		if q := parseQuestion(text, "", ""); q != nil {
			t.Errorf("parseQuestion(%q) = %s; want no question", text, q.Kind)
		}
	}
}

func TestDateReadingHelpers(t *testing.T) {
	cases := map[string]string{
		"2026-12-31":      "Thu, 31 Dec 2026",
		"31 Dec 2026":     "Thu, 31 Dec 2026",
		"12/31/2026":      "Thu, 31 Dec 2026",
		"date 2026-02-01": "Sun, 1 Feb 2026",
		"18:05":           "",
		"hello":           "",
	}
	for in, want := range cases {
		if got := dateLineValue(in); got != want {
			t.Errorf("dateLineValue(%q) = %q; want %q", in, got, want)
		}
	}
	words := map[string]string{
		"Thursday 31 December 2026": "Thursday 31 december 2026",
		"Dec 31, 2026":              "31 dec 2026",
		"December 2026":             "",
	}
	for in, want := range words {
		if got := dateInWords(in); got != want {
			t.Errorf("dateInWords(%q) = %q; want %q", in, got, want)
		}
	}
}

// ---- Tiling three or more windows --------------------------------------------------

func TestColumnRectsAndPlaceWords(t *testing.T) {
	work := Rect{0, 27, 1920, 1080}
	a, b, c := columnRect(work, 0, 3), columnRect(work, 1, 3), columnRect(work, 2, 3)
	if a.W() != 640 || b.W() != 640 || c.W() != 640 || a.X0 != 0 || b.X0 != 640 || c.X0 != 1280 {
		t.Fatalf("columns = %v %v %v; want three 640-wide columns", a, b, c)
	}
	if a.Y0 != 27 || c.Y1 != 1080 {
		t.Fatalf("columns must span the work area's height: %v", a)
	}
	if a.Overlaps(b) || b.Overlaps(c) {
		t.Fatal("the columns overlap")
	}
	if columnRect(work, 0, 1) != work {
		t.Fatalf("one column is the work area: %v", columnRect(work, 0, 1))
	}
	for side, want := range map[string]string{"left": "left half", "right": "right half", "column 2 of 3": "column 2 of 3"} {
		if got := placeWord(side); got != want {
			t.Errorf("placeWord(%q) = %q; want %q", side, got, want)
		}
	}
}

// ---- Popups: a clock popup is closed, never the window under it ---------------------

func TestPopupLikeWindow(t *testing.T) {
	yes := []x11Window{
		{Type: "utility", Class: "Xfce4-panel", Title: "xfce4-panel", Width: 228, Height: 156},
		{Type: "dialog", Class: "Galculator", Title: "", Width: 300, Height: 120},
		{Type: "normal", OverrideRedirect: true, Class: "xfce4-panel", Width: 100, Height: 40},
		{Type: "popup menu", Class: "Gtk", Width: 120, Height: 200},
	}
	for _, w := range yes {
		if !popupLikeWindow(w) {
			t.Errorf("popupLikeWindow(%+v) = false; want a popup", w)
		}
	}
	no := []x11Window{
		{Type: "normal", Class: "Galculator", Title: "galculator", Width: 341, Height: 377},
		{Type: "dock", Class: "Xfce4-panel", Title: "xfce4-panel", Width: 1920, Height: 27},
		{Type: "desktop", Class: "Xfdesktop", Title: "Desktop", Width: 1920, Height: 1080},
		{Type: "utility", Minimized: true, Width: 228, Height: 156},
	}
	for _, w := range no {
		if popupLikeWindow(w) {
			t.Errorf("popupLikeWindow(%+v) = true; want not a popup", w)
		}
	}
}

// ---- The pad's layout names the keys the letter reader reads as words ---------------

// drawGalculatorPad draws galculator's window as it is on the Xfce desktop:
// a display, then C / AC / backspace, the memory row, and the digit grid with
// the operation column and the √ % = column beside it.
func drawGalculatorPad(t *testing.T) (image.Image, Rect) {
	t.Helper()
	win := Rect{789, 365, 1130, 742}
	img := newSynthScreen(1920, 1080).withPanel().withWindow(win).img
	fill := func(r Rect, c color.RGBA) {
		for y := r.Y0; y < r.Y1; y++ {
			for x := r.X0; x < r.X1; x++ {
				img.SetRGBA(x, y, c)
			}
		}
	}
	fill(Rect{win.X0 + 2, win.Y0 + 30, win.X1 - 2, win.Y1 - 2}, color.RGBA{0xf5, 0xf5, 0xf5, 255})
	fill(Rect{win.X0 + 6, win.Y0 + 54, win.X1 - 6, win.Y0 + 113}, color.RGBA{255, 255, 255, 255}) // the display
	raw := fontFile(t, "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")
	parsed, err := opentype.Parse(raw)
	if err != nil {
		t.Fatal(err)
	}
	face, err := opentype.NewFace(parsed, &opentype.FaceOptions{Size: 12, DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		t.Fatal(err)
	}
	defer face.Close()
	key := func(x0, y0, x1, y1 int, text string) {
		fill(Rect{x0, y0, x1, y1}, color.RGBA{0xe9, 0xe9, 0xe9, 255})
		d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(color.Black)}
		w := d.MeasureString(text).Ceil()
		ascent := face.Metrics().Ascent.Ceil()
		d.Dot = fixed.P(x0+(x1-x0-w)/2, y0+(y1-y0+ascent*2/3)/2)
		d.DrawString(text)
	}
	x := func(col int) int { return win.X0 + 13 + col*65 }
	y := func(row int) int { return win.Y0 + 137 + row*40 }
	key(x(3)-20, y(0), x(3)+35, y(0)+25, "C")
	key(x(3)+45, y(0), x(4)-20, y(0)+25, "AC")
	key(x(4)+5, y(0), x(4)+60, y(0)+25, "<-")
	for col, text := range []string{"(", ")", "MS", "MR", "M+"} {
		key(x(col), y(1), x(col)+55, y(1)+34, text)
	}
	rows := [][]string{{"7", "8", "9", "/", "sqrt"}, {"4", "5", "6", "*", "%"}, {"1", "2", "3", "-", "="}, {"0", ".", "+/-", "+"}}
	for r, row := range rows {
		for c, text := range row {
			y1 := y(r+2) + 34
			if text == "=" {
				y1 = y(r+2) + 68
			}
			key(x(c), y(r+2), x(c)+55, y1, text)
		}
	}
	d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(color.Black)}
	d.Dot = fixed.P(win.X1-24, win.Y0+92)
	d.DrawString("0")
	return img, win
}

func TestPadLayoutNamesSqrtPercentAndClearKeys(t *testing.T) {
	img, win := drawGalculatorPad(t)
	s := newTestSpace(t)
	wins := `{"windows":[{"id":42,"title":"galculator","class":"Galculator","instance":"galculator","type":"normal","state":[],"x":` +
		itoa(win.X0) + `,"y":` + itoa(win.Y0) + `,"width":` + itoa(win.W()) + `,"height":` + itoa(win.H()) + `}]}`
	obs := s.NewObservation(img, wins, image.Point{}, false, 0)
	obs.ReadText = true
	ctx := context.Background()
	if err := s.ensureProber(ctx, obs, "pixel.letters", "desktop.label", "desktop.label"); err != nil {
		t.Fatalf("letters: %v", err)
	}
	s.padKeysFromDigits(obs)
	for _, cid := range []string{"desktop.button-digit-7", "desktop.button-digit-1", "desktop.button-digit-0", "desktop.button-op-plus", "desktop.button-op-equals"} {
		if keyRect(obs, cid).Empty() {
			t.Errorf("no %s key was placed on the pad", cid)
		}
	}
	sqrt := keyRect(obs, "desktop.button-op-sqrt")
	if sqrt.Empty() {
		for _, e := range obs.evidenceAll("desktop.label") {
			t.Logf("label %v %q", e.Rect, e.DetailString("text"))
		}
		t.Fatal("no square root key was named on the pad (neither its word nor its cell)")
	}
	// Right of the division key, in the row of 7 8 9.
	div := keyRect(obs, "desktop.button-op-divide")
	if !div.Empty() && (sqrt.X0 <= div.X0 || abs64(sqrt.Y0-div.Y0) > 20) {
		t.Errorf("square root key at %v; want it right of the divide key %v in the same row", sqrt, div)
	}
	pct := keyRect(obs, "desktop.button-op-percent")
	if pct.Empty() || (!sqrt.Empty() && (abs64(pct.X0-sqrt.X0) > 20 || pct.Y0 <= sqrt.Y0)) {
		t.Errorf("percent key at %v; want it under the square root key %v", pct, sqrt)
	}
	if ac := keyRect(obs, "desktop.button-op-all-clear"); ac.Empty() || ac.Y0 >= div.Y0 {
		t.Errorf("all-clear key at %v; want it above the digit rows", ac)
	}
	if neg := keyRect(obs, "desktop.button-op-negate"); neg.Empty() {
		t.Errorf("no sign (+/-) key was named on the pad")
	}
}

// A frame that did not change keeps no pixel evidence: the 4 key identified
// on the full look before is still where it was, and "click the 4 button"
// finds it instead of saying there is no such key on screen.
func TestRecognizeUsesKeptInstanceOnUnchangedFrame(t *testing.T) {
	img, win := drawGalculatorPad(t)
	s := newTestSpace(t)
	wins := `{"windows":[{"id":42,"title":"galculator","class":"Galculator","instance":"galculator","type":"normal","state":[],"x":` +
		itoa(win.X0) + `,"y":` + itoa(win.Y0) + `,"width":` + itoa(win.W()) + `,"height":` + itoa(win.H()) + `}]}`
	r := NewRunner(RunnerDeps{Space: s, TaskID: "kept", Request: "click the 4 button on the calculator", NoSentinel: true,
		Capture: func(ctx context.Context) (image.Image, error) { return img, nil },
		Windows: func(ctx context.Context) (string, error) { return wins, nil },
		MaxTime: 60 * time.Second, RecognizeAttempts: 2, RetryDelay: time.Millisecond})
	ctx := context.Background()
	obs := r.observe(ctx, true)
	if obs == nil {
		t.Fatal("no frame")
	}
	found := false
	for _, inst := range r.ep.OnScreen {
		if inst.ConceptID == "desktop.button-digit-4" && inst.Identified {
			found = true
		}
	}
	if !found {
		t.Skip("the 4 key was not identified on the full look (the letter reader read no digit here)")
	}
	// The next look at the same screen carries no pixel evidence.
	obs2 := r.observe(ctx, true)
	if len(obs2.Evidence("desktop.button-digit-4")) != 0 {
		t.Skipf("the second frame still carries the key's evidence (%d): nothing to keep", len(obs2.Evidence("desktop.button-digit-4")))
	}
	inst := r.recognize(ctx, "desktop.button-digit-4")
	if inst == nil || !inst.Identified {
		t.Fatalf("recognize(desktop.button-digit-4) on an unchanged frame = %+v, want the key kept from the full look", inst)
	}
	if inst.Rect.X0 < 790 || inst.Rect.X0 > 870 || inst.Rect.Y0 < 600 || inst.Rect.Y0 > 680 {
		t.Fatalf("the kept 4 key is at %v; want it on the pad's 4 key (around (801,621))", inst.Rect)
	}
}

// A count is not a key ("open two instances of calc" is two calculators, not
// the 2 button), and a key is opened by nothing: the key is the target only
// when it is named as a key ("the 4 button") and the request acts on it.
func TestCountWordsAreNotKeys(t *testing.T) {
	g := SeedGraph()
	for _, text := range []string{
		"open two instances of calc",
		"open three calculators and tile them",
		"open two instances of the calculator and place them side by side",
		"close two calculator windows",
	} {
		res := ResolveLocal(g, text)
		if res == nil {
			t.Fatalf("%q did not resolve", text)
		}
		if !g.IsA(res.ConceptID, "program") {
			t.Errorf("%q resolved to %s (actOn %s); want the calculator program", text, res.ConceptID, res.ActOn)
		}
	}
	for text, want := range map[string]string{
		"click the 4 button on the calculator":  "desktop.button-digit-4",
		"press the sqrt key on the calculator":  "desktop.button-op-sqrt",
		"click the AC button of the calculator": "desktop.button-op-",
		"click the 4 button":                    "desktop.button-digit-4",
		"press the 7 button on the calculator":  "desktop.button-digit-7",
		"click the 4 key on the calculator":     "desktop.button-digit-4",
	} {
		res := ResolveLocal(g, text)
		if res == nil {
			t.Fatalf("%q did not resolve", text)
		}
		if res.ActOn != want && res.ConceptID != want && !(strings.HasSuffix(want, "-") && strings.HasPrefix(res.ActOn, want)) {
			t.Errorf("%q resolved to %s (actOn %s); want the key %s", text, res.ConceptID, res.ActOn, want)
		}
	}
	// A key named as a key with no program: still the key.
	if res := ResolveLocal(g, "click the 4 button"); res == nil || res.ActOn != "desktop.button-digit-4" {
		t.Errorf("click the 4 button resolved to %+v", res)
	}
}

// A calculator resized tall (half the screen): its menu bar is the row right
// under the header, not every label in the window's upper quarter — the
// memory row's MS, MR, M+ are keys. The display is found above the keys, and
// the number it shows is read.
func TestTallCalculatorDisplayAboveTheKeys(t *testing.T) {
	win := Rect{960, 27, 1920, 1080}
	img := newSynthScreen(1920, 1080).withPanel().withWindow(win).img
	fill := func(r Rect, c color.RGBA) {
		for y := r.Y0; y < r.Y1; y++ {
			for x := r.X0; x < r.X1; x++ {
				img.SetRGBA(x, y, c)
			}
		}
	}
	fill(Rect{win.X0 + 2, win.Y0 + 30, win.X1 - 2, win.Y1 - 2}, color.RGBA{0xf5, 0xf5, 0xf5, 255})
	disp := Rect{win.X0 + 13, win.Y0 + 63, win.X1 - 12, win.Y0 + 113}
	fill(disp, color.RGBA{255, 255, 255, 255})
	raw := fontFile(t, "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")
	parsed, err := opentype.Parse(raw)
	if err != nil {
		t.Fatal(err)
	}
	face, err := opentype.NewFace(parsed, &opentype.FaceOptions{Size: 12, DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		t.Fatal(err)
	}
	defer face.Close()
	key := func(x0, y0, x1, y1 int, text string) {
		fill(Rect{x0, y0, x1, y1}, color.RGBA{0xe9, 0xe9, 0xe9, 255})
		d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(color.Black)}
		w := d.MeasureString(text).Ceil()
		ascent := face.Metrics().Ascent.Ceil()
		d.Dot = fixed.P(x0+(x1-x0-w)/2, y0+(y1-y0+ascent*2/3)/2)
		d.DrawString(text)
	}
	// The menu row under the header.
	d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(color.Black)}
	d.Dot = fixed.P(win.X0+13, win.Y0+49)
	d.DrawString("File Edit View Calculator Help")
	// C / AC / backspace, the memory row, then the digit grid — wide keys.
	x := func(col int) int { return win.X0 + 13 + col*190 }
	key(x(3)-40, win.Y0+126, x(3)+150, win.Y0+156, "C")
	key(x(3)+200, win.Y0+126, x(4)+60, win.Y0+156, "AC")
	for col, text := range []string{"(", ")", "MS", "MR", "M+"} {
		key(x(col), win.Y0+196, x(col)+180, win.Y0+276, text)
	}
	rows := [][]string{{"7", "8", "9", "/", "sqrt"}, {"4", "5", "6", "*", "%"}, {"1", "2", "3", "-", "="}, {"0", ".", "+/-", "+"}}
	for r, row := range rows {
		for c, text := range row {
			y0 := win.Y0 + 300 + r*180
			y1 := y0 + 170
			if text == "=" {
				y1 = y0 + 350
			}
			key(x(c), y0, x(c)+180, y1, text)
		}
	}
	// The display's number, large, at the right.
	big, err := opentype.NewFace(parsed, &opentype.FaceOptions{Size: 30, DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		t.Fatal(err)
	}
	defer big.Close()
	db := &font.Drawer{Dst: img, Face: big, Src: image.NewUniform(color.Black)}
	w := db.MeasureString("42").Ceil()
	db.Dot = fixed.P(disp.X1-20-w, disp.Y0+38)
	db.DrawString("42")
	s := newTestSpace(t)
	wins := `{"windows":[{"id":42,"title":"galculator","class":"Galculator","instance":"galculator","type":"normal","state":[],"x":` +
		itoa(win.X0) + `,"y":` + itoa(win.Y0) + `,"width":` + itoa(win.W()) + `,"height":` + itoa(win.H()) + `}]}`
	obs := s.NewObservation(img, wins, image.Point{}, false, 0)
	obs.ReadText = true
	ctx := context.Background()
	_ = s.ensureProber(ctx, obs, "pixel.letters", "desktop.label", "desktop.label")
	_ = s.ensureEvidence(ctx, obs, "calc.display", 0)
	s.padKeysFromDigits(obs)
	r := NewRunner(RunnerDeps{Space: s, Request: "what does the calculator show?"})
	box := r.calcDisplay(obs)
	if box.Empty() {
		t.Fatal("no display box on the tall calculator")
	}
	if box.Y0 > 200 || box.Y1 > 260 {
		t.Errorf("display box %v lies below the display (the memory row or the keys were taken for the menu bar)", box)
	}
	if got := strings.TrimSpace(readDisplay(obs, box)); got != "42" {
		t.Errorf("the display reads %q, want 42", got)
	}
	for _, e := range obs.Evidence("ui.menu-bar") {
		if e.Rect.H() > 60 {
			t.Errorf("the menu bar %v is taller than a row: the memory row's keys were taken for menu names", e.Rect)
		}
	}
}

// "close the clock popup" closes the panel's popup window alone: the
// calculator it overlaps stays (the popup was taken for a dialog over it,
// and closing "the dialog" closed the calculator). With no popup open,
// nothing is closed at all.
func TestCloseClockPopupClosesOnlyThePopup(t *testing.T) {
	for _, request := range []string{"close the clock popup", "close the popup", "close the calendar"} {
		t.Run(request, func(t *testing.T) {
			d := &fakeDesktop{wins: []*closeWin{
				{id: 1, title: "galculator", class: "Galculator", instance: "galculator", rect: Rect{960, 27, 1920, 1080}},
				{id: 2, title: "xfce4-panel", class: "Xfce4-panel", instance: "xfce4-panel", rect: Rect{1692, 27, 1920, 183}, wtype: "UTILITY"},
			}}
			rep, act := runCloseRequest(t, d, request)
			if rep.status != executionengine.StatusCompleted {
				t.Fatalf("status = %q (%q)", rep.status, rep.detail)
			}
			if d.has(2) {
				t.Fatalf("the popup is still open (detail %q, commands %v)", rep.detail, act.commands)
			}
			if !d.has(1) {
				t.Fatalf("the calculator under the popup was closed: clicks %v keys %v commands %v (detail %q)", act.clicks, act.keys, act.commands, rep.detail)
			}
			for _, c := range act.clicks {
				if closeButtonRect(Rect{960, 27, 1920, 1080}).Pad(2).ContainsPoint(c[0], c[1]) {
					t.Fatalf("clicked the calculator's close button at %v", c)
				}
			}
		})
	}
	// Nothing to close: the calculator stays, and the answer says so.
	d := &fakeDesktop{wins: []*closeWin{
		{id: 1, title: "galculator", class: "Galculator", instance: "galculator", rect: Rect{960, 27, 1920, 1080}},
	}}
	rep, act := runCloseRequest(t, d, "close the clock popup")
	if !d.has(1) {
		t.Fatalf("the calculator was closed with no popup open: clicks %v keys %v commands %v", act.clicks, act.keys, act.commands)
	}
	if rep.status != executionengine.StatusCompleted || !strings.Contains(rep.detail, "nothing to close") {
		t.Fatalf("status %s detail %q; want it said that no popup is open", rep.status, rep.detail)
	}
}

// The taskbar's item is often not proposed as a panel button (the items
// prober sees the switcher and the tray, not the taskbar's title): the
// label the reader read on the panel is the button — the panel's height
// around it, beside the applications button.
func TestTaskbarButtonFromTheLabelAlone(t *testing.T) {
	s := newTestSpace(t)
	obs := s.NewObservation(newSynthScreen(1920, 1080).withPanel().img, "", image.Point{}, false, 0)
	_ = obs.Add(&Evidence{ConceptID: "desktop.panel", ProberID: "pixel.panel", Conf: 0.9, Rect: Rect{0, 0, 1920, 27}})
	_ = obs.Add(&Evidence{ConceptID: CApplicationsButton, ProberID: "pixel.panel-items", Conf: 0.9, Rect: Rect{0, 0, 111, 27}})
	_ = obs.Add(&Evidence{ConceptID: "desktop.label", ProberID: "pixel.text", Conf: 0.9, Rect: Rect{120, 4, 200, 22}, Details: map[string]any{"text": "galculator"}})
	r := NewRunner(RunnerDeps{Space: s, Request: "click the calculator button on the panel"})
	btn, how := r.taskbarButtonFor(obs, x11Window{Title: "galculator", Class: "Galculator"}, "calculator")
	cx, cy := btn.Center()
	if btn.Empty() || cy != 13 || cx < 113 || cx > 300 {
		t.Fatalf("taskbarButtonFor from the label alone = %v (%s); want the panel's item around the galculator label", btn, how)
	}
	if btn.X0 < 111 {
		t.Fatalf("the button %v reaches into the applications button", btn)
	}
}

// A display lighter than the window's body is found even when the menu row
// above it is not read as a label (a wide, resized calculator's small grey
// menu words): the body's own light colour reads as "light" as the white
// display does, so the box was the menu row. The first band of rows lighter
// than the body is the display, and the digits on it read.
func TestDisplayBoxFoundAsLighterBandWithoutMenuLabels(t *testing.T) {
	win := Rect{960, 27, 1920, 1080}
	img := newSynthScreen(1920, 1080).withPanel().withWindow(win).img
	set := func(r Rect, c color.RGBA) {
		for y := r.Y0; y < r.Y1; y++ {
			for x := r.X0; x < r.X1; x++ {
				img.SetRGBA(x, y, c)
			}
		}
	}
	body := color.RGBA{0xf6, 0xf5, 0xf4, 255}
	set(Rect{win.X0 + 2, win.Y0 + 30, win.X1 - 2, win.Y1 - 2}, body)
	disp := Rect{win.X0 + 12, win.Y0 + 61, win.X1 - 12, win.Y0 + 113}
	set(Rect{disp.X0 - 1, disp.Y0 - 1, disp.X1 + 1, disp.Y1 + 1}, color.RGBA{213, 208, 204, 255})
	set(disp, color.RGBA{255, 255, 255, 255})
	raw := fontFile(t, "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")
	parsed, err := opentype.Parse(raw)
	if err != nil {
		t.Fatal(err)
	}
	// The menu row in galculator's faint grey: the reader proposes no label.
	menu, err := opentype.NewFace(parsed, &opentype.FaceOptions{Size: 12, DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		t.Fatal(err)
	}
	defer menu.Close()
	md := &font.Drawer{Dst: img, Face: menu, Src: image.NewUniform(color.RGBA{146, 149, 149, 255})}
	md.Dot = fixed.P(win.X0+13, win.Y0+49)
	md.DrawString("File Edit View Calculator Help")
	// The display's number, large, at the right.
	big, err := opentype.NewFace(parsed, &opentype.FaceOptions{Size: 30, DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		t.Fatal(err)
	}
	defer big.Close()
	bd := &font.Drawer{Dst: img, Face: big, Src: image.NewUniform(color.Black)}
	w := bd.MeasureString("42").Ceil()
	bd.Dot = fixed.P(disp.X1-20-w, disp.Y0+38)
	bd.DrawString("42")
	// The keys below (the pad's first row).
	small, err := opentype.NewFace(parsed, &opentype.FaceOptions{Size: 12, DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		t.Fatal(err)
	}
	defer small.Close()
	for i, text := range []string{"7", "8", "9", "/", "sqrt"} {
		x0 := win.X0 + 60 + i*184
		set(Rect{x0 - 40, win.Y0 + 300, x0 + 140, win.Y0 + 470}, color.RGBA{240, 239, 238, 255})
		d := &font.Drawer{Dst: img, Face: small, Src: image.NewUniform(color.Black)}
		tw := d.MeasureString(text).Ceil()
		d.Dot = fixed.P(x0+50+(140-40-tw)/2, win.Y0+385)
		d.DrawString(text)
	}
	s := newTestSpace(t)
	wins := `{"windows":[{"id":42,"title":"galculator","class":"Galculator","instance":"galculator","type":"normal","state":[],"x":` +
		itoa(win.X0) + `,"y":` + itoa(win.Y0) + `,"width":` + itoa(win.W()) + `,"height":` + itoa(win.H()) + `}]}`
	obs := s.NewObservation(img, wins, image.Point{}, false, 0)
	obs.ReadText = true
	ctx := context.Background()
	_ = s.ensureProber(ctx, obs, "pixel.letters", "desktop.label", "desktop.label")
	_ = s.ensureEvidence(ctx, obs, "calc.display", 0)
	r := NewRunner(RunnerDeps{Space: s, Request: "what does the calculator show?"})
	box := r.calcDisplay(obs)
	if box.Empty() {
		t.Fatal("no display box")
	}
	if box.Y0 < disp.Y0-4 || box.Y1 > disp.Y1+4 {
		t.Errorf("display box %v is not the light band %v (the menu row was taken for the display)", box, disp)
	}
	if got := strings.TrimSpace(readDisplay(obs, box)); got != "42" {
		t.Errorf("the display reads %q, want 42", got)
	}
}

// "click workspace 1 on the panel" clicks the workspace (its cell in the
// switcher), not the calculator's 1 key: a number written right after the
// thing the request names ("workspace 1") is that thing's number, not a
// key press. A key is still the target when named as one ("click the 4
// button", "press the 7 key").
func TestClickWorkspaceOnPanelIsTheWorkspaceNotTheOneKey(t *testing.T) {
	g := SeedGraph()
	for _, text := range []string{"click workspace 1 on the panel", "click workspace 2 on the panel", "click workspace 1"} {
		res := ResolveLocal(g, text)
		if res == nil {
			t.Fatalf("%q did not resolve", text)
		}
		if res.ActOn != "workspace" && res.ConceptID != "workspace" {
			t.Errorf("%q resolved to concept=%s actOn=%s (%s); want the workspace", text, res.ConceptID, res.ActOn, res.Reason)
		}
	}
	for text, want := range map[string]string{
		"click the 4 button":                   "desktop.button-digit-4",
		"press the 7 key":                      "desktop.button-digit-7",
		"click the 4 button on the calculator": "desktop.button-digit-4",
	} {
		res := ResolveLocal(g, text)
		if res == nil || (res.ActOn != want && res.ConceptID != want) {
			t.Errorf("%q resolved to %+v; want %s", text, res, want)
		}
	}
}

// "click it again" after a taskbar-button click repeats that click: the
// thing clicked is the whole previous step ("click the calculator button on
// the panel"), not the generic word "button" its resolution named — which
// would click the window/button and, on screen, the applications button.
func TestClickItAgainRepeatsThePreviousClick(t *testing.T) {
	g := SeedGraph()
	const prev = "click the calculator button on the panel"
	for _, req := range []string{"click it again", "click that again", "press it again"} {
		eff, ok := CompleteFollowup(g, req, prev)
		if !ok || eff != prev {
			t.Errorf("CompleteFollowup(%q, %q) = %q, %v; want the previous click once more", req, prev, eff, ok)
		}
	}
	// A plain "again" still repeats the previous clause.
	if eff, ok := CompleteFollowup(g, "again", prev); !ok || eff != prev {
		t.Errorf("CompleteFollowup(again) = %q, %v", eff, ok)
	}
}

// "restore the calculator" brings a minimized window back on screen and
// makes it the window in front: a restored window is the active one (the
// next click on its panel button then minimizes it, as a person sees it).
func TestRestoreMinimizedWindowIsShownAndActive(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	w := d.add(&wdWin{id: 81, title: "galculator", class: "Galculator", instance: "galculator",
		rect: Rect{789, 365, 1130, 742}, minimized: true})
	rep, _, _ := runWD(t, d, "restore the calculator")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if w.minimized || !w.active {
		t.Fatalf("after restore: minimized=%v active=%v; want shown and in front", w.minimized, w.active)
	}
}

// The panel clock's own prober is run before the clock is chosen: on a
// frame that did not change the concepts are kept and their probers are not
// run again — and the stale pixel.synth proposal on the workspace switcher
// (a panel item) was clicked as the clock while the real clock sat at the
// right end of the panel.
func TestPanelClockProbedEvenWhenEvidenceIsStale(t *testing.T) {
	raw := crashPageTestFont(t)
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).img
	fill(img, Rect{0, 0, 1920, 27}, panelColor)
	for i := 0; i < 4; i++ {
		fill(img, Rect{1612 + i*48, 3, 1612 + i*48 + 42, 24}, color.RGBA{220, 220, 220, 255})
	}
	drawTestLine(t, raw, img, 10, "2026-12-31", 1820, 1)
	drawTestLine(t, raw, img, 10, "20:22", 1832, 13)
	clockRect := Rect{1816, 0, 1882, 27}
	swRect := Rect{1612, 0, 1802, 27}
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	obs.ReadText = true
	ctx := context.Background()
	_ = obs.Add(&Evidence{ConceptID: "desktop.panel", ProberID: "pixel.panel", Conf: 0.9, Rect: Rect{0, 0, 1920, 27}})
	_ = obs.Add(&Evidence{ConceptID: "desktop.panel-button", ProberID: "pixel.panel-items", Conf: 0.9, Rect: swRect,
		Details: map[string]any{"contentRect": rectDetails(Rect{swRect.X0 + 3, 0, swRect.X1 - 3, 27})}})
	_ = obs.Add(&Evidence{ConceptID: "desktop.panel-button", ProberID: "pixel.panel-items", Conf: 0.9, Rect: clockRect,
		Details: map[string]any{"contentRect": rectDetails(Rect{clockRect.X0 + 3, 0, clockRect.X1 - 3, 27})}})
	// The stale synthetic proposal left from the frame before (the switcher).
	_ = obs.Add(&Evidence{ConceptID: "de.panel-clock", ProberID: "pixel.synth", Conf: 0.71, Rect: Rect{swRect.X0 + 1, 0, swRect.X1 - 1, 27}})
	r := NewRunner(RunnerDeps{Space: s})
	got := r.panelClockOnPanel(ctx, obs)
	if got == nil {
		t.Fatal("panelClockOnPanel found nothing")
	}
	if !clockRect.Pad(8).Overlaps(got.Rect) || got.Rect.X0 < 1700 {
		t.Fatalf("panelClockOnPanel picked %v (anchor %s), not the panel clock at %v", got.Rect, func() string {
			if got.Anchor != nil {
				return got.Anchor.ProberID
			}
			return ""
		}(), clockRect)
	}
}

// A zero read as two strokes "()" (the panel's small clock text) is still a
// zero: "2():36" is the time 20:36, so the panel clock is found and opened.
func TestClockTimeReadWithMisreadZero(t *testing.T) {
	for _, s := range []string{"20:36", "2():36", "2O:36", "9:05", "16:09", "4:09 pm"} {
		if !clockTimeIn(s) {
			t.Errorf("clockTimeIn(%q) = false; want a time", s)
		}
	}
	for _, s := range []string{"2026-12-31", "hello", "12", "b I m", "odt"} {
		if clockTimeIn(s) {
			t.Errorf("clockTimeIn(%q) = true; want no time", s)
		}
	}
}
