package conceptspace

import (
	"context"
	"fmt"
	"image"
	"math"
	"strings"
	"time"

	"github.com/BurntSushi/xgb/xproto"

	"thunderhead/internal/config"
	"thunderhead/internal/xconn"
)

// ---- The pointer, as the server has it --------------------------------------------
//
// The cursor is moved with WarpPointer and read back with QueryPointer — the
// X server's own account, not a library's memory of what it meant to do. A
// click is sent only when the pointer is where the click is meant to land;
// otherwise the action fails loudly instead of clicking wherever the pointer
// happens to be (which, to the user, looks like clicks without the mouse
// moving).

var mouseMu = make(chan struct{}, 1)

func init() { mouseMu <- struct{}{} }

// pointerPosition is the pointer's position on the root window, from the server.
func pointerPosition() (int, int, error) {
	conn, err := xconn.Shared(*config.Display)
	if err != nil {
		return 0, 0, err
	}
	screen := xproto.Setup(conn).DefaultScreen(conn)
	q, err := xproto.QueryPointer(conn, screen.Root).Reply()
	if err != nil {
		return 0, 0, fmt.Errorf("query pointer: %w", err)
	}
	return int(q.RootX), int(q.RootY), nil
}

// warpPointer moves the pointer on the root window.
func warpPointer(x, y int) error {
	conn, err := xconn.Shared(*config.Display)
	if err != nil {
		return err
	}
	screen := xproto.Setup(conn).DefaultScreen(conn)
	return xproto.WarpPointerChecked(conn, xproto.Window(0), screen.Root, 0, 0, 0, 0, int16(x), int16(y)).Check()
}

// X11CursorPosition is the cursor as the X server reports it.
func X11CursorPosition() (imagePoint, error) {
	x, y, err := pointerPosition()
	return imagePoint{x, y}, err
}

type imagePoint struct{ X, Y int }

// movePointer moves the cursor to (x, y) and confirms it against the server;
// a few attempts, each verified — never a click on an unconfirmed position.
func movePointer(x, y int) error {
	<-mouseMu
	defer func() { mouseMu <- struct{}{} }()
	var last error
	for attempt := 0; attempt < 4; attempt++ {
		if err := warpPointer(x, y); err != nil {
			last = err
		}
		time.Sleep(15 * time.Millisecond)
		cx, cy, err := pointerPosition()
		if err == nil && abs64(cx-x) <= 1 && abs64(cy-y) <= 1 {
			return nil
		}
		if err != nil {
			last = err
		} else {
			last = fmt.Errorf("pointer at (%d,%d), not (%d,%d)", cx, cy, x, y)
		}
		// A warp can be refused while a button is held or a grab is active:
		// release any stuck button, then try the library's own motion.
		_ = robotgoToggleUp()
		mouseToLibrary(x, y)
		time.Sleep(30 * time.Millisecond)
	}
	return fmt.Errorf("could not move the mouse to (%d,%d): %v", x, y, last)
}

// pointerGrabbed reports whether another client holds the pointer (an active
// grab): while one does, every click goes to that client and nothing on
// screen reacts, though the pointer still moves and keys still work — a
// window manager left mid-move by an interrupted drag is the usual holder.
func pointerGrabbed() bool {
	conn, err := xconn.Shared(*config.Display)
	if err != nil {
		return false
	}
	screen := xproto.Setup(conn).DefaultScreen(conn)
	// A momentary grab of our own: success means nobody else holds it.
	st, err := xproto.GrabPointer(conn, false, screen.Root, 0, xproto.GrabModeAsync, xproto.GrabModeAsync, xproto.Window(0), xproto.CursorNone, xproto.TimeCurrentTime).Reply()
	if err != nil {
		return false
	}
	if st.Status == xproto.GrabStatusSuccess {
		_ = xproto.UngrabPointerChecked(conn, xproto.TimeCurrentTime).Check()
		return false
	}
	return true
}

// releasePointerGrabbed tries what ends a stale grab: Escape and Alt (a
// window manager's move or resize ends on Escape), then a button release.
// It reports whether the pointer is free afterwards.
func releasePointerGrab(ctx context.Context, act Actuator) bool {
	if act == nil {
		return !pointerGrabbed()
	}
	_ = act.TapKey(ctx, "escape", nil)
	sleepCtx(ctx, 250*time.Millisecond)
	if !pointerGrabbed() {
		return true
	}
	_ = act.TapKey(ctx, "alt", nil)
	sleepCtx(ctx, 150*time.Millisecond)
	return !pointerGrabbed()
}

// restartWindowManager replaces the window manager with a fresh instance of
// itself: a grab held by a stuck one dies with its connection, and every
// window stays (the new manager adopts them). Only where the desktop's
// manager is known.
func restartWindowManager(de string) {
	cmd := ""
	switch de {
	case "xfce":
		cmd = "xfwm4 --replace"
	case "kde":
		cmd = "kwin_x11 --replace"
	case "gnome", "mate", "cinnamon":
		return // their shells are the manager: replacing them is not a recovery
	default:
		return
	}
	_ = HostActuator{}.Run(context.Background(), cmd)
}

// hostPopupMenuOpen reports whether an override-redirect popup menu is mapped
// in the X window tree right now (the desktop shell's launcher menu, a
// context menu, an open submenu). Tests replace it with a stub.
var hostPopupMenuOpen = func() bool {
	snap, err := X11Snapshot(*config.Display)
	if err != nil || snap == "" {
		return false
	}
	return len(popupMenuRects(snap, 1<<16, 1<<16)) > 0
}

