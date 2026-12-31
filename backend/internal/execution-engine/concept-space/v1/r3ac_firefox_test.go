package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// firefoxPageScreen paints the default Xfce desktop with a maximised Firefox
// window showing the FreeBSD download page, the way Firefox and the site's
// own stylesheet draw it: the window manager's title bar (the window's icon
// at the left, the centred title, the window buttons at the right), Firefox's
// tab strip under it (narrow tabs: a favicon, a title, a close mark each),
// the toolbar with its rounded address field, and the page — a boxed table
// whose links are drawn in the site's own accent colour (#a33), not the
// blue/violet every other page uses.
func firefoxPageScreen(t *testing.T, raw []byte, tabs []string, title, url string) (*image.RGBA, []Rect, []Rect) {
	t.Helper()
	sc := newSynthScreen(1920, 1080).withPanel()
	img := sc.img
	// The window: 1920x1080 under the panel (the window manager's frame
	// bounds the window, its title bar at the top).
	fill(img, Rect{0, 27, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	// The title bar the window manager draws: the window's own icon at the
	// left (a small picture the text prober reads as a box), the centred
	// title, the window's buttons at the right.
	fill(img, Rect{0, 27, 1920, 57}, color.RGBA{0xcf, 0xcc, 0xc8, 255})
	fill(img, Rect{4, 33, 24, 49}, color.RGBA{0x30, 0x90, 0xd8, 255})
	fill(img, Rect{8, 37, 20, 41}, color.RGBA{0xff, 0xc0, 0x40, 255})
	tw := drawPageText(t, raw, img, 14, color.RGBA{0x22, 0x22, 0x22, 255}, title, 720, 31)
	_ = tw
	for i, bx := range []int{1835, 1875, 1910} {
		fill(img, Rect{bx, 36, bx + 16, 48}, color.RGBA{0x22, 0x22, 0x22, 255})
		if i == 0 {
			fill(img, Rect{bx + 4, 44, bx + 12, 46}, color.RGBA{0xcf, 0xcc, 0xc8, 255})
		}
	}
	// Firefox's tab strip under the title bar.
	fill(img, Rect{0, 57, 1920, 93}, color.RGBA{0xf6, 0xf5, 0xf4, 255})
	n := max(1, len(tabs))
	tabW := (1900 - 12) / n
	var tabRects []Rect
	for i, name := range tabs {
		x0 := 12 + i*tabW
		active := i == len(tabs)-1
		if active {
			fill(img, Rect{x0 - 2, 60, x0 + tabW - 6, 90}, color.RGBA{255, 255, 255, 255})
		}
		fill(img, Rect{x0 + 6, 65, x0 + 22, 81}, color.RGBA{0xd8, 0x3a, 0x2e, 255}) // favicon
		r := drawPageText(t, raw, img, 13, color.RGBA{0x15, 0x14, 0x1a, 255}, name, x0+28, 66)
		tabRects = append(tabRects, r)
		// the tab's close mark at its right end
		cx := x0 + tabW - 22
		fill(img, Rect{cx, 69, cx + 8, 71}, color.RGBA{0x60, 0x60, 0x60, 255})
		fill(img, Rect{cx, 75, cx + 8, 77}, color.RGBA{0x60, 0x60, 0x60, 255})
	}
	// The new-tab "+" at the right end of the strip.
	plusX := 12 + n*tabW + 8
	fill(img, Rect{plusX + 5, 65, plusX + 7, 81}, color.RGBA{0x30, 0x30, 0x30, 255})
	fill(img, Rect{plusX, 72, plusX + 12, 74}, color.RGBA{0x30, 0x30, 0x30, 255})
	// The toolbar: the back/forward marks and the rounded address field.
	fill(img, Rect{0, 93, 1920, 137}, color.RGBA{0xf9, 0xf9, 0xfb, 255})
	fill(img, Rect{10, 108, 20, 124}, color.RGBA{0x50, 0x50, 0x50, 255})
	fill(img, Rect{44, 108, 54, 124}, color.RGBA{0x50, 0x50, 0x50, 255})
	fill(img, Rect{266, 100, 1726, 132}, color.RGBA{0xee, 0xee, 0xf2, 255})
	fill(img, Rect{268, 102, 1724, 130}, color.RGBA{0xff, 0xff, 0xff, 255})
	drawPageText(t, raw, img, 16, color.RGBA{0x15, 0x14, 0x1a, 255}, url, 282, 105)
	// The page: its heading, then a boxed table of links drawn in #a33.
	fill(img, Rect{0, 137, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	drawPageText(t, raw, img, 20, color.RGBA{0x10, 0x10, 0x10, 255}, "Index of /releases/amd64/amd64/ISO-IMAGES/15.2/", 10, 158)
	link := color.RGBA{170, 51, 51, 255} // #a33, the site's own link colour
	ink := color.RGBA{0x22, 0x22, 0x22, 255}
	// The table's frame: its border is a thin vertical rule running through
	// every row of the table (and a horizontal rule at its top and bottom).
	edge := color.RGBA{0xaa, 0xaa, 0xaa, 255}
	top, bottom := 218, 398
	fill(img, Rect{8, top, 10, bottom}, edge)
	fill(img, Rect{1910, top, 1912, bottom}, edge)
	fill(img, Rect{8, top, 1912, top + 2}, edge)
	fill(img, Rect{8, bottom - 2, 1912, bottom}, edge)
	fill(img, Rect{10, top + 2, 1910, top + 24}, color.RGBA{0xee, 0xee, 0xee, 255})
	drawPageText(t, raw, img, 13, link, "File Name", 14, 222)
	drawPageText(t, raw, img, 13, ink, "File Size", 1060, 222)
	drawPageText(t, raw, img, 13, ink, "Date", 1440, 222)
	rows := []struct{ name, size, date string }{
		{"Parent directory/", "-", "-"},
		{"CHECKSUM.SHA256-FreeBSD-15.2-RELEASE-amd64", "1171", "2026-Dec-11 14:51"},
		{"CHECKSUM.SHA512-FreeBSD-15.2-RELEASE-amd64", "1811", "2026-Dec-11 14:50"},
		{"FreeBSD-15.2-RELEASE-amd64-bootonly.iso", "551546880", "2026-Dec-11 10:29"},
		{"FreeBSD-15.2-RELEASE-amd64-bootonly.iso.xz", "117621720", "2026-Dec-11 10:29"},
	}
	for i, row := range rows {
		y := 248 + i*27
		if i%2 == 1 {
			fill(img, Rect{10, y - 3, 1910, y + 22}, color.RGBA{0xf4, 0xf4, 0xf4, 255})
		}
		drawPageText(t, raw, img, 13, link, row.name, 14, y)
		drawPageText(t, raw, img, 13, ink, row.size, 1060, y)
		drawPageText(t, raw, img, 13, ink, row.date, 1440, y)
	}
	return img, tabRects, nil
}

// A Firefox window on the default Xfce desktop is read the way Chromium's
// is: the window manager's title bar is the header, the tab strip is the row
// under it (never the title bar's own row), the site in the address bar
// matches the site named even when the reader garbles the leading "www.", and
// the page's boxed table rows and its red (#a33) links are read — so "show me
// where you see freeBSD text" finds the word on the page.
func TestFirefoxPageReadFromPixels(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	raw := widePageFont(t)
	tabs := []string{"The FreeBSD P", "Example Domain", "New Tab", "New Tab", "New Tab", "New Tab"}
	img, _, _ := firefoxPageScreen(t, raw, tabs, "Index of /releases/amd64/amd64/ISO-IMAGES/15.2/ — Mozilla Firefox", "www.freebsd.org")
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, TaskID: "fx-page", Request: "show me where you see freeBSD text on the screen",
		Reporter: &fakeReporter{}, Actuator: &fakeActuator{}, NoSentinel: true,
		Capture: func(ctx context.Context) (image.Image, error) { return img, nil },
		Windows: func(ctx context.Context) (string, error) {
			return browserX11JSON(7, "Index of /releases/amd64/amd64/ISO-IMAGES/15.2/ — Mozilla Firefox", "firefox", true, Rect{0, 27, 1920, 1080}), nil
		}})
	started := time.Now()
	obs := r.observe(context.Background(), true)
	if obs == nil {
		t.Fatal("no observation")
	}
	t.Logf("full observation of the Firefox page: %v", time.Since(started))
	// The tab strip: one tab per tab, not the title bar's own row.
	var tabXs []int
	for _, e := range obs.Evidence("browser.tab") {
		tabXs = append(tabXs, e.Rect.X0)
	}
	if len(tabXs) != len(tabs) {
		t.Fatalf("tabs read = %d (%v), want %d (the strip under the title bar)", len(tabXs), tabXs, len(tabs))
	}
	if len(obs.Evidence("browser.tab-new-button")) == 0 {
		t.Error("the new-tab button at the end of the strip was not read")
	}
	// The address bar's site: www.freebsd.org (or the reader's "warw.freebsd.org")
	// is freebsd.org.
	sites := []string{}
	okSite := false
	for _, e := range obs.Evidence("web.site") {
		site := e.DetailString("site")
		sites = append(sites, site)
		if siteShownMatches(site, "freebsd.org") {
			okSite = true
		}
	}
	if !okSite {
		t.Fatalf("the address bar's site %v does not confirm freebsd.org", sites)
	}
	// The page: its rows are read (the boxed table did not swallow them) and
	// its links are found in the site's red.
	var blocks, links []string
	for _, e := range obs.Evidence("web.page.text-block") {
		blocks = append(blocks, strings.ToLower(e.DetailString("text")))
	}
	for _, e := range obs.Evidence("web.page.link") {
		links = append(links, strings.ToLower(e.DetailString("text")))
	}
	namesFreeBSD := false
	for _, b := range blocks {
		for _, w := range splitWords(b) {
			if textWordMatches(w, "freebsd") {
				namesFreeBSD = true
			}
		}
	}
	if !namesFreeBSD {
		t.Errorf("the page's rows were not read (blocks: %v)", blocks)
	}
	if len(links) == 0 {
		t.Errorf("no link was found on the page (the site draws its links #a33)")
	}
	// "show me where you see freeBSD text on the screen": the word is found
	// on the page without the letter reader.
	if box, _ := r.findTextOnScreen(context.Background(), obs, "freebsd"); box.Empty() {
		t.Errorf("findTextOnScreen(freebsd) found nothing (text blocks: %v, links: %v)", blocks, links)
	}
}

// Firefox's tab strip under a window manager's title bar: the title bar's own
// labels (its icon, the window title, the window's buttons) are not tabs, and
// a crowded strip of narrow tabs is one tab per label — never the title bar's
// three labels taken for three tabs.
func TestFirefoxTabStripUnderTitleBar(t *testing.T) {
	wr := Rect{0, 27, 1920, 1080}
	labels := []*Evidence{
		labelEv(Rect{0, 29, 40, 47}, ""),                       // the window's own icon
		labelEv(Rect{720, 31, 1200, 48}, "FreeBSD — Firefox"),  // the centred window title
		labelEv(Rect{1835, 38, 1915, 47}, ""),                  // the window's buttons
		labelEv(Rect{9, 65, 167, 81}, "The FreeBSD Project"),   // tab 1
		labelEv(Rect{234, 65, 392, 81}, "The FreeBSD Project"), // tab 2
		labelEv(Rect{459, 65, 617, 81}, "The FreeBSD Project"), // tab 3
		labelEv(Rect{684, 65, 842, 81}, "Example Domain"),      // tab 4
		labelEv(Rect{909, 65, 1067, 81}, "New Tab"),            // tab 5
		labelEv(Rect{1583, 67, 1599, 79}, "+"),                 // the new-tab button
		labelEv(Rect{300, 108, 520, 124}, "www.freebsd.org"),   // the address bar's text
	}
	headers := []*Evidence{{ConceptID: "desktop.window-header", ProberID: "x11.windows", Conf: 0.85, Rect: Rect{0, 27, 1920, 61}}}
	own := func(r Rect) bool { return wr.ContainsRect(r) }
	readText := func(r Rect) string {
		for _, l := range labels {
			if l.Rect == r {
				if s, _ := l.Details["text"].(string); s != "" {
					return s
				}
			}
		}
		return ""
	}
	titleBottom, tabs, _, newTab := browserChromeRows(labels, headers, wr, own, readText)
	if len(tabs) != 5 {
		var got []Rect
		for _, tb := range tabs {
			got = append(got, tb.Rect)
		}
		t.Fatalf("tabs = %d (%v), want the 5 tabs of the strip under the title bar", len(tabs), got)
	}
	for _, tb := range tabs {
		if tb.Rect.Y0 < 60 {
			t.Errorf("a label of the title bar (%v) was taken for a tab", tb.Rect)
		}
	}
	if newTab.Empty() || newTab.X0 < 1500 {
		t.Errorf("the new-tab + was not read: %v", newTab)
	}
	if titleBottom < 48 || titleBottom > 61 {
		t.Errorf("titleBottom = %d, want the bottom of the title bar (~61)", titleBottom)
	}
}

// The address bar's site matches the site asked for when the browser shows a
// subdomain of it (www.freebsd.org for freebsd.org — what Firefox shows and
// the reader misreads as "warw.freebsd.org"), and never another site.
func TestSiteShownMatchesSubdomain(t *testing.T) {
	for _, c := range []struct {
		shown, want string
		ok          bool
	}{
		{"warw.freebsd.org", "freebsd.org", true},
		{"www.freebsd.org", "freebsd.org", true},
		{"dovnload.freebsd.org", "download.freebsd.org", true},
		{"freebsd.org", "www.freebsd.org", true},
		{"notexample.com", "example.com", false},
		{"example.org", "example.com", false},
	} {
		if got := siteShownMatches(c.shown, c.want); got != c.ok {
			t.Errorf("siteShownMatches(%q, %q) = %v, want %v", c.shown, c.want, got, c.ok)
		}
	}
}

// defaultDesktop paints the default Xfce desktop of a fresh box: the panel,
// the Home folder icon and the File System icon with their names under them.
func defaultDesktop(t *testing.T, raw []byte) *image.RGBA {
	return desktopWithHomeAt(t, raw, 44, 44)
}

// desktopWithHomeAt paints the default desktop with the Home icon at (hx,hy)
// (the File System icon stays where the desktop puts it).
func desktopWithHomeAt(t *testing.T, raw []byte, hx, hy int) *image.RGBA {
	t.Helper()
	sc := newSynthScreen(1920, 1080).withPanel()
	img := sc.img
	// Home: a blue folder with a picture on it.
	fill(img, Rect{hx, hy, hx + 40, hy + 40}, color.RGBA{0x35, 0x8a, 0xd8, 255})
	fill(img, Rect{hx + 6, hy + 6, hx + 34, hy + 14}, color.RGBA{0x2a, 0x6f, 0xb0, 255})
	fill(img, Rect{hx + 10, hy + 18, hx + 30, hy + 34}, color.RGBA{0xc8, 0xdc, 0xf0, 255})
	drawPageText(t, raw, img, 13, color.RGBA{0xf0, 0xf0, 0xf0, 255}, "Home", hx+2, hy+46)
	// File System: a white/grey drive.
	fill(img, Rect{44, 146, 84, 186}, color.RGBA{0xe0, 0xe0, 0xe0, 255})
	fill(img, Rect{48, 150, 80, 170}, color.RGBA{0xf8, 0xf8, 0xf8, 255})
	fill(img, Rect{48, 174, 80, 182}, color.RGBA{0xa8, 0xa8, 0xa8, 255})
	drawPageText(t, raw, img, 13, color.RGBA{0xf0, 0xf0, 0xf0, 255}, "File System", 14, 192)
	return img
}

// On the default Xfce desktop the icons are recognised and their names read:
// the Home folder and the File System icons are found, the names under them
// name them, and the named icon concepts exist on screen.
func TestDesktopIconsOnDefaultXfceDesktop(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	raw := widePageFont(t)
	img := defaultDesktop(t, raw)
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, TaskID: "icons", Request: "drag Home icon to the center of the screen",
		Reporter: &fakeReporter{}, Actuator: &fakeActuator{}, NoSentinel: true,
		Capture: func(ctx context.Context) (image.Image, error) { return img, nil },
		Windows: func(ctx context.Context) (string, error) { return `{"windows":[]}`, nil }})
	obs := r.observe(context.Background(), true)
	if obs == nil {
		t.Fatal("no observation")
	}
	icons := obs.Evidence("desktop.icon")
	if len(icons) < 2 {
		t.Fatalf("desktop icons found = %d, want 2 (Home and File System)", len(icons))
	}
	for _, cid := range []string{"desktop.home-icon", "desktop.fs-icon"} {
		ev := obs.Evidence(cid)
		if len(ev) == 0 {
			t.Errorf("no %s on screen: the icon's name was not read under it", cid)
			continue
		}
		// The named icon's box is the icon's own picture, not a label or the screen.
		if ev[0].Rect.H() > 160 || ev[0].Rect.W() > 160 {
			t.Errorf("%s box = %v: not an icon's box", cid, ev[0].Rect)
		}
	}
}

