package conceptspace

import (
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"strconv"
	"strings"

	"github.com/BurntSushi/xgb"
	"github.com/BurntSushi/xgb/xproto"
	"thunderhead/internal/xconn"
)

// x11Window is the compact description of a mapped X11 window used by the
// X11 prober.
type x11Window struct {
	ID               uint32   `json:"id"`
	Title            string   `json:"title"`
	Class            string   `json:"class"`
	Instance         string   `json:"instance"`
	Type             string   `json:"type"`
	X                int      `json:"x"`
	Y                int      `json:"y"`
	Width            int      `json:"width"`
	Height           int      `json:"height"`
	OverrideRedirect bool     `json:"overrideRedirect"`
	Active           bool     `json:"active"`
	State            []string `json:"state,omitempty"`
	Minimized        bool     `json:"minimized,omitempty"`
	Maximized        bool     `json:"maximized,omitempty"`
	Shaded           bool     `json:"shaded,omitempty"` // rolled up into its header: the client is unmapped, the frame stays

	// Stacking and ownership. StackRank is 1-based bottom-to-top in the real
	// X11 stacking order (root tree, with _NET_CLIENT_LIST_STACKING as a
	// fallback); 0 means the snapshot did not carry stacking information.
	StackRank    int     `json:"stackRank,omitempty"`
	TransientFor uint32  `json:"transientFor,omitempty"`
	Desktop      int     `json:"desktop"` // -2 unknown, -1 all desktops, >=0 workspace
	Modal        bool    `json:"modal,omitempty"`
	Above        bool    `json:"above,omitempty"`
	Below        bool    `json:"below,omitempty"`
	Fullscreen   bool    `json:"fullscreen,omitempty"`
	Opacity      float64 `json:"opacity,omitempty"` // 0..1 when OpacityKnown, else unknown/opaque
	OpacityKnown bool    `json:"opacityKnown,omitempty"`
}

