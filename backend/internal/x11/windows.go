package x11

import (
	"encoding/json"
	"fmt"
	"log"
	"os"
	"strings"

	"github.com/BurntSushi/xgb"
	"github.com/BurntSushi/xgb/xproto"
	"thunderhead/internal/xconn"
)

// X11WindowInfo represents comprehensive window information from X11
type X11WindowInfo struct {
	WorkArea *WorkArea   `json:"workArea,omitempty"`
	Desktop  int         `json:"desktop"`  // the current virtual desktop (0-based)
	Desktops int         `json:"desktops"` // how many virtual desktops there are
	Windows  []X11Window `json:"windows"`
}

// WorkArea is the window manager's work area (_NET_WORKAREA): the desktop
// with its panels/struts already excluded.
type WorkArea struct {
	X      int `json:"x"`
	Y      int `json:"y"`
	Width  int `json:"width"`
	Height int `json:"height"`
}

// X11Window represents a single window with all its properties
type X11Window struct {
	ID         uint32         `json:"id"`
	Title      string         `json:"title"`
	Class      string         `json:"class"`
	Name       string         `json:"name"`
	Position   WindowPosition `json:"position"`
	Size       WindowSize     `json:"size"`
	Buttons    []WindowButton `json:"buttons"`
	Visible    bool           `json:"visible"`
	Active     bool           `json:"active"`
	Desktop    int            `json:"desktop"`
	State      []string       `json:"state"`
	WindowType string         `json:"windowType"`
	PID        int            `json:"pid,omitempty"`
	// StackRank is the window's place in the window manager's stacking order
	// (1-based, bottom to top): the order of _NET_CLIENT_LIST_STACKING, the
	// same order the list is in.
	StackRank int `json:"stackRank,omitempty"`
	// TransientFor is the window this one is a transient of (WM_TRANSIENT_FOR,
	// e.g. a dialog of a terminal), 0 when none.
	TransientFor uint32 `json:"transientFor,omitempty"`
}

// WindowPosition represents the window position
type WindowPosition struct {
	X int `json:"x"`
	Y int `json:"y"`
}

// WindowSize represents the window dimensions
type WindowSize struct {
	Width  int `json:"width"`
	Height int `json:"height"`
}

// WindowButton represents window control buttons
type WindowButton struct {
	Name     string         `json:"name"`
	Position WindowPosition `json:"position"`
	Size     WindowSize     `json:"size"`
	Type     string         `json:"type"` // "close", "minimize", "maximize", "roll-up"
}

// setDisplay sets the DISPLAY environment variable
func setDisplay(display string) error {
	if display == "" {
		return nil
	}

	// Set DISPLAY environment variable for X11 connection
	return os.Setenv("DISPLAY", display)
}

// GetX11Windows retrieves all visible windows using X11 APIs
func GetX11Windows() (string, error) {
	return GetX11WindowsWithDisplay("")
}

