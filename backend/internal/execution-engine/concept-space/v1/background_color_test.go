package conceptspace

import (
	"context"
	"image"
	"image/color"
	"os"
	"regexp"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

var hexColorRe = regexp.MustCompile(`^#[0-9a-f]{6}$`)

// "change background to random color" is setting the background's color to a
// random one — not the state "in background" that tokenizes to the same word
// as the object being changed.
func TestBackgroundRandomColorResolves(t *testing.T) {
	g := SeedGraph()
	cases := []struct {
		text, concept string
		value         string
	}{
		{"change background to random color", "background", "random"},
		{"change the background to a random colour", "background", "random"},
		{"set the background to random color", "background", "random"},
		{"change the desktop background to random color", "desktop.wallpaper", "random"},
	}
	for _, c := range cases {
		res := ResolveLocal(g, c.text)
		if res == nil {
			t.Fatalf("%q did not resolve", c.text)
		}
		if res.ActionID != "act.set" || res.Params["property"] != "color" || res.Params["value"] != c.value {
			t.Errorf("%q → %s/%s params=%v, want act.set with color=%s", c.text, res.ConceptID, res.ActionID, res.Params, c.value)
		}
		if res.ConceptID != c.concept {
			t.Errorf("%q → object %s, want %s", c.text, res.ConceptID, c.concept)
		}
	}
	// A named color still resolves to the color concept (the object word
	// "background" never becomes the value).
	for text, want := range map[string]string{
		"change background to red":              "color.red",
		"change the desktop background to blue": "color.blue",
		"make the background black":             "color.black",
	} {
		res := ResolveLocal(g, text)
		if res == nil || res.Params["value"] != want || res.Params["property"] != "color" {
			t.Errorf("%q → %+v, want value %s", text, res, want)
		}
	}
}

// A random color is filled into the desktop's command as #rrggbb (and as a
// flat image of it when the command takes {image}); the same color is used
// every time the command is filled for the request, and a named color is
// still its own hex.
func TestBackgroundColorCommandFillWithRandomColor(t *testing.T) {
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, Request: "change background to random color"})
	res := &Resolution{ConceptID: "background", ActOn: "background", ActionID: "act.set", ConceptName: "background",
		Params: map[string]any{"property": "color", "value": "random"}}

	cmd1, err := r.fillCommand(res, "xsetroot -solid {color}")
	if err != nil {
		t.Fatalf("fillCommand: %v", err)
	}
	hex := strings.TrimPrefix(cmd1, "xsetroot -solid ")
	if !hexColorRe.MatchString(hex) {
		t.Fatalf("command = %q, want a #rrggbb color filled in", cmd1)
	}
	cmd2, err := r.fillCommand(res, "xsetroot -solid {color}")
	if err != nil || cmd2 != cmd1 {
		t.Fatalf("a second fill gave %q (%v), want the same color %q", cmd2, err, cmd1)
	}
	// The wallpaper command gets a flat image of that color.
	imgCmd, err := r.fillCommand(res, "plasma-apply-wallpaperimage {image}")
	if err != nil {
		t.Fatalf("fillCommand({image}): %v", err)
	}
	path := strings.TrimPrefix(imgCmd, "plasma-apply-wallpaperimage ")
	if !strings.Contains(path, strings.TrimPrefix(hex, "#")) {
		t.Fatalf("image command = %q, want the image of color %s", imgCmd, hex)
	}
	if _, err := os.Stat(path); err != nil {
		t.Fatalf("the image of the color was not written: %v (%s)", err, path)
	}
	// A named color is still substituted with its own hex.
	resNamed := &Resolution{ConceptID: "background", ActOn: "background", ActionID: "act.set",
		Params: map[string]any{"property": "color", "value": "color.red"}}
	if cmd, err := r.fillCommand(resNamed, "xsetroot -solid {color}"); err != nil || cmd != "xsetroot -solid #e02020" {
		t.Fatalf("named color fill = %q (%v), want #e02020", cmd, err)
	}
}

// coloredDesktop draws a desktop screen with a solid background color and
// the usual panel.
func coloredDesktop(bg color.RGBA) image.Image {
	sc := newSynthScreen(1920, 1080).withPanel()
	fill(sc.img, Rect{0, 27, 1920, 1080}, bg)
	return sc.img
}

