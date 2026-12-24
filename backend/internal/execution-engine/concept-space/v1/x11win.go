package conceptspace

import (
	"context"
	"encoding/json"
	"strings"
	"time"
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
			Name       string   `json:"name"`
			WindowType string   `json:"windowType"`
			Visible    *bool    `json:"visible"`
			State      []string `json:"state"`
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
		if (w.Visible != nil && !*w.Visible) || x11HiddenState(w.State) {
			xw.Minimized = true
		}
		if w.State != nil {
			xw.State = w.State
		}
		xw.Maximized = xw.Maximized || x11MaximizedState(w.State)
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

// x11HiddenState reports whether a window state list marks the window as
// hidden (minimized).
func x11HiddenState(states []string) bool {
	for _, st := range states {
		if st == "_NET_WM_STATE_HIDDEN" {
			return true
		}
	}
	return false
}

// x11WindowsProber proposes what the window manager lists: every application
// window is a running program, and a window titled or classed after a program
// is that program. Unlike pixels it also knows the minimized windows, which
// have nothing on screen but their panel entry.
type x11WindowsProber struct{}

func (x11WindowsProber) ID() string      { return "x11.windows" }
func (x11WindowsProber) Kind() string    { return "env" }
func (x11WindowsProber) Needs() []string { return nil }
func (x11WindowsProber) Desc() string {
	return "The window manager's window list: every application window is a running program; one titled or classed after a program is that program (minimized windows included)."
}

func (p x11WindowsProber) Probe(ctx context.Context, obs *Observation, _ *Pixels, scope Scope) ([]*Evidence, error) {
	if scope.Space == nil {
		return nil, nil
	}
	g := scope.Space.Graph()
	var out []*Evidence
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Width <= 0 || w.Height <= 0 {
			continue
		}
		rect := w.rect().Clamp(obs.W, obs.H)
		if rect.Empty() {
			continue
		}
		det := map[string]any{"static": true, "title": w.Title, "class": w.Class, "instance": w.Instance, "minimized": w.Minimized}
		conf := 0.95
		if w.Minimized {
			conf = 0.9
		}
		out = append(out, &Evidence{ConceptID: "program", ProberID: p.ID(), Conf: conf, Rect: rect, At: time.Now(), Details: det})
		if c := programNamedBy(g, w); c != "" {
			out = append(out, &Evidence{ConceptID: c, ProberID: p.ID(), Conf: conf, Rect: rect, At: time.Now(), Details: det})
		}
	}
	return out, nil
}

// programNamedBy returns the program concept a window is named after (its
// title, class or instance name contains one of the concept's names), the
// most specific match first; "" when none.
func programNamedBy(g *Graph, w x11Window) string {
	hay := strings.ToLower(w.Title + " " + w.Class + " " + w.Instance)
	best, bestLen := "", 0
	for _, c := range g.Concepts() {
		if c.ID == "program" || !g.IsA(c.ID, "program") {
			continue
		}
		for _, n := range append([]string{c.Name}, c.Aliases...) {
			n = strings.ToLower(strings.TrimSpace(n))
			if n != "" && strings.Contains(hay, n) && len(n) > bestLen {
				best, bestLen = c.ID, len(n)
			}
		}
	}
	return best
}

// terminalForCommand is the terminal window a command should be typed in: a
// visible window the window manager names a terminal (nil when there is none).
func (r *Runner) terminalForCommand(ctx context.Context) *x11Window {
	obs := r.recogRef
	if obs == nil {
		if obs = r.observe(ctx, true); obs == nil {
			return nil
		}
	}
	for _, w := range r.x11ProgramWindows(obs, "desktop.terminal") {
		if !w.Minimized && w.Width > 80 && w.Height > 60 {
			return &w
		}
	}
	return nil
}

// X11WindowView is a window of the window manager's list for the UI/debug.
type X11WindowView struct {
	Title     string `json:"title"`
	Class     string `json:"class"`
	Rect      Rect   `json:"rect"`
	Minimized bool   `json:"minimized"`
}

// X11Windows lists the window manager's windows of the observation.
func (o *Observation) X11Windows() []X11WindowView {
	var out []X11WindowView
	for _, w := range x11WindowsOf(o) {
		out = append(out, X11WindowView{Title: w.Title, Class: w.Class, Rect: w.rect(), Minimized: w.Minimized})
	}
	return out
}
