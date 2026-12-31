package conceptspace

import (
	"context"
	"fmt"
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

var wdFontOnce struct {
	sync.Once
	raw []byte
}

// wdFontBytes is a real sans font to paint readable dialog text with (the
// letter reader must read text it did not draw with its own font); nil when
// the machine has none.
func wdFontBytes() []byte {
	wdFontOnce.Do(func() {
		for _, p := range []string{
			"/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
			"/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
			"/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
		} {
			if b, err := os.ReadFile(p); err == nil && len(b) > 0 {
				wdFontOnce.raw = b
				return
			}
		}
	})
	return wdFontOnce.raw
}

// drawWDText paints a line of text on the fake desktop with a real font.
func drawWDText(img *image.RGBA, px int, text string, x, y int) Rect {
	raw := wdFontBytes()
	if raw == nil {
		return Rect{}
	}
	f, err := opentype.Parse(raw)
	if err != nil {
		return Rect{}
	}
	face, err := opentype.NewFace(f, &opentype.FaceOptions{Size: float64(px), DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		return Rect{}
	}
	defer face.Close()
	adv := face.Metrics().Ascent.Ceil()
	d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(color.RGBA{20, 20, 20, 255})}
	d.Dot = fixed.P(x, y+adv)
	d.DrawString(text)
	m := d.MeasureString(text)
	return Rect{X0: x - 2, Y0: y, X1: x + m.Ceil() + 2, Y1: y + face.Metrics().Height.Ceil() + 6}
}

// The words a close-confirmation dialog shows are read as its positive and
// negative answers: "Close Window"/"Close"/"Quit" are the positive answer,
// "Cancel"/"Keep"/"No" the negative one, and "Do not ask me again" is never
// an answer.
func TestCloseDialogCaptionReading(t *testing.T) {
	for _, s := range []string{"Close Window", "Close", "close", "&Close", "Quit", "Yes", "Close anyway", "Close without saving"} {
		if !confirmPositiveLabel(s) {
			t.Errorf("%q should read as the positive answer", s)
		}
	}
	for _, s := range []string{"Cancel", "cancel", "Keep", "No", "Don't close", "Not now", "Do not ask me again", "Don't ask me again", "There is still a process running.", "Close window? There is still a process running."} {
		if confirmPositiveLabel(s) {
			t.Errorf("%q must not read as the positive answer", s)
		}
	}
	for _, s := range []string{"Cancel", "Keep", "No", "No, go back", "Don't"} {
		if !confirmNegativeLabel(normLabelText(s)) {
			t.Errorf("%q should read as the negative answer", s)
		}
	}
}

// A terminal whose program still has work running puts up its own close
// confirmation dialog ("Warning: Close window? There is still a process
// running. [Cancel] [Close Window]"). "close all" answers the dialog with its
// positive button — never Cancel, never the dialog's own close button — and
// both the terminal and its dialog end up closed.
func TestCloseAllConfirmsTheProgramsCloseDialog(t *testing.T) {
	setWaitScale(t, 0.15) // the fake desktop answers at once: only waits are shortened
	if wdFontBytes() == nil {
		t.Skip("no sans font to render the dialog text")
	}
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	term := d.add(&wdWin{id: 201, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{100, 100, 800, 600}, confirmClose: true})
	calc := d.add(&wdWin{id: 202, title: "calculator", class: "Galculator", instance: "galculator",
		rect: Rect{900, 300, 1250, 700}, active: true})
	rep, act, r := runWD(t, d, "close all")
	if rep.status != executionengine.StatusCompleted {
		var notes []string
		for _, e := range r.Episode().Timeline {
			if e.Type == "act" || e.Type == "judge" || e.Type == "broken" || e.Type == "completed" || e.Type == "mistake" {
				notes = append(notes, e.Type+": "+e.Note)
			}
		}
		var ws []string
		for _, wn := range d.wins {
			ws = append(ws, fmt.Sprintf("{id:%d title:%q dialogOf:%d rect:%v active:%v}", wn.id, wn.title, wn.dialogOf, wn.rect, wn.active))
		}
		t.Fatalf("status = %q (%q) wins=%v dialogClicks=%v\ntimeline: %s", rep.status, rep.detail, ws, d.dialogClicks, strings.Join(notes, "\n  "))
	}
	for _, id := range []uint32{term.id, calc.id} {
		if d.byID(id) != nil {
			t.Fatalf("window %d is still open: %+v (detail %q)", id, d.wins, rep.detail)
		}
	}
	for _, w := range d.wins {
		if w.dialogOf != 0 {
			t.Fatalf("the close dialog is still open: %+v (detail %q)", w, rep.detail)
		}
	}
	var positive, cancel bool
	for _, c := range d.dialogClicks {
		switch {
		case c == "Close Window":
			positive = true
		case strings.Contains(strings.ToLower(c), "cancel") || c == "(dialog close)":
			cancel = true
		}
	}
	if !positive {
		t.Fatalf("the dialog's positive button was never clicked: dialogClicks=%v (detail %q)", d.dialogClicks, rep.detail)
	}
	if cancel {
		t.Fatalf("the dialog was cancelled instead of confirmed: dialogClicks=%v (detail %q)", d.dialogClicks, rep.detail)
	}
	if len(visibleAppWindowsFromJSON(t, d.windowsJSON())) != 0 {
		t.Fatalf("application windows remain in the window manager's list")
	}
	_ = act
	_ = r
}

// "close the terminal" on a terminal that asks to confirm its close: the
// dialog is answered with its positive button and the terminal closes.
func TestCloseTerminalConfirmsItsCloseDialog(t *testing.T) {
	setWaitScale(t, 0.15) // the fake desktop answers at once: only waits are shortened
	if wdFontBytes() == nil {
		t.Skip("no sans font to render the dialog text")
	}
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	term := d.add(&wdWin{id: 211, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{100, 100, 800, 600}, confirmClose: true, active: true})
	other := d.add(&wdWin{id: 212, title: "calculator", class: "Galculator", instance: "galculator", rect: Rect{900, 300, 1250, 700}})
	rep, _, _ := runWD(t, d, "close the terminal")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if d.byID(term.id) != nil {
		t.Fatalf("the terminal is still open: %+v (detail %q)", d.wins, rep.detail)
	}
	if d.byID(other.id) == nil {
		t.Fatalf("the calculator (another program) was closed: %+v", d.wins)
	}
	found := false
	for _, c := range d.dialogClicks {
		if c == "Close Window" {
			found = true
		}
		if strings.Contains(strings.ToLower(c), "cancel") {
			t.Fatalf("the dialog was cancelled: %v", d.dialogClicks)
		}
	}
	if !found {
		t.Fatalf("the close dialog's positive button was not clicked: %v (detail %q)", d.dialogClicks, rep.detail)
	}
}

// The program's own close-confirmation dialog is part of the window it asks
// about: the remaining-windows check counts the pair as one window, not two.
func TestRemainingWindowsCountsTheConfirmDialogAsPartOfItsWindow(t *testing.T) {
	if wdFontBytes() == nil {
		t.Skip("no sans font to render the dialog text")
	}
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	term := d.add(&wdWin{id: 221, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{100, 100, 800, 600}, confirmClose: true, active: true})
	d.openCloseDialog(term)
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, TaskID: "rem", Request: "close all", NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond})
	obs := r.observe(context.Background(), true)
	if n := len(visibleAppWindowsFromJSON(t, d.windowsJSON())); n != 2 {
		t.Fatalf("the fake desktop should list the terminal and its dialog, got %d", n)
	}
	res := &Resolution{ConceptID: "display", ActionID: "act.close", ActOn: "display"}
	if n := r.remainingWindows(context.Background(), obs, res, "", ""); n != 1 {
		t.Fatalf("remaining windows = %d, want 1 (the dialog is part of the terminal it asks about)", n)
	}
	resT := &Resolution{ConceptID: "desktop.terminal", ActionID: "act.close", ActOn: "desktop.terminal"}
	if n := r.remainingWindows(context.Background(), obs, resT, "desktop.terminal", ""); n != 1 {
		t.Fatalf("remaining terminal windows = %d, want 1 (not the dialog as a second one)", n)
	}
	// With the terminal closed the dialog alone is still one thing open — never
	// reported as nothing left while a dialog stands on screen.
	d.remove(term.id)
	obs2 := r.observe(context.Background(), true)
	if n := r.remainingWindows(context.Background(), obs2, res, "", ""); n != 1 {
		t.Fatalf("remaining windows with only the dialog = %d, want 1", n)
	}
}