// X11Snapshot returns a JSON list of the mapped top-level windows of a
// display with their geometry, class and type. Unlike the host's window list
// it keeps untitled windows such as panels and popup menus.
func X11Snapshot(display string) (string, error) {
	if display != "" {
		if err := os.Setenv("DISPLAY", display); err != nil {
			return "", err
		}
	}
	conn, err := xconn.Shared(display)
	if err != nil {
		return "", err
	}
	setup := xproto.Setup(conn)
	screen := setup.DefaultScreen(conn)
	tree, err := xproto.QueryTree(conn, screen.Root).Reply()
	if err != nil {
		return "", fmt.Errorf("x11 query tree: %w", err)
	}
	sw, sh := int(screen.WidthInPixels), int(screen.HeightInPixels)
	activeID := uint32(0)
	if v := x11Property(conn, screen.Root, "_NET_ACTIVE_WINDOW"); len(v) >= 4 {
		activeID = xgb.Get32(v)
	}
	clients := x11PropertyWindows(conn, screen.Root, "_NET_CLIENT_LIST")
	clientSet := make(map[xproto.Window]bool, len(clients))
	for _, id := range clients {
		clientSet[id] = true
	}
	// XQueryTree returns the root's children in stacking order, bottom-most
	// first. That is the true interleaving of managed frames and
	// override-redirect popups (menus, panels, the session dialog).
	rootRank := make(map[xproto.Window]int, len(tree.Children))
	for i, win := range tree.Children {
		rootRank[win] = i + 1
	}
	// Windows reparented under a WM frame live below a root child: map each
	// client to its top-level ancestor so it inherits that frame's rank.
	frameOf := make(map[xproto.Window]xproto.Window)
	frames := make(map[xproto.Window]bool)
	for _, win := range clients {
		if top := x11TopLevelAncestor(conn, win, screen.Root); top != 0 && top != win {
			frameOf[win] = top
			frames[top] = true
		}
	}
	// _NET_CLIENT_LIST_STACKING is authoritative for managed clients when
	// the root tree has no frame for one (some WMs keep clients elsewhere).
	stackFallback := map[xproto.Window]int{}
	stacking := x11PropertyWindows(conn, screen.Root, "_NET_CLIENT_LIST_STACKING")
	for i, win := range stacking {
		stackFallback[win] = i + 1
	}

	var windows []x11Window
	// The window manager's own list of managed clients (_NET_CLIENT_LIST —
	// what wmctrl reads) comes first: a reparenting window manager may keep a
	// client's frame off the root's child list, and a root-only walk would
	// then miss a window that is plainly on screen. Root children are walked
	// too, for override-redirect popups (menus, the session's dialog).
	ids := []xproto.Window{}
	seen := map[xproto.Window]bool{}
	for _, id := range clients {
		if id != 0 && !seen[id] {
			seen[id] = true
			ids = append(ids, id)
		}
	}
	for _, win := range tree.Children {
		if !seen[win] {
			seen[win] = true
			ids = append(ids, win)
		}
	}
	for _, win := range ids {
		// The WM's frame around a client is not itself a window: it would
		// duplicate the client at the same place. Override-redirect popups
		// are direct root children and are kept.
		if !clientSet[win] && frames[win] {
			continue
		}
		attrs, err := xproto.GetWindowAttributes(conn, win).Reply()
		if err != nil {
			continue
		}
		// A minimized (iconic) window is unmapped but still exists: it is
		// listed as minimized, so a running program is never "not open".
		minimized := attrs.MapState != xproto.MapStateViewable && x11WMStateIconic(conn, win)
		// A shaded (rolled up) window: the window manager unmaps the client and
		// keeps the frame with the title — it is on screen, as a header.
		shaded := attrs.MapState != xproto.MapStateViewable && !minimized && x11ShadedState(x11WindowStates(conn, win))
		if attrs.MapState != xproto.MapStateViewable && !minimized && !shaded {
			continue
		}
		geom, err := xproto.GetGeometry(conn, xproto.Drawable(win)).Reply()
		if err != nil {
			continue
		}
		tr, err := xproto.TranslateCoordinates(conn, win, screen.Root, 0, 0).Reply()
		if err != nil {
			continue
		}
		w := x11Window{ID: uint32(win), X: int(tr.DstX), Y: int(tr.DstY), Width: int(geom.Width), Height: int(geom.Height), OverrideRedirect: attrs.OverrideRedirect, Active: uint32(win) == activeID, Desktop: -2}
		if w.Width < 20 || w.Height < 20 || w.X+w.Width <= 0 || w.Y+w.Height <= 0 || w.X >= sw || w.Y >= sh || w.X+w.Width <= -50 || w.Y+w.Height <= -50 {
			continue
		}
		// Never include a plain WM frame as a window if it has no client
		// identity and is not an override-redirect popup.
		w.Instance, w.Class = x11WMClass(conn, win)
		w.Title = x11WMName(conn, win)
		w.Shaded = shaded
		w.Type = x11WindowType(conn, win)
		if !clientSet[win] && !attrs.OverrideRedirect && w.Title == "" && w.Class == "" && w.Instance == "" {
			continue
		}
		w.State = x11WindowStates(conn, win)
		w.Minimized = minimized || x11HiddenState(w.State)
		w.Maximized = x11MaximizedState(w.State)
		w.Modal = x11StateHas(w.State, "MODAL")
		w.Above = x11StateHas(w.State, "ABOVE") || x11StateHas(w.State, "STAYS_ON_TOP")
		w.Below = x11StateHas(w.State, "BELOW")
		w.Fullscreen = x11StateHas(w.State, "FULLSCREEN")
		if id, ok := x11Uint32Property(conn, win, "WM_TRANSIENT_FOR"); ok && id != 0 && id != uint32(win) {
			w.TransientFor = id
		}
		if d, ok := x11Uint32Property(conn, win, "_NET_WM_DESKTOP"); ok {
			if d == 0xffffffff {
				w.Desktop = -1 // on every desktop
			} else if d < 1<<20 {
				w.Desktop = int(d)
			}
		}
		if op, ok := x11Uint32Property(conn, win, "_NET_WM_WINDOW_OPACITY"); ok && op < 0xffffffff {
			w.Opacity = float64(op) / float64(0xffffffff)
			w.OpacityKnown = true
		}
		// Stacking: root child order is the real scene order; resolve the
		// client's frame when it was reparented; fall back to the EWMH list.
		if rank, ok := rootRank[win]; ok {
			w.StackRank = rank
		} else if frame := frameOf[win]; frame != 0 {
			if rank, ok := rootRank[frame]; ok {
				w.StackRank = rank
			}
		}
		if w.StackRank == 0 {
			if rank, ok := stackFallback[win]; ok {
				w.StackRank = 10000 + rank
			}
		}
		// The frame (title bar and borders) around the client: what a person
		// sees as the window.
		if fe := x11Property(conn, win, "_NET_FRAME_EXTENTS"); len(fe) >= 16 {
			l, r, t, b := int(xgb.Get32(fe[0:])), int(xgb.Get32(fe[4:])), int(xgb.Get32(fe[8:])), int(xgb.Get32(fe[12:]))
			if l+r+t+b > 0 && l < 200 && r < 200 && t < 200 && b < 200 {
				w.X, w.Y, w.Width, w.Height = w.X-l, w.Y-t, w.Width+l+r, w.Height+t+b
				if shaded {
					w.Height = t // only the title bar is on screen
				}
			}
		}
		windows = append(windows, w)
	}
	// The virtual desktops: which one is current and how many there are (what
	// switching workspaces goes by).
	desktop, desktops := -1, 0
	if v := x11Property(conn, screen.Root, "_NET_CURRENT_DESKTOP"); len(v) >= 4 {
		desktop = int(xgb.Get32(v))
	}
	if v := x11Property(conn, screen.Root, "_NET_NUMBER_OF_DESKTOPS"); len(v) >= 4 {
		desktops = int(xgb.Get32(v))
	}
	// The window manager's work area (_NET_WORKAREA): the desktop with its
	// panels/struts already excluded — where a window is kept whole inside
	// the screen.
	var workArea map[string]int
	if v := x11Property(conn, screen.Root, "_NET_WORKAREA"); len(v) >= 16 {
		wx, wy := int(xgb.Get32(v[0:])), int(xgb.Get32(v[4:]))
		ww, wh := int(xgb.Get32(v[8:])), int(xgb.Get32(v[12:]))
		if ww > 0 && wh > 0 {
			workArea = map[string]int{"x": wx, "y": wy, "width": ww, "height": wh}
		}
	}
	raw, err := json.Marshal(map[string]interface{}{"windows": windows, "desktop": desktop, "desktops": desktops, "stacking": stacking, "workArea": workArea})
	if err != nil {
		return "", err
	}
	return string(raw), nil
}

