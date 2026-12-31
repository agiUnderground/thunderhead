package conceptspace

import (
	"context"
	"image"
	"image/color"
	"image/png"
	"os"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// chromiumStripScreen paints a maximized Chromium window the way Chromium
// draws it on the Xfce desktop: the tab strip at the very top of the window
// (no window-manager title bar of its own — the header probers still find a
// band there), a tinted strip with the active tab as a lighter face on it,
// one tab per 238 px with a favicon, a title and a close mark, the new-tab
// "+" at the end, and a toolbar under it whose own labels (the navigation
// marks, the profile button) are read as text too. Returns the image and the
// label rects, left to right.
func chromiumStripScreen(t *testing.T, raw []byte, tabs []string, active int, title, url string) (*image.RGBA, []Rect) {
	t.Helper()
	sc := newSynthScreen(1920, 1080).withPanel()
	img := sc.img
	fill(img, Rect{0, 27, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	// The strip: its top edge a shade darker, the rest tinted.
	fill(img, Rect{0, 27, 1920, 34}, color.RGBA{181, 195, 217, 255})
	fill(img, Rect{0, 34, 1920, 66}, color.RGBA{209, 224, 250, 255})
	var rects []Rect
	x := 0
	for i, name := range tabs {
		if i == active {
			fill(img, Rect{x + 2, 35, x + 236, 66}, color.RGBA{252, 252, 252, 255})
		}
		// the favicon: a small, light globe the reader takes for a mark
		fill(img, Rect{x + 57, 45, x + 67, 53}, color.RGBA{0x8a, 0x8a, 0x8a, 255})
		r := drawPageText(t, raw, img, 13, color.RGBA{0x20, 0x20, 0x20, 255}, name, x+82, 40)
		rects = append(rects, r)
		// the close mark (an ×) at the right end of the tab
		mark := color.RGBA{0x50, 0x50, 0x50, 255}
		for d := -4; d <= 4; d++ {
			img.Set(x+207+d, 45+d, mark)
			img.Set(x+207+d, 45-d, mark)
			img.Set(x+208+d, 45+d, mark)
			img.Set(x+208+d, 45-d, mark)
		}
		x += 238
	}
	// the new-tab "+"
	fill(img, Rect{x + 10, 43, x + 18, 44}, color.RGBA{0x40, 0x40, 0x40, 255})
	fill(img, Rect{x + 14, 39, x + 15, 48}, color.RGBA{0x40, 0x40, 0x40, 255})
	// the toolbar: the navigation marks at the left, the address pill, the
	// profile mark at the right (two more labels in this row).
	fill(img, Rect{0, 66, 1920, 113}, color.RGBA{255, 255, 255, 255})
	fill(img, Rect{14, 80, 34, 100}, color.RGBA{0x50, 0x50, 0x50, 255})
	fill(img, Rect{46, 80, 66, 100}, color.RGBA{0x50, 0x50, 0x50, 255})
	fill(img, Rect{120, 73, 1834, 108}, color.RGBA{241, 243, 244, 255})
	drawPageText(t, raw, img, 14, color.RGBA{0x20, 0x20, 0x20, 255}, url, 160, 82)
	fill(img, Rect{1850, 78, 1872, 100}, color.RGBA{0x30, 0x90, 0xd8, 255})
	// the page
	drawPageText(t, raw, img, 20, color.RGBA{0x10, 0x10, 0x10, 255}, "Example Domain", 760, 300)
	return img, rects
}

var chromiumWin = Rect{0, 27, 1920, 1080}

func chromiumX11(title string, active bool) string {
	return browserX11JSON(31457286, title, "chromium-browser", active, chromiumWin)
}

// The tab strip of a Chromium window is at the very top of the window, inside
// the header band the header probers find: it is the strip, not a title bar —
// its tabs are read (the active one by its lighter face), never the toolbar's
// labels under it.
func TestChromiumStripReadInsideHeaderBand(t *testing.T) {
	raw := crashPageTestFont(t)
	tabs := []string{"New Tab", "Example Domain", "Example Domain", "Wikipedia", "Kernel", "Python"}
	img, _ := chromiumStripScreen(t, raw, tabs, 5, "Welcome to Python.org - Chromium", "https://www.python.org/")
	s := newTestSpace(t)
	obs := s.NewObservation(img, chromiumX11("Welcome to Python.org - Chromium", true), image.Pt(1800, 90), true, 0)
	obs.ReadText = true
	// The window manager's header band, as x11.windows and pixel.header
	// report it for a maximized window under the panel.
	obs.Add(&Evidence{ConceptID: "desktop.window-header", ProberID: "x11.windows", Conf: 0.85, Rect: Rect{0, 27, 1920, 61}, At: time.Now()})
	r := &Runner{s: s}
	st := r.browserStripOf(context.Background(), obs, x11Window{ID: 31457286, Title: "Welcome to Python.org - Chromium", Class: "chromium-browser", X: 0, Y: 27, Width: 1920, Height: 1053, Active: true})
	if st == nil {
		t.Fatalf("no strip read; tab evidence: %v", rectsOf(obs.Evidence("browser.tab")))
	}
	if len(st.tabs) != len(tabs) {
		for i, tb := range st.tabs {
			t.Logf("tab %d %v %q", i, tb, st.labels[i])
		}
		t.Fatalf("tabs read = %d (%v), want %d", len(st.tabs), st.tabs, len(tabs))
	}
	for i, tb := range st.tabs {
		cx, _ := tb.Center()
		if cx < i*238 || cx >= (i+1)*238 {
			t.Fatalf("tab %d at %v is not the %d-th tab of the strip", i, tb, i)
		}
	}
	want := []string{"New Tab", "Example Domain", "Example Domain", "Wikipedia", "Kernel", "Python"}
	for i, l := range st.labels {
		if !strings.EqualFold(strings.TrimSpace(l), want[i]) && tabLabelMatches(l, strings.Fields(want[i])) == 0 {
			t.Fatalf("tab %d read %q, want %q", i, l, want[i])
		}
	}
	if st.active != 5 {
		t.Fatalf("active tab = %d (%q), want 5 (the lighter face: Python)", st.active, labelAt(st.labels, st.active))
	}
	// The toolbar's labels are not tabs.
	for _, tb := range st.tabs {
		if tb.Y0 > 66 {
			t.Fatalf("a toolbar label counted as a tab: %v", tb)
		}
	}
	// The window title names the active tab as well when the faces do not
	// tell (a strip of one colour): the longest label that is in the title.
	if i := tabNamedByTitle(want, "Welcome to Python.org - Chromium"); i != 5 {
		t.Fatalf("tabNamedByTitle = %d, want 5", i)
	}
	if i := tabNamedByTitle([]string{"Example Domain", "New Tab"}, "New Tab - Chromium"); i != 1 {
		t.Fatalf("tabNamedByTitle = %d, want 1", i)
	}
	if browserTitleCore("Example Domain - Chromium") != "Example Domain" || browserTitleCore("Wikipedia — Mozilla Firefox") != "Wikipedia" {
		t.Fatalf("browserTitleCore strips the browser's name: %q / %q", browserTitleCore("Example Domain - Chromium"), browserTitleCore("Wikipedia — Mozilla Firefox"))
	}
}

// A click on a tab lands inside its title, right of the previous tab's close
// mark and the favicon that the reader merges into the label's left.
func TestTabClickPointIsInsideTheTitle(t *testing.T) {
	x, y := tabClickPoint(Rect{1262, 42, 1374, 54})
	if x < 1262+40 || x > 1374-10 || y != 48 {
		t.Fatalf("click point (%d,%d) is not inside the title of the tab", x, y)
	}
	x, _ = tabClickPoint(Rect{228, 39, 398, 55}) // "x @) Example Domain"
	if x < 228+60 || x > 398-10 {
		t.Fatalf("click point (%d) is on the close mark / favicon side of the tab", x)
	}
}

// pickTab: by the label's words, by place (last, first, nth, next,
// previous, active), with an honest reason when there is no such tab.
func TestPickTabByNameAndPlace(t *testing.T) {
	st := &browserStrip{tabs: make([]Rect, 5), labels: []string{"New Tab", "Example Domain", "Wikipedia", "kernel.org", "Python"}, active: 3}
	for i := range st.tabs {
		st.tabs[i] = Rect{i * 200, 40, i*200 + 150, 54}
	}
	cases := []struct {
		sel, pos string
		want     int
	}{
		{"wikipedia", "", 2}, {"kernel", "", 3}, {"python.org", "", 4}, {"example domain", "", 1},
		{"", "last", 4}, {"", "first", 0}, {"", "nth:3", 2}, {"", "active", 3}, {"", "", 3}, {"", "next", 4}, {"", "previous", 2},
	}
	for _, c := range cases {
		i, why := st.pickTab(c.sel, c.pos)
		if i != c.want {
			t.Fatalf("pickTab(%q,%q) = %d (%s), want %d", c.sel, c.pos, i, why, c.want)
		}
	}
	for _, c := range []struct{ sel, pos string }{{"gnome", ""}, {"", "nth:9"}, {"", "nth:0"}} {
		i, why := st.pickTab(c.sel, c.pos)
		if i != -1 || why == "" {
			t.Fatalf("pickTab(%q,%q) = %d (%q), want -1 with a reason", c.sel, c.pos, i, why)
		}
	}
	// next from the last tab / previous from the first: nothing there.
	last := &browserStrip{tabs: make([]Rect, 3), labels: []string{"a", "b", "c"}, active: 2}
	if i, why := last.pickTab("", "next"); i != -1 || !strings.Contains(why, "last") {
		t.Fatalf("next past the last tab: %d %q", i, why)
	}
	if i, _ := last.pickTab("", "previous"); i != 1 {
		t.Fatalf("previous from the last tab = %d, want 1", i)
	}
	// "kernel" also matches a misread "kemel.org" the way the reader writes it.
	if i, _ := st.pickTab("kernet", ""); i != 3 {
		t.Fatalf("a misread label still picks its tab: %d", i)
	}
}

// "switch to the tab with wikipedia": the tab is picked on the strip, its
// label clicked, and the switch confirmed by the active face moving onto it
// (and the window title following).
func TestSwitchToNamedTabClicksItsLabel(t *testing.T) {
	raw := crashPageTestFont(t)
	tabs := []string{"Example Domain", "Wikipedia", "kernel.org", "Python"}
	before, _ := chromiumStripScreen(t, raw, tabs, 3, "Welcome to Python.org - Chromium", "https://www.python.org/")
	after, _ := chromiumStripScreen(t, raw, tabs, 1, "Wikipedia - Chromium", "https://www.wikipedia.org/")
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{before, after}}
	act.advance = func() {
		if len(act.clicks) > 0 {
			src.advance()
		}
	}
	windows := func(ctx context.Context) (string, error) {
		if src.acted == 0 {
			return chromiumX11("Welcome to Python.org - Chromium", true), nil
		}
		return chromiumX11("Wikipedia - Chromium", true), nil
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "sw1", Request: "switch to the tab with wikipedia", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 10 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("switch tab: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s)", rep.status, rep.message)
	}
	if len(act.clicks) != 1 {
		t.Fatalf("clicks = %v, want one click on the tab's label", act.clicks)
	}
	cx, cy := act.clicks[0][0], act.clicks[0][1]
	if cx < 238 || cx >= 476 || cy < 36 || cy > 64 {
		t.Fatalf("the click (%d,%d) is not on the second tab's label (238..476, 36..64)", cx, cy)
	}
	if len(act.keys) != 0 {
		t.Fatalf("keys = %v, want none (a tab is shown by its click)", act.keys)
	}
	if !strings.Contains(rep.detail, "switched to the tab") || !strings.Contains(strings.ToLower(rep.detail), "wikipedia") {
		t.Fatalf("detail = %q", rep.detail)
	}
}

// Switching to the tab that is shown already is "already so", with no click.
func TestSwitchToShownTabIsAlreadySo(t *testing.T) {
	raw := crashPageTestFont(t)
	tabs := []string{"Example Domain", "Wikipedia", "kernel.org"}
	img, _ := chromiumStripScreen(t, raw, tabs, 1, "Wikipedia - Chromium", "https://www.wikipedia.org/")
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img, img}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) { return chromiumX11("Wikipedia - Chromium", true), nil }
	r := NewRunner(RunnerDeps{Space: s, TaskID: "sw2", Request: "switch to the tab with wikipedia", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("switch tab: %v", err)
	}
	if rep.status != executionengine.StatusCompleted || !strings.Contains(rep.detail, "already") {
		t.Fatalf("status = %s (%s), want completed/already so", rep.status, rep.message)
	}
	if len(act.clicks) != 0 {
		t.Fatalf("clicks = %v, want none for the tab already shown", act.clicks)
	}
}

// A tab the request names that is not on the strip is an honest miss: no
// click anywhere.
func TestSwitchToUnknownTabFailsHonestly(t *testing.T) {
	raw := crashPageTestFont(t)
	tabs := []string{"Example Domain", "Wikipedia", "kernel.org"}
	img, _ := chromiumStripScreen(t, raw, tabs, 1, "Wikipedia - Chromium", "https://www.wikipedia.org/")
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img, img}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) { return chromiumX11("Wikipedia - Chromium", true), nil }
	r := NewRunner(RunnerDeps{Space: s, TaskID: "sw3", Request: "switch to the tab with gnome", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("switch tab: %v", err)
	}
	if rep.status == executionengine.StatusCompleted {
		t.Fatalf("reported success for a tab that is not there: %s", rep.message)
	}
	if len(act.clicks) != 0 || len(act.keys) != 0 {
		t.Fatalf("acted on a tab that is not there: clicks=%v keys=%v", act.clicks, act.keys)
	}
	if !strings.Contains(rep.detail, "gnome") {
		t.Fatalf("detail = %q, want it to name the tab that was not found", rep.message)
	}
}

