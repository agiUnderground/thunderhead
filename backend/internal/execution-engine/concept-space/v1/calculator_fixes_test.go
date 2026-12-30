package conceptspace

import (
	"context"
	"image"
	"image/color"
	"os"
	"strings"
	"sync"
	"testing"
	"time"

	"golang.org/x/image/font"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"
	executionengine "thunderhead/internal/execution-engine"
)

type colorRGBA = color.RGBA

// ---- calculator open / close accounting -------------------------------------

// calcActuator drives a fakeDesktop for the calculator tests: a launch
// command may add a window (onRun), a click may close one (fakeDesktop), and
// every action is recorded for the assertions.
type calcActuator struct {
	fakeActuator
	d       *fakeDesktop
	onRun   func(cmd string)
	onClick func(x, y int)
}

func (a *calcActuator) Click(ctx context.Context, x, y int) error {
	_ = a.fakeActuator.Click(ctx, x, y)
	if a.d != nil {
		a.d.onClick(x, y)
	}
	if a.onClick != nil {
		a.onClick(x, y)
	}
	return nil
}

func (a *calcActuator) Run(ctx context.Context, command string) error {
	_ = a.fakeActuator.Run(ctx, command)
	if a.d != nil {
		a.d.onCommand(command)
	}
	if a.onRun != nil {
		a.onRun(command)
	}
	return nil
}

func (a *calcActuator) RunSync(ctx context.Context, command string) error {
	return a.Run(ctx, command)
}

// calcLaunchActuator adds one calculator window each time a program that
// opens a calculator is started.
func calcLaunchActuator(d *fakeDesktop) *calcActuator {
	var mu sync.Mutex
	next := 0
	return &calcActuator{d: d, onRun: func(cmd string) {
		if !strings.Contains(cmd, "calc") {
			return
		}
		mu.Lock()
		defer mu.Unlock()
		next++
		d.wins = append(d.wins, &closeWin{id: 100 + next, title: "Calculator", class: "XCalc", instance: "xcalc", rect: Rect{700, 300, 900, 600}})
	}}
}

// runCalcRequest runs a request against a fake desktop whose windows are d.
func runCalcRequest(t *testing.T, d *fakeDesktop, act *calcActuator, request string) (*fakeReporter, *Runner) {
	t.Helper()
	s := newTestSpace(t)
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "calc-test", Request: request, Reporter: rep, Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond,
		MaxTime: 120 * time.Second,
	})
	_ = r.Run(context.Background())
	return rep, r
}

func calcWins(d *fakeDesktop) int {
	n := 0
	for _, w := range d.wins {
		if w.class == "XCalc" || strings.Contains(strings.ToLower(w.title), "calculator") {
			n++
		}
	}
	return n
}

// A calculator window is recognized by the window manager's word
// (app.calculator), not only its twin desktop.calculator: the twin's alias
// list is the same ("calculator", "xcalc", "kcalc" …) and it must not take
// the window away from the program the request names.
func TestProgramNamedByPrefersTheSpecificTwin(t *testing.T) {
	s := newTestSpace(t)
	w := x11Window{Title: "Calculator", Class: "XCalc", Instance: "xcalc"}
	if got := programNamedBy(s.graph, w); got != "app.calculator" {
		t.Fatalf("programNamedBy(XCalc) = %q, want app.calculator", got)
	}
	// The window is a window of app.calculator by the window manager's own
	// list, without any pixel recognition of its parts.
	obs := s.NewObservation(newSynthScreen(1920, 1080).withPanel().withWindow(Rect{700, 300, 900, 600}).img,
		`{"windows":[{"id":42,"title":"Calculator","class":"XCalc","instance":"xcalc","type":"normal","state":[],"x":700,"y":300,"width":200,"height":300}]}`, image.Point{}, false, 0)
	insts := s.NewEvaluator(obs).EvaluateDirect(context.Background(), "app.calculator", 12)
	if len(insts) == 0 || !insts[0].Identified {
		t.Fatalf("EvaluateDirect(app.calculator) on an XCalc window = %+v, want identified", insts)
	}
}

