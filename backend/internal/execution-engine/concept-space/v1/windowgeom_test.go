package conceptspace

import (
	"context"
	"encoding/json"
	"fmt"
	"image"
	"regexp"
	"strconv"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- A fake desktop with real window-manager behaviour ---------------------------

// wdWin is one window of the fake desktop: the window manager's record of
// it (frame geometry, maximized state, minimum size) and what its pixels
// look like.
type wdWin struct {
	id           uint32
	title        string
	class        string
	instance     string
	rect         Rect
	maximized    bool
	fullscreen   bool
	minimized    bool
	saved        Rect // the frame before maximizing
	minW, minH   int  // the window manager's minimum frame size
	active       bool
	stackRank    int
	noButtons    bool       // the header is drawn without window buttons (unfocused theme)
	confirmClose bool       // closing it raises the program's own confirmation dialog first
	saveDialog   string     // closing it raises the editor's "Save changes?" dialog (the document's name as shown: "Untitled 1", "notes.txt")
	crashDialog  bool       // a crash reporter: its Close button closes it, Restart/Send do not
	kind         string     // the window manager's type ("normal" when empty; "dialog" for a dialog)
	dialogOf     uint32     // for a dialog window: the id of the window it asks about
	desktop      int        // virtual desktop the window is on (0-based)
	texts        []wdText   // readable text lines drawn on the window (a dialog's words)
	buttons      []wdButton // readable buttons drawn on the window (a dialog's answers)
}

// wdText is a line of text drawn on a fake window (read by the letter reader).
type wdText struct {
	text string
	x, y int
}

// wdButton is a button drawn on a fake window with a readable caption.
type wdButton struct {
	label    string
	rect     Rect
	positive bool
}

type wdDesktop struct {
	wins         []*wdWin
	docks        []Rect // panel/dock windows the window manager lists (e.g. a bottom taskbar)
	w, h         int
	topPanelH    int
	dialogClicks []string // captions of the dialog buttons clicked, in order
	curDesktop   int      // the virtual desktop shown now (0-based)
	ndesktops    int      // how many virtual desktops exist (0: four)
}

func newWD() *wdDesktop { return &wdDesktop{w: 1920, h: 1080, topPanelH: 27} }

func (d *wdDesktop) add(w *wdWin) *wdWin {
	if w.stackRank == 0 {
		w.stackRank = len(d.wins) + 1
	}
	d.wins = append(d.wins, w)
	return w
}

func (d *wdDesktop) byID(id uint32) *wdWin {
	for _, w := range d.wins {
		if w.id == id {
			return w
		}
	}
	return nil
}

// desktopCount is how many virtual desktops the fake desktop has (four
// unless a test says otherwise).
func (d *wdDesktop) desktopCount() int {
	if d.ndesktops > 0 {
		return d.ndesktops
	}
	return 4
}

func (d *wdDesktop) remove(id uint32) {
	for i, w := range d.wins {
		if w.id == id {
			d.wins = append(d.wins[:i], d.wins[i+1:]...)
			return
		}
	}
}

func (d *wdDesktop) screen() image.Image {
	sc := newSynthScreen(d.w, d.h)
	if d.topPanelH > 0 {
		// the top panel the synth screen draws is 27 px (0..26 panel, 26..27 border)
		sc.withPanel()
	}
	for _, r := range d.docks {
		fill(sc.img, r, panelColor)
	}
	for _, w := range d.wins {
		if w.minimized {
			continue
		}
		drawWDWindow(sc.img, w, d.w, d.h)
	}
	return sc.img
}

func drawWDWindow(img *image.RGBA, w *wdWin, sw, sh int) {
	vis := w.rect.Clamp(sw, sh)
	if vis.Empty() {
		return
	}
	fill(img, vis, windowBody)
	hdr := Rect{X0: vis.X0, Y0: vis.Y0, X1: vis.X1, Y1: min(vis.Y1, vis.Y0+28)}.Clamp(sw, sh)
	if hdr.Area() > 0 {
		fill(img, hdr, windowHeader)
	}
	if raw := wdFontBytes(); raw != nil {
		for _, t := range w.texts {
			drawWDText(img, 18, t.text, t.x, t.y)
		}
		for _, b := range w.buttons {
			fill(img, b.rect, buttonFace)
			drawWDText(img, 15, b.label, b.rect.X0+8, b.rect.Y0+5)
		}
	}
	if w.noButtons {
		return
	}
	// three buttons: minimize, maximize, close (rightmost), as the synth screen draws them
	for i, bx := range []int{w.rect.X1 - 96, w.rect.X1 - 64, w.rect.X1 - 32} {
		br := Rect{X0: bx, Y0: w.rect.Y0 + 2, X1: bx + 28, Y1: w.rect.Y0 + 26}.Clamp(sw, sh)
		if br.Empty() {
			continue
		}
		fill(img, br, buttonFace)
		gx, gy := bx+9, w.rect.Y0+9
		switch i {
		case 0:
			fill(img, Rect{gx, gy + 8, gx + 10, gy + 10}, textDark)
		case 1:
			fill(img, Rect{gx, gy, gx + 10, gy + 2}, textDark)
			fill(img, Rect{gx, gy + 8, gx + 10, gy + 10}, textDark)
			fill(img, Rect{gx, gy, gx + 2, gy + 10}, textDark)
			fill(img, Rect{gx + 8, gy, gx + 10, gy + 10}, textDark)
		default:
			for k := 0; k < 10; k++ {
				fill(img, Rect{gx + k, gy + k, gx + k + 1, gy + k + 1}, textDark)
				fill(img, Rect{gx + 9 - k, gy + k, gx + 10 - k, gy + k + 1}, textDark)
			}
		}
	}
}

func (d *wdDesktop) windowsJSON() string {
	type winJSON struct {
		ID         uint32   `json:"id"`
		Title      string   `json:"title"`
		Class      string   `json:"class"`
		Instance   string   `json:"instance"`
		Type       string   `json:"type"`
		X          int      `json:"x"`
		Y          int      `json:"y"`
		Width      int      `json:"width"`
		Height     int      `json:"height"`
		Visible    bool     `json:"visible"`
		Active     bool     `json:"active"`
		State      []string `json:"state"`
		StackRank  int      `json:"stackRank"`
		Desktop    int      `json:"desktop"`
		Minimized  bool     `json:"-"`
		ScreenOnly bool     `json:"-"`
	}
	out := struct {
		Windows  []winJSON `json:"windows"`
		Desktop  int       `json:"desktop"`
		Desktops int       `json:"desktops"`
	}{Windows: []winJSON{}, Desktop: d.curDesktop, Desktops: d.desktopCount()}
	for _, w := range d.wins {
		state := []string{}
		if w.maximized {
			state = append(state, "_NET_WM_STATE_MAXIMIZED_VERT", "_NET_WM_STATE_MAXIMIZED_HORZ")
		}
		if w.fullscreen {
			state = append(state, "_NET_WM_STATE_FULLSCREEN")
		}
		if w.minimized {
			state = append(state, "_NET_WM_STATE_HIDDEN")
		}
		kind := w.kind
		if kind == "" {
			kind = "normal"
		}
		out.Windows = append(out.Windows, winJSON{
			ID: w.id, Title: w.title, Class: w.class, Instance: w.instance, Type: kind,
			X: w.rect.X0, Y: w.rect.Y0, Width: w.rect.W(), Height: w.rect.H(),
			Visible: !w.minimized, Active: w.active, State: state, StackRank: w.stackRank, Desktop: w.desktop,
		})
	}
	for i, r := range d.docks {
		out.Windows = append(out.Windows, winJSON{
			ID: uint32(90000 + i), Title: "panel", Class: "panel", Instance: "panel", Type: "dock",
			X: r.X0, Y: r.Y0, Width: r.W(), Height: r.H(), Visible: true, StackRank: 50 + i,
		})
	}
	b, _ := json.Marshal(out)
	return string(b)
}

var (
	wdToDesk   = regexp.MustCompile(`wmctrl -i -r 0x([0-9a-fA-F]+) -t (\d+)`)
	wdXdToDesk = regexp.MustCompile(`xdotool set_desktop_for_window (\d+) (\d+)`)
	wdSwitch   = regexp.MustCompile(`wmctrl -s (\d+)`)
	wdXdSwitch = regexp.MustCompile(`xdotool set_desktop (\d+)`)
	wdUnmaxRe  = regexp.MustCompile(`wmctrl -i -r 0x([0-9a-fA-F]+) -b remove,([a-z_,]+)`)
	wdMaxRe    = regexp.MustCompile(`wmctrl -i -r 0x([0-9a-fA-F]+) -b add,maximized_vert,maximized_horz`)
	wdEdgeRe   = regexp.MustCompile(`wmctrl -i -r 0x([0-9a-fA-F]+) -e 0,(-?\d+),(-?\d+),(-?\d+),(-?\d+)`)
	wdActRe    = regexp.MustCompile(`wmctrl -i -a 0x([0-9a-fA-F]+)`)
	wdCloseRe  = regexp.MustCompile(`wmctrl -i -c 0x([0-9a-fA-F]+)`)
	wdXdClose  = regexp.MustCompile(`xdotool windowclose (\d+)`)
	wdXdSize   = regexp.MustCompile(`xdotool windowsize (\d+) (\d+) (\d+)`)
	wdXdMove   = regexp.MustCompile(`xdotool windowmove (\d+) (-?\d+) (-?\d+)`)
)

func (d *wdDesktop) onCommand(cmd string) {
	// Moving a window to another workspace and switching workspaces.
	for _, m := range wdToDesk.FindAllStringSubmatch(cmd, -1) {
		if id, err := strconv.ParseUint(m[1], 16, 32); err == nil {
			if w := d.byID(uint32(id)); w != nil {
				w.desktop, _ = strconv.Atoi(m[2])
			}
		}
	}
	for _, m := range wdXdToDesk.FindAllStringSubmatch(cmd, -1) {
		if id, err := strconv.ParseUint(m[1], 10, 32); err == nil {
			if w := d.byID(uint32(id)); w != nil {
				w.desktop, _ = strconv.Atoi(m[2])
			}
		}
	}
	if m := wdSwitch.FindStringSubmatch(cmd); m != nil {
		d.curDesktop, _ = strconv.Atoi(m[1])
	}
	for _, m := range wdXdSwitch.FindAllStringSubmatch(cmd, -1) {
		d.curDesktop, _ = strconv.Atoi(m[1])
	}
	for _, m := range wdUnmaxRe.FindAllStringSubmatch(cmd, -1) {
		id, _ := strconv.ParseUint(m[1], 16, 32)
		w := d.byID(uint32(id))
		if w == nil {
			continue
		}
		props := "," + m[2] + ","
		was := w.maximized || w.fullscreen
		if strings.Contains(props, ",maximized_vert,") || strings.Contains(props, ",maximized_horz,") {
			w.maximized = false
		}
		if strings.Contains(props, ",fullscreen,") {
			w.fullscreen = false
		}
		if was && !w.maximized && !w.fullscreen && !w.saved.Empty() {
			w.rect = w.saved
		}
	}
	if m := wdMaxRe.FindStringSubmatch(cmd); m != nil {
		if id, err := strconv.ParseUint(m[1], 16, 32); err == nil {
			if w := d.byID(uint32(id)); w != nil && !w.maximized {
				w.saved = w.rect
				w.maximized = true
				w.rect = Rect{X0: 0, Y0: 27, X1: d.w, Y1: d.h - 27}
			}
		}
	}
	if m := wdEdgeRe.FindStringSubmatch(cmd); m != nil {
		if id, err := strconv.ParseUint(m[1], 16, 32); err == nil {
			if w := d.byID(uint32(id)); w != nil {
				x, _ := strconv.Atoi(m[2])
				y, _ := strconv.Atoi(m[3])
				wd, _ := strconv.Atoi(m[4])
				ht, _ := strconv.Atoi(m[5])
				w.maximized, w.fullscreen = false, false
				if w.minW > 0 && wd < w.minW {
					wd = w.minW
				}
				if w.minH > 0 && ht < w.minH {
					ht = w.minH
				}
				w.rect = Rect{X0: x, Y0: y, X1: x + wd, Y1: y + ht}
			}
		}
	} else if m := wdXdSize.FindStringSubmatch(cmd); m != nil {
		if id, err := strconv.Atoi(m[1]); err == nil {
			if w := d.byID(uint32(id)); w != nil {
				wd, _ := strconv.Atoi(m[2])
				ht, _ := strconv.Atoi(m[3])
				w.maximized, w.fullscreen = false, false
				if w.minW > 0 && wd < w.minW {
					wd = w.minW
				}
				if w.minH > 0 && ht < w.minH {
					ht = w.minH
				}
				w.rect.X1, w.rect.Y1 = w.rect.X0+wd, w.rect.Y0+ht
			}
		}
	}
	if m := wdXdMove.FindStringSubmatch(cmd); m != nil {
		if id, err := strconv.Atoi(m[1]); err == nil {
			if w := d.byID(uint32(id)); w != nil {
				x, _ := strconv.Atoi(m[2])
				y, _ := strconv.Atoi(m[3])
				w.rect = Rect{X0: x, Y0: y, X1: x + w.rect.W(), Y1: y + w.rect.H()}
			}
		}
	}
	for _, m := range wdActRe.FindAllStringSubmatch(cmd, -1) {
		if id, err := strconv.ParseUint(m[1], 16, 32); err == nil {
			for _, w := range d.wins {
				if w.id == uint32(id) {
					w.minimized = false // wmctrl -a de-iconifies the window as it activates it
				}
				w.active = w.id == uint32(id)
			}
		}
	}
	if m := wdCloseRe.FindStringSubmatch(cmd); m != nil {
		if id, err := strconv.ParseUint(m[1], 16, 32); err == nil {
			d.closeRequested(uint32(id))
		}
	}
	if m := wdXdClose.FindStringSubmatch(cmd); m != nil {
		if id, err := strconv.Atoi(m[1]); err == nil {
			d.closeRequested(uint32(id))
		}
	}
}

type wdActuator struct {
	fakeActuator
	d *wdDesktop
}

func (a *wdActuator) Click(ctx context.Context, x, y int) error {
	_ = a.fakeActuator.Click(ctx, x, y)
	// a dialog's answer button: the positive one closes the window it asks
	// about; the negative one only closes the dialog (leaves the window open)
	for _, w := range a.d.wins {
		if w.minimized || (w.dialogOf == 0 && !w.crashDialog) {
			continue
		}
		for _, b := range w.buttons {
			if b.rect.ContainsPoint(x, y) {
				a.d.dialogClicks = append(a.d.dialogClicks, b.label)
				if w.crashDialog {
					if b.positive {
						a.d.remove(w.id) // "Close" closes the reporter; Restart/Send do not
					}
					return nil
				}
				comp := w.dialogOf
				a.d.remove(w.id)
				if b.positive {
					a.d.remove(comp)
				}
				return nil
			}
		}
		// the dialog's own close button cancels the close it asks about
		if closeButtonRect(w.rect).Pad(2).ContainsPoint(x, y) {
			a.d.dialogClicks = append(a.d.dialogClicks, "(dialog close)")
			a.d.remove(w.id)
			return nil
		}
	}
	// a click on a window's close button closes it (or raises its own
	// confirmation dialog first, as xfce4-terminal does with a running process)
	for _, w := range a.d.wins {
		if w.minimized || w.noButtons || w.dialogOf != 0 {
			continue
		}
		if closeButtonRect(w.rect).Pad(2).ContainsPoint(x, y) {
			a.d.closeRequested(w.id)
			return nil
		}
	}
	// a click inside a window focuses it
	for _, w := range a.d.wins {
		if w.minimized {
			continue
		}
		if w.rect.ContainsPoint(x, y) {
			for _, o := range a.d.wins {
				o.active = o.id == w.id
			}
			return nil
		}
	}
	return nil
}

// closeRequested closes a window the way the window manager or its own close
// button does: a window with work still running puts up its confirmation
// dialog instead of closing.
func (d *wdDesktop) closeRequested(id uint32) {
	w := d.byID(id)
	if w == nil {
		return
	}
	if w.dialogOf != 0 {
		d.remove(id) // the dialog's own close button cancels it
		return
	}
	if w.confirmClose {
		d.openCloseDialog(w)
		return
	}
	if w.saveDialog != "" {
		d.openSaveDialog(w)
		return
	}
	d.remove(id)
}

// openSaveDialog puts up the editor's "Save changes?" dialog for w, as
// Mousepad does for a modified document: Cancel / Discard Changes / Save.
// Cancel only closes the dialog (the editor stays open with its changes);
// Discard closes the editor; Save writes the file (a named document) and
// closes the editor — for an untitled document the fake has no Save As, so
// Save on an untitled document leaves the dialog up (as a real editor's
// Save As would, waiting for a name).
func (d *wdDesktop) openSaveDialog(w *wdWin) {
	for _, o := range d.wins {
		if o.dialogOf == w.id {
			return
		}
	}
	dlg := Rect{X0: w.rect.X0 + 150, Y0: w.rect.Y0 + 120, X1: w.rect.X0 + 640, Y1: w.rect.Y0 + 330}
	cancel := Rect{X0: dlg.X0 + 60, Y0: dlg.Y1 - 56, X1: dlg.X0 + 160, Y1: dlg.Y1 - 16}
	discard := Rect{X0: dlg.X0 + 180, Y0: dlg.Y1 - 56, X1: dlg.X0 + 340, Y1: dlg.Y1 - 16}
	save := Rect{X0: dlg.X0 + 360, Y0: dlg.Y1 - 56, X1: dlg.X0 + 470, Y1: dlg.Y1 - 16}
	untitled := strings.HasPrefix(strings.ToLower(w.saveDialog), "untitled")
	dw := &wdWin{
		id: 900 + w.id, title: "Save changes?", class: w.class, instance: w.instance, kind: "dialog",
		rect: dlg, dialogOf: w.id, active: true, stackRank: 40,
		texts: []wdText{
			{"Save changes to document \"" + w.saveDialog + "\" before closing?", dlg.X0 + 24, dlg.Y0 + 44},
			{"If you don't save, changes will be permanently lost.", dlg.X0 + 24, dlg.Y0 + 82},
		},
		buttons: []wdButton{
			{label: "Cancel", rect: cancel, positive: false},
			{label: "Discard Changes", rect: discard, positive: true},
			{label: "_Save", rect: save, positive: !untitled},
		},
	}
	d.wins = append(d.wins, dw)
	for _, o := range d.wins {
		o.active = o.id == dw.id
	}
}

// openCloseDialog puts up the program's close-confirmation dialog for w: the
// "Warning" dialog with its "Close window? There is still a process running."
// text and its Cancel / Close Window answers.
func (d *wdDesktop) openCloseDialog(w *wdWin) {
	for _, o := range d.wins {
		if o.dialogOf == w.id {
			return
		}
	}
	dlg := Rect{X0: w.rect.X0 + 150, Y0: w.rect.Y0 + 120, X1: w.rect.X0 + 590, Y1: w.rect.Y0 + 320}
	cancel := Rect{X0: dlg.X0 + 170, Y0: dlg.Y1 - 56, X1: dlg.X0 + 270, Y1: dlg.Y1 - 16}
	closeBtn := Rect{X0: dlg.X0 + 290, Y0: dlg.Y1 - 56, X1: dlg.X0 + 430, Y1: dlg.Y1 - 16}
	dw := &wdWin{
		id: 900 + w.id, title: "Warning", class: w.class, instance: w.instance,
		rect: dlg, dialogOf: w.id, active: true, stackRank: 40,
		texts: []wdText{
			{"Close window?", dlg.X0 + 24, dlg.Y0 + 44},
			{"There is still a process running.", dlg.X0 + 24, dlg.Y0 + 82},
		},
		buttons: []wdButton{
			{label: "Cancel", rect: cancel, positive: false},
			{label: "Close Window", rect: closeBtn, positive: true},
		},
	}
	d.wins = append(d.wins, dw)
	for _, o := range d.wins {
		o.active = o.id == dw.id
	}
}

// TapKey models the window manager's shortcut: Alt+F4 closes the focused window.
func (a *wdActuator) TapKey(ctx context.Context, key string, mods []string) error {
	_ = a.fakeActuator.TapKey(ctx, key, mods)
	if key == "f4" {
		for _, m := range mods {
			if m == "alt" {
				for _, w := range a.d.wins {
					if w.active {
						a.d.closeRequested(w.id)
						return nil
					}
				}
			}
		}
	}
	if key == "enter" {
		// Enter answers the dialog with its default (positive) button
		for _, w := range a.d.wins {
			if w.dialogOf != 0 && w.active {
				a.d.dialogClicks = append(a.d.dialogClicks, "(enter)")
				comp := w.dialogOf
				a.d.remove(w.id)
				a.d.remove(comp)
				return nil
			}
		}
	}
	return nil
}

func (a *wdActuator) RunSync(ctx context.Context, command string) error {
	_ = a.fakeActuator.RunSync(ctx, command)
	a.d.onCommand(command)
	return nil
}

func (a *wdActuator) Run(ctx context.Context, command string) error {
	_ = a.fakeActuator.Run(ctx, command)
	a.d.onCommand(command)
	return nil
}

func runWD(t *testing.T, d *wdDesktop, request string) (*fakeReporter, *wdActuator, *Runner) {
	t.Helper()
	s := newTestSpace(t)
	act := &wdActuator{fakeActuator: fakeActuator{}, d: d}
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "wd", Request: request, Reporter: rep, Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond,
		MaxTime: 120 * time.Second,
	})
	_ = r.Run(context.Background())
	return rep, act, r
}