// "close the tab with kernel": a background tab whose close mark is on the
// strip is closed by clicking that mark (the tab shown stays); when the
// strip shows no close mark there, the tab is shown by a click on its label
// and closed with Ctrl+W. The strip shows one tab less either way.
func TestCloseNamedTabShowsItThenClosesIt(t *testing.T) {
	raw := crashPageTestFont(t)
	tabs := []string{"Example Domain", "Wikipedia", "kernel.org", "Python"}
	shown, _ := chromiumStripScreen(t, raw, tabs, 3, "Welcome to Python.org - Chromium", "https://www.python.org/")
	onKernel, _ := chromiumStripScreen(t, raw, tabs, 2, "kernel.org - Chromium", "https://kernel.org/")
	after, _ := chromiumStripScreen(t, raw, []string{"Example Domain", "Wikipedia", "Python"}, 2, "Welcome to Python.org - Chromium", "https://www.python.org/")

	run := func(frames []image.Image) (*fakeActuator, *fakeReporter) {
		s := newTestSpace(t)
		act := &fakeActuator{}
		rep := &fakeReporter{}
		src := &frameSource{frames: frames}
		act.advance = func() {
			if len(act.keys) > 0 || len(act.clicks) > 0 {
				src.advance()
			}
		}
		windows := func(ctx context.Context) (string, error) {
			if len(frames) == 4 && src.acted == 2 {
				return chromiumX11("kernel.org - Chromium", true), nil
			}
			return chromiumX11("Welcome to Python.org - Chromium", true), nil
		}
		r := NewRunner(RunnerDeps{Space: s, TaskID: "cl1", Request: "close the tab with kernel", Reporter: rep, Actuator: act, NoSentinel: true,
			Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 12 * time.Second})
		if err := r.Run(context.Background()); err != nil {
			t.Fatalf("close the tab with kernel: %v", err)
		}
		return act, rep
	}

	// 1. The close mark on the strip: one click on it, no key, no tab switch.
	act, rep := run([]image.Image{shown, after})
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s)", rep.status, rep.message)
	}
	var clickX, clickY int
	for _, c := range act.clicks {
		if c[1] >= 36 && c[1] <= 64 {
			clickX, clickY = c[0], c[1]
		}
	}
	// kernel.org is the third tab (476..714): its close mark is at its right end.
	if clickX < 620 || clickX >= 714 || clickY < 36 || clickY > 64 {
		t.Fatalf("the tab click (%d,%d) is not the close mark of kernel.org's tab (620..714, 36..64); clicks=%v", clickX, clickY, act.clicks)
	}
	if len(act.keys) != 0 {
		t.Fatalf("keys = %v, want none (the close mark closes it)", act.keys)
	}
	if !strings.Contains(rep.detail, "kernel") || !strings.Contains(rep.detail, "3 tab(s) now (4 before)") {
		t.Fatalf("detail = %q, want the named tab and the strip count 4 → 3", rep.detail)
	}

	// 2. No close mark takes effect: the tab is shown by a click on its label
	// and closed with Ctrl+W.
	act2, rep2 := run([]image.Image{shown, shown, onKernel, after})
	if rep2.status != executionengine.StatusCompleted {
		t.Fatalf("fallback: status = %s (%s)", rep2.status, rep2.message)
	}
	if len(act2.keys) != 1 || act2.keys[0] != "ctrl+w" {
		t.Fatalf("fallback keys = %v, want [ctrl+w]", act2.keys)
	}
	if !strings.Contains(rep2.detail, "kernel") || !strings.Contains(rep2.detail, "3 tab(s) now (4 before)") {
		t.Fatalf("fallback detail = %q, want the named tab and the strip count 4 → 3", rep2.detail)
	}
}

