package conceptspace

import "testing"

// A window a concept's own command opens is the concept's window: "open the
// text editor" runs mousepad (gedit on GNOME, kate on KDE) and the window
// manager names that window after the program ("Untitled - Mousepad"), not
// after the job. When the recognition does not accept the program's window as
// the job's, the engine does not confirm the window it just opened and opens
// another editor on every try (observed live: four Mousepad windows, a 120 s
// timeout, "open the text editor" unfinished).
func TestDesktopJobsAreTheirPrograms(t *testing.T) {
	g := SeedGraph()
	r := &Runner{s: &Space{graph: g}}
	cases := []struct {
		concept string
		win     x11Window
	}{
		{"desktop.text-editor", x11Window{Class: "Mousepad", Instance: "mousepad", Title: "Untitled 1 - Mousepad", Type: "normal"}},
		{"desktop.text-editor", x11Window{Class: "org.gnome.gedit", Instance: "gedit", Title: "Untitled Document 1 - gedit", Type: "normal"}},
		{"desktop.file-manager", x11Window{Class: "Thunar", Instance: "thunar", Title: "app - Thunar", Type: "normal"}},
		{"desktop.terminal", x11Window{Class: "Xfce4-terminal", Instance: "xfce4-terminal", Title: "Terminal - root@host: /app", Type: "normal"}},
	}
	for _, c := range cases {
		if !r.windowNamesProgram(c.win, c.concept) {
			t.Errorf("window %q (%s) is not recognised as %s", c.win.Title, c.win.Class, c.concept)
		}
	}
	// Another program's window is not the text editor.
	if r.windowNamesProgram(x11Window{Class: "Thunar", Instance: "thunar", Title: "app - Thunar", Type: "normal"}, "desktop.text-editor") {
		t.Error("a Thunar window must not be a text editor window")
	}
	// A program that is a kind of the job is still its window (Firefox is a
	// web browser).
	if !r.windowNamesProgram(x11Window{Class: "firefox", Instance: "Navigator", Title: "Mozilla Firefox", Type: "normal"}, "desktop.web-browser") {
		t.Error("a Firefox window must be a web browser window")
	}
}
