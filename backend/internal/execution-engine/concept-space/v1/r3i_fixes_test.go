package conceptspace

import (
	"context"
	"image"
	"strings"
	"testing"
)

// "maximize the active window" names the window in use, not the input-focus
// state (ui.focus, also aliased "active window") and not background settings
// — the window manager maximizes the window that is active.
func TestActiveWindowResolvesToDesktopWindow(t *testing.T) {
	g := SeedGraph()
	for _, text := range []string{
		"maximize the active window",
		"maximize the current window",
		"maximize the focused window",
		"maximize the foreground window",
		"minimize the active window",
		"close the active window",
		"restore the active window",
	} {
		res := ResolveLocal(g, text)
		if res == nil {
			t.Fatalf("%q did not resolve", text)
		}
		if res.ConceptID != CWindow || res.ActOn != CWindow {
			t.Errorf("%q → concept=%s actOn=%s, want %s", text, res.ConceptID, res.ActOn, CWindow)
		}
		if res.Params["window"] != "active" {
			t.Errorf("%q → params=%v, want window=active", text, res.Params)
		}
	}
	if res := ResolveLocal(g, "maximize the active window"); res == nil || res.ActionID != "act.maximize" {
		t.Errorf("maximize the active window → %+v, want act.maximize", res)
	}
	// A named program still wins ("maximize the terminal").
	if res := ResolveLocal(g, "maximize the terminal"); res == nil || res.ConceptID != "desktop.terminal" {
		t.Errorf("maximize the terminal → %+v", res)
	}
}

// A block cursor at the end of the prompt is read as noise letters ("Lj"):
// the prompt is still a shell waiting for a command; a command typed at the
// prompt is not.
func TestShellPromptLineToleratesCursorNoise(t *testing.T) {
	for _, line := range []string{
		"root@284df7a5dcf0:/app#",
		"root@284df7a5dcf0:/app# Lj B",
		"root@284df7a5dcf0:/app# I B",
		"root@host:~$ N",
		"[user@host ~]$",
	} {
		if !shellPromptLine(line) {
			t.Errorf("shellPromptLine(%q) = false, want true", line)
		}
	}
	for _, line := range []string{
		"root@284df7a5dcf0:/app# uname -r B",
		"root@284df7a5dcf0:/app# ls",
		"root@284df7a5dcf0:/app# pwd",
		"Linux 284df7a5dcf0 7.0.0-56-generic",
		">>> ",
	} {
		if shellPromptLine(line) {
			t.Errorf("shellPromptLine(%q) = true, want false", line)
		}
	}
}

// With the desktop covered by windows the color change is confirmed from the
// desktop's own settings (xfconf / gsettings) and remembered for questions.
func TestCoveredBackgroundConfirmedFromSetting(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).withPanel().img
	obs := s.NewObservation(img, "", image.Pt(960, 540), true, 0)
	if got := screenCoveredShare(obs); got != 0 {
		t.Errorf("empty desktop covered share = %.2f, want 0", got)
	}
	full := `{"windows":[{"id":7,"title":"Terminal","class":"Xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":true,"stackRank":3}]}`
	obs2 := s.NewObservation(img, full, image.Pt(960, 975), true, 0)
	if got := screenCoveredShare(obs2); got < 0.8 {
		t.Errorf("maximized window covered share = %.2f, want >= 0.8", got)
	}
	rd := &fakeReader{out: "/backdrop/screen0/monitorscreen/workspace0/color1 #f08020\n/backdrop/screen0/monitorscreen/workspace0/last-image /tmp/concept-space/colorf08020.png\n"}
	r := &Runner{s: s, raw: rd}
	if !r.backgroundSettingShows(context.Background(), "#f08020") {
		t.Error("backgroundSettingShows(#f08020) = false, want true")
	}
	if r.backgroundSettingShows(context.Background(), "#ffc0cb") {
		t.Error("backgroundSettingShows(#ffc0cb) = true, want false")
	}
	r.rememberBackgroundColor("#f08020")
	if f, ok := s.Memory().GetFact("background.color"); !ok || f.Value != "#f08020" {
		t.Errorf("background.color fact = %v (%v), want #f08020", f, ok)
	}
}

type fakeReader struct {
	fakeActuator
	out string
}

func (f *fakeReader) Read(ctx context.Context, command string) (string, error) { return f.out, nil }

// The Xfce background command writes the flat color image to every backdrop
// (so an image wallpaper is replaced) with image-style 5 and the colour as
// the fallback — a color1 alone does not repaint over an image.
func TestBackgroundCommandReplacesImageOnEveryBackdrop(t *testing.T) {
	g := SeedGraph()
	found := false
	for _, e := range g.Out("background", RelDoneBy) {
		cmd := e.MetaString("cmd")
		if !containsAll(cmd, "xfce4-desktop", "last-image", "image-style -s 5", "color1", "workspace[0-9]") {
			continue
		}
		found = true
	}
	if !found {
		t.Error("no Xfce background command sets last-image + image-style 5 + color1 on every backdrop")
	}
}

func containsAll(s string, subs ...string) bool {
	for _, sub := range subs {
		if !strings.Contains(s, sub) {
			return false
		}
	}
	return true
}