// "close all tabs except the active one": the tabs right of the active one
// close from the right end, then the ones left of it from the left end; the
// active tab stays and is the only one left.
func TestCloseOtherTabsKeepsTheActiveOne(t *testing.T) {
	raw := crashPageTestFont(t)
	tabs := []string{"New Tab", "Example Domain", "Wikipedia", "Python", "kernel.org"}
	// active = 3 (Python): close kernel.org (right), then New Tab, Example
	// Domain, Wikipedia (left of it, from the left).
	frames := []struct {
		tabs   []string
		active int
	}{
		{tabs, 3},
		{tabs, 4}, // kernel.org shown
		{[]string{"New Tab", "Example Domain", "Wikipedia", "Python"}, 3},
		{[]string{"New Tab", "Example Domain", "Wikipedia", "Python"}, 0}, // New Tab shown
		{[]string{"Example Domain", "Wikipedia", "Python"}, 0},
		{[]string{"Example Domain", "Wikipedia", "Python"}, 0}, // Example Domain shown
		{[]string{"Wikipedia", "Python"}, 0},
		{[]string{"Wikipedia", "Python"}, 0}, // Wikipedia shown
		{[]string{"Python"}, 0},
	}
	var imgs []image.Image
	var titles []string
	for _, f := range frames {
		title := f.tabs[f.active] + " - Chromium"
		img, _ := chromiumStripScreen(t, raw, f.tabs, f.active, title, "https://example.com/")
		imgs = append(imgs, img)
		titles = append(titles, title)
	}
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: imgs}
	lastC, lastK := 0, 0
	act.advance = func() {
		// Only a click or a key changes the screen (the pointer move does not).
		if len(act.clicks) != lastC || len(act.keys) != lastK {
			lastC, lastK = len(act.clicks), len(act.keys)
			src.advance()
		}
	}
	windows := func(ctx context.Context) (string, error) {
		i := src.acted
		if i >= len(titles) {
			i = len(titles) - 1
		}
		return chromiumX11(titles[i], true), nil
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "cl2", Request: "close all tabs except the active one", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 30 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("close other tabs: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s)", rep.status, rep.message)
	}
	if len(act.keys) != 4 {
		t.Fatalf("keys = %v, want 4 × ctrl+w (one per other tab)", act.keys)
	}
	if !strings.Contains(rep.detail, "closed 4 tab(s)") || !strings.Contains(rep.detail, "Python") {
		t.Fatalf("detail = %q, want 4 closed and Python kept", rep.detail)
	}
	// The click before each close landed on a tab of the strip, never on the
	// kept tab (Python's place at the time of the click).
	for i, c := range act.clicks {
		if c[1] < 36 || c[1] > 64 {
			t.Fatalf("click %d at (%d,%d) is not on the tab strip", i, c[0], c[1])
		}
	}
}