// x11PropertyWindows reads a list of X11 window IDs from a root property.
func x11PropertyWindows(conn *xgb.Conn, win xproto.Window, name string) []xproto.Window {
	v := x11Property(conn, win, name)
	out := make([]xproto.Window, 0, len(v)/4)
	for i := 0; i+4 <= len(v); i += 4 {
		id := xproto.Window(xgb.Get32(v[i:]))
		if id != 0 {
			out = append(out, id)
		}
	}
	return out
}

// x11TopLevelAncestor returns the direct child of root that contains win
// (win itself when it is a root child), or 0 when it cannot be determined.
func x11TopLevelAncestor(conn *xgb.Conn, win, root xproto.Window) xproto.Window {
	cur := win
	for i := 0; i < 32; i++ {
		tree, err := xproto.QueryTree(conn, cur).Reply()
		if err != nil {
			return 0
		}
		parent := tree.Parent
		if parent == root {
			return cur
		}
		if parent == 0 || parent == cur {
			return 0
		}
		cur = parent
	}
	return 0
}

// x11Uint32Property reads the first 32-bit value of a window property.
func x11Uint32Property(conn *xgb.Conn, win xproto.Window, name string) (uint32, bool) {
	v := x11Property(conn, win, name)
	if len(v) < 4 {
		return 0, false
	}
	return xgb.Get32(v), true
}

// x11StateHas reports whether a _NET_WM_STATE list contains a state atom
// suffix (e.g. "MODAL", "ABOVE", "FULLSCREEN").
func x11StateHas(states []string, suffix string) bool {
	for _, st := range states {
		if strings.HasSuffix(strings.ToUpper(st), suffix) {
			return true
		}
	}
	return false
}

