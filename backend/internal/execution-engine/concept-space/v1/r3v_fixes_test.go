package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"testing"
)

// The Xfce background command starts with a monitor lookup, then a for-loop
// whose word list is on the header's line before "do": the binary of the
// command is the loop body's xfconf-query, never a word of the list (an
// uninstalled "binary" drops the command, leaving the empty-list variant
// that sets nothing on a fresh container).
func TestCommandBinarySkipsFlowedForList(t *testing.T) {
	cmd := `mon=$(xrandr --query | awk '/ connected/{print $1; exit}'); for d in $(xfconf-query -c xfce4-desktop -l 2>/dev/null | grep -E '^/backdrop/[^/]+/[^/]+/workspace[0-9]+/color1$' | sed -E 's#/color1$##' | sort -u) /backdrop/screen0/monitor$mon/workspace0; do xfconf-query -c xfce4-desktop -p $d/color1 -s '#2060e0' --create -t string; done`
	if got := commandBinary(cmd); got != "xfconf-query" {
		t.Fatalf("commandBinary(xfce backdrop) = %q, want xfconf-query", got)
	}
	if got := commandBinary(`until test -e /tmp/x; do xdotool key Escape; done`); got != "xdotool" {
		t.Fatalf("commandBinary(until-loop) = %q, want xdotool", got)
	}
	if got := commandBinary(`while true; do sleep 1; done`); got != "sleep" {
		t.Fatalf("commandBinary(while-loop) = %q, want sleep", got)
	}
}

// A maximized window covers the screen and is a window all the same: the
// window manager lists it, and the title bar prober's clean-up of pixel
// candidates must not throw the window manager's word away (a maximized
// browser would otherwise have "no window on screen to receive keys").
func TestMaximizedWindowManagersWindowSurvivesTheTitlebarCleanup(t *testing.T) {
	sc := newSynthScreen(1920, 1080).withPanel()
	wr := Rect{0, 27, 1920, 1080}
	sc.withWindow(wr)
	s := newTestSpace(t)
	wj := browserX11JSON(7, "Example Domain - Chromium", "chromium", true, wr)
	obs := s.NewObservation(sc.img, wj, image.Pt(960, 540), false, 0)
	obs.ReadText = true
	ctx := context.Background()
	for _, cid := range []string{"desktop.panel", "desktop.label", "desktop.window"} {
		if err := s.ensureEvidence(ctx, obs, cid, 0); err != nil {
			t.Fatal(err)
		}
	}
	wm := false
	for _, e := range obs.Evidence(CWindow) {
		if e.ProberID == "x11.windows" && e.Rect == wr {
			wm = true
		}
	}
	if !wm {
		var got []string
		for _, e := range obs.Evidence(CWindow) {
			got = append(got, e.ProberID+" "+formatRectTest(e.Rect))
		}
		t.Fatalf("the window manager's window %v was dropped from the windows on screen: %v", wr, got)
	}
}

func formatRectTest(r Rect) string {
	return strings.Join([]string{itoaTest(r.X0), itoaTest(r.Y0), itoaTest(r.X1), itoaTest(r.Y1)}, ",")
}

func itoaTest(n int) string {
	if n == 0 {
		return "0"
	}
	neg := n < 0
	if neg {
		n = -n
	}
	var b []byte
	for n > 0 {
		b = append([]byte{byte('0' + n%10)}, b...)
		n /= 10
	}
	if neg {
		return "-" + string(b)
	}
	return string(b)
}