// ---- Work area & destination geometry --------------------------------------------

func TestWorkAreaExcludesPanels(t *testing.T) {
	s := newTestSpace(t)
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}} // 48 px bottom taskbar
	d.add(&wdWin{id: 1, title: "Browser", class: "firefox", instance: "Navigator", rect: Rect{200, 120, 1200, 800}})
	r := NewRunner(RunnerDeps{Space: s, TaskID: "wa", Request: "x", NoSentinel: true,
		Capture: func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows: func(ctx context.Context) (string, error) { return d.windowsJSON(), nil }})
	obs := r.observe(context.Background(), true)
	work := desktopWorkArea(obs)
	if work.X0 != 0 || work.Y0 < 26 || work.Y0 > 27 || work.X1 != 1920 || work.Y1 > 1032 || work.Y1 < 1028 {
		t.Fatalf("work area = %v, want the screen minus the 27px top panel and the 48px bottom taskbar", work)
	}
}

func TestPlaceTargetCornerStaysInsideWorkArea(t *testing.T) {
	work := Rect{0, 27, 1920, 1032}
	cur := Rect{700, 400, 1100, 700} // 400x300
	res := &Resolution{ActionID: "act.move", Params: map[string]any{"corner": "bottom-left"}}
	got, err := placeTarget(res, Plan{}, cur, work)
	if err != nil {
		t.Fatalf("placeTarget: %v", err)
	}
	if got.W() != cur.W() || got.H() != cur.H() {
		t.Fatalf("move changed the size: %v", got)
	}
	if got.X0 < work.X0 || got.Y0 < work.Y0 || got.X1 > work.X1 || got.Y1 > work.Y1 {
		t.Fatalf("bottom-left window %v is not whole inside the work area %v", got, work)
	}
	if got.X0 > work.X0+40 || got.Y1 < work.Y1-40 {
		t.Fatalf("bottom-left window %v is not near the bottom-left of %v", got, work)
	}
	// Every corner, edge and the centre keeps the window whole in the work area.
	for _, corner := range []string{"top-left", "top-right", "bottom-right", "center", "left-center", "right-center", "top-center", "bottom-center"} {
		res := &Resolution{ActionID: "act.move", Params: map[string]any{"corner": corner}}
		got, err := placeTarget(res, Plan{}, cur, work)
		if err != nil && got == cur {
			continue
		}
		if got.X0 < work.X0 || got.Y0 < work.Y0 || got.X1 > work.X1 || got.Y1 > work.Y1 {
			t.Fatalf("corner %s put the window at %v, outside the work area %v", corner, got, work)
		}
	}
}