// "reopen the closed tab": Ctrl+Shift+T, confirmed by the strip showing one
// tab more; the tab still missing is a failure.
func TestReopenClosedTabConfirmsOnTheStrip(t *testing.T) {
	raw := crashPageTestFont(t)
	three, _ := chromiumStripScreen(t, raw, []string{"New Tab", "Wikipedia", "Python"}, 2, "Python - Chromium", "https://www.python.org/")
	four, _ := chromiumStripScreen(t, raw, []string{"New Tab", "Wikipedia", "kernel.org", "Python"}, 2, "kernel.org - Chromium", "https://kernel.org/")
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{three, four}}
	act.advance = func() {
		if len(act.keys) > 0 {
			src.advance()
		}
	}
	windows := func(ctx context.Context) (string, error) {
		if src.acted == 0 {
			return chromiumX11("Python - Chromium", true), nil
		}
		return chromiumX11("kernel.org - Chromium", true), nil
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "re1", Request: "reopen the closed tab", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 10 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("reopen the closed tab: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s)", rep.status, rep.message)
	}
	if len(act.keys) != 1 || act.keys[0] != "ctrl+shift+t" {
		t.Fatalf("keys = %v, want [ctrl+shift+t]", act.keys)
	}
	if !strings.Contains(rep.detail, "4 tab(s) now (3 before)") {
		t.Fatalf("detail = %q", rep.detail)
	}
	// Nothing comes back: a failure, never a claimed reopen.
	act2 := &fakeActuator{}
	rep2 := &fakeReporter{}
	src2 := &frameSource{frames: []image.Image{three, three}}
	act2.advance = func() {
		if len(act2.keys) > 0 {
			src2.advance()
		}
	}
	r2 := NewRunner(RunnerDeps{Space: s, TaskID: "re2", Request: "reopen the closed tab", Reporter: rep2, Actuator: act2, NoSentinel: true,
		Capture: src2.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r2.Run(context.Background()); err != nil {
		t.Fatalf("reopen the closed tab: %v", err)
	}
	if rep2.status == executionengine.StatusCompleted {
		t.Fatalf("claimed a reopen with no tab back: %s", rep2.message)
	}
}

// Questions about the tabs are answered from the strip: which tab is active,
// what tabs are open, how many.
func TestTabsAnswerReadsTheStrip(t *testing.T) {
	raw := crashPageTestFont(t)
	tabs := []string{"New Tab", "Example Domain", "Wikipedia", "kernel.org", "Python"}
	img, _ := chromiumStripScreen(t, raw, tabs, 4, "Welcome to Python.org - Chromium", "https://www.python.org/")
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img, img}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) {
		return chromiumX11("Welcome to Python.org - Chromium", true), nil
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "qa1", Request: "which tab is active?", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 10 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("which tab is active: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s)", rep.status, rep.message)
	}
	if !strings.Contains(rep.detail, "The active tab is \"Python\"") || !strings.Contains(rep.detail, "5 tab(s)") {
		t.Fatalf("detail = %q, want the active tab Python and the tab count", rep.message)
	}
	// "what tabs are open?" lists them.
	r2 := NewRunner(RunnerDeps{Space: s, TaskID: "qa2", Request: "what tabs are open?", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 10 * time.Second})
	if err := r2.Run(context.Background()); err != nil {
		t.Fatalf("what tabs are open: %v", err)
	}
	for _, w := range []string{"5 tab(s) are open", "New", "ikipedia", "ernel", "Python", "the active one is \"Python\""} {
		if !strings.Contains(rep.message, w) {
			t.Fatalf("detail = %q, want %q", rep.message, w)
		}
	}
	// "how many tabs are open?" counts.
	r3 := NewRunner(RunnerDeps{Space: s, TaskID: "qa3", Request: "how many tabs are open?", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 10 * time.Second})
	if err := r3.Run(context.Background()); err != nil {
		t.Fatalf("how many tabs: %v", err)
	}
	if !strings.Contains(rep.message, "5 tab(s) are open") {
		t.Fatalf("detail = %q, want the count", rep.message)
	}
}

