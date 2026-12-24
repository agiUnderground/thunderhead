package conceptspace

import (
	"encoding/json"
	"strings"
)

// x11WindowsOf parses the window manager's window list of an observation.
// Two spellings of the same list are in use: the engine's own X11Snapshot
// (x/y/width/height, instance, type) and the host's window list
// (position/size, name, windowType); both are read. Empty when unavailable.
func x11WindowsOf(obs *Observation) []x11Window {
	if obs == nil || obs.Windows == "" {
		return nil
	}
	var snap struct {
		Windows []struct {
			x11Window
			Name       string `json:"name"`
			WindowType string `json:"windowType"`
			Position   struct {
				X int `json:"x"`
				Y int `json:"y"`
			} `json:"position"`
			Size struct {
				Width  int `json:"width"`
				Height int `json:"height"`
			} `json:"size"`
		} `json:"windows"`
	}
	if err := json.Unmarshal([]byte(obs.Windows), &snap); err != nil {
		return nil
	}
	out := make([]x11Window, 0, len(snap.Windows))
	for _, w := range snap.Windows {
		xw := w.x11Window
		if xw.Width == 0 && w.Size.Width > 0 {
			xw.X, xw.Y, xw.Width, xw.Height = w.Position.X, w.Position.Y, w.Size.Width, w.Size.Height
		}
		if xw.Instance == "" {
			xw.Instance = w.Name
		}
		if xw.Type == "" {
			xw.Type = w.WindowType
		}
		out = append(out, xw)
	}
	return out
}

// rect is the window's screen area.
func (w x11Window) rect() Rect { return Rect{X0: w.X, Y0: w.Y, X1: w.X + w.Width, Y1: w.Y + w.Height} }

// app reports whether the window is an application's window (not a panel,
// the desktop or a popup, which the window manager lists as well). The type
// comes as "normal", "NORMAL" or the atom "_NET_WM_WINDOW_TYPE_NORMAL".
func (w x11Window) app() bool {
	t := strings.ToLower(w.Type)
	if i := strings.LastIndex(t, "_"); i >= 0 && strings.HasPrefix(t, "_net_") {
		t = t[i+1:]
	}
	return t == "" || t == "normal" || t == "dialog"
}

// programNames are the words the program is known by: its name and aliases.
func (r *Runner) programNames(conceptID string) []string {
	c, ok := r.s.graph.Get(conceptID)
	if !ok {
		return nil
	}
	var out []string
	for _, n := range append([]string{c.Name}, c.Aliases...) {
		if n = strings.ToLower(strings.TrimSpace(n)); n != "" {
			out = append(out, n)
		}
	}
	return out
}

// x11ProgramWindows returns the windows the window manager attributes to the
// program: its title, class or instance name contains one of the program's
// names ("Terminal - root@host: ~" / "xfce4-terminal" for the terminal). The
// pixels are not always sure what a window is; the window manager is.
func (r *Runner) x11ProgramWindows(obs *Observation, conceptID string) []x11Window {
	names := r.programNames(conceptID)
	if len(names) == 0 {
		return nil
	}
	var out []x11Window
	for _, w := range x11WindowsOf(obs) {
		if !w.app() {
			continue
		}
		hay := strings.ToLower(w.Title + " " + w.Class + " " + w.Instance)
		for _, n := range names {
			if strings.Contains(hay, n) {
				out = append(out, w)
				break
			}
		}
	}
	return out
}