// Chromium tints the tab strip (a gradient) and draws the active tab as a
// lighter block on it: the text prober reads the inactive tabs but loses the
// active tab's title inside its block, so a strip of two tabs was read as
// one (and "open a new tab" never saw the count change). The strip is read
// against each row's own colour as well, and a thin tall tab separator does
// not glue one tab's close mark to the next tab's favicon.
func TestBrowserTabStripOnGradientReadsEveryTab(t *testing.T) {
	raw := crashPageTestFont(t)
	sc := newSynthScreen(1920, 1080).withPanel()
	img := sc.img
	wr := Rect{0, 27, 1920, 1080}
	strip := Rect{0, 27, 1920, 60}
	// The Chromium strip: light blue, lighter at the bottom rows.
	for y := strip.Y0; y < strip.Y1; y++ {
		f := float64(y-strip.Y0) / float64(strip.H())
		c := color.RGBA{
			uint8(174 + f*37),
			uint8(187 + f*40),
			uint8(208 + f*45),
			255,
		}
		fill(img, Rect{0, y, 1920, y + 1}, c)
	}
	// Inactive tab 1: title far left; its close x at the right end; a thin
	// tall separator between the tabs.
	drawTestLine(t, raw, img, 14, "Example Domain", 74, 40)
	drawTestLine(t, raw, img, 12, "x", 250, 41)
	fill(img, Rect{274, 40, 277, 54}, color.RGBA{160, 178, 205, 255})
	// The active tab is a lighter block with its own title and close x.
	fill(img, Rect{282, 33, 514, 60}, color.RGBA{237, 242, 250, 255})
	drawTestLine(t, raw, img, 14, "Wikipedia", 312, 40)
	drawTestLine(t, raw, img, 12, "x", 490, 41)
	// The new-tab "+", then the toolbar with the address bar, then the page.
	drawTestLine(t, raw, img, 12, "+", 526, 41)
	fill(img, Rect{60, 70, 1820, 100}, color.RGBA{255, 255, 255, 255})
	drawTestLine(t, raw, img, 14, "wikipedia.org", 160, 78)
	fill(img, Rect{0, 109, 1920, 1080}, color.RGBA{250, 250, 250, 255})

	s := newTestSpace(t)
	wj := browserX11JSON(7, "Wikipedia - Chromium", "chromium", true, wr)
	obs := s.NewObservation(img, wj, image.Pt(1600, 900), true, 0)
	obs.ReadText = true
	ctx := context.Background()
	for _, cid := range []string{"desktop.panel", "desktop.label", "browser.tab"} {
		if err := s.ensureEvidence(ctx, obs, cid, 0); err != nil {
			t.Fatal(err)
		}
	}
	tabs := obs.Evidence("browser.tab")
	if len(tabs) != 2 {
		var got []string
		for _, tb := range tabs {
			got = append(got, formatRectTest(tb.Rect))
		}
		t.Fatalf("tabs read on the gradient strip = %d (%v), want 2 (the inactive tab and the active one)", len(tabs), got)
	}
}

// Two windows lying exactly on top of one another (a maximized terminal in
// front of the browser) are two windows: the window manager's id in the
// evidence tells them apart, so the browser's own window is the one raised to
// take a key (a click at the browser's focus spot would land on the terminal
// and Ctrl+T would open a terminal tab, not a browser tab).
func TestStackedWindowsAreToldApartByTheirID(t *testing.T) {
	sc := newSynthScreen(1920, 1080).withPanel()
	wr := Rect{0, 27, 1920, 1080}
	sc.withWindow(wr)
	s := newTestSpace(t)
	wj := `{"windows":[
	  {"id":11,"title":"Terminal - root@host: /app","class":"Xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":true,"stackRank":2,"state":[]},
	  {"id":12,"title":"Example Domain - Chromium","class":"Chromium-browser","instance":"chromium-browser","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":false,"stackRank":1,"state":[]}]}`
	obs := s.NewObservation(sc.img, wj, image.Pt(960, 540), false, 0)
	obs.ReadText = true
	ctx := context.Background()
	if err := s.ensureEvidence(ctx, obs, "desktop.label", 0); err != nil {
		t.Fatal(err)
	}
	if err := s.ensureEvidence(ctx, obs, CWindow, 0); err != nil {
		t.Fatal(err)
	}
	r := &Runner{s: s}
	var browser *Instance
	for _, inst := range r.programInstances(ctx, obs, "desktop.web-browser", 12) {
		if inst.Identified && x11WindowIDOf(inst) == 12 {
			browser = inst
		}
	}
	if browser == nil {
		t.Fatal("the browser window was not found by its window manager id")
	}
	top, self, covered := topWindowOver(obs, browser)
	if !covered || top.ID != 11 || self.ID != 12 {
		t.Fatalf("topWindowOver = top %d self %d covered %v, want top 11 self 12 covered true", top.ID, self.ID, covered)
	}
	// The generic window instance the evaluator makes carries the id too.
	for _, inst := range r.programInstances(ctx, obs, CWindow, 12) {
		if inst.Rect == wr && x11WindowIDOf(inst) == 0 && inst.Anchor != nil && inst.Anchor.ProberID == "x11.windows" {
			t.Fatalf("a window-manager window lost its id: %v %v", inst.Rect, inst.Anchor.Details)
		}
	}
}