// "open a new window" with a browser on screen: Ctrl+N, confirmed by the
// window manager listing one more browser window.
func TestNewBrowserWindowConfirmsOnTheWindowList(t *testing.T) {
	raw := crashPageTestFont(t)
	img, _ := chromiumStripScreen(t, raw, []string{"Wikipedia"}, 0, "Wikipedia - Chromium", "https://wikipedia.org/")
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img, img}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) {
		if len(act.keys) == 0 {
			return chromiumX11("Wikipedia - Chromium", true), nil
		}
		return `{"windows":[{"id":31457286,"title":"Wikipedia - Chromium","class":"chromium-browser","instance":"chromium-browser","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":false,"state":[]},{"id":31457287,"title":"New Tab - Chromium","class":"chromium-browser","instance":"chromium-browser","type":"normal","x":100,"y":80,"width":1200,"height":900,"active":true,"state":[]}]}`, nil
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "nw1", Request: "open a new window", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 10 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open a new window: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s)", rep.status, rep.message)
	}
	if len(act.keys) != 1 || act.keys[0] != "ctrl+n" {
		t.Fatalf("keys = %v, want [ctrl+n]", act.keys)
	}
}

// Live frames of a maximized Chromium window (read off the desktop): the
// strip is read tab by tab and the active tab is the one with the lighter
// face — the last one here in both, whatever the window title says (six
// "Example Domain" tabs share their title with the active one).
func TestLiveChromiumStrips(t *testing.T) {
	cases := []struct {
		file               string
		title              string
		tabs, active       int
		first, activeLabel string
	}{
		{"testdata/chromium-strip1.png", "Example Domain - Chromium", 1, 0, "Example", "Example"},
		{"testdata/chromium-strip6.png", "Example Domain - Chromium", 6, 5, "New Tab", "Example Domain"},
		{"testdata/chromium-strip12.png", "Wikipedia - Chromium", 12, 11, "New Tab", "viki wiki"},
	}
	for _, c := range cases {
		f, err := os.Open(c.file)
		if err != nil {
			t.Skip(err)
		}
		img, err := png.Decode(f)
		f.Close()
		if err != nil {
			t.Fatal(err)
		}
		s := newTestSpace(t)
		wj := browserX11JSON(31457286, c.title, "chromium-browser", true, Rect{0, 27, 1920, 1080})
		obs := s.NewObservation(img, wj, image.Pt(1768, 87), true, 0)
		obs.ReadText = true
		r := &Runner{s: s}
		st := r.browserStripOf(context.Background(), obs, x11Window{ID: 31457286, Title: c.title, Class: "chromium-browser", X: 0, Y: 27, Width: 1920, Height: 1053, Active: true})
		if st == nil {
			t.Fatalf("%s: no strip read", c.file)
		}
		if len(st.tabs) != c.tabs {
			for i := range st.tabs {
				t.Logf("tab %d %v %q", i, st.tabs[i], st.labels[i])
			}
			t.Fatalf("%s: tabs = %d, want %d", c.file, len(st.tabs), c.tabs)
		}
		if st.active != c.active {
			t.Fatalf("%s: active = %d (%q), want %d", c.file, st.active, labelAt(st.labels, st.active), c.active)
		}
		if tabLabelMatches(st.labels[0], strings.Fields(c.first)) == 0 {
			t.Fatalf("%s: first tab reads %q, want %q", c.file, st.labels[0], c.first)
		}
		if tabLabelMatches(st.labels[st.active], strings.Fields(c.activeLabel)) == 0 {
			t.Fatalf("%s: the active tab reads %q, want it to name %q", c.file, st.labels[st.active], c.activeLabel)
		}
		// Every tab lies in the strip row, left to right.
		for i, tb := range st.tabs {
			if tb.Y0 > 66 || tb.Y1 < 36 || (i > 0 && tb.X0 <= st.tabs[i-1].X0) {
				t.Fatalf("%s: tab %d at %v is not in the strip row, in order", c.file, i, tb)
			}
		}
	}
}