func TestPlaceTargetClampsOversizedWindow(t *testing.T) {
	work := Rect{0, 27, 1920, 1032}
	cur := Rect{100, 100, 1900, 1000} // 1800x900
	res := &Resolution{ActionID: "act.move", Params: map[string]any{"corner": "bottom-right"}}
	got, err := placeTarget(res, Plan{}, cur, work)
	if err != nil {
		t.Fatalf("placeTarget: %v", err)
	}
	// the margin cannot push it past the work area: top-left clamped
	if got.X1 > work.X1 || got.Y1 > work.Y1 {
		t.Fatalf("window %v overflows the work area %v", got, work)
	}
}

func TestPlaceTargetCenterAndResize(t *testing.T) {
	work := Rect{0, 27, 1920, 1032}
	cur := Rect{100, 100, 500, 400} // 400x300
	got, err := placeTarget(&Resolution{ActionID: "act.center", Params: map[string]any{"where": "center"}}, Plan{Params: map[string]any{"corner": "center"}}, cur, work)
	if err != nil {
		t.Fatalf("center: %v", err)
	}
	if abs64(got.W()-400) > 1 || abs64(got.H()-300) > 1 {
		t.Fatalf("centering changed the size: %v", got)
	}
	wx, wy := work.X0+(work.W()-400)/2, work.Y0+(work.H()-300)/2
	if abs64(got.X0-wx) > 2 || abs64(got.Y0-wy) > 2 {
		t.Fatalf("centered at %v, want (%d,%d)", got, wx, wy)
	}
	for _, corner := range []string{"top-left", "top-right", "bottom-left", "bottom-right", "center", "top-center", "bottom-center", "left-center", "right-center"} {
		got, err := placeTarget(&Resolution{ActionID: "act.move", Params: map[string]any{"corner": corner}}, Plan{}, cur, work)
		if err != nil {
			t.Fatalf("%s: %v", corner, err)
		}
		if got.X0 < work.X0 || got.Y0 < work.Y0 || got.X1 > work.X1 || got.Y1 > work.Y1 {
			t.Fatalf("%s placed the window at %v, outside the work area %v", corner, got, work)
		}
	}
	// resize to 100x100: the size asked, at the same place
	got, err = placeTarget(&Resolution{ActionID: "act.resize", Params: map[string]any{"width": 100, "height": 100}}, Plan{Params: map[string]any{"grab": "bottom-right"}}, cur, work)
	if err != nil {
		t.Fatalf("resize: %v", err)
	}
	if got.W() != 100 || got.H() != 100 {
		t.Fatalf("resize target %v, want 100x100", got)
	}
	// one-axis maximize: vertical keeps the width, horizontal keeps the height
	got, _ = placeTarget(&Resolution{ActionID: "act.maximize", Params: map[string]any{"axis": "vertical"}}, Plan{}, cur, work)
	if got.W() != 400 || got.H() != work.H() || got.Y0 != work.Y0 {
		t.Fatalf("vertical maximize target %v, want width 400 and the work area's height at its top", got)
	}
	got, _ = placeTarget(&Resolution{ActionID: "act.maximize", Params: map[string]any{"axis": "horizontal"}}, Plan{}, cur, work)
	if got.H() != 300 || got.W() != work.W() || got.X0 != work.X0 {
		t.Fatalf("horizontal maximize target %v, want height 300 and the work area's width at its left", got)
	}
	// tiling: the two halves of the work area, not overlapping
	left, _ := placeTarget(&Resolution{ActionID: "act.tile", Params: map[string]any{"side": "left"}}, Plan{}, cur, work)
	right, _ := placeTarget(&Resolution{ActionID: "act.tile", Params: map[string]any{"side": "right"}}, Plan{}, cur, work)
	if left.X0 != work.X0 || right.X1 != work.X1 || left.X1 != right.X0 || left.W() != work.W()/2 {
		t.Fatalf("tile halves %v / %v do not split the work area %v", left, right, work)
	}
	if left.Overlaps(right) {
		t.Fatalf("tile halves overlap: %v / %v", left, right)
	}
}

