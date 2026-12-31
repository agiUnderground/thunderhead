package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"testing"

	"golang.org/x/image/font"
)

// ---- A top panel above maximized windows is still a panel --------------------
//
// A maximized window fills the screen right under the top panel: the rows
// below the panel are window content, not the desktop. The panel must not be
// taken for a window's title bar (the clock on it could then never be found).

func TestPanelAboveMaximizedWindowIsAPanel(t *testing.T) {
	raw := crashPageTestFont(t)
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).img
	// The desktop with a top panel and its clock at the right end.
	fill(img, Rect{0, 0, 1920, 27}, panelColor)
	drawTestLine(t, raw, img, 14, "16:09", 1830, 3)
	// A maximized window filling the rest of the screen.
	win := Rect{0, 27, 1920, 1080}
	fill(img, Rect{win.X0, win.Y0, win.X1, win.Y1}, windowBody)
	fill(img, Rect{win.X0, win.Y0, win.X1, win.Y0 + 26}, windowHeader)
	wj := `{"windows":[` + kdeAppWindow(7, "notes - Mousepad", "Mousepad", 5, win) + `]}`
	obs := s.NewObservation(img, wj, image.Pt(960, 540), true, 0)
	obs.ReadText = true
	evs := probe(t, &panelProber{}, obs, Scope{Space: s})
	found := false
	for _, e := range evs {
		if e.ConceptID == "desktop.panel" && e.Rect.Y0 == 0 && e.Rect.W() >= 1800 {
			found = true
		}
	}
	if !found {
		t.Fatalf("the top panel above a maximized window was not found: %+v", evs)
	}
	// And the clock on it is identified.
	_ = s.ensureEvidence(context.Background(), obs, "desktop.panel", 0)
	_ = s.ensureProber(context.Background(), obs, "pixel.panel-items", "desktop.panel-button", "desktop.panel")
	var clock *Instance
	for _, inst := range s.NewEvaluator(obs).Evaluate(context.Background(), "de.panel-clock", 8) {
		if inst.Identified {
			clock = inst
			break
		}
	}
	if clock == nil {
		t.Fatalf("no panel clock on the panel above the maximized window (panels: %+v)", obs.Evidence("desktop.panel"))
	}
	if _, cy := clock.Rect.Center(); cy > 100 {
		t.Fatalf("clock found at %v, not on the top panel", clock.Rect)
	}
}

// ---- Tiling two named programs is one clause, and "file manager" stays the
// file manager ---------------------------------------------------------------

func TestProgramsInTextPrefersTheLongerName(t *testing.T) {
	g := SeedGraph()
	tokens := Tokenize("tile the terminal and the file manager side by side")
	progs := programsInText(g, tokens, vocabulary(g))
	ids := make([]string, 0, len(progs))
	for _, p := range progs {
		ids = append(ids, p.id)
	}
	if len(ids) != 2 || ids[0] != "desktop.terminal" || ids[1] != "desktop.file-manager" {
		t.Fatalf("programsInText = %v, want [desktop.terminal desktop.file-manager] (never Nautilus via its one-word alias \"files\")", ids)
	}
}

func TestClausesKeepTwoProgramsTiledTogether(t *testing.T) {
	got := Clauses("tile the terminal and the file manager side by side")
	if len(got) != 1 {
		t.Fatalf("Clauses = %q, want one clause (one tiling of two windows)", got)
	}
	got = Clauses("put the calculator and the terminal side by side")
	if len(got) != 1 {
		t.Fatalf("Clauses = %q, want one clause", got)
	}
	// Real two-step requests still split.
	if c := Clauses("open a terminal and create a folder called work"); len(c) != 2 {
		t.Fatalf("Clauses = %q, want two clauses", c)
	}
	if c := Clauses("close the terminal and move the file manager to the left half"); len(c) != 2 {
		t.Fatalf("Clauses = %q, want two clauses", c)
	}
}

// ---- Reading a background color setting back ---------------------------------