// "open calculator" with a calculator window already on screen opens nothing:
// it is already so. Starting the program again left a second (and a fifth)
// instance behind for a user who asked once.
func TestOpenCalculatorWhenAlreadyOpenOpensNothing(t *testing.T) {
	d := &fakeDesktop{wins: []*closeWin{
		{id: 1, title: "Calculator", class: "XCalc", instance: "xcalc", rect: Rect{700, 300, 900, 600}},
	}}
	act := calcLaunchActuator(d)
	rep, _ := runCalcRequest(t, d, act, "open calculator")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if !strings.Contains(strings.ToLower(rep.detail), "already so") {
		t.Fatalf("detail = %q, want 'already so'", rep.detail)
	}
	if len(act.commands) != 0 {
		t.Fatalf("started the calculator again although it was open: commands = %v", act.commands)
	}
	if n := calcWins(d); n != 1 {
		t.Fatalf("calculator windows = %d, want the one that was there", n)
	}
}

// A calculator that appears only after the verification window has passed is
// not launched a second time: the window is the goal reached.
func TestOpenCalculatorDoesNotRelaunchWhenTheWindowIsLate(t *testing.T) {
	d := &fakeDesktop{}
	act := calcLaunchActuator(d)
	s := newTestSpace(t)
	// One verification window short enough to miss the window once.
	for _, e := range s.graph.Out("app.calculator", RelExpect) {
		if e.To == CWindow {
			e.Meta["minMs"], e.Meta["maxMs"] = 5, 30
		}
	}
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "late-calc", Request: "open calculator", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond,
		MaxTime: 10 * time.Second,
	})
	// The window manager lists the launched window only on the second look
	// after the launch (the first look, the verification poll, sees the
	// launch too early; the look that follows the missed verification finds
	// it) — a cold start slower than the verification window.
	launches := 0
	baseWin := act.onRun
	act.onRun = func(cmd string) {
		baseWin(cmd)
		launches++
	}
	var mu sync.Mutex
	looks := 0
	winFn := func(ctx context.Context) (string, error) {
		mu.Lock()
		defer mu.Unlock()
		looks++
		if launches == 0 {
			return `{"windows":[]}`, nil
		}
		// The window appears a couple of looks after the launch: the
		// verification poll sees nothing yet.
		if looks < 3 {
			return `{"windows":[]}`, nil
		}
		return d.windowsJSON(), nil
	}
	r.deps.Windows = winFn
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open calculator: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if launches != 1 {
		t.Fatalf("launched %d time(s), want the calculator started once (commands %v)", launches, act.commands)
	}
	if n := calcWins(d); n != 1 {
		t.Fatalf("calculator windows = %d, want 1", n)
	}
}

// "open 2 calculators" is two calculators open in all: with one already
// open, one more is started — never two more.
func TestOpenTwoCalculatorsCountsTheOneAlreadyOpen(t *testing.T) {
	d := &fakeDesktop{wins: []*closeWin{
		{id: 1, title: "Calculator", class: "XCalc", instance: "xcalc", rect: Rect{600, 300, 800, 600}},
	}}
	act := calcLaunchActuator(d)
	rep, _ := runCalcRequest(t, d, act, "open 2 calculators")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if launches := len(act.commands); launches != 1 {
		t.Fatalf("ran %d launch command(s) %v, want 1 (one calculator was already open)", launches, act.commands)
	}
	if n := calcWins(d); n != 2 {
		t.Fatalf("calculator windows = %d, want 2", n)
	}
}

// "close 4 instances of calculator" with five open closes exactly four and
// leaves one — even when the instances lie exactly on one another (as the
// four opened one after the other do). It used to close all five while
// counting two.
func TestCloseFourOfFiveCalculatorInstancesLeavesOne(t *testing.T) {
	stack := Rect{789, 365, 1130, 742}
	d := &fakeDesktop{wins: []*closeWin{
		{id: 14, title: "Calculator", class: "XCalc", instance: "xcalc", rect: Rect{0, 27, 1920, 1053}},
		{id: 10, title: "Calculator", class: "XCalc", instance: "xcalc", rect: stack},
		{id: 11, title: "Calculator", class: "XCalc", instance: "xcalc", rect: stack},
		{id: 12, title: "Calculator", class: "XCalc", instance: "xcalc", rect: stack},
		{id: 13, title: "Calculator", class: "XCalc", instance: "xcalc", rect: stack},
	}}
	act := calcLaunchActuator(d)
	rep, _ := runCalcRequest(t, d, act, "close 4 instances of calculator")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	left := 0
	for _, w := range d.wins {
		if strings.Contains(w.class, "XCalc") {
			left++
		}
	}
	if left != 1 {
		t.Fatalf("%d calculator window(s) still open, want exactly 1 (windows %+v, detail %q)", left, d.wins, rep.detail)
	}
	if !strings.Contains(rep.detail, "4 window(s)") {
		t.Fatalf("detail = %q, want it to report the 4 windows closed", rep.detail)
	}
}

