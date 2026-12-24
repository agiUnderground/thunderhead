package conceptspace

import (
	"fmt"
	"time"

	"github.com/BurntSushi/xgb/xproto"

	"useless-agent/internal/config"
	"useless-agent/internal/xconn"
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
