//! Port of `backend/internal/execution-engine/concept-space/v1/seed_browser.go`.

use crate::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::sync::Arc;

/// seedBrowserAndWeb adds the browser and the web to the concept space: what a
/// browser window is made of and recognised by (its tabs, the address bar, the
/// navigation toolbar, its menus and its settings pages), what a URL and a
/// domain are, what a web page contains, and what actually happens between a
/// client and a server when a page is loaded (DNS, TCP, TLS, request, response,
/// status, redirect, cookie). It also tightens the hierarchy and the relations
/// of the controls a Linux desktop is used through every day (menus, tabs,
/// scrollbars, text fields, buttons, dialogs), which the bulk vocabulary seeded
/// earlier only named.
///
/// Nothing here is application-specific: the concepts are the common shapes and
/// meanings every browser and every desktop shows; nothing is claimed to be
/// recognized without a prober that can see it.
pub fn seed_browser_and_web(g: &Graph) {
    // addc creates a concept unless it already exists (a bulk seed may have
    // named it) and returns it.
    let addc = |id: &str, name: &str, desc: &str, kind: &str, opts: &[ConceptOpt]| -> Arc<Concept> {
        if let Some(c) = g.get(id) {
            return c;
        }
        add_concept(g, id, name, desc, kind, opts)
    };
    // e queues an edge; the edges are added once every concept is declared (a
    // concept may be named by an edge before the line that adds it) and only
    // when both ends exist: a concept the space does not have must not leave
    // a dangling edge behind.
    let pending: RefCell<Vec<(String, String, String, f64, Option<Value>)>> = RefCell::new(Vec::new());
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        pending
            .borrow_mut()
            .push((from.into(), to.into(), relation.into(), p, meta));
    };
    // part declares a visual part: the whole has it, it lies at a place in
    // the whole, and it is optional (a window may not show every panel).
    let part = |whole: &str, child: &str, loc: &str, p: f64, meta: Option<Value>| {
        let meta = meta.unwrap_or_else(|| json!({"optional": true}));
        e(whole, child, REL_HAS_PART, p, Some(meta));
        if !loc.is_empty() {
            e(child, loc, REL_LOCATED, p, Some(json!({"of": whole})));
        }
    };
    // expectAfter says what an action on from brings about: the concept to,
    // optionally constrained spatially and in time.
    let expect_after = |from: &str, to: &str, p: f64, after: &[&str], min_ms: f64, max_ms: f64, spatial: &str| {
        let mut meta = json!({"after": after, "minMs": json_num(min_ms), "maxMs": json_num(max_ms)});
        if !spatial.is_empty() {
            meta["spatial"] = json!(spatial);
        }
        e(from, to, REL_EXPECT, p, Some(meta));
    };

    // ==========================================================================
    // The browser as a visual concept: a window with its own chrome
    // ==========================================================================

    // The browser window is a window: everything true of a window holds for it.
    addc("browser.window", "browser window", "the window of a web browser: tabs and a toolbar above the page", KIND_DESKTOP, &[]);
    e("browser.window", C_WINDOW, REL_IS_A, 0.95, None);
    e("desktop.web-browser", C_WINDOW, REL_HAS_PART, 0.95, Some(json!({"optional": true, "note": "a browser is a running window"})));

    // The chrome is the browser's own frame around the page — the tabs, the
    // toolbar, the address bar, the menu button — as opposed to the page itself.
    addc("browser.chrome", "browser chrome", "the browser's own interface around the page: tabs, toolbar, address bar, menus", KIND_DESKTOP, &[]);
    part("browser.window", "browser.chrome", "rel.top", 0.9, None);
    part("browser.chrome", "browser.tab-bar", "rel.top", 0.95, None);
    part("browser.chrome", "browser.nav-toolbar", "rel.top", 0.95, None);
    part("browser.chrome", "browser.bookmarks-bar", "", 0.5, None);
    part("browser.chrome", "browser.find-bar", "", 0.25, None);
    part("browser.chrome", "browser.downloads-panel", "", 0.3, None);

    // The viewport is where the page is drawn. A browser shows a web page in
    // it; the page is not one of the browser's controls.
    addc("browser.viewport", "browser viewport", "the area of a browser window that shows the page", KIND_DESKTOP, &[attr("area", true)]);
    e("browser.viewport", "desktop.window-content", REL_IS_A, 0.95, None);
    part("browser.window", "browser.viewport", "rel.inside", 0.95, Some(json!({"optional": true, "hard": true, "note": "the page area"})));
    e("browser.viewport", "web-page", REL_SHOWS, 0.95, None);
    e("browser.viewport", "web.page", REL_SHOWS, 0.9, None);
    e("browser.viewport", "act.scroll", REL_AFFORDS, 0.95, None);
    e("browser.viewport", "browser.scroll", REL_AFFORDS, 0.9, None);
    e("browser.viewport", "act.click", REL_AFFORDS, 0.85, None);
    e("browser.viewport", "act.right-click", REL_AFFORDS, 0.8, None);
    e("browser.viewport", "browser.page-menu", REL_EXPECT, 0.8, Some(json!({"after": ["act.right-click"], "minMs": 80, "maxMs": 1500, "spatial": "rel.near"})));

    // ---- The tab strip and a tab ---------------------------------------------
    addc("browser.tab-bar", "browser tab bar", "the row of tabs at the top of a browser window, one per open page", KIND_DESKTOP, &[]);
    e("browser.tab-bar", "desktop.toolbar", REL_IS_A, 0.85, None);
    e("browser.tab-bar", "geo.rectangle", REL_REQUIRES, 0.85, Some(json!({"optional": true})));
    e("browser.tab-bar", "browser.tab", REL_HAS_PART, 0.95, Some(json!({"count": -1, "note": "one tab per page"})));
    e("browser.tab-bar", "browser.tab-new-button", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("browser.tab-bar", "browser.tab-list-button", REL_HAS_PART, 0.5, Some(json!({"optional": true})));
    e("browser.tab-bar", "act.click", REL_AFFORDS, 0.9, None);
    e("browser.tab-bar", "act.scroll", REL_AFFORDS, 0.6, None);

    addc("browser.tab", "browser tab", "one open page in a browser, shown as a labelled tab in the tab bar", KIND_DESKTOP, &[aliases(["browser tab", "web browser tab", "tab of the browser", "browser's tab", "open page tab", "tab"]), taskable()]);
    e("browser.tab", "desktop.tab", REL_IS_A, 0.95, None);
    e("browser.tab", "geo.rectangle", REL_REQUIRES, 0.85, Some(json!({"optional": true})));
    e("browser.tab", "browser.tab-title", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("browser.tab", "browser.tab-icon", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("browser.tab", "browser.tab-close", REL_HAS_PART, 0.85, Some(json!({"optional": true})));
    e("browser.tab", "web-page", REL_SHOWS, 0.9, None);
    e("browser.tab", "act.click", REL_AFFORDS, 0.95, None);
    e("browser.tab", "act.close", REL_AFFORDS, 0.8, None);
    e("browser.tab", "act.right-click", REL_AFFORDS, 0.85, None);
    e("browser.tab", "act.close-tab", REL_AFFORDS, 0.9, None);
    e("browser.tab", "browser.tab-menu", REL_EXPECT, 0.85, Some(json!({"after": ["act.right-click"], "minMs": 80, "maxMs": 1500, "spatial": "rel.near"})));
    e("browser.tab", "browser.tab-active", REL_HAS_STATE, 0.5, None);
    e("browser.tab", "browser.tab-pinned", REL_HAS_STATE, 0.15, None);
    e("browser.tab", "browser.tab-loading", REL_HAS_STATE, 0.3, None);
    e("browser.tab", "browser.tab-unresponsive", REL_HAS_STATE, 0.11, None);
    e("browser.tab", "browser.tab-crashed", REL_HAS_STATE, 0.07, None);
    e("browser.tab", "browser.tab-muted", REL_HAS_STATE, 0.1, None);

    addc("browser.tab-title", "tab title", "the label of a tab: the title of the page it shows", KIND_DESKTOP, &[]);
    e("browser.tab-title", C_LABEL, REL_IS_A, 0.95, None);
    addc("browser.tab-icon", "tab icon", "the small icon of a tab (its favicon)", KIND_DESKTOP, &[]);
    e("browser.tab-icon", C_ICON, REL_IS_A, 0.85, None);
    e("browser.tab-icon", "web.page.favicon", REL_SHOWS, 0.8, None);
    addc("browser.tab-close", "tab close button", "the small x on a tab that closes it", KIND_DESKTOP, &[]);
    e("browser.tab-close", "desktop.button", REL_IS_A, 0.9, None);
    e("browser.tab-close", "act.click", REL_AFFORDS, 1.0, None);
    e("browser.tab-close", "desktop.window-button.close", REL_IS_A, 0.5, None);
    addc("browser.tab-new-button", "new tab button", "the + at the end of the tab bar that opens a new tab", KIND_DESKTOP, &[]);
    e("browser.tab-new-button", "desktop.button", REL_IS_A, 0.9, None);
    e("browser.tab-new-button", "act.click", REL_AFFORDS, 0.95, None);
    e("browser.tab-new-button", "browser.tab", REL_EXPECT, 0.85, Some(json!({"after": ["act.click"], "minMs": 100, "maxMs": 2000})));
    addc("browser.tab-list-button", "tab list button", "the chevron at the end of the tab bar that lists every open tab", KIND_DESKTOP, &[]);
    e("browser.tab-list-button", "desktop.button", REL_IS_A, 0.9, None);
    e("browser.tab-list-button", "act.click", REL_AFFORDS, 0.9, None);
    e("browser.tab-list-button", "desktop.menu", REL_EXPECT, 0.8, Some(json!({"after": ["act.click"], "minMs": 80, "maxMs": 1500, "spatial": "rel.below"})));
    addc("browser.tab-muted", "muted tab", "a tab whose sound is silenced, marked by a crossed-out speaker", KIND_ABSTRACT, &[]);
    e("browser.tab-muted", "state", REL_IS_A, 0.9, None);
    addc("browser.tab-pinned", "pinned tab", "a tab kept narrow at the start of the tab bar, without a close button", KIND_ABSTRACT, &[]);
    e("browser.tab-pinned", "state", REL_IS_A, 0.9, None);
    addc("browser.tab-active", "active tab", "the tab currently shown in the browser window", KIND_ABSTRACT, &[]);
    e("browser.tab-active", "state.focused", REL_IS_A, 0.8, None);

    // ---- A tab that loads, hangs or crashes -----------------------------------
    addc("browser.tab-loading", "loading tab", "a tab waiting for its page: a spinner or a progress bar on the tab", KIND_ABSTRACT, &[aliases(["page loading", "tab spinner"])]);
    e("browser.tab-loading", "state", REL_IS_A, 0.9, None);
    e("browser.tab-loading", "web.state.loading", REL_IS_A, 0.95, None);
    addc("browser.tab-unresponsive", "unresponsive tab", "a page that stopped answering: the browser offers to wait or to close it", KIND_ABSTRACT, &[aliases(["page unresponsive", "unresponsive page", "page not responding", "not responding page"])]);
    e("browser.tab-unresponsive", "web.state.failed", REL_IS_A, 0.9, None);
    part("browser.tab-unresponsive", "browser.unresponsive-dialog", "", 0.95, None);
    addc("browser.unresponsive-dialog", "unresponsive page dialog", "the dialog that says a page is not responding, with Wait and Close buttons", KIND_DESKTOP, &[]);
    e("browser.unresponsive-dialog", "desktop.dialog", REL_IS_A, 0.95, None);
    e("browser.unresponsive-dialog", "browser.unresponsive-wait-button", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("browser.unresponsive-dialog", "browser.unresponsive-close-button", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    addc("browser.unresponsive-wait-button", "wait button", "the Wait button of the unresponsive page dialog", KIND_DESKTOP, &[]);
    e("browser.unresponsive-wait-button", "desktop.button", REL_IS_A, 0.9, None);
    e("browser.unresponsive-wait-button", "act.click", REL_AFFORDS, 0.95, None);
    addc("browser.unresponsive-close-button", "close page button", "the Close button of the unresponsive page dialog: ends the hung tab", KIND_DESKTOP, &[]);
    e("browser.unresponsive-close-button", "desktop.button", REL_IS_A, 0.9, None);
    e("browser.unresponsive-close-button", "act.click", REL_AFFORDS, 0.95, None);
    e("browser.unresponsive-close-button", "browser.tab", REL_EXPECT, 0.8, Some(json!({"after": ["act.click"], "gone": true, "minMs": 100, "maxMs": 2500})));

    // A crashed tab: the page's process died. The browser shows its crash page
    // — a sad-face icon and a short message ("Gah. Your tab just crashed.",
    // "Aw, Snap!", "Something went wrong while displaying this webpage.") with
    // a Restore/Restore This Tab (or Reload) button and a Close Tab button. The
    // tab is still open; the page is gone.
    // The words on the crash page name it (the letter reader reads the heading,
    // the message and the button labels), so the page and its parts carry the
    // letter prober and are looked for on every full look: the engine sees a
    // crashed tab and its Restore button instead of an unknown white page.
    addc("browser.tab-crashed", "crashed tab", "a tab whose page crashed: the crash page with a sad face and a Reload button", KIND_ABSTRACT, &[aliases(["tab crash", "crashed page", "page crashed", "tab has crashed", "tab crashed", "your tab just crashed", "tab just crashed", "gah your tab just crashed"]), probes(["pixel.letters"]), salient()]);
    e("browser.tab-crashed", "web.state.failed", REL_IS_A, 0.95, None);
    part("browser.tab-crashed", "browser.crash-page", "", 0.95, None);
    addc("browser.crash-page", "tab crash page", "the page a crashed tab shows: a sad face, a short message and a Reload button", KIND_DESKTOP, &[aliases(["crash page", "aw snap", "page crash message", "tab crash message", "tab crash reporter", "your tab just crashed", "tab just crashed", "gah your tab just crashed"]), probes(["pixel.letters"]), salient()]);
    e("browser.crash-page", "web.error-page", REL_IS_A, 0.9, None);
    // The crash message is what makes a crash page a crash page: a web page
    // is not one because a "web page" is recognized (it would be every page).
    e("browser.crash-page", "browser.crash-message", REL_HAS_PART, 0.95, Some(json!({"hard": true})));
    e("browser.crash-page", "browser.crash-reload-button", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("browser.crash-page", "browser.crash-close-button", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("browser.crash-page", "web.state.crashed", REL_HAS_STATE, 0.95, None);
    e("browser.crash-page", "act.refresh", REL_AFFORDS, 0.8, None);
    addc("browser.crash-message", "crash message", "the short message of a crash page (\"Aw, Snap!\", \"Gah. Your tab just crashed.\")", KIND_DESKTOP, &[aliases(["crash message", "your tab just crashed", "tab just crashed", "gah your tab just crashed"]), probes(["pixel.letters"]), salient()]);
    e("browser.crash-message", C_LABEL, REL_IS_A, 0.9, None);
    addc("browser.crash-reload-button", "crash reload button", "the Reload / Restore button on a crashed tab's page: loads the page again", KIND_DESKTOP, &[aliases(["reload crashed tab", "restore tab button", "reload page button on the crash page", "restore this tab", "restore tab", "reload this tab", "restore this", "restore this page", "reload this page"]), probes(["pixel.letters"]), salient()]);
    e("browser.crash-reload-button", "desktop.button", REL_IS_A, 0.9, None);
    e("browser.crash-reload-button", "act.click", REL_AFFORDS, 0.95, None);
    e("browser.crash-reload-button", "act.refresh", REL_AFFORDS, 0.9, None);
    e("browser.crash-reload-button", "web-page", REL_EXPECT, 0.8, Some(json!({"after": ["act.click"], "minMs": 200, "maxMs": 10000, "spatial": "content-changed"})));
    addc("browser.crash-close-button", "crash close button", "the Close Tab button on a crashed tab's page: closes the crashed tab", KIND_DESKTOP, &[aliases(["close crashed tab", "close tab button", "close tab on the crash page"]), probes(["pixel.letters"]), salient()]);
    e("browser.crash-close-button", "desktop.button", REL_IS_A, 0.9, None);
    e("browser.crash-close-button", "act.click", REL_AFFORDS, 0.95, None);
    e("browser.crash-close-button", "browser.tab", REL_EXPECT, 0.8, Some(json!({"after": ["act.click"], "gone": true, "minMs": 100, "maxMs": 2500})));

    // ---- Anything can crash, a browser in particular ---------------------------
    // Every program can die while it runs (its process ends abnormally); a
    // browser, with a process per tab, crashes in particular. What a crash
    // shows is the program's own crash dialog/window (report, restart, close)
    // — Firefox's crash reporter is one — or, for a tab, the crash page above.
    // The concept space expects a crash dialog/window from a program that
    // crashed; the expectation only says what may appear, it never makes a
    // regular action fail.
    addc("crash-dialog", "crash dialog", "the window a program shows when it crashes: it says the program stopped unexpectedly and offers to report the crash, restart the program or close it", KIND_DESKTOP, &[aliases(["crash dialog", "crash window", "crash reporter", "crash reporter window", "crash report dialog", "application crashed", "program crashed", "has stopped working", "stopped unexpectedly"])]);
    e("crash-dialog", "desktop.dialog", REL_IS_A, 0.95, None);
    e("crash-dialog", "desktop.window", REL_IS_A, 0.85, None);
    e("crash-dialog", "desktop.error-dialog", REL_IS_A, 0.7, None);
    e("crash-dialog", "state.crashed", REL_HAS_STATE, 0.95, None);
    e("crash-dialog", "crash-dialog-message", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("crash-dialog", "crash-report-button", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("crash-dialog", "crash-restart-button", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("crash-dialog", "act.close", REL_AFFORDS, 0.85, None);
    addc("crash-dialog-message", "crash dialog message", "the short message of a crash dialog: the program stopped working", KIND_DESKTOP, &[]);
    e("crash-dialog-message", C_LABEL, REL_IS_A, 0.9, None);
    addc("crash-report-button", "crash report button", "the button of a crash dialog that sends a crash report", KIND_DESKTOP, &[aliases(["report crash", "send crash report", "report a crash"])]);
    e("crash-report-button", "desktop.button", REL_IS_A, 0.9, None);
    e("crash-report-button", "act.click", REL_AFFORDS, 0.95, None);
    addc("crash-restart-button", "crash restart button", "the button of a crash dialog that starts the program again", KIND_DESKTOP, &[aliases(["restart program", "restart application", "reopen program"])]);
    e("crash-restart-button", "desktop.button", REL_IS_A, 0.9, None);
    e("crash-restart-button", "act.click", REL_AFFORDS, 0.95, None);
    e("crash-restart-button", "desktop.window", REL_EXPECT, 0.7, Some(json!({"after": ["act.click"], "minMs": 300, "maxMs": 10000})));

    // Knowledge that every program can crash and that a crashed program shows
    // a crash dialog/window; a browser especially (a crash reporter window or
    // its tab's crash page).
    e("program", "state.crashed", REL_HAS_STATE, 0.06, Some(json!({"note": "any program can stop working: its process dies"})));
    e("program", "crash-dialog", REL_EXPECT, 0.1, Some(json!({"note": "a program that crashed shows a crash dialog/window (report, restart or close)"})));
    e("desktop.web-browser", "state.crashed", REL_HAS_STATE, 0.15, None);
    e("desktop.web-browser", "crash-dialog", REL_EXPECT, 0.2, Some(json!({"note": "a browser that crashes shows its crash reporter window"})));
    e("desktop.web-browser", "browser.crash-page", REL_EXPECT, 0.2, Some(json!({"note": "a crashed tab shows the browser's crash page instead of the page"})));
    e("app.firefox", "crash-dialog", REL_EXPECT, 0.25, Some(json!({"note": "Mozilla's crash reporter: restart or quit Firefox"})));
    e("app.chromium", "crash-dialog", REL_EXPECT, 0.2, Some(json!({"note": "Chromium's crash window: \"Aw, Snap!\""})));

    // ---- The navigation toolbar -----------------------------------------------
    addc("browser.nav-toolbar", "browser toolbar", "the row of navigation controls in a browser: back, forward, reload, the address bar, the menu", KIND_DESKTOP, &[]);
    e("browser.nav-toolbar", "desktop.toolbar", REL_IS_A, 0.9, None);
    e("browser.nav-toolbar", "browser.back-button", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("browser.nav-toolbar", "browser.forward-button", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("browser.nav-toolbar", "browser.reload-button", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("browser.nav-toolbar", "browser.home-button", REL_HAS_PART, 0.6, Some(json!({"optional": true})));
    e("browser.nav-toolbar", "browser.url-bar", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("browser.nav-toolbar", "browser.menu-button", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("browser.nav-toolbar", "browser.downloads-button", REL_HAS_PART, 0.5, Some(json!({"optional": true})));
    e("browser.nav-toolbar", "browser.extensions-button", REL_HAS_PART, 0.4, Some(json!({"optional": true})));

    addc("browser.back-button", "browser back button", "the back arrow: returns to the previous page", KIND_DESKTOP, &[]);
    e("browser.back-button", "desktop.button", REL_IS_A, 0.95, None);
    e("browser.back-button", "act.click", REL_AFFORDS, 0.95, None);
    e("browser.back-button", "act.back", REL_CAUSES, 0.95, None);
    e("browser.back-button", "web-page", REL_EXPECT, 0.8, Some(json!({"after": ["act.click"], "minMs": 150, "maxMs": 8000, "spatial": "content-changed"})));
    addc("browser.forward-button", "browser forward button", "the forward arrow: goes forward again after going back", KIND_DESKTOP, &[]);
    e("browser.forward-button", "desktop.button", REL_IS_A, 0.95, None);
    e("browser.forward-button", "act.click", REL_AFFORDS, 0.95, None);
    e("browser.forward-button", "act.forward", REL_CAUSES, 0.95, None);
    addc("browser.reload-button", "browser reload button", "the circular arrow: loads the current page again", KIND_DESKTOP, &[]);
    e("browser.reload-button", "desktop.button", REL_IS_A, 0.95, None);
    e("browser.reload-button", "act.click", REL_AFFORDS, 0.95, None);
    e("browser.reload-button", "act.refresh", REL_CAUSES, 0.95, None);
    e("browser.reload-button", "web-page", REL_EXPECT, 0.75, Some(json!({"after": ["act.click"], "minMs": 150, "maxMs": 10000, "spatial": "content-changed"})));
    addc("browser.stop-button", "browser stop button", "the x that stops a page that is still loading", KIND_DESKTOP, &[]);
    e("browser.stop-button", "desktop.button", REL_IS_A, 0.95, None);
    e("browser.stop-button", "act.click", REL_AFFORDS, 0.95, None);
    addc("browser.home-button", "browser home button", "the house: opens the browser's home page", KIND_DESKTOP, &[]);
    e("browser.home-button", "desktop.button", REL_IS_A, 0.95, None);
    e("browser.home-button", "act.click", REL_AFFORDS, 0.95, None);

    // The browser shows a bar while a page loads: the progress bar, and the
    // stop button next to the reload button.
    addc("browser.loading-progress", "page loading bar", "the thin progress bar under the toolbar while a page loads", KIND_DESKTOP, &[]);
    e("browser.loading-progress", "desktop.progress-bar", REL_IS_A, 0.9, None);

    // ---- The address bar (URL bar, omnibox) -----------------------------------
    addc("browser.url-bar", "browser address bar", "the bar at the top of a browser showing the page's address and taking a new one", KIND_DESKTOP, &[aliases(["browser url bar", "omnibox", "address field of the browser", "url field", "browser location bar"]), taskable()]);
    // The browser window has the address bar: a site is opened in the browser
    // by its address, typed there.
    part("desktop.web-browser", "browser.url-bar", "rel.top", 0.95, None);
    e("browser.url-bar", "desktop.address-bar", REL_IS_A, 0.95, None);
    e("browser.url-bar", "desktop.text-field", REL_IS_A, 0.85, None);
    e("browser.url-bar", "geo.rectangle", REL_REQUIRES, 0.95, Some(json!({"optional": true})));
    part("browser.url-bar", "browser.url-field", "", 0.95, None);
    part("browser.url-bar", "browser.url-security-indicator", "rel.left", 0.85, None);
    part("browser.url-bar", "browser.url-star", "rel.right", 0.8, None);
    part("browser.url-bar", "browser.site-controls", "rel.left", 0.5, None);
    part("browser.url-bar", "browser.url-placeholder", "", 0.5, None);
    e("browser.url-bar", "net.url", REL_SHOWS, 0.95, None);
    e("browser.url-bar", "web.url", REL_SHOWS, 0.95, None);
    e("browser.url-bar", "act.type", REL_AFFORDS, 0.95, None);
    e("browser.url-bar", "act.click", REL_AFFORDS, 0.9, None);
    e("browser.url-bar", "act.select-all", REL_AFFORDS, 0.85, None);
    e("browser.url-bar", "browser.url-suggestions", REL_EXPECT, 0.85, Some(json!({"after": ["act.type"], "minMs": 80, "maxMs": 2000, "spatial": "rel.below"})));
    // Enter in the address bar tries what was typed as a URL; when it is not
    // one, the browser searches the web with it.
    expect_after(
        "browser.url-bar",
        "web-page",
        0.85,
        &["act.type", "act.key"],
        200.0,
        15000.0,
        "content-changed",
    );
    expect_after(
        "browser.url-bar",
        "web.search-results",
        0.6,
        &["act.type", "act.key"],
        200.0,
        15000.0,
        "content-changed",
    );
    e("browser.url-bar", "web.search-engine", REL_USES, 0.5, Some(json!({"optional": true, "note": "a search the user types in the address bar goes to the default search engine"})));

    addc("browser.url-field", "address field", "the editable text field inside the address bar, where a URL is typed", KIND_DESKTOP, &[aliases(["address entry", "url entry", "url text field"])]);
    e("browser.url-field", "desktop.text-field", REL_IS_A, 0.95, None);
    e("browser.url-field", "net.url", REL_SHOWS, 0.9, None);
    e("browser.url-field", "act.type", REL_AFFORDS, 0.95, None);
    e("browser.url-field", "act.paste", REL_AFFORDS, 0.85, None);
    e("browser.url-field", "act.select-all", REL_AFFORDS, 0.85, None);

    addc("browser.url-security-indicator", "site security indicator", "the padlock (or tune icon) at the left of the address: whether the connection is secure", KIND_DESKTOP, &[aliases(["padlock icon", "padlock", "site information icon", "connection security indicator", "security padlock"])]);
    e("browser.url-security-indicator", C_ICON, REL_IS_A, 0.9, None);
    e("browser.url-security-indicator", "net.https", REL_SHOWS, 0.85, None);
    e("browser.url-security-indicator", "net.tls", REL_SHOWS, 0.7, None);
    e("browser.url-security-indicator", "net.certificate", REL_SHOWS, 0.6, None);
    e("browser.url-security-indicator", "browser.certificate-warning", REL_EXPECT, 0.4, Some(json!({"after": ["act.click"], "minMs": 100, "maxMs": 2000})));

    addc("browser.url-star", "bookmark star", "the star at the right of the address bar: bookmarks the page", KIND_DESKTOP, &[aliases(["bookmark this page button", "star button", "add bookmark button"])]);
    e("browser.url-star", "desktop.icon-button", REL_IS_A, 0.9, None);
    e("browser.url-star", "act.click", REL_AFFORDS, 0.95, None);
    e("browser.url-star", "web.bookmark", REL_CAUSES, 0.9, None);

    addc("browser.site-controls", "site permissions icon", "the controls next to the address where a site's permissions are set (camera, location, cookies)", KIND_DESKTOP, &[aliases(["site controls", "site permissions button", "permissions icon"])]);
    e("browser.site-controls", "desktop.icon-button", REL_IS_A, 0.85, None);
    e("browser.site-controls", "act.click", REL_AFFORDS, 0.9, None);
    e("browser.site-controls", "web.cookie", REL_SHOWS, 0.5, None);

    addc("browser.url-suggestions", "address suggestions", "the dropdown of suggestions the address bar shows while typing: history, bookmarks, search", KIND_DESKTOP, &[aliases(["address bar suggestions", "url suggestions", "autocomplete suggestions", "suggestion list of the address bar"])]);
    e("browser.url-suggestions", "desktop.dropdown", REL_IS_A, 0.95, None);
    e("browser.url-suggestions", "web.history", REL_SHOWS, 0.6, None);
    e("browser.url-suggestions", "net.search-suggestion", REL_IS_A, 0.8, None);
    e("browser.url-suggestions", "act.click", REL_AFFORDS, 0.9, None);

    addc("browser.url-placeholder", "address bar placeholder", "the light placeholder text of an empty address bar (\"Search or enter address\")", KIND_DESKTOP, &[]);
    e("browser.url-placeholder", C_LABEL, REL_IS_A, 0.9, None);

    // The separate search bar some browsers show beside the address bar.
    addc("browser.search-bar", "browser search bar", "a search box of the browser itself, separate from the address bar", KIND_DESKTOP, &[aliases(["search bar of the browser", "separate search bar", "browser search field"])]);
    e("browser.search-bar", "web.search-field", REL_IS_A, 0.95, None);
    e("browser.search-bar", "desktop.text-field", REL_IS_A, 0.9, None);
    part("browser.window", "browser.search-bar", "", 0.35, None);
    e("browser.search-bar", "web.search-engine-selector", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("browser.search-bar", "act.type", REL_AFFORDS, 0.95, None);
    e("browser.search-bar", "web.search-results", REL_EXPECT, 0.8, Some(json!({"after": ["act.type", "act.key"], "minMs": 200, "maxMs": 15000, "spatial": "content-changed"})));

    addc("browser.search-engine-selector", "search engine chooser", "the small dropdown in a browser search bar that picks the search engine", KIND_DESKTOP, &[]);
    e("browser.search-engine-selector", "desktop.dropdown", REL_IS_A, 0.9, None);
    e("browser.search-engine-selector", "act.open", REL_AFFORDS, 0.8, None);
    e("browser.search-engine-selector", "web.search-engine", REL_SHOWS, 0.9, None);
    e("browser.search-engine-selector", "desktop.menu", REL_EXPECT, 0.7, Some(json!({"after": ["act.click"], "minMs": 80, "maxMs": 1500, "spatial": "rel.near"})));

    // ---- The browser's own menu -------------------------------------------------
    addc("browser.menu-button", "browser menu button", "the menu button at the right of the toolbar (an icon of three lines or dots)", KIND_DESKTOP, &[aliases(["hamburger button", "three dot menu", "three dots menu", "menu button of the browser"])]);
    e("browser.menu-button", "desktop.icon-button", REL_IS_A, 0.95, None);
    e("browser.menu-button", "act.click", REL_AFFORDS, 0.95, None);
    e("browser.menu-button", "browser.app-menu", REL_EXPECT, 0.9, Some(json!({"after": ["act.click"], "minMs": 80, "maxMs": 2000, "spatial": "rel.near"})));

    addc("browser.app-menu", "browser menu", "the browser's own main menu (hamburger menu), opened from its button", KIND_DESKTOP, &[]);
    e("browser.app-menu", "desktop.menu", REL_IS_A, 0.95, None);
    e("browser.app-menu", "act.click", REL_AFFORDS, 0.9, None);

    for id in [
        "browser.entry.new-tab",
        "browser.entry.new-window",
        "browser.entry.new-private-window",
        "browser.entry.history",
        "browser.entry.bookmarks",
        "browser.entry.downloads",
        "browser.entry.passwords",
        "browser.entry.addons",
        "browser.entry.settings",
        "browser.entry.find",
        "browser.entry.zoom",
        "browser.entry.print",
        "browser.entry.save-page",
        "browser.entry.fullscreen",
        "browser.entry.about",
        "browser.entry.quit",
    ] {
        e(
            "browser.app-menu",
            id,
            REL_HAS_PART,
            0.35,
            Some(json!({"optional": true, "note": "the browser's menu shows the entries it has"})),
        );
    }

    // The entries of the browser menu and of a page's or tab's context menu.
    let entries: [(&str, &str, &str, &str); 34] = [
        ("browser.entry.new-tab", "New Tab", "new tab entry", "opens a new tab"),
        ("browser.entry.new-window", "New Window", "new window entry", "opens a new browser window"),
        ("browser.entry.new-private-window", "New Private Window", "new private window entry,new incognito window", "opens a window that keeps no history"),
        ("browser.entry.history", "History", "history entry,browsing history entry", "shows the pages visited before"),
        ("browser.entry.bookmarks", "Bookmarks", "bookmarks entry,bookmarks menu", "shows the saved bookmarks"),
        ("browser.entry.downloads", "Downloads", "downloads entry", "shows the downloaded files"),
        ("browser.entry.passwords", "Passwords", "passwords entry,saved passwords", "shows the saved passwords"),
        ("browser.entry.addons", "Add-ons", "add-ons entry,extensions entry,addons", "shows the browser's extensions"),
        ("browser.entry.settings", "Settings", "browser settings entry,preferences entry", "opens the browser's settings page"),
        ("browser.entry.find", "Find in Page", "find in page entry,find on page", "opens the find bar"),
        ("browser.entry.zoom", "Zoom", "zoom entry,zoom controls", "sets how large pages are shown"),
        ("browser.entry.print", "Print", "print entry,print page", "prints the page"),
        ("browser.entry.save-page", "Save Page As", "save page as entry,save page", "saves the page to a file"),
        ("browser.entry.fullscreen", "Full Screen", "fullscreen entry,enter fullscreen", "fills the screen with the browser"),
        ("browser.entry.about", "About", "about entry,about browser", "shows the browser's version"),
        ("browser.entry.quit", "Quit", "quit entry,exit browser,close browser", "closes the browser"),
        ("browser.entry.zoom-in", "Zoom In", "zoom in entry", "shows pages larger"),
        ("browser.entry.zoom-out", "Zoom Out", "zoom out entry", "shows pages smaller"),
        ("browser.entry.zoom-reset", "Actual Size", "reset zoom,zoom reset entry", "shows pages at their normal size"),
        ("browser.entry.copy-link", "Copy Link Address", "copy link address entry,copy link", "copies a link's URL to the clipboard"),
        ("browser.entry.open-new-tab", "Open Link in New Tab", "open link in new tab entry", "opens a link in another tab"),
        ("browser.entry.open-new-window", "Open Link in New Window", "open link in new window entry", "opens a link in another window"),
        ("browser.entry.save-image", "Save Image As", "save image as entry", "saves an image of the page to a file"),
        ("browser.entry.view-source", "View Page Source", "view page source entry,page source", "shows the page's HTML source"),
        ("browser.entry.inspect", "Inspect", "inspect entry,inspect element", "opens the developer tools on the element"),
        ("browser.entry.translate", "Translate", "translate entry,translate page", "translates the page"),
        ("browser.entry.reload", "Reload", "reload entry,reload page entry", "loads the page again"),
        ("browser.entry.back", "Back", "back entry,go back entry", "returns to the previous page"),
        ("browser.entry.pin-tab", "Pin Tab", "pin tab entry", "pins the tab"),
        ("browser.entry.mute-tab", "Mute Tab", "mute tab entry,mute site", "silences the tab"),
        ("browser.entry.duplicate-tab", "Duplicate Tab", "duplicate tab entry", "opens the same page in another tab"),
        ("browser.entry.close-tab", "Close Tab", "close tab entry", "closes the tab"),
        ("browser.entry.close-other-tabs", "Close Other Tabs", "close other tabs entry", "closes every other tab"),
        ("browser.entry.move-tab-new-window", "Move Tab to New Window", "move tab to new window entry", "moves the tab into its own window"),
    ];
    for &(id, name, alias, desc) in &entries {
        addc(
            id,
            name,
            &format!("an entry of the browser's menu: {desc}"),
            KIND_DESKTOP,
            &[passive(), aliases([alias])],
        );
        e(id, "desktop.menu-entry", REL_IS_A, 0.9, None);
    }
    e("browser.tab-menu", "browser.entry.reload", REL_HAS_PART, 0.3, Some(json!({"optional": true})));
    e("browser.tab-menu", "browser.entry.pin-tab", REL_HAS_PART, 0.3, Some(json!({"optional": true})));
    e("browser.tab-menu", "browser.entry.mute-tab", REL_HAS_PART, 0.3, Some(json!({"optional": true})));
    e("browser.tab-menu", "browser.entry.duplicate-tab", REL_HAS_PART, 0.3, Some(json!({"optional": true})));
    e("browser.tab-menu", "browser.entry.close-tab", REL_HAS_PART, 0.5, Some(json!({"optional": true})));
    e("browser.tab-menu", "browser.entry.close-other-tabs", REL_HAS_PART, 0.3, Some(json!({"optional": true})));
    e("browser.tab-menu", "browser.entry.move-tab-new-window", REL_HAS_PART, 0.25, Some(json!({"optional": true})));
    e("browser.page-menu", "browser.entry.back", REL_HAS_PART, 0.4, Some(json!({"optional": true})));
    e("browser.page-menu", "browser.entry.reload", REL_HAS_PART, 0.45, Some(json!({"optional": true})));
    e("browser.page-menu", "browser.entry.save-page", REL_HAS_PART, 0.45, Some(json!({"optional": true})));
    e("browser.page-menu", "browser.entry.print", REL_HAS_PART, 0.35, Some(json!({"optional": true})));
    e("browser.page-menu", "browser.entry.view-source", REL_HAS_PART, 0.45, Some(json!({"optional": true})));
    e("browser.page-menu", "browser.entry.inspect", REL_HAS_PART, 0.55, Some(json!({"optional": true})));
    e("browser.page-menu", "browser.entry.translate", REL_HAS_PART, 0.3, Some(json!({"optional": true})));
    e("browser.page-menu", "browser.entry.copy-link", REL_HAS_PART, 0.35, Some(json!({"optional": true})));
    e("browser.page-menu", "browser.entry.open-new-tab", REL_HAS_PART, 0.4, Some(json!({"optional": true})));
    e("browser.page-menu", "browser.entry.open-new-window", REL_HAS_PART, 0.3, Some(json!({"optional": true})));
    e("browser.page-menu", "browser.entry.save-image", REL_HAS_PART, 0.35, Some(json!({"optional": true})));

    // What the menu entries do to the concepts the space knows.
    e("browser.entry.new-tab", "browser.tab", REL_CAUSES, 0.9, None);
    e("browser.entry.new-tab", "browser.tab", REL_EXPECT, 0.85, Some(json!({"after": ["act.click"], "minMs": 100, "maxMs": 2000})));
    e("browser.entry.new-window", "browser.window", REL_CAUSES, 0.9, None);
    e("browser.entry.new-private-window", "web.private-window", REL_CAUSES, 0.9, None);
    e("browser.entry.history", "web.history", REL_CAUSES, 0.9, None);
    e("browser.entry.bookmarks", "web.bookmark", REL_CAUSES, 0.9, None);
    e("browser.entry.downloads", "web.download-bar", REL_CAUSES, 0.8, None);
    e("browser.entry.addons", "web.extension", REL_CAUSES, 0.9, None);
    e("browser.entry.settings", "browser.settings", REL_CAUSES, 0.95, None);
    e("browser.entry.settings", "browser.settings", REL_EXPECT, 0.8, Some(json!({"after": ["act.click"], "minMs": 100, "maxMs": 5000})));
    e("browser.entry.find", "browser.find-bar", REL_CAUSES, 0.95, None);
    e("browser.entry.print", "act.print", REL_CAUSES, 0.9, None);
    e("browser.entry.save-page", "act.save", REL_CAUSES, 0.9, None);
    e("browser.entry.fullscreen", "act.fullscreen", REL_CAUSES, 0.9, None);
    e("browser.entry.quit", "act.close", REL_CAUSES, 0.95, None);
    e("browser.entry.close-tab", "act.close-tab", REL_CAUSES, 0.95, None);
    e("browser.entry.zoom-in", "act.zoom-in", REL_CAUSES, 0.95, None);
    e("browser.entry.zoom-out", "act.zoom-out", REL_CAUSES, 0.95, None);
    e("browser.entry.reload", "act.refresh", REL_CAUSES, 0.95, None);
    e("browser.entry.pin-tab", "browser.tab-pinned", REL_CAUSES, 0.95, None);
    e("browser.entry.mute-tab", "browser.tab-muted", REL_CAUSES, 0.95, None);
    e("browser.entry.translate", "web.translation", REL_CAUSES, 0.85, None);
    e("browser.entry.inspect", "browser.devtools", REL_CAUSES, 0.95, None);
    e("browser.entry.open-new-tab", "browser.tab", REL_CAUSES, 0.85, None);

    addc("browser.tab-menu", "tab context menu", "the menu that opens on a right-click on a tab", KIND_DESKTOP, &[aliases(["tab right click menu", "menu of a tab"])]);
    e("browser.tab-menu", "desktop.context-menu", REL_IS_A, 0.95, None);
    addc("browser.page-menu", "page context menu", "the menu that opens on a right-click inside a web page", KIND_DESKTOP, &[aliases(["web page context menu", "context menu of the page"])]);
    e("browser.page-menu", "desktop.context-menu", REL_IS_A, 0.95, None);

    // ---- Bars and panels of the browser -----------------------------------------
    addc("browser.bookmarks-bar", "browser bookmarks bar", "the strip of saved bookmarks under the toolbar", KIND_DESKTOP, &[]);
    e("browser.bookmarks-bar", "desktop.toolbar", REL_IS_A, 0.85, None);
    e("browser.bookmarks-bar", "web.bookmark", REL_HAS_PART, 0.9, Some(json!({"optional": true, "count": -1})));
    e("browser.bookmarks-bar", "act.click", REL_AFFORDS, 0.85, None);

    addc("browser.find-bar", "find in page bar", "the bar that opens in a browser to search the page's text (Ctrl+F)", KIND_DESKTOP, &[aliases(["find bar", "search in page bar", "find in page"])]);
    e("browser.find-bar", "desktop.toolbar", REL_IS_A, 0.85, None);
    e("browser.find-bar", "browser.find-field", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("browser.find-bar", "act.find", REL_AFFORDS, 0.9, None);
    e("browser.find-bar", "act.key", REL_MEANS, 0.0, None);
    addc("browser.find-field", "find in page field", "the text field of the find bar where the words to find are typed", KIND_DESKTOP, &[aliases(["find in page input", "find text field"])]);
    e("browser.find-field", "desktop.text-field", REL_IS_A, 0.95, None);
    e("browser.find-field", "act.type", REL_AFFORDS, 0.95, None);

    addc("browser.downloads-panel", "downloads panel", "the browser's list of downloaded files", KIND_DESKTOP, &[aliases(["downloads list", "downloads popup"])]);
    e("browser.downloads-panel", "web.download-bar", REL_IS_A, 0.0, None);
    e("browser.downloads-panel", "desktop.list", REL_IS_A, 0.85, None);
    e("browser.downloads-panel", "file", REL_SHOWS, 0.85, None);

    addc("browser.downloads-button", "downloads button", "the toolbar button that opens the browser's downloads panel", KIND_DESKTOP, &[]);
    e("browser.downloads-button", "desktop.icon-button", REL_IS_A, 0.9, None);
    e("browser.downloads-button", "act.click", REL_AFFORDS, 0.95, None);
    e("browser.downloads-button", "browser.downloads-panel", REL_EXPECT, 0.8, Some(json!({"after": ["act.click"], "minMs": 80, "maxMs": 2000, "spatial": "rel.near"})));

    addc("browser.extensions-button", "extensions button", "the toolbar button showing the browser's extensions (the puzzle piece)", KIND_DESKTOP, &[]);
    e("browser.extensions-button", "desktop.icon-button", REL_IS_A, 0.9, None);
    e("browser.extensions-button", "act.click", REL_AFFORDS, 0.95, None);
    e("browser.extensions-button", "web.extension", REL_SHOWS, 0.85, None);

    addc("browser.profile-button", "profile button", "the browser's account/profile button in the toolbar", KIND_DESKTOP, &[]);
    e("browser.profile-button", "desktop.icon-button", REL_IS_A, 0.85, None);
    e("browser.profile-button", "act.click", REL_AFFORDS, 0.9, None);

    addc("browser.status-bar", "browser status bar", "the small strip at the bottom left showing where a hovered link goes", KIND_DESKTOP, &[]);
    e("browser.status-bar", "desktop.status-bar", REL_IS_A, 0.9, None);
    e("browser.status-bar", "net.url", REL_SHOWS, 0.9, None);

    // ---- Browser settings ---------------------------------------------------------
    addc("browser.settings", "browser settings", "the browser's own settings page: search, privacy, downloads, appearance, extensions", KIND_SOFTWARE, &[aliases(["browser settings", "browser settings page", "browser preferences", "settings of the browser", "browser configuration"]), taskable()]);
    e("browser.settings", "web-page", REL_IS_A, 0.9, None);
    e("browser.settings", "desktop.settings", REL_IS_A, 0.8, None);
    e("browser.settings", "browser.internal-page", REL_IS_A, 0.9, None);
    e("browser.settings", "act.open", REL_AFFORDS, 0.9, None);
    e("browser.settings", "browser.settings-section", REL_HAS_PART, 0.9, Some(json!({"optional": true, "count": -1})));
    addc("browser.settings-section", "settings section", "one category of the browser settings page (General, Search, Privacy…)", KIND_DESKTOP, &[passive()]);
    e("browser.settings-section", "desktop.list", REL_IS_A, 0.6, None);


    let sections: [(&str, &str, &str, &str); 9] = [
        ("browser.settings.general", "General", "general settings section,general tab of the browser settings", "startup, home page and tabs"),
        ("browser.settings.search", "Search", "search settings section,search engine settings", "the default search engine"),
        ("browser.settings.privacy", "Privacy & Security", "privacy settings section,security settings section,privacy and security", "cookies, tracking protection, permissions"),
        ("browser.settings.downloads", "Downloads", "downloads settings section,download settings", "where downloads are saved and what happens to them"),
        ("browser.settings.appearance", "Appearance", "appearance settings section,theme settings", "themes, fonts and toolbar layout"),
        ("browser.settings.languages", "Languages", "language settings section,language preferences", "page language and translation"),
        ("browser.settings.extensions", "Extensions", "extensions settings section,add-ons settings", "installed extensions and their permissions"),
        ("browser.settings.sync", "Sync", "sync settings section,account sync", "syncing data between devices"),
        ("browser.settings.advanced", "Advanced", "advanced settings section,advanced preferences", "network, certificates and other advanced options"),
    ];
    for &(id, name, alias, desc) in &sections {
        addc(
            id,
            name,
            &format!("a section of the browser's settings page: {desc}"),
            KIND_DESKTOP,
            &[passive(), aliases([alias])],
        );
        e(id, "browser.settings-section", REL_IS_A, 0.95, None);
        e(
            "browser.settings",
            id,
            REL_HAS_PART,
            0.35,
            Some(json!({"optional": true})),
        );
    }
    let settings: [(&str, &str, &str, &str); 8] = [
        ("browser.setting.homepage", "Home page", "home page setting,homepage setting,startup page", "the page a browser opens first"),
        ("browser.setting.default-search", "Default search engine", "default search engine setting,search engine preference", "the engine an address-bar search goes to"),
        ("browser.setting.restore-session", "Restore previous session", "restore session setting,continue where you left off,restore tabs", "reopens the tabs of the last session"),
        ("browser.setting.clear-cookies", "Clear cookies", "clear cookies setting,delete cookies", "removes stored cookies"),
        ("browser.setting.tracking-protection", "Tracking protection", "tracking protection setting,block trackers,privacy protection level", "what the browser blocks on pages"),
        ("browser.setting.download-folder", "Download folder", "downloads folder setting,where downloads are saved", "where downloaded files go"),
        ("browser.setting.zoom", "Page zoom", "page zoom setting,default zoom", "how large pages are shown by default"),
        ("browser.setting.hardware-acceleration", "Hardware acceleration", "hardware acceleration setting,use hardware acceleration", "whether the GPU draws pages"),
    ];
    for &(id, name, alias, desc) in &settings {
        addc(
            id,
            name,
            &format!("a setting on the browser's settings page: {desc}"),
            KIND_DESKTOP,
            &[passive(), aliases([alias])],
        );
        e(
            id,
            "browser.settings-section",
            REL_LOCATED,
            0.4,
            Some(json!({"of": "browser.settings"})),
        );
        e(id, "desktop.setting-row", REL_IS_A, 0.6, None);
    }
    e("browser.setting.default-search", "web.search-engine", REL_SHOWS, 0.9, None);
    e("browser.setting.clear-cookies", "web.cookie", REL_CAUSES, 0.9, None);
    e("browser.setting.restore-session", "browser.tab", REL_CAUSES, 0.9, None);
    e("browser.setting.tracking-protection", "web.cookie", REL_EXCLUDES, 0.7, None);

    // The browser's internal pages: what the address bar shows when the page
    // is not a website (about:… in Firefox, chrome://… in Chromium).
    addc("browser.internal-page", "browser internal page", "a page the browser itself shows (about: or chrome:// addresses)", KIND_SOFTWARE, &[aliases(["internal browser page", "about page", "chrome page"]), taskable()]);
    e("browser.internal-page", "web-page", REL_IS_A, 0.85, None);
    e("browser.internal-page", "net.scheme", REL_REQUIRES, 0.8, Some(json!({"optional": true, "note": "about: or chrome: is its scheme"})));

    let internal_pages: [(&str, &str, &str, &str); 10] = [
        ("browser.page.preferences", "about:preferences", "about preferences,about:preferences,preferences page", "the settings page in Firefox"),
        ("browser.page.addons", "about:addons", "about addons,about:addons,addons manager", "the extensions manager in Firefox"),
        ("browser.page.downloads", "about:downloads", "about downloads,about:downloads", "the downloads list in Firefox"),
        ("browser.page.config", "about:config", "about config,about:config,advanced configuration", "Firefox's advanced preferences"),
        ("browser.page.support", "about:support", "about support,about:support,troubleshooting information", "Firefox's troubleshooting page"),
        ("browser.page.profiles", "about:profiles", "about profiles,about:profiles,profile manager", "Firefox's profile manager"),
        ("browser.page.chrome-settings", "chrome://settings", "chrome settings,chrome://settings", "the settings page in Chromium browsers"),
        ("browser.page.chrome-extensions", "chrome://extensions", "chrome extensions,chrome://extensions", "the extensions page in Chromium browsers"),
        ("browser.page.chrome-downloads", "chrome://downloads", "chrome downloads,chrome://downloads", "the downloads page in Chromium browsers"),
        ("browser.page.chrome-version", "chrome://version", "chrome version,chrome://version", "the version page in Chromium browsers"),
    ];
    for &(id, name, alias, desc) in &internal_pages {
        addc(
            id,
            name,
            &format!("an internal page of a browser: {desc}"),
            KIND_DESKTOP,
            &[passive(), aliases([alias])],
        );
        e(id, "browser.internal-page", REL_IS_A, 0.95, None);
    }
    e("browser.settings", "browser.page.preferences", REL_SHOWS, 0.8, None);
    e("browser.settings", "browser.page.chrome-settings", REL_SHOWS, 0.8, None);

    // ---- Pages the browser shows when something is wrong ---------------------------
    addc("browser.error-page", "browser error page", "the page a browser shows instead of the site: it can't be reached, not found, no connection", KIND_DESKTOP, &[aliases(["error page", "site error page", "page failed to load"])]);
    e("browser.error-page", "web.error-page", REL_IS_A, 0.95, None);
    e("browser.error-page", "browser.reload-button", REL_HAS_PART, 0.5, Some(json!({"optional": true})));
    e("browser.error-page", "browser.retry-button", REL_HAS_PART, 0.7, Some(json!({"optional": true})));
    addc("browser.retry-button", "retry button", "the Try Again button of a browser error page", KIND_DESKTOP, &[]);
    e("browser.retry-button", "desktop.button", REL_IS_A, 0.9, None);
    e("browser.retry-button", "act.click", REL_AFFORDS, 0.95, None);
    e("browser.retry-button", "web-page", REL_EXPECT, 0.7, Some(json!({"after": ["act.click"], "minMs": 200, "maxMs": 12000, "spatial": "content-changed"})));

    addc("browser.certificate-warning", "certificate warning page", "the page that warns a site's certificate is not trusted", KIND_DESKTOP, &[aliases(["your connection is not private", "security warning page", "certificate warning page", "connection not secure page"])]);
    e("browser.certificate-warning", "browser.error-page", REL_IS_A, 0.95, None);
    e("browser.certificate-warning", "net.certificate", REL_REQUIRES, 0.9, None);
    e("browser.certificate-warning", "net.tls", REL_REQUIRES, 0.8, None);

    addc("browser.permission-prompt", "site permission prompt", "the prompt a page opens to ask for a permission (notifications, microphone, location, camera)", KIND_DESKTOP, &[aliases(["permission prompt", "site permission prompt", "allow notifications prompt", "microphone permission prompt"])]);
    e("browser.permission-prompt", "desktop.dialog", REL_IS_A, 0.85, None);
    e("browser.permission-prompt", "web.permission", REL_IS_A, 0.9, None);

    addc("browser.popup-blocked", "popup blocked notice", "the small notice that a popup was blocked and offers to show it", KIND_DESKTOP, &[]);
    e("browser.popup-blocked", "ui.infobar", REL_IS_A, 0.8, None);

    // ---- Developer tools, zoom, page states ------------------------------------------
    addc("browser.devtools", "developer tools", "the browser's inspector for a page: DOM tree, styles, console, network", KIND_SOFTWARE, &[aliases(["devtools", "web inspector", "inspect element panel", "browser console"])]);
    e("browser.devtools", "desktop.window", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("browser.devtools", "web.page.html", REL_SHOWS, 0.8, None);
    e("browser.devtools", "code.debug", REL_IS_A, 0.5, None);
    // Opening the developer tools is the browser's own shortcut (Ctrl+Shift+I;
    // F12 toggles the same panel in Chromium and Firefox).
    addc("act.devtools", "open developer tools", "show the browser's inspector for the page shown: DOM tree, styles, console, network", KIND_ACTION, &[aliases(["open devtools", "devtools", "developer tools", "open developer tools", "web inspector", "inspect element", "open browser console"])]);
    e("act.devtools", "action", REL_IS_A, 1.0, None);
    e("act.devtools", "act.key", REL_MEANS, 0.9, Some(json!({"key": "ctrl+shift+i", "scope": "desktop.window", "note": "Ctrl+Shift+I opens the browser's developer tools for the page shown (F12 does the same)"})));
    e("act.devtools", "browser.devtools", REL_CAUSES, 0.95, None);
    e("desktop.web-browser", "act.devtools", REL_AFFORDS, 0.9, None);

    // Bookmarking the page shown (the browser's star / Ctrl+D): the saved page
    // is a web.bookmark, kept in the browser's bookmarks.
    addc("act.bookmark", "bookmark the page", "keep the address of the page the browser shows as a favourite (bookmark)", KIND_ACTION, &[aliases(["add bookmark", "bookmark page", "bookmark this page", "add to favorites", "add to favourites", "add to favorite", "add to favourite", "favorite this page", "favourite this page", "save this page", "star this page", "bookmark"])]);
    e("act.bookmark", "action", REL_IS_A, 1.0, None);
    e("act.bookmark", "act.key", REL_MEANS, 0.9, Some(json!({"key": "ctrl+d", "scope": "desktop.window", "note": "Ctrl+D bookmarks the page shown in the browser (the star in the address bar turns set; a bubble confirms it)"})));
    e("act.bookmark", "web.bookmark", REL_CAUSES, 0.9, None);
    e("desktop.web-browser", "act.bookmark", REL_AFFORDS, 0.9, None);
    e("browser.url-star", "act.bookmark", REL_AFFORDS, 0.7, None);

    addc("browser.zoom-indicator", "zoom level indicator", "the small label that shows the page zoom while it is changed", KIND_DESKTOP, &[]);
    e("browser.zoom-indicator", C_LABEL, REL_IS_A, 0.9, None);
    e("browser.zoom-indicator", "browser.page-zoom", REL_SHOWS, 0.9, None);
    addc("browser.page-zoom", "page zoom", "how large pages are drawn in a browser (100%, 125%…)", KIND_ABSTRACT, &[]);
    e("browser.page-zoom", "information", REL_IS_A, 0.8, None);

    // ---- Scrolling -------------------------------------------------------------------
    // Scrolling is not one thing: the wheel turns, the scrollbar is dragged,
    // and the keyboard has keys for it. A page scrolled to the top/bottom stops.
    addc("browser.scroll", "scroll the page", "move the visible part of a web page up or down", KIND_ACTION, &[aliases(["scroll page", "page scroll", "scroll the web page"])]);
    e("browser.scroll", "act.scroll", REL_IS_A, 0.95, None);
    e("browser.scroll", "act.scroll", REL_MEANS, 0.9, Some(json!({"scope": "browser.viewport", "note": "the mouse wheel over the page"})));
    e("browser.scroll", "act.key", REL_MEANS, 0.7, Some(json!({"scope": "browser.window", "key": "pagedown", "note": "Page Down scrolls a screenful"})));
    e("browser.scroll", "act.key", REL_MEANS, 0.65, Some(json!({"scope": "browser.window", "key": "space", "note": "Space scrolls a screenful down; Shift+Space up"})));
    e("browser.scroll", "act.drag", REL_MEANS, 0.6, Some(json!({"scope": "browser.window", "target": "browser.scrollbar", "note": "drag the scrollbar thumb"})));
    e("browser.viewport", "browser.scroll", REL_AFFORDS, 0.95, None);
    e("browser.scroll", "web.state.scrolled", REL_CAUSES, 0.9, None);
    e("browser.scroll", "browser.scroll-position", REL_CAUSES, 0.9, None);

    addc("browser.scrollbar", "browser scrollbar", "the scrollbar at the right edge of a browser window that shows where in the page one is", KIND_DESKTOP, &[]);
    e("browser.scrollbar", "desktop.scrollbar", REL_IS_A, 0.95, None);
    part("browser.window", "browser.scrollbar", "rel.right", 0.75, None);
    e("browser.scrollbar", "browser.scroll-thumb", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("browser.scrollbar", "act.drag", REL_AFFORDS, 0.9, None);
    e("browser.scrollbar", "act.scroll", REL_AFFORDS, 0.85, None);
    addc("browser.scroll-thumb", "scroll thumb", "the draggable part of a scrollbar; its position is where in the page one is", KIND_DESKTOP, &[]);
    e("browser.scroll-thumb", "ui.scroll-thumb", REL_IS_A, 0.9, None);

    addc("browser.scroll-position", "scroll position", "where in the page the view is: at the top, in the middle, at the bottom", KIND_ABSTRACT, &[]);
    e("browser.scroll-position", "state", REL_IS_A, 0.85, None);
    addc("browser.scroll-top", "page top", "the top of the page: the view is already at the start", KIND_ABSTRACT, &[]);
    e("browser.scroll-top", "browser.scroll-position", REL_IS_A, 0.9, None);
    addc("browser.scroll-bottom", "page bottom", "the end of the page: the view cannot scroll further down", KIND_ABSTRACT, &[]);
    e("browser.scroll-bottom", "browser.scroll-position", REL_IS_A, 0.9, None);
    addc("web.state.scrolled", "page scrolled", "the page is not at its top: content moved past the viewport", KIND_ABSTRACT, &[]);
    e("web.state.scrolled", "state", REL_IS_A, 0.85, None);

    // ==========================================================================
    // The web: URL, domain, page
    // ==========================================================================

    // A URL is a structured address: a scheme, a host (the domain), a port, a
    // path, a query and a fragment. Its parts are concepts of their own.
    addc("net.url", "URL", "where something is on the web: scheme, host, path, query, fragment", KIND_ABSTRACT, &[aliases(["url", "web address", "link address", "uniform resource locator"])]);
    addc("web.url", "web URL", "the address of a web page, made of scheme, domain, path, query and fragment", KIND_ABSTRACT, &[taskable()]);
    e("web.url", "net.url", REL_IS_A, 0.95, None);
    e("web.url", "information", REL_IS_A, 0.85, None);
    e("web.url", "net.scheme", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("web.url", "web.domain", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("web.url", "web.url-path", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("web.url", "web.url-query", REL_HAS_PART, 0.4, Some(json!({"optional": true})));
    e("web.url", "web.url-fragment", REL_HAS_PART, 0.3, Some(json!({"optional": true})));
    e("web.url", "web.url-port", REL_HAS_PART, 0.25, Some(json!({"optional": true})));
    e("web.url", "web.page", REL_REPRESENTS, 0.9, None);
    e("web.url", "net.dns", REL_REQUIRES, 0.9, Some(json!({"optional": true, "note": "the host name is turned into an address"})));
    e("web.url", "browser.url-bar", REL_LOCATED, 0.8, Some(json!({"of": "browser.url-bar"})));

    // A site is what a domain names and what a browser opens: "kernel.org" is
    // the site kernel.org — its domain is its address, its pages are what it
    // is made of. A request that names a website address ("go to kernel.org")
    // names this.
    addc("web.site", "website", "a site on the web, named by its domain (kernel.org): its pages are shown in the browser", KIND_SOFTWARE, &[taskable(), aliases(["website address", "web site address", "site address", "website name", "site name", "web domain", "website domain", "site domain"])]);
    e("web.site", "information", REL_IS_A, 0.85, None);
    e("web.site", "web.domain", REL_HAS_PART, 0.95, Some(json!({"optional": true, "note": "the site's address is its domain name"})));
    e("web.site", "web.page", REL_HAS_PART, 0.9, Some(json!({"optional": true, "count": -1, "note": "a site is its pages"})));
    e("web.site", "web.url", REL_REQUIRES, 0.9, Some(json!({"optional": true, "note": "a site is reached by its address"})));
    e("web.site", "net.dns", REL_REQUIRES, 0.8, Some(json!({"optional": true})));
    e("web.site", "desktop.web-browser", REL_REQUIRES, 0.9, Some(json!({"optional": true, "note": "a site is opened in a browser"})));
    e("web.site", "act.open", REL_AFFORDS, 0.9, None);
    e("web.site", "browser.tab", REL_EXPECT, 0.7, Some(json!({"after": ["act.open"], "minMs": 200, "maxMs": 15000, "spatial": "content-changed", "note": "the browser shows the site in its tab"})));
    e("desktop.web-browser", "web.site", REL_SHOWS, 0.9, None);
    e("browser.url-bar", "web.site", REL_SHOWS, 0.7, None);
    // The way to open a site: the browser's own command with the address
    // ("firefox https://kernel.org", "xdg-open https://kernel.org"). A
    // browser that is already running opens the address in its window.
    e("act.open", "act.run", REL_MEANS, 0.65, Some(json!({"scope": "web.site", "host": true, "command": true, "note": "open the site's address in the browser"})));
    e("web.site", "command", REL_DONE_BY, 0.8, Some(json!({"cmd": "{browser} {url}"})));

    addc("net.scheme", "URL scheme", "the first part of a URL: https, http, file, about, chrome…", KIND_ABSTRACT, &[aliases(["url scheme", "uri scheme", "protocol scheme", "scheme of a url"])]);

    let schemes: [(&str, &str, &str, &str); 8] = [
        ("net.scheme.https", "https", "https scheme,https protocol,secure scheme", "HTTP over TLS: the web's secure scheme"),
        ("net.scheme.http", "http", "http scheme,plain http", "the web's original, unencrypted scheme"),
        ("net.scheme.file", "file", "file scheme,file url,local file url", "a local file's address"),
        ("net.scheme.about", "about", "about scheme,about url", "a browser's own internal page scheme (Firefox)"),
        ("net.scheme.chrome", "chrome", "chrome scheme,chrome url", "a Chromium browser's own internal page scheme"),
        ("net.scheme.data", "data", "data scheme,data url,inline data url", "content embedded directly in the URL"),
        ("net.scheme.ftp", "ftp", "ftp scheme,ftp url", "an old file transfer scheme"),
        ("net.scheme.javascript", "javascript", "javascript scheme,javascript url", "a bookmarklet: script in a URL"),
    ];
    for &(id, name, alias, desc) in &schemes {
        addc(
            id,
            name,
            &format!("a URL scheme: {desc}"),
            KIND_ABSTRACT,
            &[passive(), aliases([alias])],
        );
        e(id, "net.scheme", REL_IS_A, 0.95, None);
    }
    e("net.scheme.https", "net.https", REL_REPRESENTS, 0.95, None);
    e("net.scheme.http", "net.http", REL_REPRESENTS, 0.95, None);
    e("net.scheme.https", "net.tls", REL_REQUIRES, 0.95, None);
    e("net.scheme.file", "file", REL_REPRESENTS, 0.9, None);
    e("net.scheme.about", "browser.internal-page", REL_IS_A, 0.9, None);
    e("net.scheme.chrome", "browser.internal-page", REL_IS_A, 0.9, None);

    addc("web.domain", "domain", "the name of a host on the internet: the site's name in a URL (example.com)", KIND_ABSTRACT, &[aliases(["site domain", "domain of a site", "website domain"])]);
    e("web.domain", "net.domain", REL_IS_A, 0.95, None);
    e("web.domain", "information", REL_IS_A, 0.85, None);
    e("web.domain", "web.tld", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("web.domain", "web.subdomain", REL_HAS_PART, 0.4, Some(json!({"optional": true})));
    e("web.domain", "net.dns", REL_REQUIRES, 0.9, Some(json!({"optional": true, "note": "DNS turns the name into an IP address"})));
    e("web.domain", "web.site", REL_REPRESENTS, 0.9, None);
    addc("web.tld", "top-level domain", "the ending of a domain name: .com, .org, .net, .io…", KIND_ABSTRACT, &[aliases(["tld", "top level domain", "domain suffix"])]);
    e("web.tld", "web.domain", REL_LOCATED, 0.9, Some(json!({"of": "web.domain"})));
    addc("web.subdomain", "subdomain", "the part of a domain in front of the main name (www, docs, mail)", KIND_ABSTRACT, &[aliases(["sub domain", "subdomain name"])]);
    e("web.subdomain", "web.domain", REL_LOCATED, 0.9, Some(json!({"of": "web.domain"})));
    e("web.domain", "net.ip", REL_LOCATED, 0.8, Some(json!({"of": "net.ip", "note": "resolves to an address"})));

    addc("web.url-path", "URL path", "the part of a URL after the domain: the path of the resource on the server", KIND_ABSTRACT, &[aliases(["url path", "path of a url", "path part of the url"])]);
    addc("web.url-query", "URL query", "the part of a URL after ? — the parameters sent to the server (key=value&…)", KIND_ABSTRACT, &[aliases(["url query", "query string", "url parameters", "search parameters in a url"])]);
    addc("web.url-fragment", "URL fragment", "the part of a URL after # — a position inside the page", KIND_ABSTRACT, &[aliases(["url fragment", "anchor fragment", "hash fragment", "fragment of a url"])]);
    addc("web.url-port", "URL port", "the port named in a URL (https is 443, http is 80)", KIND_ABSTRACT, &[aliases(["url port", "port in a url"])]);
    e("web.url-port", "net.port", REL_IS_A, 0.95, None);

    // How a page is fetched: the client-server interaction behind a URL.
    addc("web.protocol", "web protocol", "the rules a browser and a server speak to load a page", KIND_ABSTRACT, &[aliases(["protocol of the web"])]);
    e("web.protocol", "net.http", REL_IS_A, 0.95, None);
    e("net.https", "net.http", REL_IS_A, 0.95, None);
    e("net.http", "net.proto.http", REL_IS_A, 0.9, None);
    e("net.https", "net.proto.https", REL_IS_A, 0.9, None);
    e("net.tls", "net.proto.tls", REL_IS_A, 0.9, None);

    // A web page and its parts.
    addc("web.page", "web page", "one document shown by a browser: its header, navigation, content, links and forms", KIND_SOFTWARE, &[aliases(["web page document", "html page"]), taskable()]);
    e("web-page", "web.page", REL_IS_A, 0.95, None);
    e("web.page", "web.document", REL_IS_A, 0.95, None);
    e("web.page", "information", REL_IS_A, 0.85, None);
    addc("web.document", "web document", "a document of the web: an HTML page with its styles, scripts and media", KIND_ABSTRACT, &[aliases(["web document", "html document"])]);
    e("web.document", "information", REL_IS_A, 0.9, None);
    e("web.document", "file.html", REL_IS_A, 0.85, None);
    e("web.page", "web.page.html", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    addc("web.page.html", "page HTML", "the HTML source of a page: the elements the browser renders", KIND_ABSTRACT, &[aliases(["page html", "html source"])]);
    e("web.page.html", "file.html", REL_IS_A, 0.95, None);
    e("web.page", "web.url", REL_REQUIRES, 0.9, Some(json!({"optional": true, "note": "a page has an address"})));
    e("web.page", "web.page.header", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("web.page", "web.page.nav", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("web.page", "web.page.content", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("web.page", "web.page.footer", REL_HAS_PART, 0.7, Some(json!({"optional": true})));
    e("web.page", "web.page.link", REL_HAS_PART, 0.9, Some(json!({"optional": true, "count": -1})));
    e("web.page", "web.page.image", REL_HAS_PART, 0.85, Some(json!({"optional": true, "count": -1})));
    e("web.page", "web.page.text", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("web.page", "web.page.form", REL_HAS_PART, 0.4, Some(json!({"optional": true})));
    e("web.page", "web.page.script", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("web.page", "web.state.loading", REL_HAS_STATE, 0.4, None);
    e("web.page", "web.state.loaded", REL_HAS_STATE, 0.8, None);
    e("web.page", "web.state.failed", REL_HAS_STATE, 0.15, None);
    e("web.page", "browser.viewport", REL_LOCATED, 0.9, Some(json!({"of": "browser.viewport"})));
    e("web.page", "browser.tab", REL_LOCATED, 0.9, Some(json!({"of": "browser.tab"})));
    e("web.page", "fn.browse-web", REL_DESIGNED_FOR, 0.95, None);
    e("web.page", "act.scroll", REL_AFFORDS, 0.9, None);
    e("web.page", "act.find", REL_AFFORDS, 0.8, None);
    e("web.page", "act.print", REL_AFFORDS, 0.7, None);
    e("web.page", "act.save", REL_AFFORDS, 0.7, None);
    e("web.page", "act.zoom-in", REL_AFFORDS, 0.7, None);
    e("web.page", "act.zoom-out", REL_AFFORDS, 0.7, None);

    addc("web.page.header", "page header", "the top of a web page: its logo, site title and main navigation", KIND_DESKTOP, &[aliases(["web page header"])]);
    e("web.page.header", "web.header", REL_IS_A, 0.95, None);
    addc("web.page.nav", "page navigation", "the links at the top of a page that lead to the site's sections", KIND_DESKTOP, &[aliases(["navigation bar of a site", "site navigation bar"])]);
    e("web.page.nav", "web.navigation", REL_IS_A, 0.95, None);
    addc("web.page.content", "page content", "the main content of a web page: text, images, lists", KIND_DESKTOP, &[aliases(["main content", "page body", "article content"])]);
    e("web.page.content", "desktop.window-content", REL_IS_A, 0.85, None);
    addc("web.page.footer", "page footer", "the bottom of a web page: links, copyright, legal notices", KIND_DESKTOP, &[aliases(["web page footer", "page bottom"])]);
    e("web.page.footer", "web.footer", REL_IS_A, 0.95, None);
    addc("web.page.link", "page link", "a link on a web page: a piece of text or image that opens another URL", KIND_DESKTOP, &[aliases(["web link", "page hyperlink", "hyperlink on a page"])]);
    e("web.page.link", "desktop.link", REL_IS_A, 0.9, None);
    e("web.page.link", "web.page.element", REL_IS_A, 0.9, None);
    e("web.page.link", "web.url", REL_REQUIRES, 0.95, Some(json!({"optional": true})));
    e("web.page.link", "act.click", REL_AFFORDS, 0.95, None);
    e("web.page.link", "web.page", REL_EXPECT, 0.8, Some(json!({"after": ["act.click"], "minMs": 150, "maxMs": 12000, "spatial": "content-changed"})));
    // The elements a page is made of: a link, a button, a text block, a field
    // (an input), an image. Naming them lets a request about "the button" or
    // "the text" on a page be about the page's own element — found where it
    // is on the page and clicked there — not the desktop's.
    addc("web.page.element", "page element", "a part of a web page that is shown and can be acted on: a link, a button, a text block, a field, an image", KIND_DESKTOP, &[aliases(["page element", "element of the page", "element on the page", "element of a page"])]);
    e("web.page.element", "information", REL_IS_A, 0.85, None);
    e("web.page", "web.page.element", REL_HAS_PART, 0.9, Some(json!({"optional": true, "count": -1})));
    e("web.page.element", "act.click", REL_AFFORDS, 0.9, None);
    // A page load is slow: the site's server, the network and a full observation
    // of a maximised page (under load one poll can take 10 s) all add up, so the
    // page is given 25 s to show the load before the click is judged a miss.
    e("web.page.element", "web.page", REL_EXPECT, 0.7, Some(json!({"after": ["act.click"], "minMs": 150, "maxMs": 25000, "spatial": "content-changed"})));
    addc("web.page.button", "page button", "a button on a web page: a filled rectangle with a label that does something when clicked", KIND_DESKTOP, &[aliases(["page button", "button on the page", "button on a page", "web page button", "site button"])]);
    e("web.page.button", "web.page.element", REL_IS_A, 0.95, None);
    e("web.page.button", "desktop.button", REL_IS_A, 0.9, None);
    e("web.page.button", "web.page.link", REL_IS_A, 0.55, None);
    e("web.page.button", "act.click", REL_AFFORDS, 0.98, None);
    e("web.page.button", "web.page", REL_EXPECT, 0.8, Some(json!({"after": ["act.click"], "minMs": 150, "maxMs": 25000, "spatial": "content-changed"})));
    addc("web.page.input", "page field", "a field on a web page: a box where text is typed (an input)", KIND_DESKTOP, &[aliases(["page field", "input field on the page", "web page field", "field on the page", "field on a page", "page input", "input on the page"])]);
    e("web.page.input", "web.page.element", REL_IS_A, 0.95, None);
    e("web.page.input", "desktop.text-field", REL_IS_A, 0.9, None);
    e("web.page.input", "act.click", REL_AFFORDS, 0.95, None);
    e("web.page.input", "act.type", REL_AFFORDS, 0.95, None);
    addc("web.page.text-block", "page text block", "a block or row of text on a web page: a heading, a paragraph, a line", KIND_DESKTOP, &[aliases(["text block on a page", "text block on the page", "text row of the page", "page text block", "text block of the page", "text on the page"])]);
    e("web.page.text-block", "web.page.element", REL_IS_A, 0.9, None);
    e("web.page.text-block", "web.page.text", REL_IS_A, 0.9, None);
    e("web.page.text-block", "act.click", REL_AFFORDS, 0.7, None);
    addc("web.page.image", "page image", "a picture on a web page", KIND_DESKTOP, &[aliases(["web image", "image on a page"])]);
    e("web.page.image", C_ICON, REL_IS_A, 0.85, None);
    e("web.page.image", "web.page.element", REL_IS_A, 0.9, None);
    addc("web.page.text", "page text", "the written content of a web page", KIND_DESKTOP, &[aliases(["web page text", "text of a page"])]);
    e("web.page.text", "desktop.text-area", REL_IS_A, 0.9, None);
    addc("web.page.form", "page form", "a form on a web page: fields to fill and a submit button", KIND_DESKTOP, &[aliases(["web page form", "form on a page"])]);
    e("web.page.form", "web.form", REL_IS_A, 0.95, None);
    addc("web.page.script", "page script", "the JavaScript a page runs in the browser", KIND_ABSTRACT, &[aliases(["page script", "javascript of a page"])]);
    e("web.page.script", "code.source", REL_IS_A, 0.8, None);
    addc("web.page.favicon", "favicon", "the small icon a site gives its pages, shown on the tab and in bookmarks", KIND_ABSTRACT, &[aliases(["site icon", "favicon of a page"])]);
    e("web.page.favicon", C_ICON, REL_IS_A, 0.85, None);

    // Page states.
    addc("web.state.loading", "page loading", "the page is being fetched and rendered: spinner, progress bar, incomplete content", KIND_ABSTRACT, &[aliases(["loading page", "still loading"])]);
    e("web.state.loading", "state", REL_IS_A, 0.9, None);
    addc("web.state.loaded", "page loaded", "the page finished loading: the content is complete", KIND_ABSTRACT, &[]);
    e("web.state.loaded", "state", REL_IS_A, 0.9, None);
    addc("web.state.failed", "page failed", "the page could not be shown: an error page, a crash, a timeout", KIND_ABSTRACT, &[]);
    e("web.state.failed", "state", REL_IS_A, 0.9, None);
    addc("web.state.crashed", "page crashed", "the page's tab crashed: its process died and the browser shows the crash page", KIND_ABSTRACT, &[]);
    e("web.state.crashed", "web.state.failed", REL_IS_A, 0.95, None);

    // What an error page says.
    addc("web.error-page", "web error page", "a page that reports a failure: the site can't be reached, 404, a server error", KIND_DESKTOP, &[aliases(["web error", "error page of a site"])]);
    e("web.error-page", "web.page", REL_IS_A, 0.8, None);
    e("web.error-page", "web.state.failed", REL_HAS_STATE, 0.95, None);
    addc("web.error.not-found", "404 not found", "the page that says a page does not exist on the server (HTTP 404)", KIND_DESKTOP, &[aliases(["404", "404 not found page", "page not found"])]);
    e("web.error.not-found", "web.error-page", REL_IS_A, 0.95, None);
    e("web.error.not-found", "net.status.404", REL_REQUIRES, 0.9, None);
    addc("web.error.connection-failed", "connection failed page", "the page that says the server could not be reached (no route, DNS failure, refused)", KIND_DESKTOP, &[aliases(["this site can't be reached", "unable to connect", "server not found", "connection failed page"])]);
    e("web.error.connection-failed", "web.error-page", REL_IS_A, 0.95, None);
    e("web.error.connection-failed", "net.dns", REL_REQUIRES, 0.6, Some(json!({"optional": true})));
    e("web.error.connection-failed", "net.connection", REL_REQUIRES, 0.7, Some(json!({"optional": true})));
    addc("web.error.server-error", "server error page", "the page that says the server failed (HTTP 500…) ", KIND_DESKTOP, &[aliases(["500 server error", "500 internal server error", "server error page"])]);
    e("web.error.server-error", "web.error-page", REL_IS_A, 0.95, None);
    e("web.error.server-error", "net.status.500", REL_REQUIRES, 0.9, None);
    addc("web.error.offline", "offline page", "the page shown when the computer itself has no network connection", KIND_DESKTOP, &[aliases(["no internet page", "you are offline", "offline error page"])]);
    e("web.error.offline", "web.error-page", REL_IS_A, 0.95, None);
    e("web.error.offline", "net.offline", REL_REQUIRES, 0.9, None);

    // ==========================================================================
    // Client, server and what happens between them
    // ==========================================================================

    addc("net.message", "network message", "something one computer sends another: a request or a response", KIND_ABSTRACT, &[aliases(["network message", "http message"])]);
    addc("net.http-message", "HTTP message", "an HTTP request or response: a start line, headers and an optional body", KIND_ABSTRACT, &[aliases(["http message"])]);
    e("net.http-message", "net.message", REL_IS_A, 0.95, None);
    e("net.http-message", "net.http", REL_REQUIRES, 0.9, None);

    addc("net.http-method", "HTTP method", "what a request asks the server to do: GET, POST, PUT, DELETE…", KIND_ABSTRACT, &[aliases(["http method", "request method", "http verb"])]);
    e("net.http-method", "information", REL_IS_A, 0.9, None);

    let methods: [(&str, &str, &str, &str); 6] = [
        ("net.method.get", "GET", "get request,http get", "asks for a resource without changing it"),
        ("net.method.post", "POST", "post request,http post", "sends data, such as a form, to the server"),
        ("net.method.put", "PUT", "put request,http put", "replaces a resource"),
        ("net.method.delete", "DELETE", "delete request,http delete", "removes a resource"),
        ("net.method.head", "HEAD", "head request,http head", "asks for the headers only"),
        ("net.method.patch", "PATCH", "patch request,http patch", "changes part of a resource"),
    ];
    for &(id, name, alias, desc) in &methods {
        addc(
            id,
            name,
            &format!("an HTTP method: {desc}"),
            KIND_ABSTRACT,
            &[passive(), aliases([alias])],
        );
        e(id, "net.http-method", REL_IS_A, 0.95, None);
    }
    addc("net.header", "HTTP header", "a name/value line of a request or response (Host, Accept, Set-Cookie, Location…)", KIND_ABSTRACT, &[aliases(["http header", "request header", "response header", "headers"])]);
    e("net.header", "information", REL_IS_A, 0.9, None);
    addc("net.body", "message body", "the payload of a request or response: the HTML of a page is a response body", KIND_ABSTRACT, &[aliases(["http body", "request body", "response body", "payload of a message"])]);
    e("net.body", "information", REL_IS_A, 0.9, None);

    addc("net.request", "request", "what a client sends a server: a method, a URL, headers and maybe a body", KIND_SOFTWARE, &[aliases(["http request", "request message", "network request"])]);
    e("net.request", "net.http-message", REL_IS_A, 0.95, None);
    e("net.request", "net.http-method", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("net.request", "net.url", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("net.request", "net.header", REL_HAS_PART, 0.9, Some(json!({"optional": true, "count": -1})));
    e("net.request", "net.body", REL_HAS_PART, 0.5, Some(json!({"optional": true})));
    e("net.request", "net.user-agent", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("net.request", "net.cookie", REL_HAS_PART, 0.6, Some(json!({"optional": true})));
    e("net.request", "net.client", REL_LOCATED, 0.9, Some(json!({"of": "net.client"})));
    e("net.request", "net.response", REL_EXPECT, 0.95, Some(json!({"after": ["act.open", "act.click", "act.type"], "minMs": 50, "maxMs": 15000, "spatial": "content-changed"})));

    addc("net.response", "response", "what a server answers: a status code, headers and a body", KIND_SOFTWARE, &[aliases(["http response", "response message", "server response"])]);
    e("net.response", "net.http-message", REL_IS_A, 0.95, None);
    e("net.response", "net.status-code", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("net.response", "net.header", REL_HAS_PART, 0.9, Some(json!({"optional": true, "count": -1})));
    e("net.response", "net.body", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("net.response", "web-page", REL_SHOWS, 0.85, None);
    e("net.response", "net.server", REL_LOCATED, 0.9, Some(json!({"of": "net.server"})));
    e("net.response", "net.cookie", REL_CAUSES, 0.5, Some(json!({"optional": true, "note": "Set-Cookie"})));

    addc("net.status-code", "status code", "the three-digit number a server starts its response with: 200, 301, 404, 500", KIND_ABSTRACT, &[aliases(["http status code", "http status", "response status"])]);
    e("net.status-code", "number", REL_IS_A, 0.85, None);

    let status_codes: [(&str, &str, &str, &str); 11] = [
        ("net.status.200", "200 OK", "200 ok,200 status,http 200", "the request succeeded and the response has the content"),
        ("net.status.201", "201 Created", "201 created,http 201", "a new resource was created"),
        ("net.status.301", "301 Moved Permanently", "301 moved,301 redirect,http 301", "the URL changed for good; the browser follows the new location"),
        ("net.status.302", "302 Found", "302 found,302 redirect,http 302", "a temporary redirect to another URL"),
        ("net.status.304", "304 Not Modified", "304 not modified,http 304", "the cached copy is still current"),
        ("net.status.400", "400 Bad Request", "400 bad request,http 400", "the server could not understand the request"),
        ("net.status.401", "401 Unauthorized", "401 unauthorized,http 401", "authentication is needed"),
        ("net.status.403", "403 Forbidden", "403 forbidden,http 403", "the server refuses to give the resource"),
        ("net.status.404", "404 Not Found", "404 not found,http 404", "there is no such resource on the server"),
        ("net.status.500", "500 Internal Server Error", "500 internal server error,500 server error,http 500", "the server failed while handling the request"),
        ("net.status.503", "503 Service Unavailable", "503 service unavailable,http 503", "the server is overloaded or down for maintenance"),
    ];
    for &(id, name, alias, desc) in &status_codes {
        addc(
            id,
            name,
            &format!("an HTTP status code: {desc}"),
            KIND_ABSTRACT,
            &[passive(), aliases([alias])],
        );
        e(id, "net.status-code", REL_IS_A, 0.95, None);
        e(
            id,
            "net.response",
            REL_LOCATED,
            0.3,
            Some(json!({"of": "net.response"})),
        );
    }
    e("net.status.200", "web.page", REL_CAUSES, 0.7, None);
    e("net.status.301", "net.redirect", REL_CAUSES, 0.9, None);
    e("net.status.302", "net.redirect", REL_CAUSES, 0.9, None);
    e("net.status.404", "web.error.not-found", REL_CAUSES, 0.9, None);
    e("net.status.500", "web.error.server-error", REL_CAUSES, 0.9, None);

    addc("net.redirect", "redirect", "a server answering with the address of another place: the browser follows it", KIND_ABSTRACT, &[aliases(["http redirect", "301 redirect", "redirect to another url"])]);
    e("net.redirect", "net.response", REL_LOCATED, 0.8, Some(json!({"of": "net.response"})));
    e("net.redirect", "web.url", REL_REQUIRES, 0.9, Some(json!({"optional": true, "note": "the Location header names the new URL"})));
    e("net.redirect", "net.request", REL_CAUSES, 0.85, None);

    addc("net.client", "client", "the program that asks a server (a browser is a client)", KIND_SOFTWARE, &[aliases(["client program", "web client", "browser client"])]);
    e("net.client", "program", REL_IS_A, 0.9, None);
    e("net.client", "net.request", REL_CAUSES, 0.95, None);
    e("net.client", "net.response", REL_EXPECT, 0.9, Some(json!({"after": ["act.open", "act.click"], "minMs": 50, "maxMs": 15000})));
    e("desktop.web-browser", "net.client", REL_IS_A, 0.95, None);
    e("net.client", "net.user-agent", REL_HAS_PART, 0.9, Some(json!({"optional": true})));

    addc("net.server", "server", "the program that answers requests: it reads a request and sends a response", KIND_SOFTWARE, &[aliases(["web server", "http server", "server program"])]);
    e("net.server", "program", REL_IS_A, 0.9, None);
    e("net.server", "net.request", REL_REQUIRES, 0.9, Some(json!({"optional": true})));
    e("net.server", "net.response", REL_CAUSES, 0.95, None);
    e("net.server", "net.port", REL_HAS_PART, 0.8, Some(json!({"optional": true})));

    addc("net.cookie", "cookie", "a small piece of data a site stores in the browser and sends back with each request", KIND_ABSTRACT, &[aliases(["browser cookie", "http cookie", "session cookie"])]);
    e("net.cookie", "information", REL_IS_A, 0.9, None);
    e("net.cookie", "web.cookie", REL_IS_A, 0.95, None);
    e("net.cookie", "net.request", REL_LOCATED, 0.4, Some(json!({"of": "net.request"})));
    addc("net.session-cookie", "session cookie", "a cookie that lasts only while the browser is open", KIND_ABSTRACT, &[]);
    e("net.session-cookie", "net.cookie", REL_IS_A, 0.95, None);
    addc("net.session", "web session", "what keeps a person logged in across pages: a cookie or token sent with each request", KIND_ABSTRACT, &[aliases(["web session", "session token", "logged in session", "session id"])]);
    e("net.session", "net.cookie", REL_REQUIRES, 0.6, Some(json!({"optional": true})));
    e("net.session", "net.header", REL_LOCATED, 0.7, Some(json!({"of": "net.header"})));
    e("web.login", "net.session", REL_CAUSES, 0.9, None);
    e("web.logout", "not-exist", REL_EXPECT, 0.9, Some(meta_gone("act.click", 200, 4000)));

    addc("net.cache", "web cache", "the copy of pages and files kept locally so they need not be fetched again", KIND_ABSTRACT, &[aliases(["browser cache", "http cache", "cached page"])]);
    e("net.cache", "information", REL_IS_A, 0.9, None);
    e("net.cache", "net.response", REL_REQUIRES, 0.5, Some(json!({"optional": true})));
    e("net.cache", "act.refresh", REL_USES, 0.8, None);

    addc("net.user-agent", "user agent", "the header a client sends to say what browser and system it is", KIND_ABSTRACT, &[aliases(["user agent", "user-agent string", "browser identification"])]);
    e("net.user-agent", "net.header", REL_IS_A, 0.9, None);

    addc("net.origin", "origin", "the scheme, host and port a request came from; the same origin may share data", KIND_ABSTRACT, &[aliases(["request origin", "site origin"])]);
    e("net.origin", "web.url", REL_REQUIRES, 0.9, Some(json!({"optional": true})));

    addc("net.tls", "TLS", "the encryption layer under https: a certificate proves the server, a key encrypts the traffic", KIND_ABSTRACT, &[aliases(["transport layer security", "tls encryption", "ssl tls"])]);
    e("net.tls", "net.certificate", REL_REQUIRES, 0.9, Some(json!({"optional": true})));
    e("net.https", "net.tls", REL_REQUIRES, 0.95, None);
    e("net.tls", "net.proto.tls", REL_IS_A, 0.9, None);
    addc("net.tls-handshake", "TLS handshake", "the exchange that starts an encrypted connection: certificate, key agreement, session keys", KIND_ABSTRACT, &[aliases(["tls handshake", "ssl handshake", "secure connection handshake"])]);
    e("net.tls-handshake", "net.tls", REL_IS_A, 0.95, None);
    e("net.tls-handshake", "net.connection", REL_REQUIRES, 0.9, Some(json!({"optional": true})));

    addc("net.dns-query", "DNS lookup", "turning a domain name into an IP address before connecting", KIND_ABSTRACT, &[aliases(["dns lookup", "name resolution", "resolve domain", "dns query"])]);
    e("net.dns-query", "net.dns", REL_IS_A, 0.95, None);
    e("net.dns-query", "web.domain", REL_REQUIRES, 0.9, Some(json!({"optional": true})));
    e("net.dns-query", "net.ip", REL_CAUSES, 0.9, None);

    addc("net.connection", "connection", "an open conversation between a client and a server (a socket over TCP)", KIND_ABSTRACT, &[]);
    addc("net.tcp-connection", "TCP connection", "the reliable stream the HTTP exchange runs over", KIND_ABSTRACT, &[]);
    e("net.tcp-connection", "net.connection", REL_IS_A, 0.95, None);
    e("net.tcp-connection", "net.proto.tcp", REL_IS_A, 0.9, None);
    e("net.http", "net.tcp-connection", REL_REQUIRES, 0.9, Some(json!({"optional": true})));
    e("net.https", "net.tcp-connection", REL_REQUIRES, 0.9, Some(json!({"optional": true})));
    e("net.connection", "net.port", REL_HAS_PART, 0.9, Some(json!({"optional": true})));

    addc("net.port.80", "port 80", "the standard port of plain HTTP", KIND_ABSTRACT, &[aliases(["port 80", "http port"])]);
    e("net.port.80", "net.port", REL_IS_A, 0.9, None);
    addc("net.port.443", "port 443", "the standard port of HTTPS", KIND_ABSTRACT, &[aliases(["port 443", "https port"])]);
    e("net.port.443", "net.port", REL_IS_A, 0.9, None);
    e("net.http", "net.port.80", REL_REQUIRES, 0.7, Some(json!({"optional": true})));
    e("net.https", "net.port.443", REL_REQUIRES, 0.8, Some(json!({"optional": true})));

    // The whole exchange as one concept: what "loading a page" is.
    addc("net.exchange", "client-server exchange", "one page load: the client resolves a name, connects, requests, and the server responds", KIND_ABSTRACT, &[aliases(["client server exchange", "request response cycle", "page load exchange"])]);
    e("net.exchange", "net.client", REL_REQUIRES, 0.9, Some(json!({"optional": true})));
    e("net.exchange", "net.server", REL_REQUIRES, 0.9, Some(json!({"optional": true})));
    e("net.exchange", "net.dns-query", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("net.exchange", "net.connection", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("net.exchange", "net.request", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("net.exchange", "net.response", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("net.exchange", "web.page", REL_CAUSES, 0.85, None);

    // ==========================================================================
    // Frequently used desktop concepts: hierarchy, parts and probabilities
    // ==========================================================================

    // The controls a desktop is used through every day: a control is a kind of
    // button, a text input a kind of text field, and each names the action it
    // affords and what that action brings about.

    // The controls a desktop is used through every day: a control is a kind of
    // button, a text input a kind of text field, and each names the action it
    // affords and what that action brings about.
    let controls: [(&str, &str, &str); 54] = [
        ("ui.checkbox", "desktop.checkbox", "act.click"),
        ("ui.radio-button", "desktop.radio-button", "act.click"),
        ("ui.toggle-switch", "ui.toggle-button", "act.click"),
        ("ui.combo-box", "desktop.combo-box", "act.click"),
        ("ui.list-box", "desktop.list", "act.click"),
        ("ui.spin-box", "desktop.text-field", "act.type"),
        ("ui.slider", "desktop.slider", "act.drag"),
        ("ui.progress-bar", "desktop.progress-bar", ""),
        ("ui.filter-bar", "desktop.text-field", "act.type"),
        ("ui.menu-bar", "ui.menu-bar", "act.click"),
        ("ui.submenu", "desktop.menu", "act.click"),
        ("ui.tab-bar", "desktop.toolbar", "act.click"),
        ("ui.tab", "desktop.tab", "act.click"),
        ("ui.address-bar", "desktop.address-bar", "act.type"),
        ("ui.search-box", "desktop.text-field", "act.type"),
        ("ui.text-area", "desktop.text-area", "act.type"),
        ("ui.navigation-bar", "desktop.toolbar", "act.click"),
        ("ui.menu-button", "desktop.button", "act.click"),
        ("ui.more-button", "desktop.button", "act.click"),
        ("ui.overflow-menu", "desktop.menu", "act.click"),
        ("ui.back-button", "desktop.button", "act.click"),
        ("ui.forward-button", "desktop.button", "act.click"),
        ("ui.reload-button", "desktop.button", "act.click"),
        ("ui.home-button", "desktop.button", "act.click"),
        ("ui.scroll-bar", "desktop.scrollbar", "act.drag"),
        ("ui.list-view", "desktop.list", "act.click"),
        ("ui.grid-view", "icon-view", "act.click"),
        ("ui.tree-view", "desktop.list", "act.click"),
        ("ui.split-view", "desktop.window-content", "act.drag"),
        ("ui.sidebar", "desktop.sidebar", "act.click"),
        ("ui.status-bar", "desktop.status-bar", ""),
        ("ui.toolbar", "desktop.toolbar", "act.click"),
        ("ui.breadcrumb", "ui.breadcrumb", "act.click"),
        ("ui.tooltip", "desktop.tooltip", ""),
        ("ui.notification", "desktop.notification", ""),
        ("ui.toast", "desktop.notification", ""),
        ("ui.popover", "desktop.popup", ""),
        ("ui.accordion", "desktop.window-content", "act.click"),
        ("ui.stepper", "desktop.button-group", "act.click"),
        ("ui.badge", "desktop.label", ""),
        ("ui.infobar", "desktop.toolbar", ""),
        ("ui.alert", "desktop.dialog", ""),
        ("ui.message-box", "desktop.dialog", ""),
        ("ui.confirmation-dialog", "desktop.dialog", ""),
        ("ui.file-dialog", "ui.file-chooser", ""),
        ("ui.print-dialog", "desktop.dialog", ""),
        ("ui.about-dialog", "desktop.dialog", ""),
        ("ui.placeholder", "desktop.label", ""),
        ("ui.caret", "desktop.caret", ""),
        ("ui.command-palette", "desktop.text-field", "act.type"),
        ("ui.details-pane", "desktop.sidebar", ""),
        ("ui.preview-pane", "desktop.sidebar", ""),
        ("ui.thumbnail", "desktop.icon", ""),
        ("ui.empty-state", "desktop.window-content", ""),
    ];
    // sharedAlias reports whether two concepts are named by the same phrase:
    // the bulk vocabulary names the same control twice under two ids ("ui.tab"
    // and "desktop.tab"); linking those as kind and subkind would make the
    // duplicate the more specific answer for a request that names either.
    let shared_alias = |a: &Concept, b: &Concept| -> bool {
        for x in &a.aliases {
            for y in &b.aliases {
                if x.eq_ignore_ascii_case(y) {
                    return true;
                }
            }
        }
        false
    };
    for &(id, parent, afford) in &controls {
        let Some(c) = g.get(id) else {
            continue;
        };
        if !parent.is_empty() && parent != id {
            let skip = match g.get(parent) {
                None => false,
                Some(p) => shared_alias(&c, &p),
            };
            if !skip {
                e(id, parent, REL_IS_A, 0.85, None);
            }
        }
        if !afford.is_empty() {
            e(id, afford, REL_AFFORDS, 0.75, None);
        }
    }

    // The parts every desktop menu, window and tab strip is made of.
    e("ui.tab-bar", "ui.tab", REL_HAS_PART, 0.9, Some(json!({"count": -1, "optional": true})));
    e("ui.tab-bar", "rel.top", REL_LOCATED, 0.8, Some(json!({"of": "ui.tab-bar"})));
    e("ui.menu-bar", "desktop.menu", REL_HAS_PART, 0.5, Some(json!({"optional": true, "count": -1})));
    e("ui.scroll-thumb", "desktop.scrollbar", REL_LOCATED, 0.9, Some(json!({"of": "desktop.scrollbar"})));
    e("desktop.scrollbar", "rel.right", REL_LOCATED, 0.7, Some(json!({"of": C_WINDOW})));
    e("desktop.scrollbar", "act.scroll", REL_AFFORDS, 0.85, None);
    e("desktop.scrollbar", "change", REL_EXPECT, 0.8, Some(json!({"after": ["act.scroll", "act.drag"], "minMs": 50, "maxMs": 1500, "spatial": "content-changed"})));
    e("desktop.scrollbar", "state.scrolled", REL_HAS_STATE, 0.6, None);

    // What clicking a menu entry does and what the menu expects.
    e("desktop.menu", "act.close", REL_AFFORDS, 0.85, None);
    e("desktop.menu-entry", "act.click", REL_AFFORDS, 0.95, None);
    e("desktop.menu-entry", "act.open", REL_AFFORDS, 0.9, None);
    e("desktop.menu-entry", "desktop.menu", REL_LOCATED, 0.8, Some(json!({"of": "desktop.menu"})));
    // A submenu is opened from its entry (a submenu with no verb said is
    // opened, never closed) and lives inside the menu that owns it.
    e("ui.submenu", "act.open", REL_AFFORDS, 0.95, None);

    // A dialog is a window with a message and buttons: the buttons are the
    // dialog's parts and the dialog is a window, so what a window affords
    // (moving, closing) it affords too.

    // A dialog is a window with a message and buttons: the buttons are the
    // dialog's parts and the dialog is a window, so what a window affords
    // (moving, closing) it affords too.
    for d in [
        "desktop.dialog",
        "ui.message-box",
        "ui.modal",
        "ui.file-chooser",
        "ui.wizard",
        "ui.confirmation-dialog",
    ] {
        if !has(g, d) {
            continue;
        }
        e(d, C_WINDOW, REL_IS_A, 0.8, None);
        e(
            d,
            "desktop.window-content",
            REL_HAS_PART,
            0.8,
            Some(json!({"optional": true})),
        );
    }
    e("ui.message-box", "desktop.entry.ok", REL_HAS_PART, 0.85, Some(json!({"optional": true})));
    e("ui.message-box", "desktop.entry.cancel", REL_HAS_PART, 0.7, Some(json!({"optional": true})));
    e("ui.confirmation-dialog", "desktop.entry.ok", REL_HAS_PART, 0.85, Some(json!({"optional": true})));
    e("ui.confirmation-dialog", "desktop.entry.cancel", REL_HAS_PART, 0.85, Some(json!({"optional": true})));

    // Dialogs that report an error, and the tooltip that appears on hover.
    addc("desktop.error-dialog", "error dialog", "a dialog that reports a failure, with a message and an OK/Close button", KIND_DESKTOP, &[aliases(["error dialog", "error message dialog", "failure dialog"])]);
    e("desktop.error-dialog", "ui.message-box", REL_IS_A, 0.95, None);
    e("desktop.error-dialog", "desktop.entry.ok", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("desktop.error-dialog", "desktop.entry.cancel", REL_HAS_PART, 0.6, Some(json!({"optional": true})));
    e("desktop.error-dialog", "code.error", REL_SHOWS, 0.8, None);
    e("desktop.error-dialog", "act.close", REL_AFFORDS, 0.8, None);

    // The window controls: a window header has them on the right, and each
    // button acts on the window through the window manager.
    e(C_WINDOW, "desktop.window-header", REL_HAS_PART, 0.85, Some(json!({"optional": true, "hard": true, "note": "most windows have a header; a frameless one does not"})));
    e("desktop.window-button.minimize", C_WINDOW, REL_CAUSES, 0.9, None);
    e("desktop.window-button.maximize", C_WINDOW, REL_CAUSES, 0.9, None);

    // Settings pages: the desktop's own settings window shows a sidebar of
    // sections and a page of setting rows; a search field filters them.
    addc("desktop.setting-row", "setting row", "one row of a settings page: a label and a control (a switch, a dropdown, a field)", KIND_DESKTOP, &[]);
    e("desktop.setting-row", C_LABEL, REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("desktop.setting-row", "act.click", REL_AFFORDS, 0.8, None);
    e("desktop.settings", "desktop.sidebar", REL_HAS_PART, 0.7, Some(json!({"optional": true})));
    e("desktop.settings", "desktop.setting-row", REL_HAS_PART, 0.8, Some(json!({"optional": true, "count": -1})));
    e("desktop.settings", "desktop.text-field", REL_HAS_PART, 0.6, Some(json!({"optional": true})));

    // A notification: appears at a screen edge, puts itself away.
    e("desktop.notification", "state.visible", REL_HAS_STATE, 0.7, None);
    e("desktop.notification", "rel.top-right", REL_LOCATED, 0.4, Some(json!({"of": "display"})));
    e("desktop.notification", "act.close", REL_AFFORDS, 0.6, None);

    // The clipboard: the common bridge between two programs (copy in one,
    // paste in another).
    addc("desktop.clipboard", "clipboard", "the shared place copied text and files wait in until pasted", KIND_DESKTOP, &[aliases(["clipboard", "system clipboard", "copy buffer"])]);
    e("desktop.clipboard", "information", REL_IS_A, 0.9, None);
    e("desktop.clipboard", "act.copy", REL_CAUSES, 0.95, None);
    e("act.copy", "desktop.clipboard", REL_EXPECT, 0.9, Some(json!({"after": ["act.copy"], "minMs": 0, "maxMs": 1000})));
    e("act.paste", "desktop.clipboard", REL_REQUIRES, 0.9, Some(json!({"optional": true})));
    e("desktop.text-field", "act.paste", REL_AFFORDS, 0.85, None);
    e("desktop.text-field", "act.copy", REL_AFFORDS, 0.8, None);

    // A drag and drop: what is dragged lands where released.
    addc("desktop.drag-drop", "drag and drop", "pressing on something, moving the pointer and releasing it somewhere else", KIND_ABSTRACT, &[aliases(["drag and drop", "drag drop", "drag and release"])]);
    e("desktop.drag-drop", "act.drag", REL_IS_A, 0.95, None);
    e("desktop.drag-drop", "state.selected", REL_REQUIRES, 0.4, Some(json!({"optional": true})));
    e("desktop.drag-drop", "change", REL_CAUSES, 0.95, None);

    // Menus: a submenu opens from an entry; a menu closes on Escape or a click
    // outside; the menu itself is a transient surface over the window.
    e("desktop.menu", "desktop.window", REL_COVERS, 0.6, None);
    e("desktop.menu", "state.visible", REL_HAS_STATE, 0.8, None);
    e("desktop.menu-entry", "desktop.menu", REL_IS_A, 0.6, None);

    // What the user does most: open and close windows and programs.
    e("desktop.window", "act.maximize", REL_AFFORDS, 0.85, None);
    e("desktop.window", "act.minimize", REL_AFFORDS, 0.85, None);
    e("desktop.window", "act.close", REL_AFFORDS, 0.9, None);
    e("desktop.window", "act.move", REL_AFFORDS, 0.8, None);
    e("desktop.window", "act.resize", REL_AFFORDS, 0.85, None);
    e("desktop.window", "act.drag", REL_AFFORDS, 0.8, None);

    e("desktop.window", "state.focused", REL_HAS_STATE, 0.6, None);

    // ---- Reading the browser's chrome and a page's links ----------------------
    // The browser's own chrome is read from the pixels of a browser window:
    // the tab strip (its tabs and the new-tab button at its right end), the
    // address bar — whose text is the site shown — and the page under them.

    // ---- Reading the browser's chrome and a page's links ----------------------
    // The browser's own chrome is read from the pixels of a browser window:
    // the tab strip (its tabs and the new-tab button at its right end), the
    // address bar — whose text is the site shown — and the page under them.
    for id in [
        "browser.tab-bar",
        "browser.tab",
        "browser.tab-new-button",
        "browser.url-bar",
        "web.site",
        "web.page",
        "browser.viewport",
    ] {
        if has(g, id) {
            with_concept(g, id, |c| {
                if !list_contains(&c.probers, "pixel.browser") {
                    c.probers.push("pixel.browser".into());
                }
            });
        }
    }
    // The links, buttons and text rows of a page are read from its text lines.
    for id in ["web.page.link", "web.page.button", "web.page.text-block"] {
        if has(g, id) {
            with_concept(g, id, |c| {
                if !list_contains(&c.probers, "pixel.page-text") {
                    c.probers.push("pixel.page-text".into());
                }
            });
        }
    }

    // Opening a site in the browser that is open is done the way a person
    // does it: the address bar focused (Ctrl+L), the address typed and Enter
    // pressed. The page loads in the tab shown, so the browser's history
    // keeps it (going back returns to the page before); a request that asks
    // for a new tab opens one first (Ctrl+T). The way acts on the address
    // bar (the site is shown there now), which is where the address is
    // written.
    e("act.open", "act.type", REL_MEANS, 0.9, Some(json!({ "scope": "web.site", "target": "browser.url-bar", "text": "{url}", "enter": true, "keys": ["ctrl+l"], "note": "the address bar focused, the address typed and Enter pressed — as a person does", })));
    // The browser's own tabs and history: a new tab (Ctrl+T) adds a tab to
    // the strip and shows the new tab page, and going back / forward (Alt+←
    // / Alt+→) shows another page in the tab. What the screen shows then is
    // the change inside the browser window.
    e("desktop.web-browser", "browser.tab", REL_EXPECT, 0.8, Some(json!({ "after": ["act.new-tab", "act.back", "act.forward"], "minMs": 150, "maxMs": 6000, "spatial": "browser-changed", "note": "a new tab appears in the tab strip (the new tab page); back and forward show the previous/next page in the tab", })));
    // Downloading from a page: clicking the link that downloads the file.
    e("act.download", "act.click", REL_MEANS, 0.9, Some(json!({"scope": "web.page.link", "note": "click the link that downloads the file"})));
    e("web.page.link", "file", REL_CAUSES, 0.8, Some(json!({"note": "a link that downloads makes a file exist here"})));

    // ---- Software releases: stable, long-term support, mainline ---------------
    // Which release of a program is out is a general idea: a channel (stable,
    // long-term support, mainline, release candidate) and a version number.
    // The words are also what the letter reader corrects a page's release list
    // with ("stable:" on a release page).
    addc("release.channel", "release channel", "a track of releases: stable, long-term support (LTS), mainline, release candidate", KIND_ABSTRACT, &[aliases(["release channel", "release track", "release branch", "release line"])]);
    addc("release.stable", "stable release", "a release meant for general use: the stable channel", KIND_ABSTRACT, &[aliases(["stable", "stable release", "stable channel", "stable version", "production release"])]);
    addc("release.lts", "long-term support release", "a release maintained for years: the LTS / longterm channel", KIND_ABSTRACT, &[aliases(["lts", "long-term support", "long term support", "longterm", "long-term", "long term"])]);
    addc("release.mainline", "mainline release", "the newest development release line", KIND_ABSTRACT, &[aliases(["mainline", "main line", "development release"])]);
    addc("release.rc", "release candidate", "a release candidate: nearly final, for testing", KIND_ABSTRACT, &[aliases(["release candidate", "rc", "pre-release", "prerelease"])]);
    addc("release.beta", "beta release", "a test release before the final one", KIND_ABSTRACT, &[aliases(["beta", "beta release"])]);
    addc("release.nightly", "nightly build", "a build made from the latest code every night", KIND_ABSTRACT, &[aliases(["nightly", "nightly build", "daily build"])]);

    for id in [
        "release.stable",
        "release.lts",
        "release.mainline",
        "release.rc",
        "release.beta",
        "release.nightly",
    ] {
        e(id, "release.channel", REL_IS_A, 0.9, None);
    }
    e("release.channel", "information", REL_IS_A, 0.85, None);
    e("release.channel", "number", REL_HAS_PART, 0.4, Some(json!({"optional": true, "note": "the version number of the release"})));

    for (from, to, rel, p, meta) in pending.into_inner() {
        if !has(g, &from) || !has(g, &to) {
            continue;
        }
        add_edge(g, &from, &to, &rel, p, meta);
    }
}

/// metaGone is a small helper for "after this action the concept is gone".
pub fn meta_gone<A: AsF64, B: AsF64>(after: &str, min_ms: A, max_ms: B) -> Value {
    json!({"after": [after], "minMs": json_num(min_ms.as_f64()), "maxMs": json_num(max_ms.as_f64()), "gone": true})
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page told about by the seed knows the elements a page can have, and
    /// they are page elements that afford a click (Go `TestSeedKnowsPageElements`).
    #[test]
    fn seed_knows_page_elements() {
        let g = seed_graph();
        for id in [
            "web.page.element",
            "web.page.button",
            "web.page.input",
            "web.page.text-block",
            "web.page.link",
            "web.page.image",
        ] {
            assert!(has(&g, id), "concept {id:?} missing");
        }
        for id in ["web.page.button", "web.page.input", "web.page.text-block", "web.page.link"] {
            assert!(g.is_a(id, "web.page.element"), "{id:?} is not a page element");
            assert!(!g.out(id, REL_AFFORDS).is_empty(), "{id:?} affords nothing");
        }
        assert!(g.is_a("web.page.button", "desktop.button"), "a page button is not a button");
    }
}