// ---- Resolution of the window-placement requests ---------------------------------

func TestResolveWindowPlacementRequests(t *testing.T) {
	s := newTestSpace(t)
	g := s.Graph()
	cases := []struct {
		request   string
		action    string
		concept   string
		params    map[string]any
		checkPlan bool
	}{
		{"center window", "act.center", CWindow, map[string]any{"where": "center"}, true},
		{"move to the bottom left", "act.move", "display", map[string]any{"corner": "bottom-left"}, false},
		{"tile windows side by side", "act.tile", CWindow, nil, true},
		{"place the two windows side by side", "act.tile", CWindow, nil, true},
		{"move terminal to the left half and calculator to the right half", "act.tile", CWindow, map[string]any{"left": "desktop.terminal", "right": "app.calculator"}, true},
		{"put the calculator next to the terminal", "act.tile", "app.calculator", map[string]any{"next-to": "desktop.terminal"}, true},
		{"cover half of the calculator", "act.cover", "app.calculator", map[string]any{"fraction": 0.5}, true},
		{"using its window cover half of the calculator", "act.cover", "app.calculator", map[string]any{"fraction": 0.5}, true},
		{"put its window over the calculator", "act.cover", "app.calculator", nil, true},
		{"put the terminal window over the calculator", "act.cover", "app.calculator", map[string]any{"with": "desktop.terminal"}, true},
		{"resize window to 100 by 100 pixels", "act.resize", CWindow, map[string]any{"width": 100, "height": 100}, true},
		{"maximize terminal window vertically", "act.maximize", "desktop.terminal", map[string]any{"axis": "vertical"}, true},
		{"maximize terminal window horizontally", "act.maximize", "desktop.terminal", map[string]any{"axis": "horizontal"}, true},
		{"maximize horizontally", "act.maximize", CWindow, map[string]any{"axis": "horizontal"}, true},
	}
	for _, c := range cases {
		res := ResolveLocal(g, c.request)
		if res == nil {
			t.Errorf("%q -> nil", c.request)
			continue
		}
		if res.ActionID != c.action {
			t.Errorf("%q -> action %s, want %s", c.request, res.ActionID, c.action)
		}
		if c.concept != "" && res.ConceptID != c.concept {
			t.Errorf("%q -> concept %s, want %s", c.request, res.ConceptID, c.concept)
		}
		for k, want := range c.params {
			if got := res.Params[k]; fmt.Sprint(got) != fmt.Sprint(want) {
				t.Errorf("%q: param %s = %v, want %v", c.request, k, got, want)
			}
		}
		if c.checkPlan {
			if plans := s.Plans(res.ActionID, res.ActOn); len(plans) == 0 {
				t.Errorf("%q: no way (%s on %s) in the concept space", c.request, res.ActionID, res.ActOn)
			}
		}
	}
}