// parkCursor moves the pointer to a quiet spot of the desktop — bare, away
// from panels, windows and icons — where its pixels disturb no reading. The
// pointer goes to a thing only for the action on it, and back here after:
// over a workspace cell or a window button it changed what the probers saw.
func (r *Runner) parkCursor(ctx context.Context) {
	if r.deps.Actuator == nil || ctx.Err() != nil {
		return
	}
	// Only a real desktop has an X pointer to park: a fake actuator in the
	// tests has none (reading the X server then just fails to connect and
	// holds the action for nothing).
	if !r.hostActuator {
		return
	}
	// A popup menu open in the X server must survive the pointer being
	// parked away: a shell's launcher menu (or a submenu opened by hover)
	// closes when the pointer leaves it. While one is open the pointer stays
	// where it is — the menu is what the screen is about.
	if hostPopupMenuOpen() {
		r.event("act", "desktop.cursor", "x11.windows", "a popup menu is open: the pointer stays where it is (parking it away would close the menu)")
		return
	}
	// Near the thing that was acted on, when there is a quiet spot close to
	// it (a person's hand stays by what it works on); else the quietest spot
	// of the desktop.
	var x, y int
	if t := r.lastActed; !t.Empty() {
		if px, py, ok := r.quietSpotNear(t, 24, 24); ok {
			x, y = px, py
		} else {
			x, y = r.quietSpot(24, 24)
		}
	} else {
		x, y = r.quietSpot(24, 24)
	}
	if cur, ok := r.deps.Cursor(); ok && abs64(cur.X-x) < 6 && abs64(cur.Y-y) < 6 {
		return // already parked
	}
	if !mouseTo(x, y) {
		return
	}
	r.parkedAt = image.Point{X: x, Y: y}
	r.event("act", "desktop.cursor", "", fmt.Sprintf("pointer parked at (%d,%d): a quiet spot, so it hides nothing", x, y))
}

// cursorDisturbs reports whether the pointer lies on something identified
// (a window, a panel item, an icon): then it is in the way of a reading.
func (r *Runner) cursorDisturbs() bool {
	cur, ok := r.deps.Cursor()
	if !ok || len(r.ep.OnScreen) == 0 {
		return false
	}
	pt := Rect{X0: cur.X - 4, Y0: cur.Y - 4, X1: cur.X + 4, Y1: cur.Y + 4}
	for _, inst := range r.ep.OnScreen {
		if inst.Identified && inst.ConceptID != "desktop.cursor" && inst.Rect.Area() < r.s.LatestFrame().W*r.s.LatestFrame().H/4 && inst.Rect.Overlaps(pt) {
			return true
		}
	}
	return false
}

// quietSpotNear finds a quiet spot (uniform pixels, nothing identified) for a
// box of w×h as near a thing as possible: rings around the thing's rect,
// the nearest first.
func (r *Runner) quietSpotNear(t Rect, w, h int) (int, int, bool) {
	obs := r.s.LatestFrame()
	if obs == nil {
		return 0, 0, false
	}
	px := &Pixels{obs: obs, prober: "cursor"}
	chrome := browserChromeAreas(obs, r.s.graph)
	quiet := func(x, y int) bool {
		if x < 2 || y < 2 || x+w+2 >= obs.W || y+h+2 >= obs.H {
			return false
		}
		// Never on the browser's own toolbar or tab strip: a toolbar icon
		// opens the browser's menus and notices on a hover alone (a pointer
		// resting on Chromium's Lens icon opens its image-search notice over
		// the page).
		spot := Rect{X0: x, Y0: y, X1: x + w, Y1: y + h}
		for _, c := range chrome {
			if c.Overlaps(spot) {
				return false
			}
		}
		c0 := px.At(x+w/2, y+h/2)
		// Every pixel, not every fourth: a glyph's stroke is one or two
		// pixels wide (the pointer parked on a key's 5 hid the 5).
		for yy := y; yy < y+h; yy++ {
			for xx := x; xx < x+w; xx++ {
				if dist(px.At(xx, yy), c0) > 10 {
					return false
				}
			}
		}
		// Nothing named lies there — a glyph, a key, a button, an icon —
		// whether or not the on-screen list was built for this runner.
		box := Rect{X0: x, Y0: y, X1: x + w, Y1: y + h}
		for _, inst := range r.ep.OnScreen {
			if inst.Identified && inst.Rect.Area() < obs.W*obs.H/16 && inst.Rect.Overlaps(box) {
				return false
			}
		}
		for _, e := range obs.AllEvidence() {
			if e.Conf >= 0.3 && !e.DetailBool("inferred") && e.Rect.W() < obs.W/4 && e.Rect.H() < obs.H/4 && strings.HasPrefix(e.ConceptID, "symbol.") && e.Rect.Overlaps(box) {
				return false
			}
		}
		return true
	}
	cx, cy := t.Center()
	for ring := 24; ring <= 260; ring += 24 {
		for a := 0; a < 16; a++ {
			x := cx + int(float64(ring+t.W()/2)*math.Cos(float64(a)*math.Pi/8)) - w/2
			y := cy + int(float64(ring+t.H()/2)*math.Sin(float64(a)*math.Pi/8)) - h/2
			if quiet(x, y) {
				return x + w/2, y + h/2, true
			}
		}
	}
	return 0, 0, false
}
