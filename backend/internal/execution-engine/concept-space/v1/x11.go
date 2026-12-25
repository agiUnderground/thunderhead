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
	"useless-agent/internal/xconn"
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
	var windows []x11Window
	// The window manager's own list of managed clients (_NET_CLIENT_LIST —
	// what wmctrl reads) comes first: a reparenting window manager may keep a
	// client's frame off the root's child list, and a root-only walk would
	// then miss a window that is plainly on screen. Root children are walked
	// too, for override-redirect popups (menus, the session's dialog).
	ids := []xproto.Window{}
	seen := map[xproto.Window]bool{}
	if v := x11Property(conn, screen.Root, "_NET_CLIENT_LIST"); len(v) >= 4 {
		for i := 0; i+4 <= len(v); i += 4 {
			id := xproto.Window(xgb.Get32(v[i:]))
			if id != 0 && !seen[id] {
				seen[id] = true
				ids = append(ids, id)
			}
		}
	}
	for _, win := range tree.Children {
		if !seen[win] {
			seen[win] = true
			ids = append(ids, win)
		}
	}
	for _, win := range ids {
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
		w := x11Window{ID: uint32(win), X: int(tr.DstX), Y: int(tr.DstY), Width: int(geom.Width), Height: int(geom.Height), OverrideRedirect: attrs.OverrideRedirect, Active: uint32(win) == activeID}
		if w.Width < 20 || w.Height < 20 || w.X+w.Width <= 0 || w.Y+w.Height <= 0 || w.X >= sw || w.Y >= sh || w.X+w.Width <= -50 || w.Y+w.Height <= -50 {
			continue
		}
		w.Instance, w.Class = x11WMClass(conn, win)
		w.Title = x11WMName(conn, win)
		w.Shaded = shaded
		w.Type = x11WindowType(conn, win)
		w.State = x11WindowStates(conn, win)
		w.Minimized = minimized || x11HiddenState(w.State)
		w.Maximized = x11MaximizedState(w.State)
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
	raw, err := json.Marshal(map[string]interface{}{"windows": windows, "desktop": desktop, "desktops": desktops})
	if err != nil {
		return "", err
	}
	return string(raw), nil
}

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