// Setting the background's color by the desktop's command is confirmed by
// the background's own pixels changing color — not by waiting for a state
// concept that the screen never shows (waiting for one made the request miss
// and retry forever, right-clicking the desktop in a loop).
func TestBackgroundRandomColorSetByCommandIsVerified(t *testing.T) {
	t.Setenv("XDG_CURRENT_DESKTOP", "")
	t.Setenv("DESKTOP_SESSION", "")
	t.Setenv("XDG_SESSION_DESKTOP", "")
	s := newTestSpace(t)
	before := coloredDesktop(color.RGBA{0, 0, 0, 255})
	after := coloredDesktop(color.RGBA{30, 90, 200, 255})
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{before, after}}
	act.advance = src.advance
	r := NewRunner(RunnerDeps{Space: s, TaskID: "bg-random", Request: "change background to random color", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: func(ctx context.Context) (string, error) { return `{"windows":[]}`, nil },
		PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 20 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("change background to random color: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if len(act.rightClicks) != 0 {
		t.Fatalf("right-clicked the desktop for a color: %v", act.rightClicks)
	}
	if len(act.commands) == 0 || !regexp.MustCompile(`#[0-9a-f]{6}`).MatchString(act.commands[0]) {
		t.Fatalf("commands = %v, want the background command with a random #rrggbb color", act.commands)
	}
	met := false
	for _, e := range r.Episode().Expectations {
		if e.Relation == "color-changed" && e.Status == "met" {
			met = true
		}
	}
	if !met {
		t.Fatalf("expectations = %+v, want the color-changed expectation met", r.Episode().Expectations)
	}
}

// The right-click way (open the desktop's context menu) does not set a
// color: when the desktop's own command is there, the menu-click way is left
// out so the engine never opens the menu and closes it again in a loop.
func TestBackgroundColorDoesNotRightClickWhenCommandIsKnown(t *testing.T) {
	t.Setenv("XDG_CURRENT_DESKTOP", "")
	t.Setenv("DESKTOP_SESSION", "")
	t.Setenv("XDG_SESSION_DESKTOP", "")
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, Request: "change background to random color"})
	res := ResolveLocal(s.graph, "change background to random color")
	if res == nil {
		t.Fatal("did not resolve")
	}
	plans := r.usablePlans(r.s.Plans(res.ActionID, "background"), res, "background")
	if len(plans) == 0 {
		t.Fatal("no usable way to set the background's color")
	}
	haveCmd := false
	for _, p := range plans {
		if p.Primitive == "act.right-click" {
			t.Fatalf("a right-click is still tried for a color: %+v", p)
		}
		if p.Primitive == "act.run" && p.Command {
			haveCmd = true
		}
	}
	if !haveCmd {
		t.Fatalf("the desktop's command way is not among the ways: %+v", plans)
	}
}