// GetX11WindowsWithDisplay retrieves all visible windows using X11 APIs with specified display
func GetX11WindowsWithDisplay(display string) (string, error) {
	// Set DISPLAY environment variable if specified
	if display != "" {
		// Note: xgb.NewConn() uses DISPLAY environment variable internally
		// We need to set it before creating the connection
		if err := setDisplay(display); err != nil {
			return "", fmt.Errorf("failed to set display: %w", err)
		}
	}

	// Connect to X11 server (one connection per display for the process)
	conn, err := xconn.Shared(display)
	if err != nil {
		return "", fmt.Errorf("failed to connect to X11 server: %w", err)
	}

	setup := xproto.Setup(conn)
	screen := setup.DefaultScreen(conn)

	// Get all managed windows via EWMH (_NET_CLIENT_LIST_STACKING / _NET_CLIENT_LIST), falling back to QueryTree
	root := screen.Root
	windowIDs, err := getClientWindowList(conn, root)
	if err != nil {
		tree, treeErr := xproto.QueryTree(conn, root).Reply()
		if treeErr != nil {
			return "", fmt.Errorf("failed to query window tree: %w", treeErr)
		}
		windowIDs = tree.Children
	}

	activeWindowID, _ := getActiveWindow(conn, root)

	var windows []X11Window

	// Iterate through all windows (the client list is in stacking order,
	// bottom to top: its index is the window's stacking rank)
	for i, windowID := range windowIDs {
		window, err := getWindowInfo(conn, root, windowID, activeWindowID)
		if err != nil {
			log.Printf("Error getting window info for %d: %v", windowID, err)
			continue
		}
		window.StackRank = i + 1

		// Windows with titles: the visible ones, the minimized ones (a
		// minimized program still runs and still has its panel entry; the
		// engine must not report it as not open — Visible stays false for
		// them) and the shaded (rolled up) ones, which are on screen as their
		// title bar. A dialog the window manager lists is kept even without a
		// title: a failed child's error box inside a terminal ("Failed to
		// execute child process www-browser") and other GtkDialogs have an
		// empty title, and the engine must see them on screen.
		if (window.Title != "" || x11DialogWindow(window) || x11ModalWindow(window.State)) &&
			(window.Visible || x11HiddenState(window.State) || x11ShadedState(window.State)) {
			windows = append(windows, window)
		}
	}

	// Create the final result: the current virtual desktop and how many there
	// are (switching workspaces goes by them).
	desktop, desktops := -1, 0
	if v := getRootCardinal(conn, root, "_NET_CURRENT_DESKTOP"); v >= 0 {
		desktop = int(v)
	}
	if v := getRootCardinal(conn, root, "_NET_NUMBER_OF_DESKTOPS"); v > 0 {
		desktops = int(v)
	}
	result := X11WindowInfo{
		WorkArea: getWorkArea(conn, root),
		Desktop:  desktop,
		Desktops: desktops,
		Windows:  windows,
	}

	jsonData, err := json.MarshalIndent(result, "", "  ")
	if err != nil {
		return "", fmt.Errorf("failed to marshal window data to JSON: %w", err)
	}

	return string(jsonData), nil
}

// getClientWindowList retrieves managed client windows using EWMH properties.
func getClientWindowList(conn *xgb.Conn, root xproto.Window) ([]xproto.Window, error) {
	for _, atomName := range []string{"_NET_CLIENT_LIST_STACKING", "_NET_CLIENT_LIST"} {
		atom, err := xproto.InternAtom(conn, true, uint16(len(atomName)), atomName).Reply()
		if err != nil || atom.Atom == 0 {
			continue
		}
		prop, err := xproto.GetProperty(conn, false, root, atom.Atom, xproto.AtomWindow, 0, (1<<32)-1).Reply()
		if err != nil || prop.ValueLen == 0 {
			continue
		}
		count := int(prop.ValueLen)
		windows := make([]xproto.Window, 0, count)
		for i := 0; i < count && (i+1)*4 <= len(prop.Value); i++ {
			windows = append(windows, xproto.Window(xgb.Get32(prop.Value[i*4:])))
		}
		if len(windows) > 0 {
			return windows, nil
		}
	}
	return nil, fmt.Errorf("no EWMH client list property found")
}

// getWorkArea retrieves the window manager's work area (_NET_WORKAREA): the
// desktop minus its panels/docks as the window manager reserves them (the
// first desktop's x, y, width, height). nil when the window manager does not
// publish one.
func getWorkArea(conn *xgb.Conn, root xproto.Window) *WorkArea {
	atom, err := xproto.InternAtom(conn, true, uint16(len("_NET_WORKAREA")), "_NET_WORKAREA").Reply()
	if err != nil || atom.Atom == 0 {
		return nil
	}
	prop, err := xproto.GetProperty(conn, false, root, atom.Atom, xproto.AtomCardinal, 0, 4).Reply()
	if err != nil || prop.ValueLen < 4 || len(prop.Value) < 16 {
		return nil
	}
	x := int(xgb.Get32(prop.Value[0:]))
	y := int(xgb.Get32(prop.Value[4:]))
	w := int(xgb.Get32(prop.Value[8:]))
	h := int(xgb.Get32(prop.Value[12:]))
	if w <= 0 || h <= 0 {
		return nil
	}
	return &WorkArea{X: x, Y: y, Width: w, Height: h}
}