func TestCompleteItsWindowClause(t *testing.T) {
	// "open terminal and using its window cover half of the calculator":
	// the second clause's "its window" is the terminal of the first clause.
	got := replaceItsWindow("using its window cover half of the calculator", "terminal")
	if got != "using terminal window cover half of the calculator" {
		t.Fatalf("clause = %q", got)
	}
	s := newTestSpace(t)
	res := ResolveLocal(s.Graph(), got)
	if res == nil || res.ActionID != "act.cover" || res.ConceptID != "app.calculator" {
		t.Fatalf("resolved %+v, want cover of the calculator", res)
	}
	if res.Params["with"] != "desktop.terminal" {
		t.Fatalf("cover source = %v, want the terminal", res.Params["with"])
	}
}

// ---- The engine's window geometry -------------------------------------------------

// center window: a browser window not at the centre is moved to the centre of
// the work area, whole on screen, through the window manager — no window
// button is clicked.
func TestCenterWindowMovesToTheCentreOfTheWorkArea(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	w := d.add(&wdWin{id: 11, title: "Mozilla Firefox", class: "firefox", instance: "Navigator", rect: Rect{120, 140, 1120, 840}, active: true})
	rep, act, r := runWD(t, d, "center window")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	work := Rect{0, 27, 1920, 1032}
	wr := w.rect
	if abs64(wr.X0+(wr.W()/2)-(work.X0+work.W()/2)) > 24 || abs64(wr.Y0+(wr.H()/2)-(work.Y0+work.H()/2)) > 24 {
		t.Fatalf("window at %v is not centred in the work area %v (detail %q)", wr, work, rep.detail)
	}
	if wr.X0 < work.X0 || wr.Y0 < work.Y0 || wr.X1 > work.X1 || wr.Y1 > work.Y1 {
		t.Fatalf("centred window %v is not whole inside the work area %v", wr, work)
	}
	if len(act.clicks) != 0 {
		t.Fatalf("centering clicked the screen (%v): it must move the window, never press a window button", act.clicks)
	}
	var planFound bool
	for _, p := range r.Episode().Plans {
		if p.Goal == "act.center" && p.Primitive == "act.drag" {
			planFound = true
		}
	}
	if !planFound {
		t.Fatalf("no drag way for act.center: %+v", r.Episode().Plans)
	}
}