// x11DesktopOfWindow reads one window's _NET_WM_DESKTOP straight from the X
// server: a window moved to another workspace is unmapped and leaves the
// window list (it is not on screen), so the list cannot tell where it went —
// its desktop property can.
func x11DesktopOfWindow(display string, id uint32) (int, bool) {
	if id == 0 {
		return 0, false
	}
	if display != "" {
		_ = os.Setenv("DISPLAY", display)
	}
	conn, err := xconn.Shared(display)
	if err != nil {
		return 0, false
	}
	d, ok := x11Uint32Property(conn, xproto.Window(id), "_NET_WM_DESKTOP")
	if !ok {
		return 0, false
	}
	if d == 0xffffffff {
		return -1, true
	}
	if d >= 1<<20 {
		return 0, false
	}
	return int(d), true
}

// x11DeskClient is one window the window manager manages, with the virtual
// desktop it is on.
type x11DeskClient struct {
	ID       uint32
	Desktop  int // -1 on every desktop, -2 unknown
	Class    string
	Instance string
	Title    string
}

// x11WindowDesktops lists every managed top-level window (_NET_CLIENT_LIST)
// with the workspace it is on (_NET_WM_DESKTOP). A window on another
// workspace is unmapped and drops out of the on-screen snapshot, so this is
// how a question about where a window is ("is the file manager on this
// workspace?") is answered.
func x11WindowDesktops(display string) []x11DeskClient {
	if display != "" {
		_ = os.Setenv("DISPLAY", display)
	}
	conn, err := xconn.Shared(display)
	if err != nil {
		return nil
	}
	screen := xproto.Setup(conn).DefaultScreen(conn)
	var out []x11DeskClient
	for _, id := range x11PropertyWindows(conn, screen.Root, "_NET_CLIENT_LIST") {
		c := x11DeskClient{ID: uint32(id), Desktop: -2}
		if d, ok := x11Uint32Property(conn, id, "_NET_WM_DESKTOP"); ok {
			switch {
			case d == 0xffffffff:
				c.Desktop = -1
			case d < 1<<20:
				c.Desktop = int(d)
			}
		}
		c.Instance, c.Class = x11WMClass(conn, id)
		c.Title = x11WMName(conn, id)
		out = append(out, c)
	}
	return out
}

// x11WindowDesktopsFn is the client-list lookup (a test seam: the fake
// desktop has no X server).
var x11WindowDesktopsFn = x11WindowDesktops

// x11Desktops tells which virtual desktop is current (0-based) and how many
// there are, as the window manager reports them on a frame.
func x11Desktops(obs *Observation) (int, int) {
	if obs == nil || obs.Windows == "" {
		return -1, 0
	}
	var snap struct {
		Desktop  int `json:"desktop"`
		Desktops int `json:"desktops"`
	}
	if err := json.Unmarshal([]byte(obs.Windows), &snap); err != nil {
		return -1, 0
	}
	return snap.Desktop, snap.Desktops
}

// x11WindowStates reads _NET_WM_STATE of a window (empty when absent).
func x11WindowStates(conn *xgb.Conn, win xproto.Window) []string {
	v := x11Property(conn, win, "_NET_WM_STATE")
	var out []string
	for i := 0; i+4 <= len(v); i += 4 {
		if name, err := xproto.GetAtomName(conn, xproto.Atom(xgb.Get32(v[i:]))).Reply(); err == nil {
			out = append(out, name.Name)
		}
	}
	return out
}

// x11ShadedState reports whether the states mark the window shaded (rolled up).
func x11ShadedState(states []string) bool {
	for _, st := range states {
		if strings.Contains(st, "SHADED") {
			return true
		}
	}
	return false
}

// x11MaximizedState reports whether the states mark the window maximized
// (in at least one direction).
func x11MaximizedState(states []string) bool {
	for _, st := range states {
		if strings.Contains(st, "MAXIMIZED") {
			return true
		}
	}
	return false
}

// x11WMStateIconic reports whether the window is in the iconic (minimized)
// state according to WM_STATE.
func x11WMStateIconic(conn *xgb.Conn, win xproto.Window) bool {
	v := x11Property(conn, win, "WM_STATE")
	return len(v) >= 4 && xgb.Get32(v) == 3 // IconicState
}