// The same with the five instances at different places (no stacking): four
// are closed and one is left, never all.
func TestCloseFourOfFiveSeparateCalculatorInstancesLeavesOne(t *testing.T) {
	d := &fakeDesktop{wins: []*closeWin{
		{id: 1, title: "Calculator", class: "XCalc", instance: "xcalc", rect: Rect{80, 80, 380, 460}},
		{id: 2, title: "Calculator", class: "XCalc", instance: "xcalc", rect: Rect{480, 80, 780, 460}},
		{id: 3, title: "Calculator", class: "XCalc", instance: "xcalc", rect: Rect{880, 80, 1180, 460}},
		{id: 4, title: "Calculator", class: "XCalc", instance: "xcalc", rect: Rect{80, 560, 380, 940}},
		{id: 5, title: "Calculator", class: "XCalc", instance: "xcalc", rect: Rect{480, 560, 780, 940}},
	}}
	act := calcLaunchActuator(d)
	rep, _ := runCloseRequestWithActuator(t, d, act, "close 4 instances of calculator")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if n := calcWins(d); n != 1 {
		msgs := make([]string, 0, len(d.wins))
		for _, w := range d.wins {
			msgs = append(msgs, w.title)
		}
		t.Fatalf("%d calculator window(s) still open, want 1 (%v, detail %q)", n, msgs, rep.detail)
	}
}

// The close path with a chosen actuator (same fake desktop, test-built act).
func runCloseRequestWithActuator(t *testing.T, d *fakeDesktop, act *calcActuator, request string) (*fakeReporter, *Runner) {
	t.Helper()
	s := newTestSpace(t)
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "calc-close", Request: request, Reporter: rep, Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond,
		MaxTime: 120 * time.Second,
	})
	_ = r.Run(context.Background())
	return rep, r
}

// Opening a calculator does not maximize its window: a calculator is a small
// utility a person leaves at the size it opens at (the human-observer stage
// that maximizes a browser must not touch it).
func TestOpenCalculatorIsNotMaximized(t *testing.T) {
	var act *fakeActuator
	windows := func(ctx context.Context) (string, error) {
		if act == nil || len(act.commands) == 0 {
			return `{"windows":[]}`, nil
		}
		return `{"windows":[{"id":7,"title":"Calculator","class":"XCalc","instance":"xcalc","type":"normal","state":[],"x":700,"y":300,"width":300,"height":400}]}`, nil
	}
	s := newTestSpace(t)
	before := newSynthScreen(1920, 1080).withPanel().img
	after := newSynthScreen(1920, 1080).withPanel().withWindow(Rect{700, 300, 1000, 700}).img
	a := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{before, after}}
	a.advance = src.advance
	r := NewRunner(RunnerDeps{Space: s, TaskID: "calc-max", Request: "open calculator", Reporter: rep, Actuator: a, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 10 * time.Second})
	act = a
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open calculator: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s)", rep.status, rep.detail)
	}
	if len(a.clicks) != 0 {
		t.Fatalf("the calculator window was clicked (maximized?): clicks = %v", a.clicks)
	}
	found := false
	for _, ev := range r.Episode().Timeline {
		if ev.Type == "judge" && strings.Contains(ev.Note, "small utility") {
			found = true
		}
	}
	if !found {
		t.Fatalf("the human-observer stage did not leave the calculator at its opened size: %+v", r.Episode().Timeline)
	}
}

// ---- "open calc and calc how much 5 * 5" -----------------------------------