// A desktop icon hidden behind the windows on the workspace is still asked
// for: the desktop is shown (the covering window minimized) and the icon is
// dragged — never "no instance of icon on screen" while it is simply behind a
// window.
func TestCoveredDesktopIconIsUncovered(t *testing.T) {
	if testing.Short() {
		t.Skip("renders and reads pixels")
	}
	raw := widePageFont(t)
	desktop := defaultDesktop(t, raw)
	moved := desktopWithHomeAt(t, raw, 880, 464)
	covered := newSynthScreen(1920, 1080).withPanel()
	fill(covered.img, Rect{0, 27, 1920, 1080}, color.RGBA{0x30, 0x30, 0x34, 255})
	fill(covered.img, Rect{0, 27, 1920, 56}, color.RGBA{0xcf, 0xcc, 0xc8, 255})
	coverJSON := `{"windows":[{"id":9,"title":"Terminal - root@box: /app","class":"xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":true,"state":[]}]}`
	minJSON := `{"windows":[{"id":9,"title":"Terminal - root@box: /app","class":"xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":false,"state":["_NET_WM_STATE_HIDDEN"]}]}`
	minimized := false
	src := &frameSource{frames: []image.Image{covered.img, desktop, moved}}
	act := &fakeActuator{}
	act.advance = func() {
		if n := len(act.commands); n > 0 && strings.Contains(act.commands[n-1], "windowminimize") {
			minimized = true
		}
		src.advance()
	}
	windows := func(ctx context.Context) (string, error) {
		if minimized {
			return minJSON, nil
		}
		return coverJSON, nil
	}
	s := newTestSpace(t)
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "icon-cover", Request: "drag Home icon to the center of the screen",
		Reporter: rep, Actuator: act, NoSentinel: true, Capture: src.capture, Windows: windows,
		PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 30 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("drag Home icon with the desktop covered: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q), want completed", rep.status, rep.detail)
	}
	minimizedIt := false
	for _, c := range act.commands {
		if strings.Contains(c, "windowminimize") {
			minimizedIt = true
		}
	}
	if !minimizedIt {
		t.Fatalf("the covering window was not minimized to reveal the desktop (commands: %v)", act.commands)
	}
	if len(act.drags) == 0 {
		t.Fatalf("the Home icon was not dragged after the desktop was shown (drags: %v)", act.drags)
	}
}
