package conceptspace

import (
	"context"
	"image"
	"regexp"
	"strconv"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// A number pressed on the calculator ("press 77832 on the calculator") is
// one or more digits in order — not a single digit, not a click on the
// window; an expression pressed on the calculator stays a calculation.
func TestCalcPressSequenceAndExpressionOnCalculator(t *testing.T) {
	yes := map[string]string{
		"press 77832 on the calculator": "77832",
		"press 5 on the calculator":     "5",
		"type 123 on the calc":          "123",
		"enter 42.5 on the calculator":  "42.5",
		"press 77832":                   "77832",
	}
	for in, want := range yes {
		if got, ok := calcPressSequence(in); !ok || got != want {
			t.Errorf("calcPressSequence(%q) = %q, %v; want %q, true", in, got, ok, want)
		}
	}
	for _, in := range []string{"press 12 plus 34 on the calculator", "press 4 + 4", "clear the calculator", "press escape"} {
		if got, ok := calcPressSequence(in); ok {
			t.Errorf("calcPressSequence(%q) = %q, true; want false (not a number pressed)", in, got)
		}
	}
	// An expression pressed on the calculator is a calculation, the
	// calculator being where the keys are pressed, not part of it.
	for in, want := range map[string]string{
		"press 12 plus 34 on the calculator": "12+34",
		"press 4 + 4 on the calculator":      "4+4",
	} {
		if got, ok := calcExpr(in); !ok || got != want {
			t.Errorf("calcExpr(%q) = %q, %v; want %q, true", in, got, ok, want)
		}
	}
}

// "clear the calculator" is the calculator's own clear action on the
// calculator (its display is where the clear is seen).
func TestClearCalculatorResolvesToClear(t *testing.T) {
	s := newTestSpace(t)
	res := ResolveLocal(s.graph, "clear the calculator")
	if res == nil {
		t.Fatal("clear the calculator did not resolve")
	}
	if res.ActionID != "act.clear" {
		t.Fatalf("action = %q, want act.clear", res.ActionID)
	}
	if !calculatorConcept(s.graph, res.ActOn) && !calculatorConcept(s.graph, res.ConceptID) {
		t.Fatalf("clear the calculator resolved to %q/%q, not the calculator", res.ActOn, res.ConceptID)
	}
	if !calculatorConcept(s.graph, "app.calculator") || !calculatorConcept(s.graph, "desktop.calculator") || calculatorConcept(s.graph, "desktop.terminal") {
		t.Fatal("calculatorConcept must match the calculator's two ids and nothing else")
	}
}

// calcSessionWins is the window manager's list of one calculator window.
func calcSessionWins(win Rect) func() string {
	return func() string {
		return `{"windows":[{"id":42,"title":"Calculator","class":"XCalc","instance":"xcalc","type":"normal","state":[],"x":` +
			itoa(win.X0) + `,"y":` + itoa(win.Y0) + `,"width":` + itoa(win.W()) + `,"height":` + itoa(win.H()) + `}]}`
	}
}

// runCalcSessionTask runs one request on a synthetic calculator desktop whose
// display reads `display`, returning the reporter's end state, what was sent
// to the calculator, and the engine's error (a task that fails honestly
// returns one).
func runCalcSessionTask(t *testing.T, display, message string) (*fakeReporter, *calcActuator, error) {
	t.Helper()
	img, win, _ := drawCalcScreen(t, display)
	act := &calcActuator{}
	sess := &calcTestSession{img: func() image.Image { return img }, wins: calcSessionWins(win), act: act}
	s := newTestSpace(t)
	SetDefault(s)
	defer SetDefault(nil)
	defer s.StopCrashWatch()
	rep := &fakeReporter{}
	task := &executionengine.Task{ID: "calc-work", Message: message}
	err := (Engine{}).Run(context.Background(), task, &executionengine.Dependencies{Reporter: rep, Session: sess})
	return rep, act, err
}

// "clear the calculator" presses the clear key (or the keyboard's Escape)
// on the calculator and verifies its display reads 0.
func TestClearCalculatorShowsZero(t *testing.T) {
	rep, act, err := runCalcSessionTask(t, "0", "clear the calculator")
	if err != nil {
		t.Fatalf("clear the calculator: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q), want completed", rep.status, rep.detail)
	}
	if !strings.Contains(rep.detail, "0") {
		t.Fatalf("detail = %q, want the cleared display (0)", rep.detail)
	}
	if len(act.clicks)+len(act.commands) == 0 {
		t.Fatalf("nothing was sent to the calculator: clicks=%v commands=%v", act.clicks, act.commands)
	}
}

// "press 77832 on the calculator" presses every digit in order — each its own
// key press — and the display reading 77832 confirms it.
func TestPressNumberOnCalculatorPressesEveryDigitInOrder(t *testing.T) {
	rep, act, err := runCalcSessionTask(t, "77832", "press 77832 on the calculator")
	if err != nil {
		t.Fatalf("press 77832: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q), want completed", rep.status, rep.detail)
	}
	if !strings.Contains(rep.detail, "77832") {
		t.Fatalf("detail = %q, want it to report the display reads 77832", rep.detail)
	}
	// The digit keys were sent one at a time, in the order pressed (the
	// synthetic keypad has no recognizable digit keys, so the keyboard types
	// them; a digit click on the pad would be a click on each digit's cell).
	var digits strings.Builder
	for _, c := range act.commands {
		f := strings.Fields(c)
		if len(f) == 4 && f[0] == "xdotool" && f[1] == "key" && f[2] == "--clearmodifiers" {
			if len(f[3]) == 1 && f[3][0] >= '0' && f[3][0] <= '9' {
				digits.WriteString(f[3])
			}
		}
	}
	if got := digits.String(); got != "77832" {
		t.Fatalf("digit keys pressed = %q, want 77832 in order (commands: %v)", got, act.commands)
	}
}

// A display that does not show the number pressed is not reported as pressed.
func TestPressNumberOnCalculatorFailsWhenDisplayDiffers(t *testing.T) {
	rep, _, err := runCalcSessionTask(t, "12345", "press 77832 on the calculator")
	if err == nil || rep.status == executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q), want broken: the display reads 12345, not 77832", rep.status, rep.detail)
	}
	if !strings.Contains(rep.detail, "12345") {
		t.Fatalf("detail = %q, want it to say what the display read", rep.detail)
	}
}