// move to the bottom left: the window ends whole inside the work area, above
// the bottom taskbar — not mostly off screen.
func TestMoveBottomLeftStaysInsideWorkArea(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	w := d.add(&wdWin{id: 21, title: "calculator", class: "Galculator", instance: "galculator", rect: Rect{700, 400, 1031, 743}, active: true})
	rep, _, r := runWD(t, d, "move the calculator window to the bottom left")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	work := Rect{0, 27, 1920, 1032}
	wr := w.rect
	if wr.X0 < work.X0 || wr.Y0 < work.Y0 || wr.X1 > work.X1 || wr.Y1 > work.Y1 {
		t.Fatalf("bottom-left window %v is not whole inside the work area %v (detail %q)", wr, work, rep.detail)
	}
	if wr.X0 > work.X0+40 || wr.Y1 < work.Y1-40 {
		t.Fatalf("window %v is not near the bottom-left of %v", wr, work)
	}
	if wr.W() != 331 || wr.H() != 343 {
		t.Fatalf("moving changed the size: %v", wr)
	}
	for _, e := range r.Episode().Expectations {
		if e.Status != "met" {
			t.Fatalf("expectation %s is %s, want met", e.ConceptName, e.Status)
		}
	}
}

// A maximized window moved to a corner is restored first (through the window
// manager's state, never by clicking a button) and lands whole in the work area.
func TestMoveMaximizedWindowRestoresThenPlaces(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	w := d.add(&wdWin{id: 31, title: "calculator", class: "Galculator", instance: "galculator",
		rect: Rect{0, 27, 1920, 1056}, maximized: true, saved: Rect{700, 400, 1031, 743}, active: true})
	rep, act, _ := runWD(t, d, "move the calculator to the bottom left")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if w.maximized {
		t.Fatalf("the window is left maximized")
	}
	work := Rect{0, 27, 1920, 1032}
	if w.rect.X0 < work.X0 || w.rect.Y0 < work.Y0 || w.rect.X1 > work.X1 || w.rect.Y1 > work.Y1 {
		t.Fatalf("window %v is not whole inside the work area %v", w.rect, work)
	}
	if w.rect.W() != 331 || w.rect.H() != 343 {
		t.Fatalf("window size %v is not the restored 331x343", w.rect)
	}
	if len(act.clicks) != 0 {
		t.Fatalf("restoring clicked the screen (%v): a window button must not be pressed to un-maximize", act.clicks)
	}
}

// resize window to 100 by 100 pixels on a maximized window: un-maximized and
// resized to 100x100 (or the window manager's minimum, said honestly), never
// left maximized.
func TestResizeWindowTo100x100OnMaximizedWindow(t *testing.T) {
	t.Run("window can shrink to 100x100", func(t *testing.T) {
		d := newWD()
		d.docks = []Rect{{0, 1032, 1920, 1080}}
		w := d.add(&wdWin{id: 41, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
			rect: Rect{0, 27, 1920, 1056}, maximized: true, saved: Rect{300, 200, 1000, 700}, active: true})
		rep, _, _ := runWD(t, d, "resize window to 100 by 100 pixels")
		if rep.status != executionengine.StatusCompleted {
			t.Fatalf("status = %q (%q)", rep.status, rep.detail)
		}
		if w.maximized {
			t.Fatalf("the window is left maximized")
		}
		if abs64(w.rect.W()-100) > 16 || abs64(w.rect.H()-100) > 16 {
			t.Fatalf("window is %dx%d, want about 100x100 (detail %q)", w.rect.W(), w.rect.H(), rep.detail)
		}
	})
	t.Run("window manager minimum size is accepted and said", func(t *testing.T) {
		d := newWD()
		d.docks = []Rect{{0, 1032, 1920, 1080}}
		w := d.add(&wdWin{id: 42, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
			rect: Rect{0, 27, 1920, 1056}, maximized: true, saved: Rect{300, 200, 1000, 700}, minW: 341, minH: 377, active: true})
		rep, _, _ := runWD(t, d, "resize window to 100 by 100 pixels")
		if rep.status != executionengine.StatusCompleted {
			t.Fatalf("status = %q (%q)", rep.status, rep.detail)
		}
		if w.maximized {
			t.Fatalf("the window is left maximized")
		}
		if w.rect.W() != 341 || w.rect.H() != 377 {
			t.Fatalf("window is %dx%d, want the window manager's minimum 341x377", w.rect.W(), w.rect.H())
		}
		if !strings.Contains(rep.detail, "341x377") || !strings.Contains(rep.detail, "minimum") {
			t.Fatalf("the minimum size was not reported honestly: %q", rep.detail)
		}
	})
}