// getActiveWindow retrieves the currently focused window ID from _NET_ACTIVE_WINDOW.
func getActiveWindow(conn *xgb.Conn, root xproto.Window) (xproto.Window, error) {
	atom, err := xproto.InternAtom(conn, true, uint16(len("_NET_ACTIVE_WINDOW")), "_NET_ACTIVE_WINDOW").Reply()
	if err != nil || atom.Atom == 0 {
		return 0, err
	}
	prop, err := xproto.GetProperty(conn, false, root, atom.Atom, xproto.AtomWindow, 0, 1).Reply()
	if err != nil || prop.ValueLen == 0 || len(prop.Value) < 4 {
		return 0, fmt.Errorf("active window not found")
	}
	return xproto.Window(xgb.Get32(prop.Value)), nil
}

// getFrameExtents retrieves _NET_FRAME_EXTENTS (left, right, top, bottom) for a window.
func getFrameExtents(conn *xgb.Conn, windowID xproto.Window) (left, right, top, bottom int) {
	atom, err := xproto.InternAtom(conn, true, uint16(len("_NET_FRAME_EXTENTS")), "_NET_FRAME_EXTENTS").Reply()
	if err != nil || atom.Atom == 0 {
		return 0, 0, 0, 0
	}
	prop, err := xproto.GetProperty(conn, false, windowID, atom.Atom, xproto.AtomCardinal, 0, 4).Reply()
	if err != nil || prop.ValueLen < 4 || len(prop.Value) < 16 {
		return 0, 0, 0, 0
	}
	return int(xgb.Get32(prop.Value[0:])),
		int(xgb.Get32(prop.Value[4:])),
		int(xgb.Get32(prop.Value[8:])),
		int(xgb.Get32(prop.Value[12:]))
}

// getWindowInfo retrieves detailed information about a single window
func getWindowInfo(conn *xgb.Conn, root xproto.Window, windowID xproto.Window, activeWindowID xproto.Window) (X11Window, error) {
	window := X11Window{
		ID:      uint32(windowID),
		Visible: true,
		Active:  windowID == activeWindowID && activeWindowID != 0,
	}

	// Get window geometry
	geom, err := xproto.GetGeometry(conn, xproto.Drawable(windowID)).Reply()
	if err != nil {
		return window, fmt.Errorf("failed to get window geometry: %w", err)
	}

	// Translate to absolute screen coordinates relative to root
	absX := int(geom.X)
	absY := int(geom.Y)
	if coords, err := xproto.TranslateCoordinates(conn, windowID, root, 0, 0).Reply(); err == nil {
		absX = int(coords.DstX)
		absY = int(coords.DstY)
	}

	// Include WM frame extents if present so position/size cover the title bar and borders
	frameLeft, frameRight, frameTop, frameBottom := getFrameExtents(conn, windowID)
	window.Position = WindowPosition{
		X: absX - frameLeft,
		Y: absY - frameTop,
	}
	window.Size = WindowSize{
		Width:  int(geom.Width) + frameLeft + frameRight,
		Height: int(geom.Height) + frameTop + frameBottom,
	}

	// Get window attributes
	attr, err := xproto.GetWindowAttributes(conn, windowID).Reply()
	if err != nil {
		return window, fmt.Errorf("failed to get window attributes: %w", err)
	}

	window.Visible = attr.MapState == xproto.MapStateViewable

	// Get window name (title)
	if name, err := getWindowName(conn, windowID); err == nil {
		window.Title = name
	}

	// Get window class and name
	if class, name, err := getWindowClass(conn, windowID); err == nil {
		window.Class = class
		window.Name = name
	}

	// Get window state
	if states, err := getWindowState(conn, windowID); err == nil {
		window.State = states
		for _, s := range states {
			if s == "_NET_WM_STATE_HIDDEN" {
				window.Visible = false
				break
			}
		}
	}

	// Get window type
	if wType, err := getWindowType(conn, windowID); err == nil {
		window.WindowType = wType
	}

	// Get desktop/workspace
	if desktop, err := getWindowDesktop(conn, windowID); err == nil {
		window.Desktop = desktop
	}

	// The window this one is transient for (a dialog of its parent window)
	if parent, err := getWindowTransientFor(conn, windowID); err == nil {
		window.TransientFor = parent
	}

	// Get PID if available
	if pid, err := getWindowPID(conn, windowID); err == nil {
		window.PID = pid
	}

	// Detect window buttons using actual WM frame top height when available
	window.Buttons = detectWindowButtons(window.Position, window.Size, frameTop)

	return window, nil
}