// geomActuator applies the window manager's geometry command (wmctrl -e) to
// a fake desktop: placing a window really moves it there.
type geomActuator struct {
	calcActuator
}

var reWmctrlGeom = regexp.MustCompile(`wmctrl -i -r 0x([0-9a-fA-F]+) -e 0,(-?\d+),(-?\d+),(\d+),(\d+)`)

func (a *geomActuator) RunSync(ctx context.Context, command string) error { return a.Run(ctx, command) }

func (a *geomActuator) Run(ctx context.Context, command string) error {
	_ = a.calcActuator.Run(ctx, command)
	if a.d == nil {
		return nil
	}
	if m := reWmctrlGeom.FindStringSubmatch(command); m != nil {
		id, _ := strconv.ParseInt(m[1], 16, 64)
		x, _ := strconv.Atoi(m[2])
		y, _ := strconv.Atoi(m[3])
		w, _ := strconv.Atoi(m[4])
		h, _ := strconv.Atoi(m[5])
		for _, win := range a.d.wins {
			if win.id == int(id) {
				win.rect = Rect{x, y, x + w, y + h}
			}
		}
	}
	return nil
}

// Two calculator windows tiled side by side: the left one takes the left
// half, the right one the right half, adjacent — neither is maximized (the
// human-observer stage never maximizes a calculator).
func TestTileTwoCalculatorsSideBySide(t *testing.T) {
	d := &fakeDesktop{wins: []*closeWin{
		{id: 1, title: "galculator", class: "Galculator", instance: "galculator", rect: Rect{789, 365, 1130, 742}},
		{id: 2, title: "galculator", class: "Galculator", instance: "galculator", rect: Rect{849, 425, 1190, 802}},
	}}
	act := &geomActuator{calcActuator: *calcLaunchActuator(d)}
	act.d = d
	s := newTestSpace(t)
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "tile-calcs", Request: "place the two calculator windows side by side", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond,
		MaxTime: 30 * time.Second,
	})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("tile: %v", err)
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
	if right.rect.X0 != left.rect.X1 || left.rect.Y0 != 27 || right.rect.Y1 != 1080 {
		t.Fatalf("windows not adjacent halves: left %+v right %+v", left.rect, right.rect)
	}
	// The human-observer stage was not triggered: nothing was maximized.
	for _, ev := range r.Episode().Timeline {
		if strings.Contains(ev.Note, "maximiz") {
			t.Fatalf("a calculator was maximized: %+v", ev)
		}
	}
}

// With the two calculators tiled side by side, "close the right calculator"
// closes the one in the right half and leaves the left one.
func TestCloseRightCalculatorClosesTheRightOne(t *testing.T) {
	d := &fakeDesktop{wins: []*closeWin{
		{id: 1, title: "galculator", class: "Galculator", instance: "galculator", rect: Rect{0, 27, 960, 1080}},
		{id: 2, title: "galculator", class: "Galculator", instance: "galculator", rect: Rect{960, 27, 1920, 1080}},
	}}
	act := &calcActuator{d: d}
	act.d = d
	rep, _ := runCloseRequestWithActuator(t, d, act, "close the right calculator")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q), want completed", rep.status, rep.detail)
	}
	if d.has(1) == false || d.has(2) == true {
		t.Fatalf("windows left: %+v, want only the left one (id 1)", d.wins)
	}
}

// A calculator window (a big light surface with rows of large text on its
// keypad) is not a lock screen: a big text or a field inside an application
// window is the window's own, not a lock screen's clock or password field —
// while the same big text over the bare desktop still is one.
func TestCalculatorWindowIsNotALockScreen(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).img // a bare uniform desktop
	label := Rect{886, 649, 1172, 680}
	big := &Evidence{ConceptID: "desktop.label", ProberID: "pixel.text", Conf: 0.8, Rect: label, Details: map[string]any{"text": "789/sqrt"}}
	// Inside a window: the window's own text, not a lock screen.
	obs := s.NewObservation(img, `{"windows":[]}`, image.Point{}, true, 0)
	obs.Add(&Evidence{ConceptID: CWindow, ProberID: "pixel.window", Conf: 0.95, Rect: Rect{849, 425, 1200, 836}})
	obs.Add(big)
	if evs := probe(t, &lockScreenProber{}, obs, Scope{Space: s, ConceptID: "de.lock-screen"}); len(evs) != 0 {
		t.Fatalf("a calculator window was taken for a lock screen: %+v", evs)
	}
	// The same big text on the bare desktop (no window): a lock screen.
	obs2 := s.NewObservation(img, `{"windows":[]}`, image.Point{}, true, 0)
	obs2.Add(big)
	if evs := probe(t, &lockScreenProber{}, obs2, Scope{Space: s, ConceptID: "de.lock-screen"}); len(evs) == 0 {
		t.Fatal("a big centred text over the desktop was not taken for a lock screen")
	}
}