// maximize vertically: the window takes the work area's height, keeps its
// width, and is not maximized horizontally.
func TestMaximizeTerminalVertically(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	w := d.add(&wdWin{id: 51, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{200, 160, 900, 660}, active: true})
	rep, _, _ := runWD(t, d, "maximize terminal window vertically")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	work := Rect{0, 27, 1920, 1032}
	if abs64(w.rect.H()-work.H()) > 8 || w.rect.Y0 != work.Y0 {
		t.Fatalf("window %v is not the work area's height %d from its top %d", w.rect, work.H(), work.Y0)
	}
	if w.rect.W() != 700 {
		t.Fatalf("vertical maximize changed the width: %v (was 700)", w.rect.W())
	}
	if w.rect.X0 != 200 {
		t.Fatalf("vertical maximize moved the window horizontally: x=%d (was 200)", w.rect.X0)
	}
	if w.maximized || w.fullscreen {
		t.Fatalf("the window is left maximized")
	}
	if w.rect.X0 <= work.X0 && w.rect.X1 >= work.X1 {
		t.Fatalf("vertical maximize made the window full width")
	}
}

// maximize horizontally: the window takes the work area's width, keeps its height.
func TestMaximizeHorizontally(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	w := d.add(&wdWin{id: 52, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{200, 160, 900, 660}, active: true})
	rep, _, _ := runWD(t, d, "maximize horizontally")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	work := Rect{0, 27, 1920, 1032}
	if w.rect.W() != work.W() || w.rect.X0 != work.X0 {
		t.Fatalf("window %v does not span the work area's width %d", w.rect, work.W())
	}
	if w.rect.H() != 500 || w.rect.Y0 != 160 {
		t.Fatalf("horizontal maximize changed the height/position: %v (was 500 at y=160)", w.rect)
	}
	if w.maximized {
		t.Fatalf("the window is left maximized")
	}
}