// x11DialogWindow reports whether a window manager entry is a dialog, a popup
// or another transient window (by its _NET_WM_WINDOW_TYPE): such a window is
// kept even when it has no title.
func x11DialogWindow(w X11Window) bool {
	t := strings.ToLower(w.WindowType)
	for _, k := range []string{"dialog", "popup", "utility", "notification", "splash"} {
		if strings.Contains(t, k) {
			return true
		}
	}
	return false
}

// x11ModalWindow reports whether a window's state list marks it modal: a modal
// window blocks its parent, so it is kept even with no title.
func x11ModalWindow(states []string) bool {
	for _, s := range states {
		if strings.HasSuffix(strings.ToUpper(s), "MODAL") {
			return true
		}
	}
	return false
}

// getWindowTransientFor retrieves WM_TRANSIENT_FOR: the window this one is a
// dialog / transient of (0 when none).
func getWindowTransientFor(conn *xgb.Conn, windowID xproto.Window) (uint32, error) {
	atom, err := xproto.InternAtom(conn, true, uint16(len("WM_TRANSIENT_FOR")), "WM_TRANSIENT_FOR").Reply()
	if err != nil || atom.Atom == 0 {
		return 0, fmt.Errorf("no WM_TRANSIENT_FOR atom")
	}
	prop, err := xproto.GetProperty(conn, false, windowID, atom.Atom, xproto.AtomWindow, 0, 1).Reply()
	if err != nil || prop.ValueLen == 0 || len(prop.Value) < 4 {
		return 0, fmt.Errorf("no WM_TRANSIENT_FOR property")
	}
	id := xgb.Get32(prop.Value)
	if id == uint32(windowID) {
		return 0, nil
	}
	return id, nil
}

// getWindowName retrieves the window title/name
func getWindowName(conn *xgb.Conn, windowID xproto.Window) (string, error) {
	// Try _NET_WM_NAME first (UTF-8)
	nameAtom, err := xproto.InternAtom(conn, true, uint16(len("_NET_WM_NAME")), "_NET_WM_NAME").Reply()
	if err != nil {
		return "", err
	}

	prop, err := xproto.GetProperty(conn, false, windowID, nameAtom.Atom, xproto.AtomAny, 0, (1<<32)-1).Reply()
	if err == nil && prop.ValueLen > 0 {
		return string(prop.Value), nil
	}

	// Fallback to WM_NAME
	wmNameAtom, err := xproto.InternAtom(conn, true, uint16(len("WM_NAME")), "WM_NAME").Reply()
	if err != nil {
		return "", err
	}

	prop, err = xproto.GetProperty(conn, false, windowID, wmNameAtom.Atom, xproto.AtomAny, 0, (1<<32)-1).Reply()
	if err == nil && prop.ValueLen > 0 {
		return string(prop.Value), nil
	}

	return "", fmt.Errorf("window name not found")
}

