package conceptspace

import (
	"context"
	"encoding/json"
	"fmt"
	"strings"
	"time"

	"thunderhead/internal/config"
)

// x11WindowsOf parses the window manager's window list of an observation.
// Two spellings of the same list are in use: the engine's own X11Snapshot
// (x/y/width/height, instance, type) and the host's window list
// (position/size, name, windowType, visible, active, state). Both are read.
func x11WindowsOf(obs *Observation) []x11Window {
	if obs == nil || obs.Windows == "" {
		return nil
	}
	var snap struct {
		Windows []struct {
			ID               uint32   `json:"id"`
			Title            string   `json:"title"`
			Class            string   `json:"class"`
			Instance         string   `json:"instance"`
			Name             string   `json:"name"`
			Type             string   `json:"type"`
			WindowType       string   `json:"windowType"`
			Visible          *bool    `json:"visible"`
			Active           bool     `json:"active"`
			State            []string `json:"state"`
			Shaded           bool     `json:"shaded"`
			OverrideRedirect bool     `json:"overrideRedirect"`
			StackRank        int      `json:"stackRank"`
			TransientFor     uint32   `json:"transientFor"`
			Desktop          *int     `json:"desktop"`
			Modal            bool     `json:"modal"`
			Above            bool     `json:"above"`
			Below            bool     `json:"below"`
			Fullscreen       bool     `json:"fullscreen"`
			Opacity          *float64 `json:"opacity"`
			X                int      `json:"x"`
			Y                int      `json:"y"`
			Width            int      `json:"width"`
			Height           int      `json:"height"`
			Position         struct {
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
		xw := x11Window{ID: w.ID, Title: w.Title, Class: w.Class, Instance: w.Instance, Type: w.Type, X: w.X, Y: w.Y, Width: w.Width, Height: w.Height, Active: w.Active, State: w.State, Shaded: w.Shaded, OverrideRedirect: w.OverrideRedirect,
			StackRank: w.StackRank, TransientFor: w.TransientFor, Desktop: -2, Modal: w.Modal, Above: w.Above, Below: w.Below, Fullscreen: w.Fullscreen}
		if w.Opacity != nil {
			xw.Opacity, xw.OpacityKnown = *w.Opacity, true
		}
		if w.Desktop != nil {
			// X11's "all desktops" is 0xFFFFFFFF (the engine's own snapshot
			// uses -1): a sticky window (a panel, a launcher popup) belongs to
			// every desktop and must not be skipped as another desktop's.
			d := *w.Desktop
			if d < 0 || d >= 0x7FFFFFFF {
				d = -1
			}
			xw.Desktop = d
		}
		if xw.Instance == "" {
			xw.Instance = w.Name
		}
		if xw.Type == "" {
			xw.Type = w.WindowType
		}
		if xw.Width == 0 && w.Size.Width > 0 {
			xw.X, xw.Y, xw.Width, xw.Height = w.Position.X, w.Position.Y, w.Size.Width, w.Size.Height
		}
		for _, st := range w.State {
			u := strings.ToUpper(st)
			if strings.Contains(u, "ABOVE") {
				xw.Above = true
			}
			if strings.Contains(u, "BELOW") {
				xw.Below = true
			}
			if strings.Contains(u, "FULLSCREEN") {
				xw.Fullscreen = true
			}
		}
		xw.Shaded = w.Shaded || x11ShadedState(w.State)
		// A shaded (rolled up) window is unmapped too (the host list reports
		// it visible=false) but it is on screen as its title bar: not a
		// minimized window.
		if ((w.Visible != nil && !*w.Visible) || x11HiddenState(w.State)) && !xw.Shaded {
			xw.Minimized = true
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
	if t != "" && t != "normal" && t != "dialog" {
		return false
	}
	// A window the window manager describes with neither a class, an
	// instance nor a title is a frame or a container around a client (the
	// window manager's own window for it), not an application's window: it
	// would otherwise "cover" the very window it belongs to.
	if w.Class == "" && w.Instance == "" && strings.TrimSpace(w.Title) == "" {
		return false
	}
	// The root/desktop is listed as a class-less window covering the screen:
	// not an application's window.
	if (w.Class == "" && w.Instance == "") && int64(w.Width)*int64(w.Height) >= 1920*1080/2 {
		return false
	}
	hay := strings.ToLower(w.Class + " " + w.Instance + " " + w.Title)
	for _, sh := range shellClasses {
		if strings.Contains(hay, sh) {
			return false // the desktop, a panel, the session, the window manager: the shell, not a program's window
		}
	}
	return true
}

// shellClasses are the desktop's own processes (their windows are not
// application windows: the desktop, the panels, the session, settings daemons).
var shellClasses = []string{"xfdesktop", "xfce4-panel", "xfce4-session", "xfsettingsd", "xfwm4", "wrapper-2.0", "xfce4-settings-helper", "plasmashell", "kwin", "gnome-shell", "mutter", "xfconfd", "at-spi", "dbus"}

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

// programKindNames adds the names of the programs that are kinds of the
// concept: a Firefox window is a web browser window too.
func (r *Runner) programKindNames(conceptID string) []string {
	if r.kindNames != nil {
		if names, ok := r.kindNames[conceptID]; ok {
			return names
		}
	}
	names := r.programNames(conceptID)
	for _, e := range r.s.graph.In(conceptID, RelIsA) {
		names = append(names, r.programNames(e.From)...)
	}
	// A program that is the concept by a statement — Thunar is a file
	// manager, Firefox a web browser — is its window's name too: the window
	// manager names the program, and the program is the thing asked for.
	for _, e := range r.s.graph.In(conceptID, RelIs) {
		names = append(names, r.programNames(e.From)...)
	}
	// A program the concept's own commands start is the concept's window
	// too: "open the text editor" runs mousepad (or gedit on GNOME, kate on
	// KDE) and the window manager names that window after the program
	// ("Untitled - Mousepad"), not after the job. Without this the window
	// the action just opened was not recognised as the concept's, so the
	// engine opened another editor on every try and never confirmed one.
	for _, e := range r.s.graph.Out(conceptID, RelDoneBy) {
		cmd := commandBinary(e.MetaString("cmd"))
		if cmd == "" || strings.ContainsAny(cmd, "{}") {
			continue
		}
		if pid := programNamedIn(r.s.graph, strings.ToLower(cmd)); pid != "" && pid != conceptID {
			names = append(names, r.programNames(pid)...)
		}
	}
	names = uniqStrings(names)
	if r.kindNames == nil {
		r.kindNames = map[string][]string{}
	}
	r.kindNames[conceptID] = names
	return names
}

// x11ProgramWindows returns the windows the window manager attributes to the
// program: its title, class or instance name contains one of the program's
// names ("Terminal - root@host: ~" / "xfce4-terminal" for the terminal). The
// pixels are not always sure what a window is; the window manager is.
func (r *Runner) x11ProgramWindows(obs *Observation, conceptID string) []x11Window {
	if len(r.programKindNames(conceptID)) == 0 {
		return nil
	}
	var out []x11Window
	for _, w := range x11WindowsOf(obs) {
		if !w.app() {
			continue
		}
		if r.windowNamesProgram(w, conceptID) {
			out = append(out, w)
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
		if w.Width <= 0 || w.Height <= 0 {
			continue
		}
		rect := w.rect().Clamp(obs.W, obs.H)
		if rect.Empty() {
			continue
		}
		// A popup the window manager does not manage (override-redirect) is a
		// menu or a dropdown: it is on screen exactly as long as it is
		// listed, whatever its pixels look like and whoever owns it.
		if w.OverrideRedirect && w.Width >= 60 && w.Height >= 40 && !w.Minimized {
			// The window manager's word that this is a popup menu is strong:
			// its type says so outright, else an unmanaged popup of this size
			// is one in practice (the applications menu has no type set).
			conf := 0.9
			if t := strings.ToLower(w.Type); strings.Contains(t, "menu") || strings.Contains(t, "dropdown") || strings.Contains(t, "popup") {
				conf = 0.95
			}
			out = append(out, &Evidence{ConceptID: "desktop.menu", ProberID: p.ID(), Conf: conf, Rect: rect, At: time.Now(),
				Details: map[string]any{"static": true, "title": w.Title, "class": w.Class, "popup": true, "type": w.Type}})
		}
		// A dock window is a panel of the desktop: the window manager knows
		// it exactly. A busy panel (window buttons, clock, tray) no longer
		// reads as one uniform strip of pixels, so without this the panel —
		// and the clock and the applications button on it — is lost once
		// several windows are open.
		if !w.app() && !w.Minimized {
			t := strings.ToLower(w.Type)
			if t == "dock" || t == "panel" || strings.Contains(t, "dock") || strings.Contains(t, "panel") {
				edge := ""
				switch {
				case rect.Y0 <= 8:
					edge = "top"
				case rect.Y1 >= obs.H-8:
					edge = "bottom"
				case rect.X0 <= 8:
					edge = "left"
				case rect.X1 >= obs.W-8:
					edge = "right"
				}
				if edge != "" && rect.W() >= 200 && rect.H() >= 14 && rect.H() <= obs.H/4 {
					out = append(out, &Evidence{ConceptID: CPanel, ProberID: p.ID(), Conf: 0.95, Rect: rect, At: time.Now(),
						Details: map[string]any{"shape": "rectangle", "shapeConf": 0.95, "edge": edge, "height": rect.H(), "width": rect.W(), "from": "window-manager", "title": w.Title, "class": w.Class}})
				}
			}
		}
		if !w.app() {
			continue
		}
		det := map[string]any{"static": true, "title": w.Title, "class": w.Class, "instance": w.Instance, "minimized": w.Minimized, "active": w.Active, "id": w.ID}
		conf := 0.95
		if w.Minimized {
			conf = 0.9
		}
		out = append(out, &Evidence{ConceptID: "program", ProberID: p.ID(), Conf: conf, Rect: rect, At: time.Now(), Details: det})
		// The window manager is the ground truth of what windows exist and
		// where: a window is a window even where the pixels cannot see its
		// frame (covered, black on black, mid-move); a dialog-type or
		// transient window is a dialog. The pixels confirm and describe.
		if !w.Minimized && w.Width >= 100 && w.Height >= 60 && w.Title != "" && w.Class != "" {
			out = append(out, &Evidence{ConceptID: CWindow, ProberID: p.ID(), Conf: 0.95, Rect: rect, At: time.Now(), Details: copyDetails(det, "from", "window-manager")})
			// The header is the top of the window as the window manager
			// bounds it: the window buttons are looked for there (on a black
			// window over a black desktop the pixels cannot find the top).
			hdr := Rect{X0: rect.X0, Y0: rect.Y0, X1: rect.X1, Y1: min(rect.Y1, rect.Y0+34)}
			out = append(out, &Evidence{ConceptID: "desktop.window-header", ProberID: p.ID(), Conf: 0.85, Rect: hdr, At: time.Now(), Details: copyDetails(det, "from", "window-manager")})
			out = append(out, &Evidence{ConceptID: "geo.rectangle", ProberID: p.ID(), Conf: 0.85, Rect: rect, At: time.Now(), Details: copyDetails(det, "from", "window-manager")})
			t := strings.ToLower(w.Type)
			if strings.Contains(t, "dialog") || strings.Contains(t, "utility") || strings.Contains(strings.ToLower(w.Title), "log out") {
				_, modal := sessionDialogIn([]x11Window{w})
				out = append(out, &Evidence{ConceptID: "desktop.dialog", ProberID: p.ID(), Conf: 0.9, Rect: rect, At: time.Now(), Details: copyDetails(det, "modal", modal)})
			}
		}
		if c := programNamedBy(g, w); c != "" {
			out = append(out, &Evidence{ConceptID: c, ProberID: p.ID(), Conf: conf, Rect: rect, At: time.Now(), Details: det})
			// A program that is a kind of run dialog (the Application Finder)
			// is a run dialog on screen: the ways written for one apply to it.
			if g.IsA(c, "desktop.run-dialog") {
				out = append(out, &Evidence{ConceptID: "desktop.run-dialog", ProberID: p.ID(), Conf: conf, Rect: rect, At: time.Now(), Details: copyDetails(det, "from", "window-manager")})
			}
			// A window of a program that is a kind of a concept is that
			// concept's window too: a Firefox window is a web browser window.
			for _, e := range g.Out(c, RelIsA) {
				if e.To == "program" || e.To == CWindow || e.To == "desktop.window" || e.To == "software" {
					continue
				}
				if cc, ok := g.Get(e.To); ok && cc.ID != "program" {
					out = append(out, &Evidence{ConceptID: e.To, ProberID: p.ID(), Conf: conf * 0.85, Rect: rect, At: time.Now(),
						Details: copyDetails(det, "from", "window-manager", "kind-of", c)})
				}
			}
		}
	}
	return out, nil
}

// programNamedBy returns the program concept a window is named after, the
// most specific match first; "" when none. The window manager's WM_CLASS
// (class, instance) names the program; the title is read only when the
// class and instance name no program at all (a browser page titled after
// Thunar is still the browser's window).
func programNamedBy(g *Graph, w x11Window) string {
	// A crash-reporter dialog ("GIMP Crash Debug", class "Gimp-debug-tool")
	// names the program it belongs to, but it is not the program open: the
	// program crashed. Counting it as the program's window made "open gimp"
	// answer "already so — GIMP is on screen" with only the crash dialog
	// there.
	if crashReporterTitle(w) {
		return ""
	}
	if c := programNamedByIdentity(g, w); c != "" {
		return c
	}
	return programNamedIn(g, strings.ToLower(w.Title))
}

// programWindowOnScreen reports whether a window of the program is on
// screen: the program itself is there. Its name read in a web page's text
// (pixel.letters naming a concept the page mentions) is page content, not the
// program.
func programWindowOnScreen(g *Graph, obs *Observation, id string) bool {
	if g == nil || obs == nil || id == "" {
		return false
	}
	for _, w := range x11WindowsOf(obs) {
		if w.Minimized || w.Width < 40 || w.Height < 40 {
			continue
		}
		if p := programNamedBy(g, w); p != "" && (p == id || g.IsA(p, id) || g.IsA(id, p)) {
			return true
		}
	}
	return false
}

// programNamedByIdentity returns the program concept named by the window's
// WM_CLASS class or instance; "" when none.
func programNamedByIdentity(g *Graph, w x11Window) string {
	return programNamedIn(g, strings.ToLower(w.Class+" "+w.Instance))
}

// programNamedIn returns the program concept one of whose names (name or
// alias) appears in hay, the longest match first; "" when none. Between two
// programs named by the same word (a calculator's name and its desktop
// twin's: "calculator" is a name of both), the more specific one — the
// program that is a kind of the other, app.calculator over
// desktop.calculator — is the program the window is named after.
func programNamedIn(g *Graph, hay string) string {
	best, bestLen := "", 0
	for _, c := range g.Concepts() {
		if c.ID == "program" || !g.IsA(c.ID, "program") {
			continue
		}
		for _, n := range append([]string{c.Name}, c.Aliases...) {
			n = strings.ToLower(strings.TrimSpace(n))
			if n == "" || !strings.Contains(hay, n) {
				continue
			}
			switch {
			case len(n) > bestLen:
				best, bestLen = c.ID, len(n)
			case len(n) == bestLen && best != "" && c.ID != best && g.IsA(c.ID, best):
				best = c.ID
			}
		}
	}
	return best
}

// terminalForCommand is the terminal window a command should be typed in: a
// visible terminal at a shell prompt (nil when there is none — a terminal
// running a program, a Python REPL, is not a shell).
func (r *Runner) terminalForCommand(ctx context.Context) *x11Window {
	obs := r.recogRef
	if obs == nil {
		if obs = r.observe(ctx, true); obs == nil {
			return nil
		}
	}
	return r.shellTerminalIn(obs)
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

// sessionDialogClasses name the windows a desktop session asks in (log out,
// restart, shut down): modal, they swallow every click and key meant for
// anything else, and Alt+F4 on an empty desktop opens one.
var sessionDialogClasses = []string{"xfce4-session", "xfce4-session-logout", "ksmserver", "gnome-session-quit", "logout", "shutdown", "shutdown-dialog", "sessreg"}

// sessionDialog is the session's modal dialog on screen, if any. The
// fallback reads the X tree directly, which only makes sense when the
// window list is the host's (it skips windows it cannot describe, the
// session's dialog among them): a synthetic window list is complete as given.
func sessionDialog(obs *Observation, hostX11 bool) (x11Window, bool) {
	if obs == nil {
		return x11Window{}, false
	}
	ws := x11WindowsOf(obs)
	if w, ok := sessionDialogIn(ws); ok {
		return w, true
	}
	if !hostX11 {
		return x11Window{}, false
	}
	if snap, err := X11Snapshot(*config.Display); err == nil && snap != "" {
		var o Observation
		o.Windows = snap
		return sessionDialogIn(x11WindowsOf(&o))
	}
	return x11Window{}, false
}

func sessionDialogIn(ws []x11Window) (x11Window, bool) {
	for _, w := range ws {
		if w.Minimized || w.Width < 150 || w.Height < 80 {
			continue
		}
		hay := strings.ToLower(w.Class + " " + w.Instance + " " + w.Title)
		if strings.Contains(hay, "log out") || strings.Contains(hay, "logout") {
			return w, true
		}
		for _, c := range sessionDialogClasses {
			if strings.Contains(hay, c) {
				return w, true
			}
		}
	}
	return x11Window{}, false
}

// dismissSessionDialog closes the session's modal dialog with Escape (its
// Cancel) when one is on screen; it reports whether one was there.
func (r *Runner) dismissSessionDialog(ctx context.Context) bool {
	// The window manager's list says whether a session dialog is open: no
	// full look (all probers over the whole screen) is needed for it, and it
	// is checked at most once a second (it is called before every action).
	if time.Since(r.lastSessionDialogCheck) < time.Second {
		return false
	}
	r.lastSessionDialogCheck = time.Now()
	obs := r.observe(ctx, false)
	if obs == nil {
		return false
	}
	w, ok := sessionDialog(obs, r.hostX11)
	if !ok {
		return false
	}
	r.event("guard", "desktop.dialog", "x11.windows", fmt.Sprintf("the session's dialog is open at %v (%s): closed with Escape — it would swallow every action", w.rect(), w.Class))
	_ = r.deps.Actuator.TapKey(ctx, "esc", nil)
	sleepCtx(ctx, 600*time.Millisecond)
	if again := r.observe(ctx, false); again != nil {
		if _, still := sessionDialog(again, r.hostX11); still {
			r.event("guard", "desktop.dialog", "", "the session's dialog is still open after Escape")
			return true
		}
	}
	r.event("guard", "desktop.dialog", "", "the session's dialog is gone")
	return true
}

func copyDetails(d map[string]any, kv ...any) map[string]any {
	out := map[string]any{}
	for k, v := range d {
		out[k] = v
	}
	for i := 0; i+1 < len(kv); i += 2 {
		out[kv[i].(string)] = kv[i+1]
	}
	return out
}

// windowExistedBefore reports whether the window manager already listed this
// window before the action of the current attempt.
func (r *Runner) windowExistedBefore(w x11Window) bool {
	for _, b := range r.x11Before {
		if b.ID == w.ID {
			return true
		}
	}
	return false
}