func TestCalcClauseSplitsFromOpenCalc(t *testing.T) {
	cases := map[string][]string{
		"open calc and calc how much 5 * 5":          {"open calc", "calc how much 5 * 5"},
		"open calculator and calculate 5 + 5":        {"open calculator", "calculate 5 + 5"},
		"open calc then how much is 5 times 5":       {"open calc", "how much is 5 times 5"},
		"open calculator and how much 5 * 5":         {"open calculator", "how much 5 * 5"},
		"open calculator and calc how much is 5 * 5": {"open calculator", "calc how much is 5 * 5"},
	}
	for text, want := range cases {
		got := Clauses(text)
		if len(got) != len(want) {
			t.Errorf("Clauses(%q) = %q, want %q", text, got, want)
			continue
		}
		for i := range want {
			if got[i] != want[i] {
				t.Errorf("Clauses(%q)[%d] = %q, want %q", text, i, got[i], want[i])
			}
		}
	}
}

func TestCalcExprVariants(t *testing.T) {
	yes := map[string]string{
		"calculate 5 + 5":             "5+5",
		"calc how much 5 * 5":         "5*5",
		"calc how much is 5 * 5":      "5*5",
		"how much is 5 * 5":           "5*5",
		"how much 5 * 5":              "5*5",
		"calculate how much is 5 * 5": "5*5",
		"how much is 5 times 5":       "5*5",
		"how much is 12 / 3":          "12/3",
		"what is 12 / 3":              "12/3",
		"press 4 + 4":                 "4+4",
		"how much is 5 * 5?":          "5*5",
	}
	for in, want := range yes {
		got, ok := calcExpr(in)
		if !ok || got != want {
			t.Errorf("calcExpr(%q) = %q, %v; want %q, true", in, got, ok, want)
		}
	}
	for _, in := range []string{
		"open calc", "open calculator", "open 3 calculators", "how much does the calculator cost",
		"calculate the area of 5 x 5", "change background to random color", "how much is it",
	} {
		if got, ok := calcExpr(in); ok {
			t.Errorf("calcExpr(%q) = %q, true; want false", in, got)
		}
	}
}

// drawCalcScreen draws a calculator window with a display reading `display`
// and a dark keypad under it, so the display's light box is found where it
// is and the digits read back as drawn.
func drawCalcScreen(t *testing.T, display string) (image.Image, Rect, Rect) {
	t.Helper()
	win := Rect{700, 300, 1100, 800}
	base := newSynthScreen(1920, 1080).withPanel().withWindow(win)
	img := base.img
	fill := func(r Rect, c colorRGBA) {
		for y := max(0, r.Y0); y < min(img.Bounds().Dy(), r.Y1); y++ {
			for x := max(0, r.X0); x < min(img.Bounds().Dx(), r.X1); x++ {
				img.SetRGBA(x, y, c)
			}
		}
	}
	dark := colorRGBA{R: 0x30, G: 0x30, B: 0x30, A: 0xff}
	white := colorRGBA{R: 0xff, G: 0xff, B: 0xff, A: 0xff}
	// Dark margin inside the window, a white display box, a dark keypad.
	fill(Rect{win.X0 + 2, win.Y0 + 34, win.X1 - 2, win.Y1 - 2}, dark)
	disp := Rect{win.X0 + 20, win.Y0 + 50, win.X1 - 20, win.Y0 + 150}
	fill(disp, white)
	// The keys: dark blocks so the display's light box ends at its border.
	for row := 0; row < 4; row++ {
		for col := 0; col < 4; col++ {
			x0 := win.X0 + 20 + col*95
			y0 := win.Y0 + 170 + row*80
			fill(Rect{x0, y0, x0 + 80, y0 + 65}, colorRGBA{R: 0x90, G: 0x90, B: 0x90, A: 0xff})
		}
	}
	drawCalcDigits(t, img, disp, display)
	return img, win, disp
}

// drawCalcDigits writes a number right-aligned in a display box with the
// installed DejaVu font (skipping when the font is not installed).
func drawCalcDigits(t *testing.T, img *image.RGBA, disp Rect, text string) {
	t.Helper()
	raw := fontFile(t, "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")
	f, err := opentype.Parse(raw)
	if err != nil {
		t.Fatal(err)
	}
	face, err := opentype.NewFace(f, &opentype.FaceOptions{Size: 30, DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		t.Fatal(err)
	}
	defer face.Close()
	d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(color.Black)}
	w := d.MeasureString(text).Ceil()
	x := disp.X1 - 16 - w
	if x < disp.X0+8 {
		x = disp.X0 + 8
	}
	ascent := face.Metrics().Ascent.Ceil()
	baseline := disp.Y0 + (disp.H()+ascent*2/3)/2
	d.Dot = fixed.P(x, baseline)
	d.DrawString(text)
}