// getWindowClass retrieves the window class and instance name
func getWindowClass(conn *xgb.Conn, windowID xproto.Window) (string, string, error) {
	classAtom, err := xproto.InternAtom(conn, true, uint16(len("WM_CLASS")), "WM_CLASS").Reply()
	if err != nil {
		return "", "", err
	}

	prop, err := xproto.GetProperty(conn, false, windowID, classAtom.Atom, xproto.AtomString, 0, (1<<32)-1).Reply()
	if err != nil || prop.ValueLen == 0 {
		return "", "", fmt.Errorf("window class not found")
	}

	// WM_CLASS contains two null-terminated strings: instance and class
	parts := strings.Split(string(prop.Value), "\x00")
	if len(parts) >= 2 {
		return parts[1], parts[0], nil // class, instance
	} else if len(parts) == 1 {
		return parts[0], parts[0], nil
	}

	return "", "", fmt.Errorf("invalid WM_CLASS format")
}

// x11HiddenState reports whether a window state list marks the window as
// hidden (minimized, on another desktop or shaded).
func x11HiddenState(states []string) bool {
	for _, s := range states {
		if s == "_NET_WM_STATE_HIDDEN" {
			return true
		}
	}
	return false
}

// getWindowState retrieves the window state (maximized, minimized, etc.)
func getWindowState(conn *xgb.Conn, windowID xproto.Window) ([]string, error) {
	stateAtom, err := xproto.InternAtom(conn, true, uint16(len("_NET_WM_STATE")), "_NET_WM_STATE").Reply()
	if err != nil {
		return nil, err
	}

	prop, err := xproto.GetProperty(conn, false, windowID, stateAtom.Atom, xproto.AtomAtom, 0, (1<<32)-1).Reply()
	if err != nil || prop.ValueLen == 0 {
		return []string{}, nil
	}

	var states []string
	for i := 0; i < int(prop.ValueLen) && (i+1)*4 <= len(prop.Value); i++ {
		atomID := xproto.Atom(xgb.Get32(prop.Value[i*4:]))

		if atomName, err := getAtomName(conn, atomID); err == nil {
			states = append(states, atomName)
		}
	}

	return states, nil
}

// getWindowType retrieves the window type
func getWindowType(conn *xgb.Conn, windowID xproto.Window) (string, error) {
	typeAtom, err := xproto.InternAtom(conn, true, uint16(len("_NET_WM_WINDOW_TYPE")), "_NET_WM_WINDOW_TYPE").Reply()
	if err != nil {
		return "", err
	}

	prop, err := xproto.GetProperty(conn, false, windowID, typeAtom.Atom, xproto.AtomAtom, 0, (1<<32)-1).Reply()
	if err != nil || prop.ValueLen == 0 || len(prop.Value) < 4 {
		return "NORMAL", nil // Default type
	}

	// Get the first window type atom
	atomID := xproto.Atom(xgb.Get32(prop.Value))

	if atomName, err := getAtomName(conn, atomID); err == nil {
		return atomName, nil
	}

	return "NORMAL", nil
}

// getWindowDesktop retrieves the desktop/workspace number
func getWindowDesktop(conn *xgb.Conn, windowID xproto.Window) (int, error) {
	desktopAtom, err := xproto.InternAtom(conn, true, uint16(len("_NET_WM_DESKTOP")), "_NET_WM_DESKTOP").Reply()
	if err != nil {
		return 0, err
	}

	prop, err := xproto.GetProperty(conn, false, windowID, desktopAtom.Atom, xproto.AtomCardinal, 0, 1).Reply()
	if err != nil || prop.ValueLen == 0 {
		return 0, nil // Default to desktop 0
	}

	if len(prop.Value) >= 4 {
		desktop := xgb.Get32(prop.Value)
		return int(desktop), nil
	}

	return 0, nil
}

// getWindowPID retrieves the process ID of the window
func getWindowPID(conn *xgb.Conn, windowID xproto.Window) (int, error) {
	pidAtom, err := xproto.InternAtom(conn, true, uint16(len("_NET_WM_PID")), "_NET_WM_PID").Reply()
	if err != nil {
		return 0, err
	}

	prop, err := xproto.GetProperty(conn, false, windowID, pidAtom.Atom, xproto.AtomCardinal, 0, 1).Reply()
	if err != nil || prop.ValueLen == 0 {
		return 0, nil
	}

	if len(prop.Value) >= 4 {
		pid := xgb.Get32(prop.Value)
		return int(pid), nil
	}

	return 0, nil
}