func TestSettingReadbackCommand(t *testing.T) {
	xfce := `mon=$(xrandr --query | awk '/ connected/{print $1; exit}'); xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor$mon/workspace0/color-style -s 1 --create -t int; xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor$mon/workspace0/color1 -s '#ff8000' --create -t string`
	got, ok := settingReadbackCommand(xfce, "#ff8000")
	if !ok {
		t.Fatalf("no readback for the xfce color command")
	}
	if !strings.HasPrefix(got, "mon=$(xrandr") || !strings.HasSuffix(got, "xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor$mon/workspace0/color1") {
		t.Fatalf("xfce readback = %q, want the shell set-up kept and the color query without -s", got)
	}
	if strings.Contains(got, colorOfOrange) {
		t.Fatalf("xfce readback still names the color it wrote: %q", got)
	}
	if _, ok := settingReadbackCommand(xfce, "#00ff00"); ok {
		t.Fatalf("a color the command never wrote must not be read back")
	}
	// The Xfce way that sets a flat image of the color as the wallpaper.
	xfceImg := `mon=$(xrandr --query | awk '/ connected/{print $1; exit}'); xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor$mon/workspace0/last-image -s /tmp/concept-space/colorff8000.png --create -t string; xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor$mon/workspace0/image-style -s 5 --create -t int`
	got, ok = settingReadbackCommand(xfceImg, "#ff8000")
	if !ok || !strings.HasSuffix(got, "xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor$mon/workspace0/last-image") {
		t.Fatalf("xfce image readback = %q (%v)", got, ok)
	}
	gnome := `gsettings set org.gnome.desktop.background picture-options 'none' && gsettings set org.gnome.desktop.background primary-color '#ff8000'`
	got, ok = settingReadbackCommand(gnome, "#ff8000")
	if !ok || got != "gsettings get org.gnome.desktop.background primary-color" {
		t.Fatalf("gsettings readback = %q (%v)", got, ok)
	}
}

// colorOfOrange is the hex the seed graph gives the color orange.
const colorOfOrange = "#f08020"

// ---- A terminal prompt with a block cursor at its end ------------------------
//
// The block cursor after the prompt reads as a letter ("I"), and the
// scrollbar down the right edge reads as more of them: the prompt line comes
// out as "root@host:/app# I |N" and must still be a shell prompt.

func TestShellPromptLineWithCursorNoise(t *testing.T) {
	for _, line := range []string{
		"root@f7ee75f3897l:/app# I",
		"root@f7ee75f3897l:/app# I |N",
		"user@host:~$ l",
		"user@host:~$ B",
	} {
		if !shellPromptLine(line) {
			t.Errorf("shellPromptLine(%q) = false, want true (the cursor read as a letter after the prompt)", line)
		}
	}
	// A prompt with a command typed after it is not a bare prompt.
	for _, line := range []string{
		"user@host:/tmp$ python3",
		"root@host:/app# rm -f -- /tmp/x",
	} {
		if shellPromptLine(line) {
			t.Errorf("shellPromptLine(%q) = true, want false", line)
		}
	}
}

func TestTerminalPromptWithCursorAndScrollbarRecognized(t *testing.T) {
	d := newTextDrawer(t)
	w, h := 900, 400
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	bg := color.RGBA{24, 24, 24, 255}
	fill(img, Rect{0, 0, w, h}, bg)
	// the scrollbar down the right edge, as a terminal draws one
	fill(img, Rect{w - 12, 0, w, h}, color.RGBA{110, 110, 110, 255})
	ink := color.RGBA{232, 232, 232, 255}
	prompt := "root@f7ee75f38971:/app#"
	d.draw(img, 8, 40, prompt, ink)
	// the block cursor right after the prompt
	tw := font.MeasureString(d.face, prompt).Ceil()
	fill(img, Rect{8 + tw + 3, 29, 8 + tw + 12, 43}, ink)
	s := newTestSpace(t)
	obs := s.NewObservation(img, `{"windows":[]}`, image.Point{0, 0}, false, 0)
	lines := terminalLastLines(obs, &x11Window{Width: w, Height: h}, 3)
	if at, ok := terminalAtShellPrompt(obs, &x11Window{Width: w, Height: h}); !at || !ok {
		t.Fatalf("terminalAtShellPrompt = (%v, %v), want the prompt recognized (lines %q)", at, ok, lines)
	}
}

