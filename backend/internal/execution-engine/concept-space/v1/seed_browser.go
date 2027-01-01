package conceptspace

import "strings"

// seedBrowserAndWeb adds the browser and the web to the concept space: what a
// browser window is made of and recognised by (its tabs, the address bar, the
// navigation toolbar, its menus and its settings pages), what a URL and a
// domain are, what a web page contains, and what actually happens between a
// client and a server when a page is loaded (DNS, TCP, TLS, request, response,
// status, redirect, cookie). It also tightens the hierarchy and the relations
// of the controls a Linux desktop is used through every day (menus, tabs,
// scrollbars, text fields, buttons, dialogs), which the bulk vocabulary seeded
// earlier only named.
//
// Nothing here is application-specific: the concepts are the common shapes and
// meanings every browser and every desktop shows; nothing is claimed to be
// recognized without a prober that can see it.
func seedBrowserAndWeb(g *Graph) {
	// addc creates a concept unless it already exists (a bulk seed may have
	// named it) and returns it.
	addc := func(id, name, desc, kind string, opts ...conceptOpt) *Concept {
		if c, ok := g.Get(id); ok {
			return c
		}
		c := &Concept{ID: id, Name: name, Description: desc, Kind: kind}
		for _, o := range opts {
			o(c)
		}
		return g.AddConcept(c)
	}
	// e queues an edge; the edges are added once every concept is declared (a
	// concept may be named by an edge before the line that adds it) and only
	// when both ends exist: a concept the space does not have must not leave
	// a dangling edge behind.
	type pendEdge struct {
		from, to, rel string
		p             float64
		meta          map[string]any
	}
	var pending []pendEdge
	e := func(from, to, relation string, p float64, meta map[string]any) {
		pending = append(pending, pendEdge{from, to, relation, p, meta})
	}
	defer func() {
		for _, x := range pending {
			if _, ok := g.Get(x.from); !ok {
				continue
			}
			if _, ok := g.Get(x.to); !ok {
				continue
			}
			g.AddEdge(x.from, x.to, x.rel, x.p, x.meta)
		}
	}()
	// part declares a visual part: the whole has it, it lies at a place in
	// the whole, and it is optional (a window may not show every panel).
	part := func(whole, child, loc string, p float64, meta map[string]any) {
		if meta == nil {
			meta = map[string]any{"optional": true}
		}
		e(whole, child, RelHasPart, p, meta)
		if loc != "" {
			e(child, loc, RelLocated, p, map[string]any{"of": whole})
		}
	}
	// expectAfter says what an action on from brings about: the concept to,
	// optionally constrained spatially and in time.
	expectAfter := func(from, to string, p float64, after []string, minMs, maxMs float64, spatial string) {
		meta := map[string]any{"after": after, "minMs": minMs, "maxMs": maxMs}
		if spatial != "" {
			meta["spatial"] = spatial
		}
		e(from, to, RelExpect, p, meta)
	}

	// ==========================================================================
	// The browser as a visual concept: a window with its own chrome
	// ==========================================================================

	// The browser window is a window: everything true of a window holds for it.
	addc("browser.window", "browser window", "the window of a web browser: tabs and a toolbar above the page", KindDesktop)
	e("browser.window", CWindow, RelIsA, 0.95, nil)
	e("desktop.web-browser", CWindow, RelHasPart, 0.95, map[string]any{"optional": true, "note": "a browser is a running window"})

	// The chrome is the browser's own frame around the page — the tabs, the
	// toolbar, the address bar, the menu button — as opposed to the page itself.
	addc("browser.chrome", "browser chrome", "the browser's own interface around the page: tabs, toolbar, address bar, menus", KindDesktop)
	part("browser.window", "browser.chrome", "rel.top", 0.9, nil)
	part("browser.chrome", "browser.tab-bar", "rel.top", 0.95, nil)
	part("browser.chrome", "browser.nav-toolbar", "rel.top", 0.95, nil)
	part("browser.chrome", "browser.bookmarks-bar", "", 0.5, nil)
	part("browser.chrome", "browser.find-bar", "", 0.25, nil)
	part("browser.chrome", "browser.downloads-panel", "", 0.3, nil)

	// The viewport is where the page is drawn. A browser shows a web page in
	// it; the page is not one of the browser's controls.
	addc("browser.viewport", "browser viewport", "the area of a browser window that shows the page", KindDesktop, attr("area", true))
	e("browser.viewport", "desktop.window-content", RelIsA, 0.95, nil)
	part("browser.window", "browser.viewport", "rel.inside", 0.95, map[string]any{"optional": true, "hard": true, "note": "the page area"})
	e("browser.viewport", "web-page", RelShows, 0.95, nil)
	e("browser.viewport", "web.page", RelShows, 0.9, nil)
	e("browser.viewport", "act.scroll", RelAffords, 0.95, nil)
	e("browser.viewport", "browser.scroll", RelAffords, 0.9, nil)
	e("browser.viewport", "act.click", RelAffords, 0.85, nil)
	e("browser.viewport", "act.right-click", RelAffords, 0.8, nil)
	e("browser.viewport", "browser.page-menu", RelExpect, 0.8, map[string]any{"after": []string{"act.right-click"}, "minMs": 80, "maxMs": 1500, "spatial": "rel.near"})

	// ---- The tab strip and a tab ---------------------------------------------
	addc("browser.tab-bar", "browser tab bar", "the row of tabs at the top of a browser window, one per open page", KindDesktop)
	e("browser.tab-bar", "desktop.toolbar", RelIsA, 0.85, nil)
	e("browser.tab-bar", "geo.rectangle", RelRequires, 0.85, map[string]any{"optional": true})
	e("browser.tab-bar", "browser.tab", RelHasPart, 0.95, map[string]any{"count": -1, "note": "one tab per page"})
	e("browser.tab-bar", "browser.tab-new-button", RelHasPart, 0.9, map[string]any{"optional": true})
	e("browser.tab-bar", "browser.tab-list-button", RelHasPart, 0.5, map[string]any{"optional": true})
	e("browser.tab-bar", "act.click", RelAffords, 0.9, nil)
	e("browser.tab-bar", "act.scroll", RelAffords, 0.6, nil)

	addc("browser.tab", "browser tab", "one open page in a browser, shown as a labelled tab in the tab bar", KindDesktop,
		aliases("browser tab", "web browser tab", "tab of the browser", "browser's tab", "open page tab", "tab"), taskable())
	e("browser.tab", "desktop.tab", RelIsA, 0.95, nil)
	e("browser.tab", "geo.rectangle", RelRequires, 0.85, map[string]any{"optional": true})
	e("browser.tab", "browser.tab-title", RelHasPart, 0.9, map[string]any{"optional": true})
	e("browser.tab", "browser.tab-icon", RelHasPart, 0.8, map[string]any{"optional": true})
	e("browser.tab", "browser.tab-close", RelHasPart, 0.85, map[string]any{"optional": true})
	e("browser.tab", "web-page", RelShows, 0.9, nil)
	e("browser.tab", "act.click", RelAffords, 0.95, nil)
	e("browser.tab", "act.close", RelAffords, 0.8, nil)
	e("browser.tab", "act.right-click", RelAffords, 0.85, nil)
	e("browser.tab", "act.close-tab", RelAffords, 0.9, nil)
	e("browser.tab", "browser.tab-menu", RelExpect, 0.85, map[string]any{"after": []string{"act.right-click"}, "minMs": 80, "maxMs": 1500, "spatial": "rel.near"})
	e("browser.tab", "browser.tab-active", RelHasState, 0.5, nil)
	e("browser.tab", "browser.tab-pinned", RelHasState, 0.15, nil)
	e("browser.tab", "browser.tab-loading", RelHasState, 0.3, nil)
	e("browser.tab", "browser.tab-unresponsive", RelHasState, 0.11, nil)
	e("browser.tab", "browser.tab-crashed", RelHasState, 0.07, nil)
	e("browser.tab", "browser.tab-muted", RelHasState, 0.1, nil)

	addc("browser.tab-title", "tab title", "the label of a tab: the title of the page it shows", KindDesktop)
	e("browser.tab-title", CLabel, RelIsA, 0.95, nil)
	addc("browser.tab-icon", "tab icon", "the small icon of a tab (its favicon)", KindDesktop)
	e("browser.tab-icon", CIcon, RelIsA, 0.85, nil)
	e("browser.tab-icon", "web.page.favicon", RelShows, 0.8, nil)
	addc("browser.tab-close", "tab close button", "the small x on a tab that closes it", KindDesktop)
	e("browser.tab-close", "desktop.button", RelIsA, 0.9, nil)
	e("browser.tab-close", "act.click", RelAffords, 1.0, nil)
	e("browser.tab-close", "desktop.window-button.close", RelIsA, 0.5, nil)
	addc("browser.tab-new-button", "new tab button", "the + at the end of the tab bar that opens a new tab", KindDesktop)
	e("browser.tab-new-button", "desktop.button", RelIsA, 0.9, nil)
	e("browser.tab-new-button", "act.click", RelAffords, 0.95, nil)
	e("browser.tab-new-button", "browser.tab", RelExpect, 0.85, map[string]any{"after": []string{"act.click"}, "minMs": 100, "maxMs": 2000})
	addc("browser.tab-list-button", "tab list button", "the chevron at the end of the tab bar that lists every open tab", KindDesktop)
	e("browser.tab-list-button", "desktop.button", RelIsA, 0.9, nil)
	e("browser.tab-list-button", "act.click", RelAffords, 0.9, nil)
	e("browser.tab-list-button", "desktop.menu", RelExpect, 0.8, map[string]any{"after": []string{"act.click"}, "minMs": 80, "maxMs": 1500, "spatial": "rel.below"})
	addc("browser.tab-muted", "muted tab", "a tab whose sound is silenced, marked by a crossed-out speaker", KindAbstract)
	e("browser.tab-muted", "state", RelIsA, 0.9, nil)
	addc("browser.tab-pinned", "pinned tab", "a tab kept narrow at the start of the tab bar, without a close button", KindAbstract)
	e("browser.tab-pinned", "state", RelIsA, 0.9, nil)
	addc("browser.tab-active", "active tab", "the tab currently shown in the browser window", KindAbstract)
	e("browser.tab-active", "state.focused", RelIsA, 0.8, nil)

	// ---- A tab that loads, hangs or crashes -----------------------------------
	addc("browser.tab-loading", "loading tab", "a tab waiting for its page: a spinner or a progress bar on the tab", KindAbstract, aliases("page loading", "tab spinner"))
	e("browser.tab-loading", "state", RelIsA, 0.9, nil)
	e("browser.tab-loading", "web.state.loading", RelIsA, 0.95, nil)
	addc("browser.tab-unresponsive", "unresponsive tab", "a page that stopped answering: the browser offers to wait or to close it", KindAbstract,
		aliases("page unresponsive", "unresponsive page", "page not responding", "not responding page"))
	e("browser.tab-unresponsive", "web.state.failed", RelIsA, 0.9, nil)
	part("browser.tab-unresponsive", "browser.unresponsive-dialog", "", 0.95, nil)
	addc("browser.unresponsive-dialog", "unresponsive page dialog", "the dialog that says a page is not responding, with Wait and Close buttons", KindDesktop)
	e("browser.unresponsive-dialog", "desktop.dialog", RelIsA, 0.95, nil)
	e("browser.unresponsive-dialog", "browser.unresponsive-wait-button", RelHasPart, 0.9, map[string]any{"optional": true})
	e("browser.unresponsive-dialog", "browser.unresponsive-close-button", RelHasPart, 0.9, map[string]any{"optional": true})
	addc("browser.unresponsive-wait-button", "wait button", "the Wait button of the unresponsive page dialog", KindDesktop)
	e("browser.unresponsive-wait-button", "desktop.button", RelIsA, 0.9, nil)
	e("browser.unresponsive-wait-button", "act.click", RelAffords, 0.95, nil)
	addc("browser.unresponsive-close-button", "close page button", "the Close button of the unresponsive page dialog: ends the hung tab", KindDesktop)
	e("browser.unresponsive-close-button", "desktop.button", RelIsA, 0.9, nil)
	e("browser.unresponsive-close-button", "act.click", RelAffords, 0.95, nil)
	e("browser.unresponsive-close-button", "browser.tab", RelExpect, 0.8, map[string]any{"after": []string{"act.click"}, "gone": true, "minMs": 100, "maxMs": 2500})

	// A crashed tab: the page's process died. The browser shows its crash page
	// — a sad-face icon and a short message ("Gah. Your tab just crashed.",
	// "Aw, Snap!", "Something went wrong while displaying this webpage.") with
	// a Restore/Restore This Tab (or Reload) button and a Close Tab button. The
	// tab is still open; the page is gone.
	// The words on the crash page name it (the letter reader reads the heading,
	// the message and the button labels), so the page and its parts carry the
	// letter prober and are looked for on every full look: the engine sees a
	// crashed tab and its Restore button instead of an unknown white page.
	addc("browser.tab-crashed", "crashed tab", "a tab whose page crashed: the crash page with a sad face and a Reload button", KindAbstract,
		aliases("tab crash", "crashed page", "page crashed", "tab has crashed", "tab crashed",
			"your tab just crashed", "tab just crashed", "gah your tab just crashed"), probes("pixel.letters"), salient())
	e("browser.tab-crashed", "web.state.failed", RelIsA, 0.95, nil)
	part("browser.tab-crashed", "browser.crash-page", "", 0.95, nil)
	addc("browser.crash-page", "tab crash page", "the page a crashed tab shows: a sad face, a short message and a Reload button", KindDesktop,
		aliases("crash page", "aw snap", "page crash message", "tab crash message",
			"tab crash reporter", "your tab just crashed", "tab just crashed", "gah your tab just crashed"), probes("pixel.letters"), salient())
	e("browser.crash-page", "web.error-page", RelIsA, 0.9, nil)
	// The crash message is what makes a crash page a crash page: a web page
	// is not one because a "web page" is recognized (it would be every page).
	e("browser.crash-page", "browser.crash-message", RelHasPart, 0.95, map[string]any{"hard": true})
	e("browser.crash-page", "browser.crash-reload-button", RelHasPart, 0.95, map[string]any{"optional": true})
	e("browser.crash-page", "browser.crash-close-button", RelHasPart, 0.9, map[string]any{"optional": true})
	e("browser.crash-page", "web.state.crashed", RelHasState, 0.95, nil)
	e("browser.crash-page", "act.refresh", RelAffords, 0.8, nil)
	addc("browser.crash-message", "crash message", "the short message of a crash page (\"Aw, Snap!\", \"Gah. Your tab just crashed.\")", KindDesktop,
		aliases("crash message", "your tab just crashed", "tab just crashed", "gah your tab just crashed"), probes("pixel.letters"), salient())
	e("browser.crash-message", CLabel, RelIsA, 0.9, nil)
	addc("browser.crash-reload-button", "crash reload button", "the Reload / Restore button on a crashed tab's page: loads the page again", KindDesktop,
		aliases("reload crashed tab", "restore tab button", "reload page button on the crash page",
			"restore this tab", "restore tab", "reload this tab",
			"restore this", "restore this page", "reload this page"), probes("pixel.letters"), salient())
	e("browser.crash-reload-button", "desktop.button", RelIsA, 0.9, nil)
	e("browser.crash-reload-button", "act.click", RelAffords, 0.95, nil)
	e("browser.crash-reload-button", "act.refresh", RelAffords, 0.9, nil)
	e("browser.crash-reload-button", "web-page", RelExpect, 0.8, map[string]any{"after": []string{"act.click"}, "minMs": 200, "maxMs": 10000, "spatial": "content-changed"})
	addc("browser.crash-close-button", "crash close button", "the Close Tab button on a crashed tab's page: closes the crashed tab", KindDesktop,
		aliases("close crashed tab", "close tab button", "close tab on the crash page"), probes("pixel.letters"), salient())
	e("browser.crash-close-button", "desktop.button", RelIsA, 0.9, nil)
	e("browser.crash-close-button", "act.click", RelAffords, 0.95, nil)
	e("browser.crash-close-button", "browser.tab", RelExpect, 0.8, map[string]any{"after": []string{"act.click"}, "gone": true, "minMs": 100, "maxMs": 2500})

	// ---- Anything can crash, a browser in particular ---------------------------
	// Every program can die while it runs (its process ends abnormally); a
	// browser, with a process per tab, crashes in particular. What a crash
	// shows is the program's own crash dialog/window (report, restart, close)
	// — Firefox's crash reporter is one — or, for a tab, the crash page above.
	// The concept space expects a crash dialog/window from a program that
	// crashed; the expectation only says what may appear, it never makes a
	// regular action fail.
	addc("crash-dialog", "crash dialog", "the window a program shows when it crashes: it says the program stopped unexpectedly and offers to report the crash, restart the program or close it", KindDesktop,
		aliases("crash dialog", "crash window", "crash reporter", "crash reporter window", "crash report dialog",
			"application crashed", "program crashed", "has stopped working", "stopped unexpectedly"))
	e("crash-dialog", "desktop.dialog", RelIsA, 0.95, nil)
	e("crash-dialog", "desktop.window", RelIsA, 0.85, nil)
	e("crash-dialog", "desktop.error-dialog", RelIsA, 0.7, nil)
	e("crash-dialog", "state.crashed", RelHasState, 0.95, nil)
	e("crash-dialog", "crash-dialog-message", RelHasPart, 0.95, map[string]any{"optional": true})
	e("crash-dialog", "crash-report-button", RelHasPart, 0.8, map[string]any{"optional": true})
	e("crash-dialog", "crash-restart-button", RelHasPart, 0.8, map[string]any{"optional": true})
	e("crash-dialog", "act.close", RelAffords, 0.85, nil)
	addc("crash-dialog-message", "crash dialog message", "the short message of a crash dialog: the program stopped working", KindDesktop)
	e("crash-dialog-message", CLabel, RelIsA, 0.9, nil)
	addc("crash-report-button", "crash report button", "the button of a crash dialog that sends a crash report", KindDesktop,
		aliases("report crash", "send crash report", "report a crash"))
	e("crash-report-button", "desktop.button", RelIsA, 0.9, nil)
	e("crash-report-button", "act.click", RelAffords, 0.95, nil)
	addc("crash-restart-button", "crash restart button", "the button of a crash dialog that starts the program again", KindDesktop,
		aliases("restart program", "restart application", "reopen program"))
	e("crash-restart-button", "desktop.button", RelIsA, 0.9, nil)
	e("crash-restart-button", "act.click", RelAffords, 0.95, nil)
	e("crash-restart-button", "desktop.window", RelExpect, 0.7, map[string]any{"after": []string{"act.click"}, "minMs": 300, "maxMs": 10000})

	// Knowledge that every program can crash and that a crashed program shows
	// a crash dialog/window; a browser especially (a crash reporter window or
	// its tab's crash page).
	e("program", "state.crashed", RelHasState, 0.06, map[string]any{"note": "any program can stop working: its process dies"})
	e("program", "crash-dialog", RelExpect, 0.1, map[string]any{"note": "a program that crashed shows a crash dialog/window (report, restart or close)"})
	e("desktop.web-browser", "state.crashed", RelHasState, 0.15, nil)
	e("desktop.web-browser", "crash-dialog", RelExpect, 0.2, map[string]any{"note": "a browser that crashes shows its crash reporter window"})
	e("desktop.web-browser", "browser.crash-page", RelExpect, 0.2, map[string]any{"note": "a crashed tab shows the browser's crash page instead of the page"})
	e("app.firefox", "crash-dialog", RelExpect, 0.25, map[string]any{"note": "Mozilla's crash reporter: restart or quit Firefox"})
	e("app.chromium", "crash-dialog", RelExpect, 0.2, map[string]any{"note": "Chromium's crash window: \"Aw, Snap!\""})

	// ---- The navigation toolbar -----------------------------------------------
	addc("browser.nav-toolbar", "browser toolbar", "the row of navigation controls in a browser: back, forward, reload, the address bar, the menu", KindDesktop)
	e("browser.nav-toolbar", "desktop.toolbar", RelIsA, 0.9, nil)
	e("browser.nav-toolbar", "browser.back-button", RelHasPart, 0.95, map[string]any{"optional": true})
	e("browser.nav-toolbar", "browser.forward-button", RelHasPart, 0.95, map[string]any{"optional": true})
	e("browser.nav-toolbar", "browser.reload-button", RelHasPart, 0.9, map[string]any{"optional": true})
	e("browser.nav-toolbar", "browser.home-button", RelHasPart, 0.6, map[string]any{"optional": true})
	e("browser.nav-toolbar", "browser.url-bar", RelHasPart, 0.95, map[string]any{"optional": true})
	e("browser.nav-toolbar", "browser.menu-button", RelHasPart, 0.9, map[string]any{"optional": true})
	e("browser.nav-toolbar", "browser.downloads-button", RelHasPart, 0.5, map[string]any{"optional": true})
	e("browser.nav-toolbar", "browser.extensions-button", RelHasPart, 0.4, map[string]any{"optional": true})

	addc("browser.back-button", "browser back button", "the back arrow: returns to the previous page", KindDesktop)
	e("browser.back-button", "desktop.button", RelIsA, 0.95, nil)
	e("browser.back-button", "act.click", RelAffords, 0.95, nil)
	e("browser.back-button", "act.back", RelCauses, 0.95, nil)
	e("browser.back-button", "web-page", RelExpect, 0.8, map[string]any{"after": []string{"act.click"}, "minMs": 150, "maxMs": 8000, "spatial": "content-changed"})
	addc("browser.forward-button", "browser forward button", "the forward arrow: goes forward again after going back", KindDesktop)
	e("browser.forward-button", "desktop.button", RelIsA, 0.95, nil)
	e("browser.forward-button", "act.click", RelAffords, 0.95, nil)
	e("browser.forward-button", "act.forward", RelCauses, 0.95, nil)
	addc("browser.reload-button", "browser reload button", "the circular arrow: loads the current page again", KindDesktop)
	e("browser.reload-button", "desktop.button", RelIsA, 0.95, nil)
	e("browser.reload-button", "act.click", RelAffords, 0.95, nil)
	e("browser.reload-button", "act.refresh", RelCauses, 0.95, nil)
	e("browser.reload-button", "web-page", RelExpect, 0.75, map[string]any{"after": []string{"act.click"}, "minMs": 150, "maxMs": 10000, "spatial": "content-changed"})
	addc("browser.stop-button", "browser stop button", "the x that stops a page that is still loading", KindDesktop)
	e("browser.stop-button", "desktop.button", RelIsA, 0.95, nil)
	e("browser.stop-button", "act.click", RelAffords, 0.95, nil)
	addc("browser.home-button", "browser home button", "the house: opens the browser's home page", KindDesktop)
	e("browser.home-button", "desktop.button", RelIsA, 0.95, nil)
	e("browser.home-button", "act.click", RelAffords, 0.95, nil)

	// The browser shows a bar while a page loads: the progress bar, and the
	// stop button next to the reload button.
	addc("browser.loading-progress", "page loading bar", "the thin progress bar under the toolbar while a page loads", KindDesktop)
	e("browser.loading-progress", "desktop.progress-bar", RelIsA, 0.9, nil)

	// ---- The address bar (URL bar, omnibox) -----------------------------------
	addc("browser.url-bar", "browser address bar", "the bar at the top of a browser showing the page's address and taking a new one", KindDesktop,
		aliases("browser url bar", "omnibox", "address field of the browser", "url field", "browser location bar"), taskable())
	// The browser window has the address bar: a site is opened in the browser
	// by its address, typed there.
	part("desktop.web-browser", "browser.url-bar", "rel.top", 0.95, nil)
	e("browser.url-bar", "desktop.address-bar", RelIsA, 0.95, nil)
	e("browser.url-bar", "desktop.text-field", RelIsA, 0.85, nil)
	e("browser.url-bar", "geo.rectangle", RelRequires, 0.95, map[string]any{"optional": true})
	part("browser.url-bar", "browser.url-field", "", 0.95, nil)
	part("browser.url-bar", "browser.url-security-indicator", "rel.left", 0.85, nil)
	part("browser.url-bar", "browser.url-star", "rel.right", 0.8, nil)
	part("browser.url-bar", "browser.site-controls", "rel.left", 0.5, nil)
	part("browser.url-bar", "browser.url-placeholder", "", 0.5, nil)
	e("browser.url-bar", "net.url", RelShows, 0.95, nil)
	e("browser.url-bar", "web.url", RelShows, 0.95, nil)
	e("browser.url-bar", "act.type", RelAffords, 0.95, nil)
	e("browser.url-bar", "act.click", RelAffords, 0.9, nil)
	e("browser.url-bar", "act.select-all", RelAffords, 0.85, nil)
	e("browser.url-bar", "browser.url-suggestions", RelExpect, 0.85, map[string]any{"after": []string{"act.type"}, "minMs": 80, "maxMs": 2000, "spatial": "rel.below"})
	// Enter in the address bar tries what was typed as a URL; when it is not
	// one, the browser searches the web with it.
	expectAfter("browser.url-bar", "web-page", 0.85, []string{"act.type", "act.key"}, 200, 15000, "content-changed")
	expectAfter("browser.url-bar", "web.search-results", 0.6, []string{"act.type", "act.key"}, 200, 15000, "content-changed")
	e("browser.url-bar", "web.search-engine", RelUses, 0.5, map[string]any{"optional": true, "note": "a search the user types in the address bar goes to the default search engine"})

	addc("browser.url-field", "address field", "the editable text field inside the address bar, where a URL is typed", KindDesktop,
		aliases("address entry", "url entry", "url text field"))
	e("browser.url-field", "desktop.text-field", RelIsA, 0.95, nil)
	e("browser.url-field", "net.url", RelShows, 0.9, nil)
	e("browser.url-field", "act.type", RelAffords, 0.95, nil)
	e("browser.url-field", "act.paste", RelAffords, 0.85, nil)
	e("browser.url-field", "act.select-all", RelAffords, 0.85, nil)

	addc("browser.url-security-indicator", "site security indicator", "the padlock (or tune icon) at the left of the address: whether the connection is secure", KindDesktop,
		aliases("padlock icon", "padlock", "site information icon", "connection security indicator", "security padlock"))
	e("browser.url-security-indicator", CIcon, RelIsA, 0.9, nil)
	e("browser.url-security-indicator", "net.https", RelShows, 0.85, nil)
	e("browser.url-security-indicator", "net.tls", RelShows, 0.7, nil)
	e("browser.url-security-indicator", "net.certificate", RelShows, 0.6, nil)
	e("browser.url-security-indicator", "browser.certificate-warning", RelExpect, 0.4, map[string]any{"after": []string{"act.click"}, "minMs": 100, "maxMs": 2000})

	addc("browser.url-star", "bookmark star", "the star at the right of the address bar: bookmarks the page", KindDesktop,
		aliases("bookmark this page button", "star button", "add bookmark button"))
	e("browser.url-star", "desktop.icon-button", RelIsA, 0.9, nil)
	e("browser.url-star", "act.click", RelAffords, 0.95, nil)
	e("browser.url-star", "web.bookmark", RelCauses, 0.9, nil)

	addc("browser.site-controls", "site permissions icon", "the controls next to the address where a site's permissions are set (camera, location, cookies)", KindDesktop,
		aliases("site controls", "site permissions button", "permissions icon"))
	e("browser.site-controls", "desktop.icon-button", RelIsA, 0.85, nil)
	e("browser.site-controls", "act.click", RelAffords, 0.9, nil)
	e("browser.site-controls", "web.cookie", RelShows, 0.5, nil)

	addc("browser.url-suggestions", "address suggestions", "the dropdown of suggestions the address bar shows while typing: history, bookmarks, search", KindDesktop,
		aliases("address bar suggestions", "url suggestions", "autocomplete suggestions", "suggestion list of the address bar"))
	e("browser.url-suggestions", "desktop.dropdown", RelIsA, 0.95, nil)
	e("browser.url-suggestions", "web.history", RelShows, 0.6, nil)
	e("browser.url-suggestions", "net.search-suggestion", RelIsA, 0.8, nil)
	e("browser.url-suggestions", "act.click", RelAffords, 0.9, nil)

	addc("browser.url-placeholder", "address bar placeholder", "the light placeholder text of an empty address bar (\"Search or enter address\")", KindDesktop)
	e("browser.url-placeholder", CLabel, RelIsA, 0.9, nil)

	// The separate search bar some browsers show beside the address bar.
	addc("browser.search-bar", "browser search bar", "a search box of the browser itself, separate from the address bar", KindDesktop,
		aliases("search bar of the browser", "separate search bar", "browser search field"))
	e("browser.search-bar", "web.search-field", RelIsA, 0.95, nil)
	e("browser.search-bar", "desktop.text-field", RelIsA, 0.9, nil)
	part("browser.window", "browser.search-bar", "", 0.35, nil)
	e("browser.search-bar", "web.search-engine-selector", RelHasPart, 0.8, map[string]any{"optional": true})
	e("browser.search-bar", "act.type", RelAffords, 0.95, nil)
	e("browser.search-bar", "web.search-results", RelExpect, 0.8, map[string]any{"after": []string{"act.type", "act.key"}, "minMs": 200, "maxMs": 15000, "spatial": "content-changed"})

	addc("browser.search-engine-selector", "search engine chooser", "the small dropdown in a browser search bar that picks the search engine", KindDesktop)
	e("browser.search-engine-selector", "desktop.dropdown", RelIsA, 0.9, nil)
	e("browser.search-engine-selector", "act.open", RelAffords, 0.8, nil)
	e("browser.search-engine-selector", "web.search-engine", RelShows, 0.9, nil)
	e("browser.search-engine-selector", "desktop.menu", RelExpect, 0.7, map[string]any{"after": []string{"act.click"}, "minMs": 80, "maxMs": 1500, "spatial": "rel.near"})

	// ---- The browser's own menu -------------------------------------------------
	addc("browser.menu-button", "browser menu button", "the menu button at the right of the toolbar (an icon of three lines or dots)", KindDesktop,
		aliases("hamburger button", "three dot menu", "three dots menu", "menu button of the browser"))
	e("browser.menu-button", "desktop.icon-button", RelIsA, 0.95, nil)
	e("browser.menu-button", "act.click", RelAffords, 0.95, nil)
	e("browser.menu-button", "browser.app-menu", RelExpect, 0.9, map[string]any{"after": []string{"act.click"}, "minMs": 80, "maxMs": 2000, "spatial": "rel.near"})

	addc("browser.app-menu", "browser menu", "the browser's own main menu (hamburger menu), opened from its button", KindDesktop)
	e("browser.app-menu", "desktop.menu", RelIsA, 0.95, nil)
	e("browser.app-menu", "act.click", RelAffords, 0.9, nil)
	for _, id := range []string{"browser.entry.new-tab", "browser.entry.new-window", "browser.entry.new-private-window",
		"browser.entry.history", "browser.entry.bookmarks", "browser.entry.downloads", "browser.entry.passwords",
		"browser.entry.addons", "browser.entry.settings", "browser.entry.find", "browser.entry.zoom",
		"browser.entry.print", "browser.entry.save-page", "browser.entry.fullscreen", "browser.entry.about", "browser.entry.quit"} {
		e("browser.app-menu", id, RelHasPart, 0.35, map[string]any{"optional": true, "note": "the browser's menu shows the entries it has"})
	}

	// The entries of the browser menu and of a page's or tab's context menu.
	entries := []struct {
		id, name, alias, desc string
	}{
		{"browser.entry.new-tab", "New Tab", "new tab entry", "opens a new tab"},
		{"browser.entry.new-window", "New Window", "new window entry", "opens a new browser window"},
		{"browser.entry.new-private-window", "New Private Window", "new private window entry,new incognito window", "opens a window that keeps no history"},
		{"browser.entry.history", "History", "history entry,browsing history entry", "shows the pages visited before"},
		{"browser.entry.bookmarks", "Bookmarks", "bookmarks entry,bookmarks menu", "shows the saved bookmarks"},
		{"browser.entry.downloads", "Downloads", "downloads entry", "shows the downloaded files"},
		{"browser.entry.passwords", "Passwords", "passwords entry,saved passwords", "shows the saved passwords"},
		{"browser.entry.addons", "Add-ons", "add-ons entry,extensions entry,addons", "shows the browser's extensions"},
		{"browser.entry.settings", "Settings", "browser settings entry,preferences entry", "opens the browser's settings page"},
		{"browser.entry.find", "Find in Page", "find in page entry,find on page", "opens the find bar"},
		{"browser.entry.zoom", "Zoom", "zoom entry,zoom controls", "sets how large pages are shown"},
		{"browser.entry.print", "Print", "print entry,print page", "prints the page"},
		{"browser.entry.save-page", "Save Page As", "save page as entry,save page", "saves the page to a file"},
		{"browser.entry.fullscreen", "Full Screen", "fullscreen entry,enter fullscreen", "fills the screen with the browser"},
		{"browser.entry.about", "About", "about entry,about browser", "shows the browser's version"},
		{"browser.entry.quit", "Quit", "quit entry,exit browser,close browser", "closes the browser"},
		{"browser.entry.zoom-in", "Zoom In", "zoom in entry", "shows pages larger"},
		{"browser.entry.zoom-out", "Zoom Out", "zoom out entry", "shows pages smaller"},
		{"browser.entry.zoom-reset", "Actual Size", "reset zoom,zoom reset entry", "shows pages at their normal size"},
		{"browser.entry.copy-link", "Copy Link Address", "copy link address entry,copy link", "copies a link's URL to the clipboard"},
		{"browser.entry.open-new-tab", "Open Link in New Tab", "open link in new tab entry", "opens a link in another tab"},
		{"browser.entry.open-new-window", "Open Link in New Window", "open link in new window entry", "opens a link in another window"},
		{"browser.entry.save-image", "Save Image As", "save image as entry", "saves an image of the page to a file"},
		{"browser.entry.view-source", "View Page Source", "view page source entry,page source", "shows the page's HTML source"},
		{"browser.entry.inspect", "Inspect", "inspect entry,inspect element", "opens the developer tools on the element"},
		{"browser.entry.translate", "Translate", "translate entry,translate page", "translates the page"},
		{"browser.entry.reload", "Reload", "reload entry,reload page entry", "loads the page again"},
		{"browser.entry.back", "Back", "back entry,go back entry", "returns to the previous page"},
		{"browser.entry.pin-tab", "Pin Tab", "pin tab entry", "pins the tab"},
		{"browser.entry.mute-tab", "Mute Tab", "mute tab entry,mute site", "silences the tab"},
		{"browser.entry.duplicate-tab", "Duplicate Tab", "duplicate tab entry", "opens the same page in another tab"},
		{"browser.entry.close-tab", "Close Tab", "close tab entry", "closes the tab"},
		{"browser.entry.close-other-tabs", "Close Other Tabs", "close other tabs entry", "closes every other tab"},
		{"browser.entry.move-tab-new-window", "Move Tab to New Window", "move tab to new window entry", "moves the tab into its own window"},
	}
	for _, en := range entries {
		addc(en.id, en.name, "an entry of the browser's menu: "+en.desc, KindDesktop, passive(), aliases(en.alias))
		e(en.id, "desktop.menu-entry", RelIsA, 0.9, nil)
	}
	e("browser.tab-menu", "browser.entry.reload", RelHasPart, 0.3, map[string]any{"optional": true})
	e("browser.tab-menu", "browser.entry.pin-tab", RelHasPart, 0.3, map[string]any{"optional": true})
	e("browser.tab-menu", "browser.entry.mute-tab", RelHasPart, 0.3, map[string]any{"optional": true})
	e("browser.tab-menu", "browser.entry.duplicate-tab", RelHasPart, 0.3, map[string]any{"optional": true})
	e("browser.tab-menu", "browser.entry.close-tab", RelHasPart, 0.5, map[string]any{"optional": true})
	e("browser.tab-menu", "browser.entry.close-other-tabs", RelHasPart, 0.3, map[string]any{"optional": true})
	e("browser.tab-menu", "browser.entry.move-tab-new-window", RelHasPart, 0.25, map[string]any{"optional": true})
	e("browser.page-menu", "browser.entry.back", RelHasPart, 0.4, map[string]any{"optional": true})
	e("browser.page-menu", "browser.entry.reload", RelHasPart, 0.45, map[string]any{"optional": true})
	e("browser.page-menu", "browser.entry.save-page", RelHasPart, 0.45, map[string]any{"optional": true})
	e("browser.page-menu", "browser.entry.print", RelHasPart, 0.35, map[string]any{"optional": true})
	e("browser.page-menu", "browser.entry.view-source", RelHasPart, 0.45, map[string]any{"optional": true})
	e("browser.page-menu", "browser.entry.inspect", RelHasPart, 0.55, map[string]any{"optional": true})
	e("browser.page-menu", "browser.entry.translate", RelHasPart, 0.3, map[string]any{"optional": true})
	e("browser.page-menu", "browser.entry.copy-link", RelHasPart, 0.35, map[string]any{"optional": true})
	e("browser.page-menu", "browser.entry.open-new-tab", RelHasPart, 0.4, map[string]any{"optional": true})
	e("browser.page-menu", "browser.entry.open-new-window", RelHasPart, 0.3, map[string]any{"optional": true})
	e("browser.page-menu", "browser.entry.save-image", RelHasPart, 0.35, map[string]any{"optional": true})

	// What the menu entries do to the concepts the space knows.
	e("browser.entry.new-tab", "browser.tab", RelCauses, 0.9, nil)
	e("browser.entry.new-tab", "browser.tab", RelExpect, 0.85, map[string]any{"after": []string{"act.click"}, "minMs": 100, "maxMs": 2000})
	e("browser.entry.new-window", "browser.window", RelCauses, 0.9, nil)
	e("browser.entry.new-private-window", "web.private-window", RelCauses, 0.9, nil)
	e("browser.entry.history", "web.history", RelCauses, 0.9, nil)
	e("browser.entry.bookmarks", "web.bookmark", RelCauses, 0.9, nil)
	e("browser.entry.downloads", "web.download-bar", RelCauses, 0.8, nil)
	e("browser.entry.addons", "web.extension", RelCauses, 0.9, nil)
	e("browser.entry.settings", "browser.settings", RelCauses, 0.95, nil)
	e("browser.entry.settings", "browser.settings", RelExpect, 0.8, map[string]any{"after": []string{"act.click"}, "minMs": 100, "maxMs": 5000})
	e("browser.entry.find", "browser.find-bar", RelCauses, 0.95, nil)
	e("browser.entry.print", "act.print", RelCauses, 0.9, nil)
	e("browser.entry.save-page", "act.save", RelCauses, 0.9, nil)
	e("browser.entry.fullscreen", "act.fullscreen", RelCauses, 0.9, nil)
	e("browser.entry.quit", "act.close", RelCauses, 0.95, nil)
	e("browser.entry.close-tab", "act.close-tab", RelCauses, 0.95, nil)
	e("browser.entry.zoom-in", "act.zoom-in", RelCauses, 0.95, nil)
	e("browser.entry.zoom-out", "act.zoom-out", RelCauses, 0.95, nil)
	e("browser.entry.reload", "act.refresh", RelCauses, 0.95, nil)
	e("browser.entry.pin-tab", "browser.tab-pinned", RelCauses, 0.95, nil)
	e("browser.entry.mute-tab", "browser.tab-muted", RelCauses, 0.95, nil)
	e("browser.entry.translate", "web.translation", RelCauses, 0.85, nil)
	e("browser.entry.inspect", "browser.devtools", RelCauses, 0.95, nil)
	e("browser.entry.open-new-tab", "browser.tab", RelCauses, 0.85, nil)

	addc("browser.tab-menu", "tab context menu", "the menu that opens on a right-click on a tab", KindDesktop, aliases("tab right click menu", "menu of a tab"))
	e("browser.tab-menu", "desktop.context-menu", RelIsA, 0.95, nil)
	addc("browser.page-menu", "page context menu", "the menu that opens on a right-click inside a web page", KindDesktop, aliases("web page context menu", "context menu of the page"))
	e("browser.page-menu", "desktop.context-menu", RelIsA, 0.95, nil)

	// ---- Bars and panels of the browser -----------------------------------------
	addc("browser.bookmarks-bar", "browser bookmarks bar", "the strip of saved bookmarks under the toolbar", KindDesktop)
	e("browser.bookmarks-bar", "desktop.toolbar", RelIsA, 0.85, nil)
	e("browser.bookmarks-bar", "web.bookmark", RelHasPart, 0.9, map[string]any{"optional": true, "count": -1})
	e("browser.bookmarks-bar", "act.click", RelAffords, 0.85, nil)

	addc("browser.find-bar", "find in page bar", "the bar that opens in a browser to search the page's text (Ctrl+F)", KindDesktop,
		aliases("find bar", "search in page bar", "find in page"))
	e("browser.find-bar", "desktop.toolbar", RelIsA, 0.85, nil)
	e("browser.find-bar", "browser.find-field", RelHasPart, 0.95, map[string]any{"optional": true})
	e("browser.find-bar", "act.find", RelAffords, 0.9, nil)
	e("browser.find-bar", "act.key", RelMeans, 0.0, nil)
	addc("browser.find-field", "find in page field", "the text field of the find bar where the words to find are typed", KindDesktop,
		aliases("find in page input", "find text field"))
	e("browser.find-field", "desktop.text-field", RelIsA, 0.95, nil)
	e("browser.find-field", "act.type", RelAffords, 0.95, nil)

	addc("browser.downloads-panel", "downloads panel", "the browser's list of downloaded files", KindDesktop,
		aliases("downloads list", "downloads popup"))
	e("browser.downloads-panel", "web.download-bar", RelIsA, 0.0, nil)
	e("browser.downloads-panel", "desktop.list", RelIsA, 0.85, nil)
	e("browser.downloads-panel", "file", RelShows, 0.85, nil)

	addc("browser.downloads-button", "downloads button", "the toolbar button that opens the browser's downloads panel", KindDesktop)
	e("browser.downloads-button", "desktop.icon-button", RelIsA, 0.9, nil)
	e("browser.downloads-button", "act.click", RelAffords, 0.95, nil)
	e("browser.downloads-button", "browser.downloads-panel", RelExpect, 0.8, map[string]any{"after": []string{"act.click"}, "minMs": 80, "maxMs": 2000, "spatial": "rel.near"})

	addc("browser.extensions-button", "extensions button", "the toolbar button showing the browser's extensions (the puzzle piece)", KindDesktop)
	e("browser.extensions-button", "desktop.icon-button", RelIsA, 0.9, nil)
	e("browser.extensions-button", "act.click", RelAffords, 0.95, nil)
	e("browser.extensions-button", "web.extension", RelShows, 0.85, nil)

	addc("browser.profile-button", "profile button", "the browser's account/profile button in the toolbar", KindDesktop)
	e("browser.profile-button", "desktop.icon-button", RelIsA, 0.85, nil)
	e("browser.profile-button", "act.click", RelAffords, 0.9, nil)

	addc("browser.status-bar", "browser status bar", "the small strip at the bottom left showing where a hovered link goes", KindDesktop)
	e("browser.status-bar", "desktop.status-bar", RelIsA, 0.9, nil)
	e("browser.status-bar", "net.url", RelShows, 0.9, nil)

	// ---- Browser settings ---------------------------------------------------------
	addc("browser.settings", "browser settings", "the browser's own settings page: search, privacy, downloads, appearance, extensions", KindSoftware,
		aliases("browser settings", "browser settings page", "browser preferences", "settings of the browser", "browser configuration"), taskable())
	e("browser.settings", "web-page", RelIsA, 0.9, nil)
	e("browser.settings", "desktop.settings", RelIsA, 0.8, nil)
	e("browser.settings", "browser.internal-page", RelIsA, 0.9, nil)
	e("browser.settings", "act.open", RelAffords, 0.9, nil)
	e("browser.settings", "browser.settings-section", RelHasPart, 0.9, map[string]any{"optional": true, "count": -1})
	addc("browser.settings-section", "settings section", "one category of the browser settings page (General, Search, Privacy…)", KindDesktop, passive())
	e("browser.settings-section", "desktop.list", RelIsA, 0.6, nil)

	sections := []struct{ id, name, alias, desc string }{
		{"browser.settings.general", "General", "general settings section,general tab of the browser settings", "startup, home page and tabs"},
		{"browser.settings.search", "Search", "search settings section,search engine settings", "the default search engine"},
		{"browser.settings.privacy", "Privacy & Security", "privacy settings section,security settings section,privacy and security", "cookies, tracking protection, permissions"},
		{"browser.settings.downloads", "Downloads", "downloads settings section,download settings", "where downloads are saved and what happens to them"},
		{"browser.settings.appearance", "Appearance", "appearance settings section,theme settings", "themes, fonts and toolbar layout"},
		{"browser.settings.languages", "Languages", "language settings section,language preferences", "page language and translation"},
		{"browser.settings.extensions", "Extensions", "extensions settings section,add-ons settings", "installed extensions and their permissions"},
		{"browser.settings.sync", "Sync", "sync settings section,account sync", "syncing data between devices"},
		{"browser.settings.advanced", "Advanced", "advanced settings section,advanced preferences", "network, certificates and other advanced options"},
	}
	for _, s := range sections {
		addc(s.id, s.name, "a section of the browser's settings page: "+s.desc, KindDesktop, passive(), aliases(s.alias))
		e(s.id, "browser.settings-section", RelIsA, 0.95, nil)
		e("browser.settings", s.id, RelHasPart, 0.35, map[string]any{"optional": true})
	}
	settings := []struct{ id, name, alias, desc string }{
		{"browser.setting.homepage", "Home page", "home page setting,homepage setting,startup page", "the page a browser opens first"},
		{"browser.setting.default-search", "Default search engine", "default search engine setting,search engine preference", "the engine an address-bar search goes to"},
		{"browser.setting.restore-session", "Restore previous session", "restore session setting,continue where you left off,restore tabs", "reopens the tabs of the last session"},
		{"browser.setting.clear-cookies", "Clear cookies", "clear cookies setting,delete cookies", "removes stored cookies"},
		{"browser.setting.tracking-protection", "Tracking protection", "tracking protection setting,block trackers,privacy protection level", "what the browser blocks on pages"},
		{"browser.setting.download-folder", "Download folder", "downloads folder setting,where downloads are saved", "where downloaded files go"},
		{"browser.setting.zoom", "Page zoom", "page zoom setting,default zoom", "how large pages are shown by default"},
		{"browser.setting.hardware-acceleration", "Hardware acceleration", "hardware acceleration setting,use hardware acceleration", "whether the GPU draws pages"},
	}
	for _, s := range settings {
		addc(s.id, s.name, "a setting on the browser's settings page: "+s.desc, KindDesktop, passive(), aliases(s.alias))
		e(s.id, "browser.settings-section", RelLocated, 0.4, map[string]any{"of": "browser.settings"})
		e(s.id, "desktop.setting-row", RelIsA, 0.6, nil)
	}
	e("browser.setting.default-search", "web.search-engine", RelShows, 0.9, nil)
	e("browser.setting.clear-cookies", "web.cookie", RelCauses, 0.9, nil)
	e("browser.setting.restore-session", "browser.tab", RelCauses, 0.9, nil)
	e("browser.setting.tracking-protection", "web.cookie", RelExcludes, 0.7, nil)

	// The browser's internal pages: what the address bar shows when the page
	// is not a website (about:… in Firefox, chrome://… in Chromium).
	addc("browser.internal-page", "browser internal page", "a page the browser itself shows (about: or chrome:// addresses)", KindSoftware,
		aliases("internal browser page", "about page", "chrome page"), taskable())
	e("browser.internal-page", "web-page", RelIsA, 0.85, nil)
	e("browser.internal-page", "net.scheme", RelRequires, 0.8, map[string]any{"optional": true, "note": "about: or chrome: is its scheme"})
	for _, ip := range []struct{ id, name, alias, desc string }{
		{"browser.page.preferences", "about:preferences", "about preferences,about:preferences,preferences page", "the settings page in Firefox"},
		{"browser.page.addons", "about:addons", "about addons,about:addons,addons manager", "the extensions manager in Firefox"},
		{"browser.page.downloads", "about:downloads", "about downloads,about:downloads", "the downloads list in Firefox"},
		{"browser.page.config", "about:config", "about config,about:config,advanced configuration", "Firefox's advanced preferences"},
		{"browser.page.support", "about:support", "about support,about:support,troubleshooting information", "Firefox's troubleshooting page"},
		{"browser.page.profiles", "about:profiles", "about profiles,about:profiles,profile manager", "Firefox's profile manager"},
		{"browser.page.chrome-settings", "chrome://settings", "chrome settings,chrome://settings", "the settings page in Chromium browsers"},
		{"browser.page.chrome-extensions", "chrome://extensions", "chrome extensions,chrome://extensions", "the extensions page in Chromium browsers"},
		{"browser.page.chrome-downloads", "chrome://downloads", "chrome downloads,chrome://downloads", "the downloads page in Chromium browsers"},
		{"browser.page.chrome-version", "chrome://version", "chrome version,chrome://version", "the version page in Chromium browsers"},
	} {
		addc(ip.id, ip.name, "an internal page of a browser: "+ip.desc, KindDesktop, passive(), aliases(ip.alias))
		e(ip.id, "browser.internal-page", RelIsA, 0.95, nil)
	}
	e("browser.settings", "browser.page.preferences", RelShows, 0.8, nil)
	e("browser.settings", "browser.page.chrome-settings", RelShows, 0.8, nil)

	// ---- Pages the browser shows when something is wrong ---------------------------
	addc("browser.error-page", "browser error page", "the page a browser shows instead of the site: it can't be reached, not found, no connection", KindDesktop,
		aliases("error page", "site error page", "page failed to load"))
	e("browser.error-page", "web.error-page", RelIsA, 0.95, nil)
	e("browser.error-page", "browser.reload-button", RelHasPart, 0.5, map[string]any{"optional": true})
	e("browser.error-page", "browser.retry-button", RelHasPart, 0.7, map[string]any{"optional": true})
	addc("browser.retry-button", "retry button", "the Try Again button of a browser error page", KindDesktop)
	e("browser.retry-button", "desktop.button", RelIsA, 0.9, nil)
	e("browser.retry-button", "act.click", RelAffords, 0.95, nil)
	e("browser.retry-button", "web-page", RelExpect, 0.7, map[string]any{"after": []string{"act.click"}, "minMs": 200, "maxMs": 12000, "spatial": "content-changed"})

	addc("browser.certificate-warning", "certificate warning page", "the page that warns a site's certificate is not trusted", KindDesktop,
		aliases("your connection is not private", "security warning page", "certificate warning page", "connection not secure page"))
	e("browser.certificate-warning", "browser.error-page", RelIsA, 0.95, nil)
	e("browser.certificate-warning", "net.certificate", RelRequires, 0.9, nil)
	e("browser.certificate-warning", "net.tls", RelRequires, 0.8, nil)

	addc("browser.permission-prompt", "site permission prompt", "the prompt a page opens to ask for a permission (notifications, microphone, location, camera)", KindDesktop,
		aliases("permission prompt", "site permission prompt", "allow notifications prompt", "microphone permission prompt"))
	e("browser.permission-prompt", "desktop.dialog", RelIsA, 0.85, nil)
	e("browser.permission-prompt", "web.permission", RelIsA, 0.9, nil)

	addc("browser.popup-blocked", "popup blocked notice", "the small notice that a popup was blocked and offers to show it", KindDesktop)
	e("browser.popup-blocked", "ui.infobar", RelIsA, 0.8, nil)

	// ---- Developer tools, zoom, page states ------------------------------------------
	addc("browser.devtools", "developer tools", "the browser's inspector for a page: DOM tree, styles, console, network", KindSoftware,
		aliases("devtools", "web inspector", "inspect element panel", "browser console"))
	e("browser.devtools", "desktop.window", RelHasPart, 0.8, map[string]any{"optional": true})
	e("browser.devtools", "web.page.html", RelShows, 0.8, nil)
	e("browser.devtools", "code.debug", RelIsA, 0.5, nil)
	// Opening the developer tools is the browser's own shortcut (Ctrl+Shift+I;
	// F12 toggles the same panel in Chromium and Firefox).
	addc("act.devtools", "open developer tools", "show the browser's inspector for the page shown: DOM tree, styles, console, network", KindAction,
		aliases("open devtools", "devtools", "developer tools", "open developer tools", "web inspector", "inspect element", "open browser console"))
	e("act.devtools", "action", RelIsA, 1.0, nil)
	e("act.devtools", "act.key", RelMeans, 0.9, map[string]any{"key": "ctrl+shift+i", "scope": "desktop.window",
		"note": "Ctrl+Shift+I opens the browser's developer tools for the page shown (F12 does the same)"})
	e("act.devtools", "browser.devtools", RelCauses, 0.95, nil)
	e("desktop.web-browser", "act.devtools", RelAffords, 0.9, nil)

	// Bookmarking the page shown (the browser's star / Ctrl+D): the saved page
	// is a web.bookmark, kept in the browser's bookmarks.
	addc("act.bookmark", "bookmark the page", "keep the address of the page the browser shows as a favourite (bookmark)", KindAction,
		aliases("add bookmark", "bookmark page", "bookmark this page", "add to favorites", "add to favourites", "add to favorite", "add to favourite",
			"favorite this page", "favourite this page", "save this page", "star this page", "bookmark"))
	e("act.bookmark", "action", RelIsA, 1.0, nil)
	e("act.bookmark", "act.key", RelMeans, 0.9, map[string]any{"key": "ctrl+d", "scope": "desktop.window",
		"note": "Ctrl+D bookmarks the page shown in the browser (the star in the address bar turns set; a bubble confirms it)"})
	e("act.bookmark", "web.bookmark", RelCauses, 0.9, nil)
	e("desktop.web-browser", "act.bookmark", RelAffords, 0.9, nil)
	e("browser.url-star", "act.bookmark", RelAffords, 0.7, nil)

	addc("browser.zoom-indicator", "zoom level indicator", "the small label that shows the page zoom while it is changed", KindDesktop)
	e("browser.zoom-indicator", CLabel, RelIsA, 0.9, nil)
	e("browser.zoom-indicator", "browser.page-zoom", RelShows, 0.9, nil)
	addc("browser.page-zoom", "page zoom", "how large pages are drawn in a browser (100%, 125%…)", KindAbstract)
	e("browser.page-zoom", "information", RelIsA, 0.8, nil)

	// ---- Scrolling -------------------------------------------------------------------
	// Scrolling is not one thing: the wheel turns, the scrollbar is dragged,
	// and the keyboard has keys for it. A page scrolled to the top/bottom stops.
	addc("browser.scroll", "scroll the page", "move the visible part of a web page up or down", KindAction, aliases("scroll page", "page scroll", "scroll the web page"))
	e("browser.scroll", "act.scroll", RelIsA, 0.95, nil)
	e("browser.scroll", "act.scroll", RelMeans, 0.9, map[string]any{"scope": "browser.viewport", "note": "the mouse wheel over the page"})
	e("browser.scroll", "act.key", RelMeans, 0.7, map[string]any{"scope": "browser.window", "key": "pagedown", "note": "Page Down scrolls a screenful"})
	e("browser.scroll", "act.key", RelMeans, 0.65, map[string]any{"scope": "browser.window", "key": "space", "note": "Space scrolls a screenful down; Shift+Space up"})
	e("browser.scroll", "act.drag", RelMeans, 0.6, map[string]any{"scope": "browser.window", "target": "browser.scrollbar", "note": "drag the scrollbar thumb"})
	e("browser.viewport", "browser.scroll", RelAffords, 0.95, nil)
	e("browser.scroll", "web.state.scrolled", RelCauses, 0.9, nil)
	e("browser.scroll", "browser.scroll-position", RelCauses, 0.9, nil)

	addc("browser.scrollbar", "browser scrollbar", "the scrollbar at the right edge of a browser window that shows where in the page one is", KindDesktop)
	e("browser.scrollbar", "desktop.scrollbar", RelIsA, 0.95, nil)
	part("browser.window", "browser.scrollbar", "rel.right", 0.75, nil)
	e("browser.scrollbar", "browser.scroll-thumb", RelHasPart, 0.95, map[string]any{"optional": true})
	e("browser.scrollbar", "act.drag", RelAffords, 0.9, nil)
	e("browser.scrollbar", "act.scroll", RelAffords, 0.85, nil)
	addc("browser.scroll-thumb", "scroll thumb", "the draggable part of a scrollbar; its position is where in the page one is", KindDesktop)
	e("browser.scroll-thumb", "ui.scroll-thumb", RelIsA, 0.9, nil)

	addc("browser.scroll-position", "scroll position", "where in the page the view is: at the top, in the middle, at the bottom", KindAbstract)
	e("browser.scroll-position", "state", RelIsA, 0.85, nil)
	addc("browser.scroll-top", "page top", "the top of the page: the view is already at the start", KindAbstract)
	e("browser.scroll-top", "browser.scroll-position", RelIsA, 0.9, nil)
	addc("browser.scroll-bottom", "page bottom", "the end of the page: the view cannot scroll further down", KindAbstract)
	e("browser.scroll-bottom", "browser.scroll-position", RelIsA, 0.9, nil)
	addc("web.state.scrolled", "page scrolled", "the page is not at its top: content moved past the viewport", KindAbstract)
	e("web.state.scrolled", "state", RelIsA, 0.85, nil)

	// ==========================================================================
	// The web: URL, domain, page
	// ==========================================================================

	// A URL is a structured address: a scheme, a host (the domain), a port, a
	// path, a query and a fragment. Its parts are concepts of their own.
	addc("net.url", "URL", "where something is on the web: scheme, host, path, query, fragment", KindAbstract,
		aliases("url", "web address", "link address", "uniform resource locator"))
	addc("web.url", "web URL", "the address of a web page, made of scheme, domain, path, query and fragment", KindAbstract, taskable())
	e("web.url", "net.url", RelIsA, 0.95, nil)
	e("web.url", "information", RelIsA, 0.85, nil)
	e("web.url", "net.scheme", RelHasPart, 0.95, map[string]any{"optional": true})
	e("web.url", "web.domain", RelHasPart, 0.95, map[string]any{"optional": true})
	e("web.url", "web.url-path", RelHasPart, 0.9, map[string]any{"optional": true})
	e("web.url", "web.url-query", RelHasPart, 0.4, map[string]any{"optional": true})
	e("web.url", "web.url-fragment", RelHasPart, 0.3, map[string]any{"optional": true})
	e("web.url", "web.url-port", RelHasPart, 0.25, map[string]any{"optional": true})
	e("web.url", "web.page", RelRepresents, 0.9, nil)
	e("web.url", "net.dns", RelRequires, 0.9, map[string]any{"optional": true, "note": "the host name is turned into an address"})
	e("web.url", "browser.url-bar", RelLocated, 0.8, map[string]any{"of": "browser.url-bar"})

	// A site is what a domain names and what a browser opens: "kernel.org" is
	// the site kernel.org — its domain is its address, its pages are what it
	// is made of. A request that names a website address ("go to kernel.org")
	// names this.
	addc("web.site", "website", "a site on the web, named by its domain (kernel.org): its pages are shown in the browser", KindSoftware, taskable(),
		aliases("website address", "web site address", "site address", "website name", "site name", "web domain", "website domain", "site domain"))
	e("web.site", "information", RelIsA, 0.85, nil)
	e("web.site", "web.domain", RelHasPart, 0.95, map[string]any{"optional": true, "note": "the site's address is its domain name"})
	e("web.site", "web.page", RelHasPart, 0.9, map[string]any{"optional": true, "count": -1, "note": "a site is its pages"})
	e("web.site", "web.url", RelRequires, 0.9, map[string]any{"optional": true, "note": "a site is reached by its address"})
	e("web.site", "net.dns", RelRequires, 0.8, map[string]any{"optional": true})
	e("web.site", "desktop.web-browser", RelRequires, 0.9, map[string]any{"optional": true, "note": "a site is opened in a browser"})
	e("web.site", "act.open", RelAffords, 0.9, nil)
	e("web.site", "browser.tab", RelExpect, 0.7, map[string]any{"after": []string{"act.open"}, "minMs": 200, "maxMs": 15000, "spatial": "content-changed", "note": "the browser shows the site in its tab"})
	e("desktop.web-browser", "web.site", RelShows, 0.9, nil)
	e("browser.url-bar", "web.site", RelShows, 0.7, nil)
	// The way to open a site: the browser's own command with the address
	// ("firefox https://kernel.org", "xdg-open https://kernel.org"). A
	// browser that is already running opens the address in its window.
	e("act.open", "act.run", RelMeans, 0.65, map[string]any{"scope": "web.site", "host": true, "command": true, "note": "open the site's address in the browser"})
	e("web.site", "command", RelDoneBy, 0.8, map[string]any{"cmd": "{browser} {url}"})

	addc("net.scheme", "URL scheme", "the first part of a URL: https, http, file, about, chrome…", KindAbstract,
		aliases("url scheme", "uri scheme", "protocol scheme", "scheme of a url"))
	schemes := []struct{ id, name, alias, desc string }{
		{"net.scheme.https", "https", "https scheme,https protocol,secure scheme", "HTTP over TLS: the web's secure scheme"},
		{"net.scheme.http", "http", "http scheme,plain http", "the web's original, unencrypted scheme"},
		{"net.scheme.file", "file", "file scheme,file url,local file url", "a local file's address"},
		{"net.scheme.about", "about", "about scheme,about url", "a browser's own internal page scheme (Firefox)"},
		{"net.scheme.chrome", "chrome", "chrome scheme,chrome url", "a Chromium browser's own internal page scheme"},
		{"net.scheme.data", "data", "data scheme,data url,inline data url", "content embedded directly in the URL"},
		{"net.scheme.ftp", "ftp", "ftp scheme,ftp url", "an old file transfer scheme"},
		{"net.scheme.javascript", "javascript", "javascript scheme,javascript url", "a bookmarklet: script in a URL"},
	}
	for _, s := range schemes {
		addc(s.id, s.name, "a URL scheme: "+s.desc, KindAbstract, passive(), aliases(s.alias))
		e(s.id, "net.scheme", RelIsA, 0.95, nil)
	}
	e("net.scheme.https", "net.https", RelRepresents, 0.95, nil)
	e("net.scheme.http", "net.http", RelRepresents, 0.95, nil)
	e("net.scheme.https", "net.tls", RelRequires, 0.95, nil)
	e("net.scheme.file", "file", RelRepresents, 0.9, nil)
	e("net.scheme.about", "browser.internal-page", RelIsA, 0.9, nil)
	e("net.scheme.chrome", "browser.internal-page", RelIsA, 0.9, nil)

	addc("web.domain", "domain", "the name of a host on the internet: the site's name in a URL (example.com)", KindAbstract,
		aliases("site domain", "domain of a site", "website domain"))
	e("web.domain", "net.domain", RelIsA, 0.95, nil)
	e("web.domain", "information", RelIsA, 0.85, nil)
	e("web.domain", "web.tld", RelHasPart, 0.9, map[string]any{"optional": true})
	e("web.domain", "web.subdomain", RelHasPart, 0.4, map[string]any{"optional": true})
	e("web.domain", "net.dns", RelRequires, 0.9, map[string]any{"optional": true, "note": "DNS turns the name into an IP address"})
	e("web.domain", "web.site", RelRepresents, 0.9, nil)
	addc("web.tld", "top-level domain", "the ending of a domain name: .com, .org, .net, .io…", KindAbstract, aliases("tld", "top level domain", "domain suffix"))
	e("web.tld", "web.domain", RelLocated, 0.9, map[string]any{"of": "web.domain"})
	addc("web.subdomain", "subdomain", "the part of a domain in front of the main name (www, docs, mail)", KindAbstract, aliases("sub domain", "subdomain name"))
	e("web.subdomain", "web.domain", RelLocated, 0.9, map[string]any{"of": "web.domain"})
	e("web.domain", "net.ip", RelLocated, 0.8, map[string]any{"of": "net.ip", "note": "resolves to an address"})

	addc("web.url-path", "URL path", "the part of a URL after the domain: the path of the resource on the server", KindAbstract,
		aliases("url path", "path of a url", "path part of the url"))
	addc("web.url-query", "URL query", "the part of a URL after ? — the parameters sent to the server (key=value&…)", KindAbstract,
		aliases("url query", "query string", "url parameters", "search parameters in a url"))
	addc("web.url-fragment", "URL fragment", "the part of a URL after # — a position inside the page", KindAbstract,
		aliases("url fragment", "anchor fragment", "hash fragment", "fragment of a url"))
	addc("web.url-port", "URL port", "the port named in a URL (https is 443, http is 80)", KindAbstract, aliases("url port", "port in a url"))
	e("web.url-port", "net.port", RelIsA, 0.95, nil)

	// How a page is fetched: the client-server interaction behind a URL.
	addc("web.protocol", "web protocol", "the rules a browser and a server speak to load a page", KindAbstract, aliases("protocol of the web"))
	e("web.protocol", "net.http", RelIsA, 0.95, nil)
	e("net.https", "net.http", RelIsA, 0.95, nil)
	e("net.http", "net.proto.http", RelIsA, 0.9, nil)
	e("net.https", "net.proto.https", RelIsA, 0.9, nil)
	e("net.tls", "net.proto.tls", RelIsA, 0.9, nil)

	// A web page and its parts.
	addc("web.page", "web page", "one document shown by a browser: its header, navigation, content, links and forms", KindSoftware,
		aliases("web page document", "html page"), taskable())
	e("web-page", "web.page", RelIsA, 0.95, nil)
	e("web.page", "web.document", RelIsA, 0.95, nil)
	e("web.page", "information", RelIsA, 0.85, nil)
	addc("web.document", "web document", "a document of the web: an HTML page with its styles, scripts and media", KindAbstract, aliases("web document", "html document"))
	e("web.document", "information", RelIsA, 0.9, nil)
	e("web.document", "file.html", RelIsA, 0.85, nil)
	e("web.page", "web.page.html", RelHasPart, 0.9, map[string]any{"optional": true})
	addc("web.page.html", "page HTML", "the HTML source of a page: the elements the browser renders", KindAbstract, aliases("page html", "html source"))
	e("web.page.html", "file.html", RelIsA, 0.95, nil)
	e("web.page", "web.url", RelRequires, 0.9, map[string]any{"optional": true, "note": "a page has an address"})
	e("web.page", "web.page.header", RelHasPart, 0.8, map[string]any{"optional": true})
	e("web.page", "web.page.nav", RelHasPart, 0.8, map[string]any{"optional": true})
	e("web.page", "web.page.content", RelHasPart, 0.95, map[string]any{"optional": true})
	e("web.page", "web.page.footer", RelHasPart, 0.7, map[string]any{"optional": true})
	e("web.page", "web.page.link", RelHasPart, 0.9, map[string]any{"optional": true, "count": -1})
	e("web.page", "web.page.image", RelHasPart, 0.85, map[string]any{"optional": true, "count": -1})
	e("web.page", "web.page.text", RelHasPart, 0.95, map[string]any{"optional": true})
	e("web.page", "web.page.form", RelHasPart, 0.4, map[string]any{"optional": true})
	e("web.page", "web.page.script", RelHasPart, 0.8, map[string]any{"optional": true})
	e("web.page", "web.state.loading", RelHasState, 0.4, nil)
	e("web.page", "web.state.loaded", RelHasState, 0.8, nil)
	e("web.page", "web.state.failed", RelHasState, 0.15, nil)
	e("web.page", "browser.viewport", RelLocated, 0.9, map[string]any{"of": "browser.viewport"})
	e("web.page", "browser.tab", RelLocated, 0.9, map[string]any{"of": "browser.tab"})
	e("web.page", "fn.browse-web", RelDesignedFor, 0.95, nil)
	e("web.page", "act.scroll", RelAffords, 0.9, nil)
	e("web.page", "act.find", RelAffords, 0.8, nil)
	e("web.page", "act.print", RelAffords, 0.7, nil)
	e("web.page", "act.save", RelAffords, 0.7, nil)
	e("web.page", "act.zoom-in", RelAffords, 0.7, nil)
	e("web.page", "act.zoom-out", RelAffords, 0.7, nil)

	addc("web.page.header", "page header", "the top of a web page: its logo, site title and main navigation", KindDesktop, aliases("web page header"))
	e("web.page.header", "web.header", RelIsA, 0.95, nil)
	addc("web.page.nav", "page navigation", "the links at the top of a page that lead to the site's sections", KindDesktop, aliases("navigation bar of a site", "site navigation bar"))
	e("web.page.nav", "web.navigation", RelIsA, 0.95, nil)
	addc("web.page.content", "page content", "the main content of a web page: text, images, lists", KindDesktop, aliases("main content", "page body", "article content"))
	e("web.page.content", "desktop.window-content", RelIsA, 0.85, nil)
	addc("web.page.footer", "page footer", "the bottom of a web page: links, copyright, legal notices", KindDesktop, aliases("web page footer", "page bottom"))
	e("web.page.footer", "web.footer", RelIsA, 0.95, nil)
	addc("web.page.link", "page link", "a link on a web page: a piece of text or image that opens another URL", KindDesktop, aliases("web link", "page hyperlink", "hyperlink on a page"))
	e("web.page.link", "desktop.link", RelIsA, 0.9, nil)
	e("web.page.link", "web.page.element", RelIsA, 0.9, nil)
	e("web.page.link", "web.url", RelRequires, 0.95, map[string]any{"optional": true})
	e("web.page.link", "act.click", RelAffords, 0.95, nil)
	e("web.page.link", "web.page", RelExpect, 0.8, map[string]any{"after": []string{"act.click"}, "minMs": 150, "maxMs": 12000, "spatial": "content-changed"})
	// The elements a page is made of: a link, a button, a text block, a field
	// (an input), an image. Naming them lets a request about "the button" or
	// "the text" on a page be about the page's own element — found where it
	// is on the page and clicked there — not the desktop's.
	addc("web.page.element", "page element", "a part of a web page that is shown and can be acted on: a link, a button, a text block, a field, an image", KindDesktop,
		aliases("page element", "element of the page", "element on the page", "element of a page"))
	e("web.page.element", "information", RelIsA, 0.85, nil)
	e("web.page", "web.page.element", RelHasPart, 0.9, map[string]any{"optional": true, "count": -1})
	e("web.page.element", "act.click", RelAffords, 0.9, nil)
	// A page load is slow: the site's server, the network and a full observation
	// of a maximised page (under load one poll can take 10 s) all add up, so the
	// page is given 25 s to show the load before the click is judged a miss.
	e("web.page.element", "web.page", RelExpect, 0.7, map[string]any{"after": []string{"act.click"}, "minMs": 150, "maxMs": 25000, "spatial": "content-changed"})
	addc("web.page.button", "page button", "a button on a web page: a filled rectangle with a label that does something when clicked", KindDesktop,
		aliases("page button", "button on the page", "button on a page", "web page button", "site button"))
	e("web.page.button", "web.page.element", RelIsA, 0.95, nil)
	e("web.page.button", "desktop.button", RelIsA, 0.9, nil)
	e("web.page.button", "web.page.link", RelIsA, 0.55, nil)
	e("web.page.button", "act.click", RelAffords, 0.98, nil)
	e("web.page.button", "web.page", RelExpect, 0.8, map[string]any{"after": []string{"act.click"}, "minMs": 150, "maxMs": 25000, "spatial": "content-changed"})
	addc("web.page.input", "page field", "a field on a web page: a box where text is typed (an input)", KindDesktop,
		aliases("page field", "input field on the page", "web page field", "field on the page", "field on a page", "page input", "input on the page"))
	e("web.page.input", "web.page.element", RelIsA, 0.95, nil)
	e("web.page.input", "desktop.text-field", RelIsA, 0.9, nil)
	e("web.page.input", "act.click", RelAffords, 0.95, nil)
	e("web.page.input", "act.type", RelAffords, 0.95, nil)
	addc("web.page.text-block", "page text block", "a block or row of text on a web page: a heading, a paragraph, a line", KindDesktop,
		aliases("text block on a page", "text block on the page", "text row of the page", "page text block", "text block of the page", "text on the page"))
	e("web.page.text-block", "web.page.element", RelIsA, 0.9, nil)
	e("web.page.text-block", "web.page.text", RelIsA, 0.9, nil)
	e("web.page.text-block", "act.click", RelAffords, 0.7, nil)
	addc("web.page.image", "page image", "a picture on a web page", KindDesktop, aliases("web image", "image on a page"))
	e("web.page.image", CIcon, RelIsA, 0.85, nil)
	e("web.page.image", "web.page.element", RelIsA, 0.9, nil)
	addc("web.page.text", "page text", "the written content of a web page", KindDesktop, aliases("web page text", "text of a page"))
	e("web.page.text", "desktop.text-area", RelIsA, 0.9, nil)
	addc("web.page.form", "page form", "a form on a web page: fields to fill and a submit button", KindDesktop, aliases("web page form", "form on a page"))
	e("web.page.form", "web.form", RelIsA, 0.95, nil)
	addc("web.page.script", "page script", "the JavaScript a page runs in the browser", KindAbstract, aliases("page script", "javascript of a page"))
	e("web.page.script", "code.source", RelIsA, 0.8, nil)
	addc("web.page.favicon", "favicon", "the small icon a site gives its pages, shown on the tab and in bookmarks", KindAbstract, aliases("site icon", "favicon of a page"))
	e("web.page.favicon", CIcon, RelIsA, 0.85, nil)

	// Page states.
	addc("web.state.loading", "page loading", "the page is being fetched and rendered: spinner, progress bar, incomplete content", KindAbstract, aliases("loading page", "still loading"))
	e("web.state.loading", "state", RelIsA, 0.9, nil)
	addc("web.state.loaded", "page loaded", "the page finished loading: the content is complete", KindAbstract)
	e("web.state.loaded", "state", RelIsA, 0.9, nil)
	addc("web.state.failed", "page failed", "the page could not be shown: an error page, a crash, a timeout", KindAbstract)
	e("web.state.failed", "state", RelIsA, 0.9, nil)
	addc("web.state.crashed", "page crashed", "the page's tab crashed: its process died and the browser shows the crash page", KindAbstract)
	e("web.state.crashed", "web.state.failed", RelIsA, 0.95, nil)

	// What an error page says.
	addc("web.error-page", "web error page", "a page that reports a failure: the site can't be reached, 404, a server error", KindDesktop,
		aliases("web error", "error page of a site"))
	e("web.error-page", "web.page", RelIsA, 0.8, nil)
	e("web.error-page", "web.state.failed", RelHasState, 0.95, nil)
	addc("web.error.not-found", "404 not found", "the page that says a page does not exist on the server (HTTP 404)", KindDesktop,
		aliases("404", "404 not found page", "page not found"))
	e("web.error.not-found", "web.error-page", RelIsA, 0.95, nil)
	e("web.error.not-found", "net.status.404", RelRequires, 0.9, nil)
	addc("web.error.connection-failed", "connection failed page", "the page that says the server could not be reached (no route, DNS failure, refused)", KindDesktop,
		aliases("this site can't be reached", "unable to connect", "server not found", "connection failed page"))
	e("web.error.connection-failed", "web.error-page", RelIsA, 0.95, nil)
	e("web.error.connection-failed", "net.dns", RelRequires, 0.6, map[string]any{"optional": true})
	e("web.error.connection-failed", "net.connection", RelRequires, 0.7, map[string]any{"optional": true})
	addc("web.error.server-error", "server error page", "the page that says the server failed (HTTP 500…) ", KindDesktop,
		aliases("500 server error", "500 internal server error", "server error page"))
	e("web.error.server-error", "web.error-page", RelIsA, 0.95, nil)
	e("web.error.server-error", "net.status.500", RelRequires, 0.9, nil)
	addc("web.error.offline", "offline page", "the page shown when the computer itself has no network connection", KindDesktop,
		aliases("no internet page", "you are offline", "offline error page"))
	e("web.error.offline", "web.error-page", RelIsA, 0.95, nil)
	e("web.error.offline", "net.offline", RelRequires, 0.9, nil)

	// ==========================================================================
	// Client, server and what happens between them
	// ==========================================================================

	addc("net.message", "network message", "something one computer sends another: a request or a response", KindAbstract, aliases("network message", "http message"))
	addc("net.http-message", "HTTP message", "an HTTP request or response: a start line, headers and an optional body", KindAbstract, aliases("http message"))
	e("net.http-message", "net.message", RelIsA, 0.95, nil)
	e("net.http-message", "net.http", RelRequires, 0.9, nil)

	addc("net.http-method", "HTTP method", "what a request asks the server to do: GET, POST, PUT, DELETE…", KindAbstract,
		aliases("http method", "request method", "http verb"))
	e("net.http-method", "information", RelIsA, 0.9, nil)
	for _, m := range []struct{ id, name, alias, desc string }{
		{"net.method.get", "GET", "get request,http get", "asks for a resource without changing it"},
		{"net.method.post", "POST", "post request,http post", "sends data, such as a form, to the server"},
		{"net.method.put", "PUT", "put request,http put", "replaces a resource"},
		{"net.method.delete", "DELETE", "delete request,http delete", "removes a resource"},
		{"net.method.head", "HEAD", "head request,http head", "asks for the headers only"},
		{"net.method.patch", "PATCH", "patch request,http patch", "changes part of a resource"},
	} {
		addc(m.id, m.name, "an HTTP method: "+m.desc, KindAbstract, passive(), aliases(m.alias))
		e(m.id, "net.http-method", RelIsA, 0.95, nil)
	}
	addc("net.header", "HTTP header", "a name/value line of a request or response (Host, Accept, Set-Cookie, Location…)", KindAbstract,
		aliases("http header", "request header", "response header", "headers"))
	e("net.header", "information", RelIsA, 0.9, nil)
	addc("net.body", "message body", "the payload of a request or response: the HTML of a page is a response body", KindAbstract,
		aliases("http body", "request body", "response body", "payload of a message"))
	e("net.body", "information", RelIsA, 0.9, nil)

	addc("net.request", "request", "what a client sends a server: a method, a URL, headers and maybe a body", KindSoftware,
		aliases("http request", "request message", "network request"))
	e("net.request", "net.http-message", RelIsA, 0.95, nil)
	e("net.request", "net.http-method", RelHasPart, 0.9, map[string]any{"optional": true})
	e("net.request", "net.url", RelHasPart, 0.95, map[string]any{"optional": true})
	e("net.request", "net.header", RelHasPart, 0.9, map[string]any{"optional": true, "count": -1})
	e("net.request", "net.body", RelHasPart, 0.5, map[string]any{"optional": true})
	e("net.request", "net.user-agent", RelHasPart, 0.8, map[string]any{"optional": true})
	e("net.request", "net.cookie", RelHasPart, 0.6, map[string]any{"optional": true})
	e("net.request", "net.client", RelLocated, 0.9, map[string]any{"of": "net.client"})
	e("net.request", "net.response", RelExpect, 0.95, map[string]any{"after": []string{"act.open", "act.click", "act.type"}, "minMs": 50, "maxMs": 15000, "spatial": "content-changed"})

	addc("net.response", "response", "what a server answers: a status code, headers and a body", KindSoftware,
		aliases("http response", "response message", "server response"))
	e("net.response", "net.http-message", RelIsA, 0.95, nil)
	e("net.response", "net.status-code", RelHasPart, 0.95, map[string]any{"optional": true})
	e("net.response", "net.header", RelHasPart, 0.9, map[string]any{"optional": true, "count": -1})
	e("net.response", "net.body", RelHasPart, 0.8, map[string]any{"optional": true})
	e("net.response", "web-page", RelShows, 0.85, nil)
	e("net.response", "net.server", RelLocated, 0.9, map[string]any{"of": "net.server"})
	e("net.response", "net.cookie", RelCauses, 0.5, map[string]any{"optional": true, "note": "Set-Cookie"})

	addc("net.status-code", "status code", "the three-digit number a server starts its response with: 200, 301, 404, 500", KindAbstract,
		aliases("http status code", "http status", "response status"))
	e("net.status-code", "number", RelIsA, 0.85, nil)
	for _, s := range []struct{ id, name, alias, desc string }{
		{"net.status.200", "200 OK", "200 ok,200 status,http 200", "the request succeeded and the response has the content"},
		{"net.status.201", "201 Created", "201 created,http 201", "a new resource was created"},
		{"net.status.301", "301 Moved Permanently", "301 moved,301 redirect,http 301", "the URL changed for good; the browser follows the new location"},
		{"net.status.302", "302 Found", "302 found,302 redirect,http 302", "a temporary redirect to another URL"},
		{"net.status.304", "304 Not Modified", "304 not modified,http 304", "the cached copy is still current"},
		{"net.status.400", "400 Bad Request", "400 bad request,http 400", "the server could not understand the request"},
		{"net.status.401", "401 Unauthorized", "401 unauthorized,http 401", "authentication is needed"},
		{"net.status.403", "403 Forbidden", "403 forbidden,http 403", "the server refuses to give the resource"},
		{"net.status.404", "404 Not Found", "404 not found,http 404", "there is no such resource on the server"},
		{"net.status.500", "500 Internal Server Error", "500 internal server error,500 server error,http 500", "the server failed while handling the request"},
		{"net.status.503", "503 Service Unavailable", "503 service unavailable,http 503", "the server is overloaded or down for maintenance"},
	} {
		addc(s.id, s.name, "an HTTP status code: "+s.desc, KindAbstract, passive(), aliases(s.alias))
		e(s.id, "net.status-code", RelIsA, 0.95, nil)
		e(s.id, "net.response", RelLocated, 0.3, map[string]any{"of": "net.response"})
	}
	e("net.status.200", "web.page", RelCauses, 0.7, nil)
	e("net.status.301", "net.redirect", RelCauses, 0.9, nil)
	e("net.status.302", "net.redirect", RelCauses, 0.9, nil)
	e("net.status.404", "web.error.not-found", RelCauses, 0.9, nil)
	e("net.status.500", "web.error.server-error", RelCauses, 0.9, nil)

	addc("net.redirect", "redirect", "a server answering with the address of another place: the browser follows it", KindAbstract,
		aliases("http redirect", "301 redirect", "redirect to another url"))
	e("net.redirect", "net.response", RelLocated, 0.8, map[string]any{"of": "net.response"})
	e("net.redirect", "web.url", RelRequires, 0.9, map[string]any{"optional": true, "note": "the Location header names the new URL"})
	e("net.redirect", "net.request", RelCauses, 0.85, nil)

	addc("net.client", "client", "the program that asks a server (a browser is a client)", KindSoftware,
		aliases("client program", "web client", "browser client"))
	e("net.client", "program", RelIsA, 0.9, nil)
	e("net.client", "net.request", RelCauses, 0.95, nil)
	e("net.client", "net.response", RelExpect, 0.9, map[string]any{"after": []string{"act.open", "act.click"}, "minMs": 50, "maxMs": 15000})
	e("desktop.web-browser", "net.client", RelIsA, 0.95, nil)
	e("net.client", "net.user-agent", RelHasPart, 0.9, map[string]any{"optional": true})

	addc("net.server", "server", "the program that answers requests: it reads a request and sends a response", KindSoftware,
		aliases("web server", "http server", "server program"))
	e("net.server", "program", RelIsA, 0.9, nil)
	e("net.server", "net.request", RelRequires, 0.9, map[string]any{"optional": true})
	e("net.server", "net.response", RelCauses, 0.95, nil)
	e("net.server", "net.port", RelHasPart, 0.8, map[string]any{"optional": true})

	addc("net.cookie", "cookie", "a small piece of data a site stores in the browser and sends back with each request", KindAbstract,
		aliases("browser cookie", "http cookie", "session cookie"))
	e("net.cookie", "information", RelIsA, 0.9, nil)
	e("net.cookie", "web.cookie", RelIsA, 0.95, nil)
	e("net.cookie", "net.request", RelLocated, 0.4, map[string]any{"of": "net.request"})
	addc("net.session-cookie", "session cookie", "a cookie that lasts only while the browser is open", KindAbstract)
	e("net.session-cookie", "net.cookie", RelIsA, 0.95, nil)
	addc("net.session", "web session", "what keeps a person logged in across pages: a cookie or token sent with each request", KindAbstract,
		aliases("web session", "session token", "logged in session", "session id"))
	e("net.session", "net.cookie", RelRequires, 0.6, map[string]any{"optional": true})
	e("net.session", "net.header", RelLocated, 0.7, map[string]any{"of": "net.header"})
	e("web.login", "net.session", RelCauses, 0.9, nil)
	e("web.logout", "not-exist", RelExpect, 0.9, metaGone("act.click", 200, 4000))

	addc("net.cache", "web cache", "the copy of pages and files kept locally so they need not be fetched again", KindAbstract,
		aliases("browser cache", "http cache", "cached page"))
	e("net.cache", "information", RelIsA, 0.9, nil)
	e("net.cache", "net.response", RelRequires, 0.5, map[string]any{"optional": true})
	e("net.cache", "act.refresh", RelUses, 0.8, nil)

	addc("net.user-agent", "user agent", "the header a client sends to say what browser and system it is", KindAbstract,
		aliases("user agent", "user-agent string", "browser identification"))
	e("net.user-agent", "net.header", RelIsA, 0.9, nil)

	addc("net.origin", "origin", "the scheme, host and port a request came from; the same origin may share data", KindAbstract,
		aliases("request origin", "site origin"))
	e("net.origin", "web.url", RelRequires, 0.9, map[string]any{"optional": true})

	addc("net.tls", "TLS", "the encryption layer under https: a certificate proves the server, a key encrypts the traffic", KindAbstract,
		aliases("transport layer security", "tls encryption", "ssl tls"))
	e("net.tls", "net.certificate", RelRequires, 0.9, map[string]any{"optional": true})
	e("net.https", "net.tls", RelRequires, 0.95, nil)
	e("net.tls", "net.proto.tls", RelIsA, 0.9, nil)
	addc("net.tls-handshake", "TLS handshake", "the exchange that starts an encrypted connection: certificate, key agreement, session keys", KindAbstract,
		aliases("tls handshake", "ssl handshake", "secure connection handshake"))
	e("net.tls-handshake", "net.tls", RelIsA, 0.95, nil)
	e("net.tls-handshake", "net.connection", RelRequires, 0.9, map[string]any{"optional": true})

	addc("net.dns-query", "DNS lookup", "turning a domain name into an IP address before connecting", KindAbstract,
		aliases("dns lookup", "name resolution", "resolve domain", "dns query"))
	e("net.dns-query", "net.dns", RelIsA, 0.95, nil)
	e("net.dns-query", "web.domain", RelRequires, 0.9, map[string]any{"optional": true})
	e("net.dns-query", "net.ip", RelCauses, 0.9, nil)

	addc("net.connection", "connection", "an open conversation between a client and a server (a socket over TCP)", KindAbstract)
	addc("net.tcp-connection", "TCP connection", "the reliable stream the HTTP exchange runs over", KindAbstract)
	e("net.tcp-connection", "net.connection", RelIsA, 0.95, nil)
	e("net.tcp-connection", "net.proto.tcp", RelIsA, 0.9, nil)
	e("net.http", "net.tcp-connection", RelRequires, 0.9, map[string]any{"optional": true})
	e("net.https", "net.tcp-connection", RelRequires, 0.9, map[string]any{"optional": true})
	e("net.connection", "net.port", RelHasPart, 0.9, map[string]any{"optional": true})

	addc("net.port.80", "port 80", "the standard port of plain HTTP", KindAbstract, aliases("port 80", "http port"))
	e("net.port.80", "net.port", RelIsA, 0.9, nil)
	addc("net.port.443", "port 443", "the standard port of HTTPS", KindAbstract, aliases("port 443", "https port"))
	e("net.port.443", "net.port", RelIsA, 0.9, nil)
	e("net.http", "net.port.80", RelRequires, 0.7, map[string]any{"optional": true})
	e("net.https", "net.port.443", RelRequires, 0.8, map[string]any{"optional": true})

	// The whole exchange as one concept: what "loading a page" is.
	addc("net.exchange", "client-server exchange", "one page load: the client resolves a name, connects, requests, and the server responds", KindAbstract,
		aliases("client server exchange", "request response cycle", "page load exchange"))
	e("net.exchange", "net.client", RelRequires, 0.9, map[string]any{"optional": true})
	e("net.exchange", "net.server", RelRequires, 0.9, map[string]any{"optional": true})
	e("net.exchange", "net.dns-query", RelHasPart, 0.8, map[string]any{"optional": true})
	e("net.exchange", "net.connection", RelHasPart, 0.9, map[string]any{"optional": true})
	e("net.exchange", "net.request", RelHasPart, 0.95, map[string]any{"optional": true})
	e("net.exchange", "net.response", RelHasPart, 0.95, map[string]any{"optional": true})
	e("net.exchange", "web.page", RelCauses, 0.85, nil)

	// ==========================================================================
	// Frequently used desktop concepts: hierarchy, parts and probabilities
	// ==========================================================================

	// The controls a desktop is used through every day: a control is a kind of
	// button, a text input a kind of text field, and each names the action it
	// affords and what that action brings about.
	controls := []struct {
		id, parent, afford string
	}{
		{"ui.checkbox", "desktop.checkbox", "act.click"},
		{"ui.radio-button", "desktop.radio-button", "act.click"},
		{"ui.toggle-switch", "ui.toggle-button", "act.click"},
		{"ui.combo-box", "desktop.combo-box", "act.click"},
		{"ui.list-box", "desktop.list", "act.click"},
		{"ui.spin-box", "desktop.text-field", "act.type"},
		{"ui.slider", "desktop.slider", "act.drag"},
		{"ui.progress-bar", "desktop.progress-bar", ""},
		{"ui.filter-bar", "desktop.text-field", "act.type"},
		{"ui.menu-bar", "ui.menu-bar", "act.click"},
		{"ui.submenu", "desktop.menu", "act.click"},
		{"ui.tab-bar", "desktop.toolbar", "act.click"},
		{"ui.tab", "desktop.tab", "act.click"},
		{"ui.address-bar", "desktop.address-bar", "act.type"},
		{"ui.search-box", "desktop.text-field", "act.type"},
		{"ui.text-area", "desktop.text-area", "act.type"},
		{"ui.navigation-bar", "desktop.toolbar", "act.click"},
		{"ui.menu-button", "desktop.button", "act.click"},
		{"ui.more-button", "desktop.button", "act.click"},
		{"ui.overflow-menu", "desktop.menu", "act.click"},
		{"ui.back-button", "desktop.button", "act.click"},
		{"ui.forward-button", "desktop.button", "act.click"},
		{"ui.reload-button", "desktop.button", "act.click"},
		{"ui.home-button", "desktop.button", "act.click"},
		{"ui.scroll-bar", "desktop.scrollbar", "act.drag"},
		{"ui.list-view", "desktop.list", "act.click"},
		{"ui.grid-view", "icon-view", "act.click"},
		{"ui.tree-view", "desktop.list", "act.click"},
		{"ui.split-view", "desktop.window-content", "act.drag"},
		{"ui.sidebar", "desktop.sidebar", "act.click"},
		{"ui.status-bar", "desktop.status-bar", ""},
		{"ui.toolbar", "desktop.toolbar", "act.click"},
		{"ui.breadcrumb", "ui.breadcrumb", "act.click"},
		{"ui.tooltip", "desktop.tooltip", ""},
		{"ui.notification", "desktop.notification", ""},
		{"ui.toast", "desktop.notification", ""},
		{"ui.popover", "desktop.popup", ""},
		{"ui.accordion", "desktop.window-content", "act.click"},
		{"ui.stepper", "desktop.button-group", "act.click"},
		{"ui.badge", "desktop.label", ""},
		{"ui.infobar", "desktop.toolbar", ""},
		{"ui.alert", "desktop.dialog", ""},
		{"ui.message-box", "desktop.dialog", ""},
		{"ui.confirmation-dialog", "desktop.dialog", ""},
		{"ui.file-dialog", "ui.file-chooser", ""},
		{"ui.print-dialog", "desktop.dialog", ""},
		{"ui.about-dialog", "desktop.dialog", ""},
		{"ui.placeholder", "desktop.label", ""},
		{"ui.caret", "desktop.caret", ""},
		{"ui.command-palette", "desktop.text-field", "act.type"},
		{"ui.details-pane", "desktop.sidebar", ""},
		{"ui.preview-pane", "desktop.sidebar", ""},
		{"ui.thumbnail", "desktop.icon", ""},
		{"ui.empty-state", "desktop.window-content", ""},
	}
	// sharedAlias reports whether two concepts are named by the same phrase:
	// the bulk vocabulary names the same control twice under two ids ("ui.tab"
	// and "desktop.tab"); linking those as kind and subkind would make the
	// duplicate the more specific answer for a request that names either.
	sharedAlias := func(a, b *Concept) bool {
		for _, x := range a.Aliases {
			for _, y := range b.Aliases {
				if strings.EqualFold(x, y) {
					return true
				}
			}
		}
		return false
	}
	for _, ctl := range controls {
		c, ok := g.Get(ctl.id)
		if !ok {
			continue
		}
		if ctl.parent != "" && ctl.parent != ctl.id {
			if p, ok := g.Get(ctl.parent); !ok || !sharedAlias(c, p) {
				e(ctl.id, ctl.parent, RelIsA, 0.85, nil)
			}
		}
		if ctl.afford != "" {
			e(ctl.id, ctl.afford, RelAffords, 0.75, nil)
		}
	}

	// The parts every desktop menu, window and tab strip is made of.
	e("ui.tab-bar", "ui.tab", RelHasPart, 0.9, map[string]any{"count": -1, "optional": true})
	e("ui.tab-bar", "rel.top", RelLocated, 0.8, map[string]any{"of": "ui.tab-bar"})
	e("ui.menu-bar", "desktop.menu", RelHasPart, 0.5, map[string]any{"optional": true, "count": -1})
	e("ui.scroll-thumb", "desktop.scrollbar", RelLocated, 0.9, map[string]any{"of": "desktop.scrollbar"})
	e("desktop.scrollbar", "rel.right", RelLocated, 0.7, map[string]any{"of": CWindow})
	e("desktop.scrollbar", "act.scroll", RelAffords, 0.85, nil)
	e("desktop.scrollbar", "change", RelExpect, 0.8, map[string]any{"after": []string{"act.scroll", "act.drag"}, "minMs": 50, "maxMs": 1500, "spatial": "content-changed"})
	e("desktop.scrollbar", "state.scrolled", RelHasState, 0.6, nil)

	// What clicking a menu entry does and what the menu expects.
	e("desktop.menu", "act.close", RelAffords, 0.85, nil)
	e("desktop.menu-entry", "act.click", RelAffords, 0.95, nil)
	e("desktop.menu-entry", "act.open", RelAffords, 0.9, nil)
	e("desktop.menu-entry", "desktop.menu", RelLocated, 0.8, map[string]any{"of": "desktop.menu"})
	// A submenu is opened from its entry (a submenu with no verb said is
	// opened, never closed) and lives inside the menu that owns it.
	e("ui.submenu", "act.open", RelAffords, 0.95, nil)

	// A dialog is a window with a message and buttons: the buttons are the
	// dialog's parts and the dialog is a window, so what a window affords
	// (moving, closing) it affords too.
	for _, d := range []string{"desktop.dialog", "ui.message-box", "ui.modal", "ui.file-chooser", "ui.wizard", "ui.confirmation-dialog"} {
		if _, ok := g.Get(d); !ok {
			continue
		}
		e(d, CWindow, RelIsA, 0.8, nil)
		e(d, "desktop.window-content", RelHasPart, 0.8, map[string]any{"optional": true})
	}
	e("ui.message-box", "desktop.entry.ok", RelHasPart, 0.85, map[string]any{"optional": true})
	e("ui.message-box", "desktop.entry.cancel", RelHasPart, 0.7, map[string]any{"optional": true})
	e("ui.confirmation-dialog", "desktop.entry.ok", RelHasPart, 0.85, map[string]any{"optional": true})
	e("ui.confirmation-dialog", "desktop.entry.cancel", RelHasPart, 0.85, map[string]any{"optional": true})

	// Dialogs that report an error, and the tooltip that appears on hover.
	addc("desktop.error-dialog", "error dialog", "a dialog that reports a failure, with a message and an OK/Close button", KindDesktop,
		aliases("error dialog", "error message dialog", "failure dialog"))
	e("desktop.error-dialog", "ui.message-box", RelIsA, 0.95, nil)
	e("desktop.error-dialog", "desktop.entry.ok", RelHasPart, 0.8, map[string]any{"optional": true})
	e("desktop.error-dialog", "desktop.entry.cancel", RelHasPart, 0.6, map[string]any{"optional": true})
	e("desktop.error-dialog", "code.error", RelShows, 0.8, nil)
	e("desktop.error-dialog", "act.close", RelAffords, 0.8, nil)

	// The window controls: a window header has them on the right, and each
	// button acts on the window through the window manager.
	e(CWindow, "desktop.window-header", RelHasPart, 0.85, map[string]any{"optional": true, "hard": true, "note": "most windows have a header; a frameless one does not"})
	e("desktop.window-button.minimize", CWindow, RelCauses, 0.9, nil)
	e("desktop.window-button.maximize", CWindow, RelCauses, 0.9, nil)

	// Settings pages: the desktop's own settings window shows a sidebar of
	// sections and a page of setting rows; a search field filters them.
	addc("desktop.setting-row", "setting row", "one row of a settings page: a label and a control (a switch, a dropdown, a field)", KindDesktop)
	e("desktop.setting-row", CLabel, RelHasPart, 0.8, map[string]any{"optional": true})
	e("desktop.setting-row", "act.click", RelAffords, 0.8, nil)
	e("desktop.settings", "desktop.sidebar", RelHasPart, 0.7, map[string]any{"optional": true})
	e("desktop.settings", "desktop.setting-row", RelHasPart, 0.8, map[string]any{"optional": true, "count": -1})
	e("desktop.settings", "desktop.text-field", RelHasPart, 0.6, map[string]any{"optional": true})

	// A notification: appears at a screen edge, puts itself away.
	e("desktop.notification", "state.visible", RelHasState, 0.7, nil)
	e("desktop.notification", "rel.top-right", RelLocated, 0.4, map[string]any{"of": "display"})
	e("desktop.notification", "act.close", RelAffords, 0.6, nil)

	// The clipboard: the common bridge between two programs (copy in one,
	// paste in another).
	addc("desktop.clipboard", "clipboard", "the shared place copied text and files wait in until pasted", KindDesktop,
		aliases("clipboard", "system clipboard", "copy buffer"))
	e("desktop.clipboard", "information", RelIsA, 0.9, nil)
	e("desktop.clipboard", "act.copy", RelCauses, 0.95, nil)
	e("act.copy", "desktop.clipboard", RelExpect, 0.9, map[string]any{"after": []string{"act.copy"}, "minMs": 0, "maxMs": 1000})
	e("act.paste", "desktop.clipboard", RelRequires, 0.9, map[string]any{"optional": true})
	e("desktop.text-field", "act.paste", RelAffords, 0.85, nil)
	e("desktop.text-field", "act.copy", RelAffords, 0.8, nil)

	// A drag and drop: what is dragged lands where released.
	addc("desktop.drag-drop", "drag and drop", "pressing on something, moving the pointer and releasing it somewhere else", KindAbstract,
		aliases("drag and drop", "drag drop", "drag and release"))
	e("desktop.drag-drop", "act.drag", RelIsA, 0.95, nil)
	e("desktop.drag-drop", "state.selected", RelRequires, 0.4, map[string]any{"optional": true})
	e("desktop.drag-drop", "change", RelCauses, 0.95, nil)

	// Menus: a submenu opens from an entry; a menu closes on Escape or a click
	// outside; the menu itself is a transient surface over the window.
	e("desktop.menu", "desktop.window", RelCovers, 0.6, nil)
	e("desktop.menu", "state.visible", RelHasState, 0.8, nil)
	e("desktop.menu-entry", "desktop.menu", RelIsA, 0.6, nil)

	// What the user does most: open and close windows and programs.
	e("desktop.window", "act.maximize", RelAffords, 0.85, nil)
	e("desktop.window", "act.minimize", RelAffords, 0.85, nil)
	e("desktop.window", "act.close", RelAffords, 0.9, nil)
	e("desktop.window", "act.move", RelAffords, 0.8, nil)
	e("desktop.window", "act.resize", RelAffords, 0.85, nil)
	e("desktop.window", "act.drag", RelAffords, 0.8, nil)

	e("desktop.window", "state.focused", RelHasState, 0.6, nil)

	// ---- Reading the browser's chrome and a page's links ----------------------
	// The browser's own chrome is read from the pixels of a browser window:
	// the tab strip (its tabs and the new-tab button at its right end), the
	// address bar — whose text is the site shown — and the page under them.
	for _, id := range []string{"browser.tab-bar", "browser.tab", "browser.tab-new-button", "browser.url-bar", "web.site", "web.page", "browser.viewport"} {
		if c, ok := g.Get(id); ok && !containsString(c.Probers, "pixel.browser") {
			c.Probers = append(c.Probers, "pixel.browser")
		}
	}
	// The links, buttons and text rows of a page are read from its text lines.
	for _, id := range []string{"web.page.link", "web.page.button", "web.page.text-block"} {
		if c, ok := g.Get(id); ok && !containsString(c.Probers, "pixel.page-text") {
			c.Probers = append(c.Probers, "pixel.page-text")
		}
	}

	// Opening a site in the browser that is open is done the way a person
	// does it: the address bar focused (Ctrl+L), the address typed and Enter
	// pressed. The page loads in the tab shown, so the browser's history
	// keeps it (going back returns to the page before); a request that asks
	// for a new tab opens one first (Ctrl+T). The way acts on the address
	// bar (the site is shown there now), which is where the address is
	// written.
	e("act.open", "act.type", RelMeans, 0.9, map[string]any{
		"scope": "web.site", "target": "browser.url-bar", "text": "{url}", "enter": true,
		"keys": []string{"ctrl+l"},
		"note": "the address bar focused, the address typed and Enter pressed — as a person does",
	})
	// The browser's own tabs and history: a new tab (Ctrl+T) adds a tab to
	// the strip and shows the new tab page, and going back / forward (Alt+←
	// / Alt+→) shows another page in the tab. What the screen shows then is
	// the change inside the browser window.
	e("desktop.web-browser", "browser.tab", RelExpect, 0.8, map[string]any{
		"after": []string{"act.new-tab", "act.back", "act.forward"},
		"minMs": 150, "maxMs": 6000, "spatial": "browser-changed",
		"note": "a new tab appears in the tab strip (the new tab page); back and forward show the previous/next page in the tab",
	})
	// Downloading from a page: clicking the link that downloads the file.
	e("act.download", "act.click", RelMeans, 0.9, map[string]any{"scope": "web.page.link", "note": "click the link that downloads the file"})
	e("web.page.link", "file", RelCauses, 0.8, map[string]any{"note": "a link that downloads makes a file exist here"})

	// ---- Software releases: stable, long-term support, mainline ---------------
	// Which release of a program is out is a general idea: a channel (stable,
	// long-term support, mainline, release candidate) and a version number.
	// The words are also what the letter reader corrects a page's release list
	// with ("stable:" on a release page).
	addc("release.channel", "release channel", "a track of releases: stable, long-term support (LTS), mainline, release candidate", KindAbstract,
		aliases("release channel", "release track", "release branch", "release line"))
	addc("release.stable", "stable release", "a release meant for general use: the stable channel", KindAbstract,
		aliases("stable", "stable release", "stable channel", "stable version", "production release"))
	addc("release.lts", "long-term support release", "a release maintained for years: the LTS / longterm channel", KindAbstract,
		aliases("lts", "long-term support", "long term support", "longterm", "long-term", "long term"))
	addc("release.mainline", "mainline release", "the newest development release line", KindAbstract,
		aliases("mainline", "main line", "development release"))
	addc("release.rc", "release candidate", "a release candidate: nearly final, for testing", KindAbstract,
		aliases("release candidate", "rc", "pre-release", "prerelease"))
	addc("release.beta", "beta release", "a test release before the final one", KindAbstract, aliases("beta", "beta release"))
	addc("release.nightly", "nightly build", "a build made from the latest code every night", KindAbstract,
		aliases("nightly", "nightly build", "daily build"))
	for _, id := range []string{"release.stable", "release.lts", "release.mainline", "release.rc", "release.beta", "release.nightly"} {
		e(id, "release.channel", RelIsA, 0.9, nil)
	}
	e("release.channel", "information", RelIsA, 0.85, nil)
	e("release.channel", "number", RelHasPart, 0.4, map[string]any{"optional": true, "note": "the version number of the release"})
}

// metaGone is a small helper for "after this action the concept is gone".
func metaGone(after string, minMs, maxMs float64) map[string]any {
	return map[string]any{"after": []string{after}, "minMs": minMs, "maxMs": maxMs, "gone": true}
}