// getAtomName retrieves the name of an X11 atom
func getAtomName(conn *xgb.Conn, atom xproto.Atom) (string, error) {
	name, err := xproto.GetAtomName(conn, atom).Reply()
	if err != nil {
		return "", err
	}
	return name.Name, nil
}

// detectWindowButtons approximates window button positions based on window geometry
func detectWindowButtons(pos WindowPosition, size WindowSize, frameTop int) []WindowButton {
	var buttons []WindowButton

	// Standard window button size and positioning
	buttonWidth := 24
	buttonHeight := 24
	buttonSpacing := 8
	headerHeight := frameTop
	if headerHeight <= 0 {
		headerHeight = 32
	}
	if buttonHeight > headerHeight {
		buttonHeight = headerHeight
	}

	// Only add buttons if window is large enough to have a title bar
	if size.Height < headerHeight+50 || size.Width < buttonWidth*4 {
		return buttons
	}

	// Calculate button positions (right-aligned)
	rightEdge := pos.X + size.Width - 8

	// Close button (red, usually rightmost)
	buttons = append(buttons, WindowButton{
		Name: "close",
		Position: WindowPosition{
			X: rightEdge - buttonWidth,
			Y: pos.Y + (headerHeight-buttonHeight)/2,
		},
		Size: WindowSize{
			Width:  buttonWidth,
			Height: buttonHeight,
		},
		Type: "close",
	})

	// Maximize button (green)
	rightEdge -= buttonWidth + buttonSpacing
	buttons = append(buttons, WindowButton{
		Name: "maximize",
		Position: WindowPosition{
			X: rightEdge - buttonWidth,
			Y: pos.Y + (headerHeight-buttonHeight)/2,
		},
		Size: WindowSize{
			Width:  buttonWidth,
			Height: buttonHeight,
		},
		Type: "maximize",
	})

	// Minimize button (yellow)
	rightEdge -= buttonWidth + buttonSpacing
	buttons = append(buttons, WindowButton{
		Name: "minimize",
		Position: WindowPosition{
			X: rightEdge - buttonWidth,
			Y: pos.Y + (headerHeight-buttonHeight)/2,
		},
		Size: WindowSize{
			Width:  buttonWidth,
			Height: buttonHeight,
		},
		Type: "minimize",
	})

	// Roll-up/Shade button (if space permits)
	if size.Width > buttonWidth*5 {
		rightEdge -= buttonWidth + buttonSpacing
		buttons = append(buttons, WindowButton{
			Name: "roll-up",
			Position: WindowPosition{
				X: rightEdge - buttonWidth,
				Y: pos.Y + (headerHeight-buttonHeight)/2,
			},
			Size: WindowSize{
				Width:  buttonWidth,
				Height: buttonHeight,
			},
			Type: "roll-up",
		})
	}

	return buttons
}

// x11ShadedState reports whether a window state list marks the window as
// shaded (rolled up into its title bar).
func x11ShadedState(states []string) bool {
	for _, st := range states {
		if strings.Contains(st, "SHADED") {
			return true
		}
	}
	return false
}

// getRootCardinal reads a single 32-bit root-window property (-1 absent).
func getRootCardinal(conn *xgb.Conn, root xproto.Window, name string) uint32 {
	atom, err := xproto.InternAtom(conn, true, uint16(len(name)), name).Reply()
	if err != nil || atom.Atom == 0 {
		return 0
	}
	prop, err := xproto.GetProperty(conn, false, root, atom.Atom, xproto.AtomCardinal, 0, 1).Reply()
	if err != nil || prop.ValueLen < 1 || len(prop.Value) < 4 {
		return ^uint32(0)
	}
	return xgb.Get32(prop.Value)
}