// x11Property reads a window property (nil when absent).
func x11Property(conn *xgb.Conn, win xproto.Window, name string) []byte {
	atom, err := xproto.InternAtom(conn, true, uint16(len(name)), name).Reply()
	if err != nil {
		return nil
	}
	reply, err := xproto.GetProperty(conn, false, win, atom.Atom, xproto.AtomAny, 0, 1<<16).Reply()
	if err != nil {
		return nil
	}
	return reply.Value
}

// x11WMClass returns (instance, class) from WM_CLASS.
func x11WMClass(conn *xgb.Conn, win xproto.Window) (string, string) {
	v := x11Property(conn, win, "WM_CLASS")
	parts := strings.Split(strings.TrimRight(string(v), "\x00"), "\x00")
	if len(parts) >= 2 {
		return parts[0], parts[1]
	}
	if len(parts) == 1 {
		return "", parts[0]
	}
	return "", ""
}

// x11WMName returns the window title (_NET_WM_NAME or WM_NAME).
func x11WMName(conn *xgb.Conn, win xproto.Window) string {
	if v := x11Property(conn, win, "_NET_WM_NAME"); len(v) > 0 {
		return strings.TrimRight(string(v), "\x00")
	}
	v := x11Property(conn, win, "WM_NAME")
	return strings.TrimRight(string(v), "\x00")
}

// x11WindowType returns the lower-cased _NET_WM_WINDOW_TYPE ("normal" by default).
func x11WindowType(conn *xgb.Conn, win xproto.Window) string {
	v := x11Property(conn, win, "_NET_WM_WINDOW_TYPE")
	if len(v) < 4 {
		return "normal"
	}
	name, err := xproto.GetAtomName(conn, xproto.Atom(xgb.Get32(v))).Reply()
	if err != nil {
		return "normal"
	}
	return strings.ToLower(strings.TrimPrefix(name.Name, "_NET_WM_WINDOW_TYPE_"))
}

// x11WindowsCLI lists the visible windows the way Xfce's own tools do:
// `wmctrl -lGx` (id desktop x y w h host class title), falling back to
// `xdotool search --onlyvisible` per window. Empty when the tools are absent.
func x11WindowsCLI(display string) []x11Window {
	env := append(os.Environ(), "DISPLAY="+display)
	run := func(name string, args ...string) ([]byte, error) {
		cmd := exec.Command(name, args...)
		cmd.Env = env
		return cmd.Output()
	}
	var out []x11Window
	if rows, err := run("wmctrl", "-lGx"); err == nil {
		for _, line := range strings.Split(string(rows), "\n") {
			f := strings.Fields(line)
			if len(f) < 9 {
				continue
			}
			x, _ := strconv.Atoi(f[2])
			y, _ := strconv.Atoi(f[3])
			w, _ := strconv.Atoi(f[4])
			h, _ := strconv.Atoi(f[5])
			if w <= 0 || h <= 0 {
				continue
			}
			out = append(out, x11Window{Title: strings.Join(f[8:], " "), Class: f[7], Type: "normal", X: x, Y: y, Width: w, Height: h})
		}
	}
	if len(out) > 0 {
		return out
	}
	ids, err := run("xdotool", "search", "--onlyvisible", "--name", ".")
	if err != nil {
		return nil
	}
	for n, id := range strings.Fields(string(ids)) {
		if n >= 40 {
			break
		}
		g, err := run("xdotool", "getwindowgeometry", "--shell", id)
		if err != nil {
			continue
		}
		var w x11Window
		for _, kv := range strings.Split(string(g), "\n") {
			k, v, _ := strings.Cut(kv, "=")
			switch k {
			case "X":
				w.X, _ = strconv.Atoi(v)
			case "Y":
				w.Y, _ = strconv.Atoi(v)
			case "WIDTH":
				w.Width, _ = strconv.Atoi(v)
			case "HEIGHT":
				w.Height, _ = strconv.Atoi(v)
			}
		}
		if w.Width <= 0 || w.Height <= 0 {
			continue
		}
		if t, err := run("xdotool", "getwindowname", id); err == nil {
			w.Title = strings.TrimSpace(string(t))
		}
		w.Type = "normal"
		out = append(out, w)
	}
	return out
}