// tile windows side by side: each window takes half the work-area width,
// left and right, without overlap, verified from the window list.
func TestTileWindowsSideBySide(t *testing.T) {
	for _, req := range []string{"tile windows side by side", "place the two windows side by side"} {
		t.Run(req, func(t *testing.T) {
			d := newWD()
			d.docks = []Rect{{0, 1032, 1920, 1080}}
			a := d.add(&wdWin{id: 61, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal", rect: Rect{100, 100, 900, 700}, active: true})
			b := d.add(&wdWin{id: 62, title: "calculator", class: "Galculator", instance: "galculator", rect: Rect{900, 300, 1250, 680}})
			rep, _, _ := runWD(t, d, req)
			if rep.status != executionengine.StatusCompleted {
				t.Fatalf("status = %q (%q)", rep.status, rep.detail)
			}
			work := Rect{0, 27, 1920, 1032}
			ra, rb := a.rect, b.rect
			if ra.Overlaps(rb) {
				t.Fatalf("tiled windows still overlap: %v / %v", ra, rb)
			}
			for _, r := range []Rect{ra, rb} {
				if r.X0 < work.X0 || r.Y0 < work.Y0 || r.X1 > work.X1 || r.Y1 > work.Y1 {
					t.Fatalf("tiled window %v is not whole inside the work area %v", r, work)
				}
				if abs64(r.W()-work.W()/2) > 8 {
					t.Fatalf("tiled window width %d is not half the work area width %d", r.W(), work.W()/2)
				}
				if abs64(r.H()-work.H()) > 8 {
					t.Fatalf("tiled window height %d is not the work area height %d", r.H(), work.H())
				}
			}
			if ra.X0 != work.X0 && rb.X0 != work.X0 || ra.X1 != work.X0+work.W()/2 && rb.X1 != work.X0+work.W()/2 {
				t.Fatalf("tiled windows are not the left and right halves: %v / %v", ra, rb)
			}
		})
	}
}

// "move terminal to the left half and calculator to the right half": the
// terminal takes the left half, the calculator the right half, and they do
// not overlap.
func TestMoveTerminalLeftHalfCalculatorRightHalf(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	term := d.add(&wdWin{id: 71, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal", rect: Rect{100, 100, 900, 700}, active: true})
	calc := d.add(&wdWin{id: 72, title: "calculator", class: "Galculator", instance: "galculator", rect: Rect{900, 300, 1250, 680}})
	rep, _, _ := runWD(t, d, "move terminal to the left half and calculator to the right half")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	work := Rect{0, 27, 1920, 1032}
	mid := work.X0 + work.W()/2
	if term.rect.X0 != work.X0 || term.rect.X1 != mid {
		t.Fatalf("terminal %v is not the left half [%d,%d]", term.rect, work.X0, mid)
	}
	if calc.rect.X0 != mid || calc.rect.X1 != work.X1 {
		t.Fatalf("calculator %v is not the right half [%d,%d]", calc.rect, mid, work.X1)
	}
	if term.rect.Overlaps(calc.rect) {
		t.Fatalf("the two windows overlap: %v / %v", term.rect, calc.rect)
	}
}

// "put the calculator next to the terminal": the terminal keeps the left
// half, the calculator is placed in the right half beside it.
func TestPutCalculatorNextToTerminal(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	term := d.add(&wdWin{id: 81, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal", rect: Rect{100, 100, 900, 700}, active: true})
	calc := d.add(&wdWin{id: 82, title: "calculator", class: "Galculator", instance: "galculator", rect: Rect{900, 300, 1250, 680}})
	rep, _, _ := runWD(t, d, "put the calculator next to the terminal")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	work := Rect{0, 27, 1920, 1032}
	if term.rect.Overlaps(calc.rect) {
		t.Fatalf("the windows overlap: %v / %v", term.rect, calc.rect)
	}
	if term.rect.X0 != work.X0 || calc.rect.X1 != work.X1 {
		t.Fatalf("terminal %v / calculator %v are not side by side across %v", term.rect, calc.rect, work)
	}
}

// "open terminal and using its window cover half of the calculator" — the
// covering window (the newly opened terminal) is placed over half of the
// calculator and the two overlap over about half of the calculator.
func TestCoverHalfOfTheCalculator(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	calc := d.add(&wdWin{id: 91, title: "calculator", class: "Galculator", instance: "galculator", rect: Rect{700, 350, 1400, 950}, minW: 200, minH: 150, stackRank: 2})
	term := d.add(&wdWin{id: 92, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal", rect: Rect{100, 100, 800, 500}, active: true, stackRank: 3})
	s := newTestSpace(t)
	// the previous step ("open terminal") is what "its window" refers to
	s.Memory().SetFact("last.opened", "desktop.terminal", "terminal", 0.95, "action", 0)
	act := &wdActuator{fakeActuator: fakeActuator{}, d: d}
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "cover", Request: "using its window cover half of the calculator", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 120 * time.Second})
	_ = r.Run(context.Background())
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	overlap := term.rect.Intersection(calc.rect).Area()
	ratio := float64(overlap) / float64(calc.rect.Area())
	if ratio < 0.35 || ratio > 0.65 {
		t.Fatalf("the window covers %.0f%% of the calculator, want about half (terminal %v, calculator %v)", ratio*100, term.rect, calc.rect)
	}
	if term.rect.W() > calc.rect.W()/2+40 && term.rect.H() > calc.rect.H()/2+40 {
		t.Fatalf("the covering window %v was not resized to half the calculator %v", term.rect, calc.rect)
	}
	if !term.active {
		t.Fatalf("the covering window was not raised over the calculator")
	}
}

// "close all": an unfocused window whose header buttons are not drawn (a
// theme that hides them when unfocused) and a window mostly off screen (only
// its header visible) are both closed; the window manager's list has no
// application window left.
func TestCloseAllClosesUnfocusedAndMostlyOffscreenWindows(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	focused := d.add(&wdWin{id: 101, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal", rect: Rect{100, 100, 800, 600}, active: true})
	unfocused := d.add(&wdWin{id: 102, title: "calculator", class: "Galculator", instance: "galculator", rect: Rect{700, 300, 1031, 643}, noButtons: true})
	offscreen := d.add(&wdWin{id: 103, title: "Downloads - Thunar", class: "Thunar", instance: "thunar", rect: Rect{300, 1056, 900, 1356}, noButtons: true}) // only its header (1056..1080) on screen
	rep, _, _ := runWD(t, d, "close all")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	for _, w := range []*wdWin{focused, unfocused, offscreen} {
		if d.byID(w.id) != nil {
			t.Fatalf("window %d (%s) is still open: %+v (detail %q)", w.id, w.title, d.wins, rep.detail)
		}
	}
	if left := len(visibleAppWindowsFromJSON(t, d.windowsJSON())); left != 0 {
		t.Fatalf("%d application window(s) remain in the window manager's list", left)
	}
}

func visibleAppWindowsFromJSON(t *testing.T, js string) []x11Window {
	t.Helper()
	obs := &Observation{Windows: js}
	var out []x11Window
	for _, w := range x11WindowsOf(obs) {
		if w.app() && !w.Minimized {
			out = append(out, w)
		}
	}
	return out
}

// close all never reports success while an application window remains.
func TestCloseAllFailsWhenAWindowRemains(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	// a window the window manager lists, not closable by any command (frame only? no: a normal window, but the fake Actuator fails every command)
	d.add(&wdWin{id: 111, title: "calculator", class: "Galculator", instance: "galculator", rect: Rect{700, 300, 1031, 643}, noButtons: true})
	s := newTestSpace(t)
	act := &wdActuator{fakeActuator: fakeActuator{}, d: d}
	failing := &stuckActuator{wdActuator: act}
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "close-fail", Request: "close all", Reporter: rep, Actuator: failing, NoSentinel: true,
		Capture:  func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:  func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 4 * time.Second})
	_ = r.Run(context.Background())
	if rep.status == executionengine.StatusCompleted {
		t.Fatalf("close all reported completed while a window remained open: %q", rep.detail)
	}
}

// stuckActuator does nothing the desktop would react to: the window stays
// open whatever the engine tries.
type stuckActuator struct {
	*wdActuator
}

func (a *stuckActuator) Click(ctx context.Context, x, y int) error              { return nil }
func (a *stuckActuator) TapKey(ctx context.Context, k string, m []string) error { return nil }
func (a *stuckActuator) RunSync(ctx context.Context, command string) error {
	return fmt.Errorf("commands disabled in this test")
}
func (a *stuckActuator) Run(ctx context.Context, command string) error {
	return fmt.Errorf("commands disabled in this test")
}

// "close all" after another task is about every window, never scoped to the
// program the previous request named (which left every other window open).
func TestWholeDesktopCloseIsNotScopedToThePreviousSubject(t *testing.T) {
	g := newTestSpace(t).Graph()
	for _, req := range []string{"close all", "close all windows", "close everything"} {
		if eff, ok := CompleteFollowup(g, req, "open terminal"); ok {
			t.Fatalf("%q was completed to %q (scoped to the previous subject)", req, eff)
		}
		if res := ResolveLocal(g, req); res == nil || (res.ActionID != "act.close" && res.ActionID != "act.close-all") || res.ActOn != "display" {
			t.Fatalf("%q resolves to %+v, want closing the whole display", req, res)
		}
	}
	if eff, ok := CompleteFollowup(g, "maximize", "open terminal"); !ok || !strings.Contains(eff, "terminal") {
		t.Fatalf("maximize follow-up = %q (%v), want the terminal", eff, ok)
	}
}

// The window manager's own work area (_NET_WORKAREA) is used when published:
// it already has the desktop's panels/struts excluded.
func TestWorkAreaPrefersTheWindowManagersOwn(t *testing.T) {
	s := newTestSpace(t)
	d := newWD()
	obs := s.NewObservation(d.screen(), `{"workArea":{"x":0,"y":40,"width":1920,"height":980},"windows":[]}`, image.Point{}, false, 0)
	work := desktopWorkArea(obs)
	if work != (Rect{X0: 0, Y0: 40, X1: 1920, Y1: 1020}) {
		t.Fatalf("work area = %v, want the window manager's own work area {0 40 1920 1020}", work)
	}
	cur := Rect{300, 300, 700, 600}
	got, err := placeTarget(&Resolution{ActionID: "act.move", Params: map[string]any{"corner": "bottom-left"}}, Plan{}, cur, work)
	if err != nil {
		t.Fatalf("placeTarget: %v", err)
	}
	if got.Y1 > work.Y1 || got.X0 < work.X0 || got.Y0 < work.Y0 {
		t.Fatalf("window %v placed outside the window manager's work area %v", got, work)
	}
}