// A fake Session that reads and acts on a synthetic desktop, and records the
// input a calculation sends.
type calcTestSession struct {
	mu      sync.Mutex
	img     func() image.Image
	wins    func() string
	act     *calcActuator
	cursorX int
	cursorY int
}

func (s *calcTestSession) CaptureScreenshot(ctx context.Context) (image.Image, error) {
	return s.img(), nil
}
func (s *calcTestSession) CursorPosition() (int, int) { return s.cursorX, s.cursorY }
func (s *calcTestSession) CursorPositionJSON() (string, error) {
	return `{"x":0,"y":0}`, nil
}
func (s *calcTestSession) WindowsJSON(ctx context.Context) (string, error) { return s.wins(), nil }
func (s *calcTestSession) PrepareArtifactsDir(taskID string) (string, error) {
	return os.MkdirTemp("", "calc-session-*")
}
func (s *calcTestSession) TaskActuator() Actuator { return s.act }

// "open calc and calc how much 5 * 5" is two steps: the calculator is opened
// (here already on screen, so nothing is started) and the calculation is done
// on that calculator: the display reads 25 and the task ends completed.
func TestOpenCalcAndCalcHowMuchFiveTimesFive(t *testing.T) {
	img, win, _ := drawCalcScreen(t, "25")
	winRect := win
	winsJSON := func() string {
		return `{"windows":[{"id":42,"title":"Calculator","class":"XCalc","instance":"xcalc","type":"normal","state":[],"x":` +
			itoa(winRect.X0) + `,"y":` + itoa(winRect.Y0) + `,"width":` + itoa(winRect.W()) + `,"height":` + itoa(winRect.H()) + `}]}`
	}
	act := &calcActuator{}
	sess := &calcTestSession{
		img:  func() image.Image { return img },
		wins: winsJSON,
		act:  act,
	}
	s := newTestSpace(t)
	SetDefault(s)
	defer SetDefault(nil)
	defer s.StopCrashWatch()

	rep := &fakeReporter{}
	task := &executionengine.Task{ID: "calc-chain", Message: "open calc and calc how much 5 * 5"}
	if err := (Engine{}).Run(context.Background(), task, &executionengine.Dependencies{Reporter: rep, Session: sess}); err != nil {
		t.Fatalf("task failed: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if !strings.Contains(rep.detail, "25") {
		t.Fatalf("detail = %q, want the result 25 on the calculator's display", rep.detail)
	}
	// The calculation was done on the calculator, by keys or by keyboard.
	if len(act.clicks)+len(act.commands) == 0 {
		t.Fatalf("nothing was sent to the calculator: clicks=%v commands=%v", act.clicks, act.commands)
	}
}

// The galculator window as it is on screen: the menu bar ("File Edit View
// Calculator Help") is read as one label; the display box lies below it and
// the number on it is read from there (a menubar read as separate labels
// used to leave the box over the menu row, so the result read the menu
// names back instead of the number).
func TestGalculatorDisplayBoxBelowMenuBar(t *testing.T) {
	img := loadGalculator(t)
	s := newTestSpace(t)
	wins := `{"windows":[{"id":42,"title":"galculator","class":"Galculator","instance":"galculator","type":"normal","state":[],"x":795,"y":369,"width":333,"height":377}]}`
	obs := s.NewObservation(img, wins, image.Point{}, false, 0)
	obs.ReadText = true
	ctx := context.Background()
	for _, cid := range []string{"desktop.calculator", "desktop.label", "calc.display"} {
		if err := s.ensureEvidence(ctx, obs, cid, 0); err != nil {
			t.Fatal(err)
		}
	}
	r := NewRunner(RunnerDeps{Space: s})
	disp := r.calcDisplay(obs)
	if got := readDisplay(obs, disp); got != "0" {
		t.Fatalf("the display at %v reads %q, want 0 (the number on the galculator display)", disp, got)
	}
	if disp.H() > 120 || disp.W() < 200 {
		t.Fatalf("display box %v is not the display (the upper light box under the menu bar)", disp)
	}
}