// ---- A busy panel (many window buttons) is still a panel --------------------
//
// The pixels of a top panel filled with window buttons, a workspace switcher
// and a clock are no longer one uniform strip: the window manager's dock
// window says where the panel is, and the clock on it is found again.

func TestBusyPanelFromWindowManagerCarriesTheClock(t *testing.T) {
	raw := crashPageTestFont(t)
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).img
	fill(img, Rect{0, 0, 1920, 27}, panelColor)
	// many window buttons across the panel
	for i := 0; i < 9; i++ {
		fill(img, Rect{130 + i*170, 2, 130 + i*170 + 140, 25}, greyBlock)
	}
	drawTestLine(t, raw, img, 14, "16:09", 1830, 3)
	// a maximized window right below the panel
	fill(img, Rect{0, 27, 1920, 1080}, windowBody)
	wj := `{"workArea":{"x":0,"y":27,"width":1920,"height":1053},"windows":[` +
		`{"id":1,"title":"xfce4-panel","class":"Xfce4-panel","instance":"xfce4-panel","type":"dock","x":0,"y":0,"width":1920,"height":27,"stackRank":9,"state":[]},` +
		kdeAppWindow(7, "notes - Mousepad", "Mousepad", 5, Rect{0, 27, 1920, 1080}) + `]}`
	obs := s.NewObservation(img, wj, image.Pt(960, 540), true, 0)
	obs.ReadText = true
	ctx := context.Background()
	_ = s.ensureEvidence(ctx, obs, CPanel, 0)
	fromWM := false
	for _, e := range obs.Evidence(CPanel) {
		if e.ProberID == "x11.windows" && e.Rect.Y0 == 0 && e.Rect.W() == 1920 && e.Rect.H() == 27 {
			fromWM = true
		}
	}
	if !fromWM {
		t.Fatalf("the dock window did not become the panel: %+v", obs.Evidence(CPanel))
	}
	_ = s.ensureProber(ctx, obs, "pixel.panel-items", "desktop.panel-button", "desktop.panel")
	var clock *Instance
	for _, inst := range s.NewEvaluator(obs).Evaluate(ctx, "de.panel-clock", 8) {
		if inst.Identified {
			clock = inst
			break
		}
	}
	if clock == nil {
		t.Fatalf("no panel clock on the busy panel (panels: %+v, items: %d)", obs.Evidence(CPanel), len(obs.Evidence("desktop.panel-button")))
	}
	if _, cy := clock.Rect.Center(); cy > 100 {
		t.Fatalf("clock found at %v, not on the top panel", clock.Rect)
	}
}

// ---- The answer box on the desktop does not outstay its welcome ------------

func TestAnswerBoxDurationIsBounded(t *testing.T) {
	if got := sayDuration(1); got != sayMinSec {
		t.Fatalf("sayDuration(1) = %d, want the minimum %d", got, sayMinSec)
	}
	if got := sayDuration(200); got != sayMaxSec {
		t.Fatalf("sayDuration(200) = %d, want the cap %d (a long report must not cover the next step for half a minute)", got, sayMaxSec)
	}
	for _, n := range []int{3, 10, 40} {
		if got := sayDuration(n); got < sayMinSec || got > sayMaxSec {
			t.Fatalf("sayDuration(%d) = %d, outside [%d,%d]", n, got, sayMinSec, sayMaxSec)
		}
	}
	// Taking down a box that is not up is harmless.
	DismissMessage()
	DismissMessage()
}