// "right click on the tab with wikipedia": a right click on that tab's label
// opens its context menu — confirmed by the window manager listing the menu
// window; no left click, no key, and the tab shown is not changed.
func TestRightClickTabOpensItsMenu(t *testing.T) {
	raw := crashPageTestFont(t)
	tabs := []string{"Example Domain", "Wikipedia", "kernel.org"}
	img, _ := chromiumStripScreen(t, raw, tabs, 2, "kernel.org - Chromium", "https://kernel.org/")
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	src := &frameSource{frames: []image.Image{img, img}}
	act.advance = src.advance
	windows := func(ctx context.Context) (string, error) {
		ws := browserX11JSON(31457286, "kernel.org - Chromium", "chromium-browser", true, chromiumWin)
		if len(act.rightClicks) > 0 {
			ws = strings.TrimSuffix(ws, "]}") + `,{"id":31457365,"title":"","class":"chromium-browser","instance":"chromium-browser","type":"menu","x":478,"y":39,"width":410,"height":578,"overrideRedirect":true,"state":[]}]}`
		}
		return ws, nil
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "rc1", Request: "right click on the tab with wikipedia", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: src.capture, Windows: windows, PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 10 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("right click on the tab: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%s)", rep.status, rep.message)
	}
	if len(act.rightClicks) != 1 || len(act.clicks) != 0 || len(act.keys) != 0 {
		t.Fatalf("right-clicks=%v clicks=%v keys=%v, want one right click only", act.rightClicks, act.clicks, act.keys)
	}
	cx, cy := act.rightClicks[0][0], act.rightClicks[0][1]
	if cx < 238 || cx >= 476 || cy < 36 || cy > 64 {
		t.Fatalf("the right click (%d,%d) is not on the second tab's label (238..476, 36..64)", cx, cy)
	}
	if !strings.Contains(rep.detail, "opened the menu of the tab") || !strings.Contains(strings.ToLower(rep.detail), "wikipedia") {
		t.Fatalf("detail = %q", rep.message)
	}
	// Without a menu appearing, the right click is not claimed as a success.
	act2 := &fakeActuator{}
	rep2 := &fakeReporter{}
	src2 := &frameSource{frames: []image.Image{img, img}}
	act2.advance = src2.advance
	r2 := NewRunner(RunnerDeps{Space: s, TaskID: "rc2", Request: "right click on the tab with wikipedia", Reporter: rep2, Actuator: act2, NoSentinel: true,
		Capture: src2.capture, Windows: func(ctx context.Context) (string, error) {
			return browserX11JSON(31457286, "kernel.org - Chromium", "chromium-browser", true, chromiumWin), nil
		},
		PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 8 * time.Second})
	if err := r2.Run(context.Background()); err != nil {
		t.Fatalf("right click on the tab: %v", err)
	}
	if rep2.status == executionengine.StatusCompleted {
		t.Fatalf("claimed the menu opened without one: %s", rep2.message)
	}
}