// The desktop commands are filled in for the request: every placeholder is
// substituted (a random color becomes #rrggbb, {image} becomes the flat PNG
// of that color), and a color passed as a shell argument is quoted — a bare
// #rrggbb starts a shell comment ("xsetroot -solid #dee65d" ran "xsetroot
// -solid" and failed with "-solid requires an argument").
func TestBackgroundCommandsFilledAndColorQuoted(t *testing.T) {
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, Request: "change background to random color"})
	res := &Resolution{ConceptID: "background", ActOn: "background", ActionID: "act.set", ConceptName: "background",
		Params: map[string]any{"property": "color", "value": "random"}}

	var cmds []string
	for _, e := range s.graph.Out("background", RelDoneBy) {
		if c := e.MetaString("cmd"); c != "" {
			cmds = append(cmds, c)
		}
	}
	if len(cmds) == 0 {
		t.Fatal("no background commands in the graph")
	}
	seen := map[string]bool{}
	for _, raw := range cmds {
		filled, err := r.fillCommand(res, raw)
		if err != nil {
			t.Fatalf("fillCommand(%q): %v", raw, err)
		}
		for _, ph := range []string{"{color}", "{image}", "{name}", "{installer}", "{downloader}", "{browser}", "{url}", "{domain}"} {
			if strings.Contains(filled, ph) {
				t.Fatalf("the placeholder %s was left in %q", ph, filled)
			}
		}
		hex, _ := res.Params["valueHex"].(string)
		if !hexColorRe.MatchString(hex) {
			t.Fatalf("valueHex = %q, want a #rrggbb color", hex)
		}
		// Every color in the command is the request's color.
		if strings.Contains(raw, "{color}") && !strings.Contains(filled, hex) {
			t.Errorf("command %q does not carry the color %s", filled, hex)
		}
		// A color that is a bare shell argument is quoted: it is never
		// preceded by whitespace outside quotes.
		if i := strings.Index(filled, hex); i > 0 && !strings.ContainsAny(filled[i-1:i], `"'\`) {
			t.Errorf("the color %s is not quoted in %q (a shell reads # as a comment)", hex, filled)
		}
		seen[raw] = true
		// The KDE commands specifically: the color wallpaper script and the
		// wallpaper image must both get their value.
		switch {
		case strings.Contains(raw, "plasma-apply-wallpaperimage"):
			path := strings.TrimSpace(strings.TrimPrefix(filled, "plasma-apply-wallpaperimage"))
			if !strings.HasSuffix(path, ".png") {
				t.Errorf("plasma-apply-wallpaperimage got %q, want the flat PNG of the color", path)
			}
			if _, err := os.Stat(path); err != nil {
				t.Errorf("wallpaper image %q was not written: %v", path, err)
			}
		case strings.Contains(raw, "writeConfig"):
			if !strings.Contains(filled, `"Color","`+hex+`"`) {
				t.Errorf("the KDE color script got %q, want writeConfig with %s", filled, hex)
			}
		case strings.Contains(raw, "xsetroot -solid"):
			if !strings.Contains(filled, "xsetroot -solid '"+hex+"'") {
				t.Errorf("xsetroot command = %q, want the color quoted", filled)
			}
		}
	}
	// The xsetroot command is part of the graph: quoted there.
	found := false
	for raw := range seen {
		if strings.Contains(raw, "xsetroot -solid") {
			found = true
		}
	}
	if !found {
		t.Fatal("no xsetroot command in the graph")
	}
}

// A background that changed is confirmed on the screen itself: with windows
// covering part of the desktop the change shows in the share between them.
func TestColorChangedOnBackgroundWithWindowsOnScreen(t *testing.T) {
	s := newTestSpace(t)
	desk := func(bg color.RGBA) image.Image {
		sc := newSynthScreen(1920, 1080).withPanel()
		fill(sc.img, Rect{0, 27, 1920, 1080}, bg)
		// A window covering ~60% of the screen (a terminal and a calculator).
		fill(sc.img, Rect{0, 27, 1300, 1040}, color.RGBA{0x30, 0x30, 0x30, 255})
		return sc.img
	}
	before := s.NewObservation(desk(color.RGBA{0x2f, 0x3a, 0x52, 255}), "", image.Point{}, false, 0)
	after := s.NewObservation(desk(color.RGBA{0xde, 0xe6, 0x5d, 255}), "", image.Point{}, false, 0)
	screen := Rect{0, 0, 1920, 1080}
	if ok, why := colorChangedIn(after, before, screen, ""); !ok {
		t.Fatalf("a yellow background with windows on the screen was not seen as changed: %s", why)
	}
	if ok, why := colorChangedIn(after, before, screen, "#dee65d"); !ok {
		t.Fatalf("the named color was not seen on the background: %s", why)
	}
	// A spot fully under the window did not change: the old 40 px spot could
	// sit there while the background changed around it.
	underWindow := Rect{200, 200, 240, 240}
	if ok, _ := colorChangedIn(after, before, underWindow, ""); ok {
		t.Fatal("the covered spot reported a change")
	}
	// An unchanged screen is not a change.
	if ok, _ := colorChangedIn(before, before, screen, ""); ok {
		t.Fatal("an unchanged background reported a change")
	}
}

// The color-change expectation of a background request watches the whole
// screen (not a 40 px spot of it): the background is what lies between the
// windows.
func TestBackgroundColorExpectationCoversTheScreen(t *testing.T) {
	t.Setenv("XDG_CURRENT_DESKTOP", "")
	t.Setenv("DESKTOP_SESSION", "")
	t.Setenv("XDG_SESSION_DESKTOP", "")
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, Request: "change background to random color"})
	res := ResolveLocal(s.graph, "change background to random color")
	if res == nil {
		t.Fatal("did not resolve")
	}
	spot := &Instance{ConceptID: "background", ConceptName: "background", Rect: Rect{940, 520, 980, 560}}
	exps := r.expectations(res, Plan{Goal: "act.set", Primitive: "act.run", Command: true, Params: map[string]any{"host": true}}, spot)
	var cc *ExpectationState
	for _, e := range exps {
		if e.Relation == "color-changed" {
			cc = e
		}
	}
	if cc == nil {
		t.Fatalf("no color-changed expectation: %+v", exps)
	}
	if cc.Rect.W() < 1000 || cc.Rect.H() < 600 {
		t.Fatalf("color-changed expectation rect = %v, want the whole screen", cc.Rect)
	}
}
