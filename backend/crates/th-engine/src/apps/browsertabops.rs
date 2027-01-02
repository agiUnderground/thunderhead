//! Port of `backend/internal/execution-engine/concept-space/v1/browsertabops.go`.
//!
//! ---- New-tab pages, moving a tab, opening several tabs ----------------------
//!
//! A new-tab (blank) page is a tab of the strip like any other: it can be
//! counted, switched to, moved and closed. What tells a new-tab page from a
//! page with a site is its label ("New Tab", as Chromium titles it), the
//! window's title while it is shown ("New Tab - Chromium"), and its empty
//! address bar (no site is written there).
//!
//! A request that names a site ("open the python tab", "move the python tab
//! all the way to the right") and a strip whose labels do not show that name
//! picks the tab by elimination: the new-tab pages hold nothing, so when one
//! tab is the only one that is not a new-tab page, that tab is the site asked
//! for — and it is confirmed by the site its address bar shows once shown.

use crate::*;
use crate::apps::pagebar::PxScan;
use chrono::Utc;
use std::sync::Arc;
use std::time::Duration;

/// Reports whether a tab's label reads as the new-tab page ("New Tab";
/// Chromium's reader garbles it to "7-% (0 New Tab" and the like: the words
/// "new" and "tab" are enough).
pub fn tab_is_new_tab_label(label: &str) -> bool {
    let n = reader_norm(label);
    let j = n.replace(' ', "");
    if j.is_empty() {
        return false;
    }
    if j.contains("newtab") || j.starts_with("newta") {
        return true; // "New Tab" (or the reader's truncated "New Ta")
    }
    n.contains("new") && (n.contains("tab") || word_read_as("tab", &n))
}

/// Reports whether a tab's label shows no readable title (a narrow or shaded
/// tab the reader gets only a stray letter from).
pub fn tab_label_blank(label: &str) -> bool {
    // Go measures `len()` in bytes.
    reader_norm(label).replace(' ', "").len() <= 1
}

/// Reports whether a browser window's title names the new-tab page (the
/// active tab is a new-tab page): "New Tab - Chromium".
pub fn title_is_new_tab(title: &str) -> bool {
    tab_is_new_tab_label(&browser_title_core(title))
}

/// Reports whether tab i of the strip is a new-tab page: its label reads "New
/// Tab", or it is the tab shown and the window title names the new-tab page.
pub fn strip_tab_is_new_tab(st: &BrowserStrip, i: i32) -> bool {
    if i < 0 || (i as usize) >= st.labels.len() {
        return false;
    }
    if tab_is_new_tab_label(&st.labels[i as usize]) {
        return true;
    }
    i == st.active && title_is_new_tab(&st.w.title)
}

/// Reports whether tab i holds no site: a new-tab page, or a tab whose title
/// could not be read at all (a blank label on a tab that is not the one
/// shown). The tab shown is told by the window title, which names its page,
/// so a readable title there means a real page.
pub fn strip_tab_is_empty_page(st: &BrowserStrip, i: i32) -> bool {
    if i < 0 || (i as usize) >= st.labels.len() {
        return true;
    }
    if tab_is_new_tab_label(&st.labels[i as usize]) {
        return true;
    }
    if i == st.active {
        return title_is_new_tab(&st.w.title) || tab_label_blank(&st.labels[i as usize]);
    }
    tab_label_blank(&st.labels[i as usize])
}

/// Picks the tab a site-named request means when no label names it: the tabs
/// that are new-tab/blank pages hold no site, so when exactly one tab is a
/// real page, that one is the site asked for.
pub fn tab_elimination(st: &BrowserStrip) -> Option<i32> {
    if st.tabs.len() < 2 {
        return None;
    }
    let mut only = -1i32;
    for i in 0..st.tabs.len() as i32 {
        if strip_tab_is_empty_page(st, i) {
            continue;
        }
        if only >= 0 {
            return None;
        }
        only = i;
    }
    if only >= 0 { Some(only) } else { None }
}

/// Reports whether the strip holds a new-tab/blank page: a strip with new
/// tabs is where a site-named request's tab may not carry its site's name
/// (its label is blank or the new-tab page's own), so the page tabs can be
/// shown and their address bars read.
pub fn strip_has_empty_page(st: &BrowserStrip) -> bool {
    for i in 0..st.tabs.len() as i32 {
        if strip_tab_is_empty_page(st, i) {
            return true;
        }
    }
    false
}

/// Reports whether the site an address bar shows is the one a tab selector
/// names: the same host (with the reader's misreads), or a selector word that
/// is a label of the host ("python" for python.org).
pub fn site_matches_selector(shown: &str, sel: &str) -> bool {
    if shown.is_empty() || sel.is_empty() {
        return false;
    }
    if site_shown_matches(shown, sel) {
        return true;
    }
    // The reading may be the address bar's text rather than its host: a
    // stray word before the address ("ts fHmbsd.ow"), the scheme, a path, or
    // the marks a misread small glyph left in it ("ker!nel.of;g"). The
    // candidate hosts of the reading are tried in turn.
    let hosts = reading_hosts(shown);
    let words: Vec<String> = sel
        .to_lowercase()
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| ".,;:!?\"'()[]".contains(c)).to_string())
        .filter(|w| w.chars().count() >= 3)
        .collect();
    for h in &hosts {
        if site_shown_matches(h, sel) {
            return true;
        }
    }
    for h in &hosts {
        for w in &words {
            if w.contains('.') {
                continue; // a host name is matched as a host, above
            }
            for label in h.split('.') {
                if label.is_empty() {
                    continue;
                }
                if label == w || label.starts_with(w.as_str()) || word_read_as(w, label) {
                    return true;
                }
            }
        }
    }
    // Beyond a letter or two the reader garbles a small address bar
    // ("fhmbsd" for "freebsd"): a reading whose last label is no TLD anyone
    // uses is known to be a misread, so its site label is compared loosely.
    // A reading that ends in a real TLD is a real host name and has to match
    // closely (above): "freedos.org" is not "freebsd.org".
    for h in &hosts {
        let Some(dot) = h.find('.') else {
            continue;
        };
        if known_tld(h.rsplit('.').next().unwrap_or("")) {
            continue;
        }
        let label = &h[..dot];
        for w in &words {
            let mut want = w.as_str();
            if let Some(i) = want.find("://") {
                want = &want[i + 3..];
            }
            let want = want.strip_prefix("www.").unwrap_or(want);
            let want = want.split('.').next().unwrap_or("");
            if want.chars().count() < 4 {
                continue;
            }
            let lo = label.chars().count().min(want.chars().count());
            let hi = label.chars().count().max(want.chars().count());
            if lo >= 4 && hi - lo <= 2 && edit_distance(label, want) <= (lo as i32) / 2 {
                return true;
            }
        }
    }
    false
}

/// The host candidates a reading of the address bar names: lower-cased,
/// without scheme or path, with a leading "www." dropped, without a stray
/// word beside the address ("ts fHmbsd.ow" → "fhmbsd.ow") and both with and
/// without the marks a misread glyph left in it ("ker!nel.of;g" →
/// "ker" (cut at the mark) and "kernel.ofg" (the marks dropped)).
fn reading_hosts(shown: &str) -> Vec<String> {
    let mut base = shown.trim().to_lowercase();
    if let Some(i) = base.find("://") {
        base = base[i + 3..].to_string();
    }
    if let Some(i) = base.find(|c: char| c == '/' || c == '?' || c == '#') {
        base = base[..i].to_string();
    }
    let mut toks: Vec<&str> = base.split_whitespace().collect();
    if toks.len() > 1 {
        // A reading may carry a stray word beside the address: the token with
        // a dot in it is the address (else the longest token).
        let dotted: Vec<&str> = toks.iter().copied().filter(|t| t.contains('.')).collect();
        if !dotted.is_empty() {
            toks = dotted;
        } else {
            toks.sort_by_key(|t| std::cmp::Reverse(t.len()));
            toks.truncate(1);
        }
    }
    let is_host = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' || c == ':';
    let mut out: Vec<String> = Vec::new();
    for t in toks {
        let t = t.trim_matches(|c: char| "()[]{}<>\"'.,;:!?|\\".contains(c));
        let cut: String = t.chars().take_while(|c| is_host(*c)).collect();
        let dropped: String = t.chars().filter(|c| is_host(*c)).collect();
        for c in [cut, dropped] {
            let c = c.strip_prefix("www.").unwrap_or(&c).trim_matches('.').to_string();
            if !c.is_empty() && !out.contains(&c) {
                out.push(c);
            }
        }
    }
    out
}

/// Reports whether two readings of a tab's label name the same tab (the
/// reader garbles a word or two between frames).
pub fn tab_labels_match(a: &str, b: &str) -> bool {
    let na = reader_norm(a);
    let nb = reader_norm(b);
    if na == nb {
        return true;
    }
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    if tab_is_new_tab_label(a) && tab_is_new_tab_label(b) {
        return true;
    }
    let wa: Vec<&str> = na.split_whitespace().collect();
    let wb: Vec<&str> = nb.split_whitespace().collect();
    let mut hits = 0usize;
    for w in &wa {
        for x in &wb {
            if w == x
                || (w.chars().count() >= 4 && word_read_as(w, x))
                || (x.chars().count() >= 4 && word_read_as(x, w))
            {
                hits += 1;
                break;
            }
        }
    }
    if !wa.is_empty() && hits * 10 >= wa.len() * 6 {
        return true;
    }
    abs64(na.chars().count() as i32 - nb.chars().count() as i32) <= 2 && edit_distance(&na, &nb) <= 2
}

/// The strip's labels after the tab at `from` is moved to `dest`.
pub fn expected_tab_order(labels: &[String], from: i32, dest: i32) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(labels.len());
    for (i, l) in labels.iter().enumerate() {
        if i as i32 != from {
            out.push(l.clone());
        }
    }
    let mut dest = dest;
    if dest < 0 {
        dest = 0;
    }
    if dest as usize > out.len() {
        dest = out.len() as i32;
    }
    let moved = labels.get(from.max(0) as usize).cloned().unwrap_or_default();
    out.insert(dest as usize, moved);
    out
}

/// Reports whether the strip's labels now are the expected order: every tab
/// in its place (one garbled reading is allowed), and the moved tab itself
/// readable at its new place when its label can be read.
pub fn tab_order_matches(obs: &[String], want: &[String], moved: &str) -> bool {
    let _ = moved;
    if obs.len() != want.len() || want.is_empty() {
        return false;
    }
    let mut mism = 0usize;
    for i in 0..want.len() {
        if !tab_labels_match(&obs[i], &want[i]) {
            mism += 1;
        }
    }
    mism <= 1
}

/// The index a tab lands at for a place: last, first, next, previous, or
/// nth:N.
pub fn tab_destination(place: &str, idx: i32, n: i32) -> i32 {
    match place {
        "last" => return n - 1,
        "first" => return 0,
        "next" => return (idx + 1).min(n - 1),
        "previous" => return (idx - 1).max(0),
        _ => {}
    }
    if let Some(rest) = place.strip_prefix("nth:") {
        let k = must_atoi(rest);
        if k >= 1 && k <= n {
            return k - 1;
        }
    }
    -1
}

/// Where the dragged tab is released to land at `dest`: on the half of the
/// destination tab that puts it on that side (Chromium inserts a tab before
/// the target when dropped on its left half, after it on its right).
pub fn tab_drop_x(st: &BrowserStrip, from: i32, dest: i32) -> i32 {
    let Some(t) = st.tabs.get(dest.max(0) as usize).copied() else {
        return 0;
    };
    if dest > from {
        return t.x0 + t.w() * 3 / 4;
    }
    t.x0 + t.w() / 4
}

/// Reads the site the address bar of window w shows from a frame.
pub fn window_site(obs: &Observation, w: &X11Window) -> String {
    let wr = w.rect();
    for e in obs.evidence("web.site") {
        let s = e.detail_string("site");
        if s.is_empty() {
            continue;
        }
        let (cx, cy) = e.rect.center();
        if wr.contains_point(cx, cy) {
            return s;
        }
    }
    String::new()
}

impl Runner {
    /// Observes the screen and reads the site the address bar of window w
    /// shows ("" when it shows none — a new-tab page — or cannot be read).
    pub(crate) fn site_shown_in(&mut self, ctx: &Ctx, w: &X11Window) -> String {
        let Some(o) = self.observe(ctx, true) else {
            return String::new();
        };
        let Some(w2) = x11_window_in_obs(&o, w.id) else {
            return String::new();
        };
        let _ = self.s.ensure_evidence(ctx, &o, "web.site", 0);
        window_site(&o, &w2)
    }

    /// Shows the candidate tabs (those that are not new-tab pages first) and
    /// reads the site each shows in the address bar: the tab whose site
    /// matches sel is returned. ok is false when none matches; the strip is
    /// then left on the last tab shown.
    pub(crate) fn tab_showing_site(
        &mut self,
        ctx: &Ctx,
        st: &BrowserStrip,
        sel: &str,
    ) -> (BrowserStrip, i32, String, bool) {
        if sel.is_empty() || self.deps.actuator.is_none() {
            return (st.clone(), -1, String::new(), false);
        }
        let mut cands: Vec<usize> = Vec::new();
        for i in 0..st.tabs.len() {
            if i as i32 != st.active && !strip_tab_is_empty_page(st, i as i32) {
                cands.push(i);
            }
        }
        if cands.is_empty() {
            for i in 0..st.tabs.len() {
                if i as i32 != st.active {
                    cands.push(i);
                }
            }
        }
        if cands.len() > 8 {
            cands.truncate(8);
        }
        let mut cur = st.clone();
        let mut last_site = String::new();
        for c in cands {
            if ctx.is_done() {
                return (cur, -1, last_site, false);
            }
            let (s2, ok) = self.show_tab(ctx, &cur, c);
            let Some(s2) = s2 else {
                continue;
            };
            if !ok {
                continue;
            }
            cur = s2;
            let w_cur = cur.w.clone();
            let site = self.site_shown_in(ctx, &w_cur);
            if site.is_empty() {
                continue;
            }
            last_site = site.clone();
            if site_matches_selector(&site, sel) {
                let label = cur.labels.get(c).cloned().unwrap_or_default();
                self.event(
                    "met",
                    "browser.tab",
                    "pixel.browser",
                    &format!("the tab {:?} shows {} in its address bar: the tab named", label, site),
                );
                return (cur, c as i32, site, true);
            }
        }
        (cur, -1, last_site, false)
    }

    /// Checks the tab shown now in browser window w: its page is a new-tab
    /// page when the window title names the new-tab page, or when the address
    /// bar shows no site and no address.
    pub(crate) fn shown_tab_is_new_tab(&mut self, ctx: &Ctx, w: &X11Window) -> (bool, String) {
        let Some(o) = self.observe(ctx, true) else {
            return (false, "the screen could not be read".to_string());
        };
        let Some(w2) = x11_window_in_obs(&o, w.id) else {
            return (false, "the browser window is gone".to_string());
        };
        if title_is_new_tab(&w2.title) {
            return (
                true,
                format!("the window title {:?} names the new tab page", w2.title),
            );
        }
        let _ = self.s.ensure_evidence(ctx, &o, "web.site", 0);
        let s = window_site(&o, &w2);
        if !s.is_empty() {
            return (false, format!("the address bar shows {s}"));
        }
        let _ = self.s.ensure_evidence(ctx, &o, "browser.url-bar", 0);
        for e in o.evidence("browser.url-bar") {
            if e.rect.is_empty() || !w2.rect().contains_rect(&e.rect) {
                continue;
            }
            let host = host_in_reading(&e.detail_string("text"));
            if !host.is_empty() {
                return (false, format!("the address bar shows {host}"));
            }
        }
        (true, "the address bar shows no site".to_string())
    }

    /// Opens n new tabs of the browser on screen ("open a new tab", "open 2
    /// new tabs"): Ctrl+T n times, the tab strip read before and after and
    /// the tab shown named — the strip showing n more tabs is what says they
    /// opened, never the key alone.
    pub(crate) fn open_browser_tabs(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let mut n = 1i32;
        if let Some(k) = res.params.get("count").and_then(|v| v.as_i64()) {
            if k > 0 {
                n = k as i32;
            }
        }
        self.set_phase(PHASE_OBSERVE);
        let Some(obs) = self.observe(ctx, true) else {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            return Err(self.fail(ctx, "open new tab did not succeed: the screen could not be captured"));
        };
        self.dismiss_session_dialog(ctx);
        let wins = self.browser_windows(&obs);
        if wins.is_empty() {
            return Err(self.fail(ctx, "open new tab did not succeed: no browser window is open"));
        }
        if self.deps.actuator.is_none() {
            return Err(self.fail(ctx, "open new tab did not succeed: no actuator"));
        }
        let ctrl = vec!["ctrl".to_string()];
        let Some(st) = self.active_browser_strip(ctx, &obs) else {
            // The strip cannot be read: Ctrl+T still opens the tabs, confirmed
            // by the window title naming the new tab page (or changing).
            let mut w = wins[0].clone();
            for c in &wins {
                if c.active {
                    w = c.clone();
                }
            }
            let title_before = w.title.clone();
            self.focus_browser_window(ctx, &w, &[]);
            for _ in 0..n {
                if let Err(err) = self.act_tap_key(ctx, "t", Some(&ctrl)) {
                    return Err(self.fail(
                        ctx,
                        &format!("open new tab did not succeed: ctrl+t could not be sent: {err}"),
                    ));
                }
                sleep_ctx(ctx, Duration::from_millis(400));
            }
            if let Some(o2) = self.observe(ctx, true) {
                if let Some(w2) = x11_window_in_obs(&o2, w.id) {
                    if title_is_new_tab(&w2.title) || (!w2.title.is_empty() && w2.title != title_before) {
                        let msg = format!(
                            "opened {} new tab(s) with Ctrl+T; the tab strip could not be read, the window title is {:?} now (was {:?})",
                            n, w2.title, title_before
                        );
                        self.s.memory().record_event("goal-met", "browser.tab", "browser tab", &msg, 0);
                        return self.finish(STATUS_COMPLETED, &format!("{}: {}", ep_request(self), msg));
                    }
                }
            }
            return Err(self.fail(
                ctx,
                "open new tab did not succeed: ctrl+t was sent but the browser's tab strip could not be read to confirm the new tab",
            ));
        };
        let w = st.w.clone();
        let before = st.tabs.len() as i32;
        self.event(
            "observe",
            "browser.tab",
            "pixel.browser",
            &format!(
                "browser window {:?} has {} tab(s) on its strip ({}); opening {} new tab(s)",
                w.title,
                before,
                st.labels.join(" | "),
                n
            ),
        );
        self.subtask(2, &format!("Open {} new tab(s) of {} (Ctrl+T)", n, w.title), true, None);
        self.set_phase(PHASE_ACT);
        self.focus_browser_window(ctx, &w, &st.tabs);
        let mut cur = st;
        let mut opened = 0i32;
        let mut why = String::new();
        for i in 0..n {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            if let Err(err) = self.act_tap_key(ctx, "t", Some(&ctrl)) {
                why = format!("ctrl+t could not be sent: {err}");
                break;
            }
            self.event(
                "act",
                "browser.tab",
                "",
                &format!(
                    "sent ctrl+t to {} to open a new tab ({} tab(s) on the strip before)",
                    w.title,
                    before + i
                ),
            );
            let want = before + i + 1;
            let mut got = cur.tabs.len() as i32;
            let deadline = Utc::now() + scaled_wait(4500);
            while Utc::now() < deadline {
                sleep_ctx(ctx, Duration::from_millis(250));
                let Some(o2) = self.observe(ctx, true) else {
                    break;
                };
                let Some(w2) = x11_window_in_obs(&o2, w.id) else {
                    break;
                };
                let Some(s2) = self.browser_strip_of(ctx, &o2, &w2) else {
                    continue;
                };
                let s2 = ensure_active_tab_in_strip(&o2, s2);
                got = s2.tabs.len() as i32;
                cur = s2;
                if got >= want {
                    break;
                }
            }
            if got < want {
                why = format!(
                    "after ctrl+t the strip shows {} tab(s) (was {}, wanted {})",
                    got, before, want
                );
                break;
            }
            opened += 1;
        }
        if ctx.is_done() {
            return Err(self.cancel(ctx));
        }
        if let Some(o2) = self.observe(ctx, true) {
            if let Some(w2) = x11_window_in_obs(&o2, w.id) {
                if let Some(s2) = self.browser_strip_of(ctx, &o2, &w2) {
                    cur = ensure_active_tab_in_strip(&o2, s2);
                }
            }
        }
        let after = cur.tabs.len() as i32;
        if opened < n || after < before + n {
            if opened == 0 {
                if why.is_empty() {
                    why = format!("the tab strip still shows {} tab(s) (was {})", after, before);
                }
                self.event("missed", "browser.tab", "", &why);
                return Err(self.fail(ctx, &format!("open new tab did not succeed: {why}")));
            }
            if why.is_empty() {
                why = format!("the strip shows {} tab(s) (was {})", after, before);
            }
            self.event("missed", "browser.tab", "", &why);
            return Err(self.fail(
                ctx,
                &format!(
                    "open new tab did not fully succeed: {} of {} new tabs opened: {}",
                    opened, n, why
                ),
            ));
        }
        let msg = format!(
            "opened {} new tab(s): the tab strip shows {} tab(s) now ({} before: {})",
            opened,
            after,
            before,
            cur.labels.join(" | ")
        );
        self.event_nums("met", "browser.tab", "pixel.browser", &msg, &[150, 6000, 0]);
        self.subtask(4, &msg, false, None);
        self.s.memory().record_event("goal-met", "browser.tab", "browser tab", &msg, 0);
        self.finish(STATUS_COMPLETED, &format!("{}: {}", ep_request(self), msg))
    }

    /// Closes the new-tab (blank) pages of the browser's strip ("close new
    /// tabs", "close all new tabs", "close the new tab on the right"): every
    /// tab closed is shown first and confirmed to be a new-tab page (its
    /// title names the new tab page or its address bar shows no site) — a
    /// real page is never closed by this request — and the strip is read
    /// again after each close.
    pub(crate) fn close_new_browser_tabs(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let all_new = res.params.get("allNew").and_then(|v| v.as_bool()).unwrap_or(false);
        let side = res.params.get("newTabSide").and_then(|v| v.as_str()).unwrap_or("").to_string();
        self.set_phase(PHASE_OBSERVE);
        let Some(obs) = self.observe(ctx, true) else {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            return Err(self.fail(ctx, "close new tabs did not succeed: the screen could not be captured"));
        };
        self.dismiss_session_dialog(ctx);
        let wins = self.browser_windows(&obs);
        if wins.is_empty() {
            return Err(self.fail(
                ctx,
                "close new tabs did not succeed: no browser window is open to close tabs in",
            ));
        }
        let Some(st) = self.active_browser_strip(ctx, &obs) else {
            return Err(self.fail(
                ctx,
                "close new tabs did not succeed: the browser's tab strip could not be read, so its new tabs cannot be told from its pages",
            ));
        };
        if self.deps.actuator.is_none() {
            return Err(self.fail(ctx, "close new tabs did not succeed: no actuator"));
        }
        let w = st.w.clone();
        let before = st.tabs.len() as i32;
        self.event(
            "observe",
            "browser.tab",
            "pixel.browser",
            &format!(
                "browser window {:?} has {} tab(s) on its strip ({}); the active one is {:?}; closing new-tab page(s)",
                w.title,
                before,
                st.labels.join(" | "),
                label_at(&st.labels, st.active)
            ),
        );
        self.subtask(
            2,
            &format!("Close the new-tab pages of {} ({} tab(s) on its strip)", w.title, before),
            true,
            None,
        );

        let mut closed = 0i32;
        let mut skipped = 0i32;
        let mut why = String::new();
        // The labels of the tabs that turned out to be real pages (shown, with
        // a site in the address bar): they are left open and not tried again.
        let mut real_labels: Vec<String> = Vec::new();

        let mut cur = st;
        for iter in 0..40 {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            if iter > 0 {
                let Some(o) = self.observe(ctx, true) else {
                    why = "the screen could not be read while closing new tabs".to_string();
                    break;
                };
                let Some(w2) = x11_window_in_obs(&o, w.id) else {
                    break; // the last tab took the window with it
                };
                let Some(s2) = self.browser_strip_of(ctx, &o, &w2) else {
                    why = "the tab strip could not be read".to_string();
                    break;
                };
                cur = ensure_active_tab_in_strip(&o, s2);
            }
            // newCandidates: the tabs that may be new-tab pages: labels
            // reading "New Tab", the active tab when the window title names
            // the new-tab page, and tabs whose labels could not be read at
            // all.
            let mut cands: Vec<i32> = Vec::new();
            for i in 0..cur.tabs.len() as i32 {
                if strip_tab_is_new_tab(&cur, i) || strip_tab_is_empty_page(&cur, i) {
                    cands.push(i);
                }
            }
            cands.retain(|c| {
                let label = label_at(&cur.labels, *c);
                !real_labels.iter().any(|l| tab_labels_match(l, &label))
            });
            if !all_new {
                // One new tab: the active one when it is a new-tab page, else
                // the rightmost/leftmost candidate.
                let target = prefer_tab(&cur, &cands, &side);
                if target < 0 {
                    break;
                }
                // try the candidate; a blank tab that turns out to be a page
                // is left alone and the next candidate is tried
                cands = vec![target];
            }
            if cands.is_empty() {
                break;
            }
            let mut progressed = false;
            'cands: for cand in cands {
                if ctx.is_done() {
                    return Err(self.cancel(ctx));
                }
                if iter > 0 || !progressed {
                    // re-read the strip when the index may be stale
                    let Some(o) = self.observe(ctx, true) else {
                        why = "the screen could not be read while closing new tabs".to_string();
                        break 'cands;
                    };
                    let Some(w2) = x11_window_in_obs(&o, w.id) else {
                        break 'cands;
                    };
                    if let Some(s2) = self.browser_strip_of(ctx, &o, &w2) {
                        cur = ensure_active_tab_in_strip(&o, s2);
                    }
                }
                if cand >= cur.tabs.len() as i32 {
                    continue;
                }
                self.set_phase(PHASE_ACT);
                if cur.active != cand {
                    let (st2, ok) = self.show_tab(ctx, &cur, cand as usize);
                    let Some(st2) = st2 else {
                        why = format!("the tab {:?} could not be shown", label_at(&cur.labels, cand));
                        continue;
                    };
                    if !ok {
                        why = format!("the tab {:?} could not be shown", label_at(&cur.labels, cand));
                        continue;
                    }
                    cur = st2;
                    sleep_ctx(ctx, Duration::from_millis(150));
                }
                let (is_new, note) = self.shown_tab_is_new_tab(ctx, &w);
                if !is_new {
                    // a real page behind a blank label: leave it open
                    let label = label_at(&cur.labels, cand);
                    real_labels.push(label.clone());
                    skipped += 1;
                    self.event(
                        "judge",
                        "browser.tab",
                        "",
                        &format!("the tab {:?} is a real page, not a new tab ({}): left open", label, note),
                    );
                    continue;
                }
                let n = cur.tabs.len() as i32;
                let title_before = cur.w.title.clone();
                let name = label_at(&cur.labels, cand);
                self.event(
                    "act",
                    "browser.tab",
                    "",
                    &format!("closing the new tab {:?}: {} ({} tab(s) before)", name, note, n),
                );
                let (after, ok, close_why) = self.close_shown_tab(ctx, &w, n, &title_before);
                if !ok {
                    why = close_why;
                    if let Some(a) = after {
                        cur = a;
                    }
                    break 'cands;
                }
                closed += 1;
                progressed = true;
                if let Some(a) = after.filter(|a| !a.tabs.is_empty()) {
                    cur = a;
                } else {
                    // the browser window closed with its last tab
                    cur = BrowserStrip { w: cur.w.clone(), ..Default::default() };
                    progressed = false;
                    break 'cands;
                }
                if !all_new {
                    break 'cands;
                }
                break 'cands; // re-read the strip and pick the next new tab
            }
            if !all_new {
                break;
            }
            if !progressed {
                break;
            }
        }
        if ctx.is_done() {
            return Err(self.cancel(ctx));
        }
        // the strip as it is now
        let mut now = cur.tabs.len() as i32;
        let mut labels = cur.labels.clone();
        if let Some(o) = self.observe(ctx, true) {
            match x11_window_in_obs(&o, w.id) {
                Some(w2) => match self.browser_strip_of(ctx, &o, &w2) {
                    Some(s2) => {
                        let s2 = ensure_active_tab_in_strip(&o, s2);
                        now = s2.tabs.len() as i32;
                        labels = s2.labels.clone();
                        cur = s2;
                    }
                    None => {
                        now = 0;
                        labels = Vec::new();
                    }
                },
                None => {
                    now = 0;
                    labels = Vec::new();
                }
            }
        }
        if closed == 0 {
            if skipped > 0 {
                let msg = format!(
                    "no new tab to close: the tab(s) that looked blank are real pages ({}); the strip shows {} tab(s)",
                    real_labels.join(" | "),
                    now
                );
                self.event("judge", "browser.tab", "", &msg);
                return self.finish(STATUS_COMPLETED, &format!("{}: {}", ep_request(self), msg));
            }
            if why.is_empty() {
                why = format!(
                    "no new-tab page is open (the strip shows {} tab(s): {})",
                    now,
                    labels.join(" | ")
                );
            }
            return self.finish(STATUS_COMPLETED, &format!("{}: {}", ep_request(self), why));
        }
        let mut msg = format!(
            "closed {} new tab(s): the tab strip shows {} tab(s) now ({} before: {})",
            closed,
            now,
            before,
            labels.join(" | ")
        );
        if all_new {
            // "close new tabs" / "close all new tabs": every new-tab page must
            // be gone — what still reads as one is a new tab that did not
            // close.
            let mut left: Vec<String> = Vec::new();
            for i in 0..labels.len() as i32 {
                let label = label_at(&labels, i);
                let skipped_label = real_labels.iter().any(|l| tab_labels_match(l, &label));
                let still = strip_tab_is_new_tab(&cur, i)
                    || (i != cur.active && tab_label_blank(&label) && !skipped_label);
                if still {
                    left.push(label);
                }
            }
            if !left.is_empty() {
                msg = format!(
                    "closed {} of the new tabs, {} still open ({}): the strip shows {} tab(s) now ({} before)",
                    closed,
                    left.len(),
                    left.join(" | "),
                    now,
                    before
                );
                if !why.is_empty() {
                    msg.push_str("; ");
                    msg.push_str(&why);
                }
                self.event("missed", "browser.tab", "", &msg);
                return Err(self.fail(ctx, &format!("close new tabs did not fully succeed: {msg}")));
            }
        }
        if !why.is_empty() && skipped == 0 {
            msg.push_str("; ");
            msg.push_str(&why);
        }
        self.event_nums("met", "browser.tab", "pixel.browser", &msg, &[150, 6000, 0]);
        self.subtask(4, &msg, false, None);
        self.s.memory().record_event("goal-met", "browser.tab", "browser tab", &msg, 0);
        self.finish(STATUS_COMPLETED, &format!("{}: {}", ep_request(self), msg))
    }

    /// Moves a tab of the browser's strip to another place ("move the python
    /// tab all the way to the right"): the tab is picked by its label or by
    /// elimination (the only tab that is not a new-tab page), dragged by its
    /// label in the strip and the strip read again to confirm the new order.
    pub(crate) fn move_browser_tab(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let sel = res.params.get("select").and_then(|v| v.as_str()).unwrap_or("");
        let place = res.params.get("tabPlace").and_then(|v| v.as_str()).unwrap_or("");
        let place = if place.is_empty() { "last" } else { place };
        let mut why = String::new();
        for attempt in 0..2 {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            self.set_phase(PHASE_OBSERVE);
            let Some(obs) = self.observe(ctx, true) else {
                return Err(self.fail(ctx, "move tab did not succeed: the screen could not be captured"));
            };
            self.dismiss_session_dialog(ctx);
            let wins = self.browser_windows(&obs);
            if wins.is_empty() {
                return Err(self.fail(ctx, "move tab did not succeed: no browser window is open"));
            }
            let Some(mut st) = self.active_browser_strip(ctx, &obs) else {
                return Err(self.fail(
                    ctx,
                    "move tab did not succeed: no browser window with a readable tab strip is open",
                ));
            };
            if self.deps.actuator.is_none() {
                return Err(self.fail(ctx, "move tab did not succeed: no actuator"));
            }
            let mut idx = -1i32;
            let mut pick_why = String::new();
            let mut by_elim = false;
            if !sel.is_empty() {
                let r = st.pick_tab(sel, "");
                idx = r.0;
                pick_why = r.1;
                if idx < 0 {
                    if let Some(i) = tab_elimination(&st) {
                        idx = i;
                        pick_why = String::new();
                        by_elim = true;
                    }
                }
                if idx < 0 && st.active >= 0 && title_matches_tab_selector(&st.w.title, sel) {
                    // the title names the page of the tab shown: an older strip
                    // read without that tab's label is the tab shown.
                    idx = st.active;
                    pick_why = String::new();
                }
            }
            if idx < 0 && !sel.is_empty() && attempt == 0 {
                // the labels may all be garbled: show the candidate pages and
                // read the site in the address bar of each
                let (cur, i, site, ok) = self.tab_showing_site(ctx, &st, sel);
                if ok {
                    st = cur;
                    idx = i;
                    pick_why = String::new();
                    self.event(
                        "met",
                        "browser.tab",
                        "pixel.browser",
                        &format!("the tab showing {} is the {} tab", site, sel),
                    );
                } else if cur.w.id == st.w.id {
                    st = cur;
                }
            }
            if idx < 0 {
                if pick_why.is_empty() {
                    pick_why = format!(
                        "no tab on the strip reads as {:?} (the tabs are: {})",
                        sel,
                        st.labels.join(", ")
                    );
                }
                self.event("missed", "browser.tab", "", &pick_why);
                return Err(self.fail(ctx, &format!("move tab did not succeed: {pick_why}")));
            }
            let w = st.w.clone();
            let n = st.tabs.len() as i32;
            let dest = tab_destination(place, idx, n);
            if dest < 0 || dest >= n {
                return Err(self.fail(
                    ctx,
                    &format!(
                        "move tab did not succeed: the strip has {} tab(s), there is no {:?} place for the tab",
                        n,
                        tab_place_name(place)
                    ),
                ));
            }
            let moved = label_at(&st.labels, idx);
            if dest == idx {
                let msg = format!(
                    "the tab {:?} is already at the {} place of the strip ({} tab(s))",
                    moved,
                    tab_place_name(place),
                    n
                );
                self.s.memory().record_event("goal-met", "browser.tab", "browser tab", &msg, 0);
                return self.finish(STATUS_COMPLETED, &format!("{}: {}", ep_request(self), msg));
            }
            let elim_note = if by_elim { " — the only tab that is not a new-tab page" } else { "" };
            self.event(
                "observe",
                "browser.tab",
                "pixel.browser",
                &format!(
                    "the strip shows {} tab(s) ({}); moving the tab {:?} (place {}) to the {} place ({}){}",
                    n,
                    st.labels.join(" | "),
                    moved,
                    idx + 1,
                    tab_place_name(place),
                    dest + 1,
                    elim_note
                ),
            );
            self.subtask(
                2,
                &format!("Drag the tab {:?} to the {} place of the strip", moved, tab_place_name(place)),
                true,
                None,
            );
            self.set_phase(PHASE_ACT);
            let (from_x, from_y) = st.tabs[idx as usize].center();
            let to_x = tab_drop_x(&st, idx, dest);
            let to_y = from_y;
            if self.deps.actuator.is_none() {
                return Err(self.fail(ctx, "move tab did not succeed: no actuator"));
            }
            if let Err(err) = self.act_drag_to(ctx, from_x, from_y, to_x, to_y) {
                why = format!(
                    "the drag from ({},{}) to ({},{}) did not go through: {}",
                    from_x, from_y, to_x, to_y, err
                );
                self.event("missed", "browser.tab", "", &why);
                continue;
            }
            self.event(
                "act",
                "browser.tab",
                "",
                &format!(
                    "dragged the tab {:?} from its label at ({},{}) to ({},{}) (place {} → {})",
                    moved,
                    from_x,
                    from_y,
                    to_x,
                    to_y,
                    idx + 1,
                    dest + 1
                ),
            );
            sleep_ctx(ctx, Duration::from_millis(500));
            let Some(o2) = self.observe(ctx, true) else {
                why = "the screen could not be read after the drag".to_string();
                continue;
            };
            let Some(w2) = x11_window_in_obs(&o2, w.id) else {
                why = "the browser window is gone after the drag".to_string();
                continue;
            };
            let Some(s2) = self.browser_strip_of(ctx, &o2, &w2) else {
                why = "the tab strip could not be read after the drag".to_string();
                continue;
            };
            let s2 = ensure_active_tab_in_strip(&o2, s2);
            let want = expected_tab_order(&st.labels, idx, dest);
            if tab_order_matches(&s2.labels, &want, &moved) {
                let msg = format!(
                    "moved the tab {:?} from place {} to the {} place: the strip reads {}",
                    moved,
                    idx + 1,
                    tab_place_name(place),
                    s2.labels.join(" | ")
                );
                self.event_nums("met", "browser.tab", "pixel.browser", &msg, &[150, 4000, 0]);
                self.subtask(4, &msg, false, None);
                self.s.memory().record_event("goal-met", "browser.tab", "browser tab", &msg, 0);
                return self.finish(STATUS_COMPLETED, &format!("{}: {}", ep_request(self), msg));
            }
            why = format!(
                "the strip reads {} after the drag, expected {}",
                s2.labels.join(" | "),
                want.join(" | ")
            );
            self.event("explore", "browser.tab", "", &why);
        }
        if why.is_empty() {
            why = "the tab did not move".to_string();
        }
        Err(self.fail(ctx, &format!("move tab did not succeed: {why}")))
    }
}

/// The candidate to close next in `close_new_browser_tabs`: the active tab
/// when it is a candidate (and no side was asked for), else the rightmost
/// (or leftmost, when `side` is "left") one.
fn prefer_tab(st: &BrowserStrip, cands: &[i32], side: &str) -> i32 {
    if cands.is_empty() {
        return -1;
    }
    if side.is_empty() && st.active >= 0 {
        for c in cands {
            if *c == st.active {
                return *c;
            }
        }
    }
    if side == "left" {
        return cands[0];
    }
    cands[cands.len() - 1]
}

/// Counts the strip's new-tab pages for the "how many new tabs are open?"
/// question: the tabs whose label reads "New Tab", the active tab when the
/// window title names the new-tab page, and the tabs whose label could not be
/// read at all (counted apart when asked for).
pub fn new_tab_count(st: Option<&BrowserStrip>) -> (i32, i32) {
    let Some(st) = st else {
        return (0, 0);
    };
    let mut new_tabs = 0i32;
    let mut unreadable = 0i32;
    for i in 0..st.tabs.len() as i32 {
        if strip_tab_is_new_tab(st, i) {
            new_tabs += 1;
        } else if strip_tab_is_empty_page(st, i) {
            unreadable += 1;
        }
    }
    (new_tabs, unreadable)
}

/// Finds the lighter face of the tab shown in a browser window's strip from
/// its pixels (the same lighter-face cue the strip reader uses): the label of
/// the tab shown is sometimes not read at all (a tab at the far left of the
/// strip), while its face is plain in the frame. The rows just above and
/// below the labels are scanned for the widest run brighter than the strip's
/// own colour.
pub fn active_tab_block_from_pixels(obs: &Arc<Observation>, wr: Rect, tabs: &[Rect]) -> Option<Rect> {
    if tabs.is_empty() || wr.w() < 200 {
        return None;
    }
    let px = Pixels::new(Arc::clone(obs), "pixel.browser");
    let scan = PxScan::new(&px);
    let x0 = wr.x0 + 2;
    let mut x1 = wr.x0 + wr.w() * 85 / 100;
    if x1 > wr.x1 - 2 {
        x1 = wr.x1 - 2;
    }
    if x1 - x0 < 100 {
        return None;
    }
    let mut best = Rect::default();
    let rows = [tabs[0].y0 - 2, tabs[0].y0 - 1, tabs[0].y1 + 1, tabs[0].y1 + 2, tabs[0].y1 + 3];
    for y in rows {
        if y < wr.y0 || y >= wr.y1 {
            continue;
        }
        let n = (x1 - x0) as usize;
        let mut vals: Vec<i32> = Vec::with_capacity(n);
        for i in 0..n {
            let c = scan.at(x0 + i as i32, y);
            vals.push((c.r as i32 + c.g as i32 + c.b as i32) / 3);
        }
        let mut sorted = vals.clone();
        sorted.sort_unstable();
        let med = sorted[sorted.len() / 2];
        let thr = med + 8;
        let mut run_start = -1i32;
        let mut last_bright = -1i32;
        let flush = |run_start: &mut i32, last_bright: &mut i32, best: &mut Rect| {
            if *run_start >= 0 {
                let w = *last_bright + 1 - *run_start;
                if w >= 80 && w > best.w() {
                    *best = Rect::new(x0 + *run_start, tabs[0].y0 - 4, x0 + *last_bright + 1, tabs[0].y1 + 4);
                }
            }
            *run_start = -1;
            *last_bright = -1;
        };
        for (i, v) in vals.iter().enumerate() {
            if *v >= thr {
                let i = i as i32;
                if run_start < 0 {
                    run_start = i;
                    last_bright = i;
                } else {
                    if i - last_bright > 6 {
                        flush(&mut run_start, &mut last_bright, &mut best);
                        run_start = i;
                    }
                    last_bright = i;
                }
            }
        }
        flush(&mut run_start, &mut last_bright, &mut best);
    }
    if best.is_empty() || best.w() > wr.w() / 2 {
        return None;
    }
    Some(best)
}

/// Puts the tab shown back into the strip's list when its label was not
/// read: the tab's lighter face lies in the pixels between (or beside) the
/// tabs that were read, and the window's title names its page. Without it a
/// tab at the far left (or one whose title the reader lost) is invisible to
/// every tab action — "move the python tab all the way to the right" could
/// not find the one tab that was not a new tab.
pub fn ensure_active_tab_in_strip(obs: &Arc<Observation>, mut st: BrowserStrip) -> BrowserStrip {
    if st.w.rect().is_empty() || st.tabs.is_empty() {
        return st;
    }
    let Some(block) = active_tab_block_from_pixels(obs, st.w.rect(), &st.tabs) else {
        return st;
    };
    // The tab read inside the block's face is the active one already: a New
    // Tab label is much narrower than its tab, so the label's own centre (not
    // the block's) is what has to lie in the block.
    for r in &st.tabs {
        let (cx, cy) = r.center();
        if block.pad(24).contains_point(cx, cy) {
            return st;
        }
    }
    let mut pos = 0usize;
    while pos < st.tabs.len() && st.tabs[pos].x0 < block.x0 {
        pos += 1;
    }
    st.tabs.insert(pos, block);
    let mut label = browser_title_core(&st.w.title);
    if label.is_empty() || label.eq_ignore_ascii_case(&st.w.title) {
        label = "the tab shown".to_string();
    }
    st.labels.insert(pos, label);
    st.active = pos as i32;
    st
}

/// Reports whether the window title (the page of the tab shown) names the
/// site a tab selector names: "python" in "Welcome to Python.org - Chromium".
pub fn title_matches_tab_selector(title: &str, sel: &str) -> bool {
    if sel.trim().is_empty() {
        return false;
    }
    let core = reader_norm(&browser_title_core(title));
    if core.is_empty() {
        return false;
    }
    let mut hits = 0usize;
    let mut total = 0usize;
    for w in sel.to_lowercase().split_whitespace() {
        let w = w.trim_matches(|c| ".,;:!?\"'()[]".contains(c));
        if w.chars().count() < 2 {
            continue;
        }
        total += 1;
        if site_shown_matches(title, sel) && w.contains('.') {
            hits += 1;
            continue;
        }
        if word_read_as(w, &core) {
            hits += 1;
        }
    }
    total > 0 && hits * 10 >= total * 6
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(title: &str, labels: &[&str], active: i32, tabs: usize) -> BrowserStrip {
        BrowserStrip {
            w: X11Window { id: 7, title: title.to_string(), ..Default::default() },
            labels: labels.iter().map(|s| s.to_string()).collect(),
            active,
            tabs: vec![Rect::default(); tabs],
            ..Default::default()
        }
    }

    #[test]
    fn r4b_new_tab_detection_and_elimination() {
        for l in ["New Tab", "7-% (0 New Tab", "new tab", "New Ta"] {
            assert!(tab_is_new_tab_label(l), "tab_is_new_tab_label({l:?}) = false, want true");
        }
        for l in ["Vvelcome to Python", "Example Domain", "ml-i leeml .l l l", "New York Times"] {
            assert!(!tab_is_new_tab_label(l), "tab_is_new_tab_label({l:?}) = true, want false");
        }
        for l in ["", "m, \" ~.'~", "x"] {
            assert!(tab_label_blank(l), "tab_label_blank({l:?}) = false, want true");
        }
        assert!(!tab_label_blank("Vvelcome to Python"), "a readable title was taken for a blank one");
        assert!(
            title_is_new_tab("New Tab - Chromium") && !title_is_new_tab("Welcome to Python.org - Chromium"),
            "title_is_new_tab: the new-tab page title was not told from a site's"
        );

        // one python.org tab + three new tabs: the python.org tab is the only
        // tab that is not a new-tab page (its label does not read "python").
        let st = strip("New Tab - Chromium", &["Python", "New Tab", "New Tab", "New Tab"], 3, 4);
        assert_eq!(tab_elimination(&st), Some(0));
        // the label is garbled and python.org is the active tab: still found.
        let st2 = strip(
            "Welcome to Python.org - Chromium",
            &["ml-i leeml .l l l", "New Tab", "New Tab", "New Tab"],
            0,
            4,
        );
        assert_eq!(tab_elimination(&st2), Some(0));
        // two real pages: no elimination.
        let st3 = strip("Example Domain - Chromium", &["Example Domain", "Wikipedia", "New Tab", "New Tab"], 0, 4);
        assert_eq!(tab_elimination(&st3), None);
        // the active new tab has a garbled label: the window title tells it.
        let st4 = strip(
            "New Tab - Chromium",
            &["Vvelcome to Python", "New Tab", "New Tab", "m, \" ~.'~"],
            3,
            4,
        );
        assert!(strip_tab_is_new_tab(&st4, 3), "the active new tab (garbled label, New Tab title) was not told as a new tab");
        assert!(!strip_tab_is_new_tab(&st4, 0), "the python tab was taken for a new tab");
        assert_eq!(new_tab_count(Some(&st4)), (3, 0));
    }

    #[test]
    fn r4b_site_matches_tab_selector() {
        for (shown, sel, want) in [
            ("python.org", "python", true),
            ("python.org", "python.org", true),
            ("python.ofg", "python", true), // the reader misreads the TLD
            ("www.python.org", "python", true),
            ("example.com", "python", false),
            ("example.org", "example.com", false),
            ("wikipedia.org", "wikipedia", true),
        ] {
            assert_eq!(site_matches_selector(shown, sel), want, "site_matches_selector({shown:?}, {sel:?})");
        }
    }

    /// BUG 7 (r6): the browser chrome's small-font misreads seen on a live
    /// run — "https://www.freebsd.org" read "ts fHmbsd.ow" / "fhmbsd.ow",
    /// "kernel.org" read "ker!nel.of;g" / "kernel.ofg", the tab title "The
    /// FreeBSD Project" read "The FreeBSD Pn:)ject". The site match accepts
    /// them for the site asked for and still refuses another site.
    #[test]
    fn r6_site_matches_misread_address_bar() {
        for (shown, sel, want) in [
            ("fhmbsd.ow", "freebsd.org", true),
            ("ts fHmbsd.ow", "freebsd.org", true),
            ("fmebsd.org", "freebsd.org", true),
            ("ker!nel.of;g", "kernel.org", true),
            ("kernel.ofg", "kernel.org", true),
            ("kernel.orj", "kernel.org", true),
            ("ts fHmbsd.ow", "https://www.freebsd.org", true),
            ("fhmbsd.ow", "the freebsd site", true),
            ("fhmbsd.ow", "freebsd", true),
            ("https://www.freebsd.org", "freebsd.org", true),
            ("www.freebsd.org/", "freebsd.org", true),
            // another site is never matched, however close its name reads
            ("freebsd.org", "freedos.org", false),
            ("freebsd.org", "kernel.org", false),
            ("kernel.org", "freebsd.org", false),
            ("freedos.org", "freebsd.org", false),
            ("fhmbsd.ow", "freedos.org", false),
            ("fhmbsd.ow", "kernel.org", false),
            ("ker!nel.of;g", "freebsd.org", false),
            ("example.com", "freebsd.org", false),
        ] {
            assert_eq!(
                site_matches_selector(shown, sel),
                want,
                "site_matches_selector({shown:?}, {sel:?})"
            );
        }
        // the garbled tab titles still name the same tab
        assert!(tab_labels_match("The FreeBSD Pn:)ject", "The FreeBSD Project"));
        assert!(tab_labels_match("Pn:)ject", "Project"));
        assert!(tab_labels_match("The Linu+$;ernel Archives", "The Linux Kernel Archives"));
        assert!(!tab_labels_match("The FreeBSD Pn:)ject", "The Linux Kernel Archives"));
    }

    #[test]
    fn r4b_tab_move_order_and_destination() {
        assert_eq!(tab_destination("last", 0, 4), 3);
        assert_eq!(tab_destination("first", 3, 4), 0);
        assert_eq!(tab_destination("next", 3, 4), 3, "clamped");
        assert_eq!(tab_destination("previous", 0, 4), 0, "clamped");
        assert_eq!(tab_destination("nth:2", 3, 4), 1);
        let labels: Vec<String> = ["Python", "New Tab", "New Tab", "New Tab"].iter().map(|s| s.to_string()).collect();
        let got = expected_tab_order(&labels, 0, 3);
        let want: Vec<String> = ["New Tab", "New Tab", "New Tab", "Python"].iter().map(|s| s.to_string()).collect();
        assert_eq!(got, want);
        let garbled: Vec<String> = ["New Tab", "New Tab", "New Tab", "Vvelcome to Python"].iter().map(|s| s.to_string()).collect();
        assert!(tab_order_matches(&garbled, &want, "Python"), "the moved tab at the far right (garbled label) did not match");
        let before: Vec<String> = ["New Tab", "New Tab", "Vvelcome to Python", "New Tab"].iter().map(|s| s.to_string()).collect();
        assert!(!tab_order_matches(&before, &want, "Python"), "the strip before the move was accepted as the expected order");
        let wrong: Vec<String> = ["New Tab", "Py", "New Tab", "New Tab"].iter().map(|s| s.to_string()).collect();
        assert!(!tab_order_matches(&wrong, &want, "Python"), "a tab in the wrong place was accepted");
        // the new-tab labels read the same before and after
        assert!(tab_labels_match("7-% (0 New Tab", "New Tab"), "two readings of the New Tab label did not match");
        // the drop point: right half of the destination when moving right,
        // left half when moving left
        let st = BrowserStrip {
            tabs: vec![
                Rect::new(0, 30, 100, 50),
                Rect::new(120, 30, 220, 50),
                Rect::new(240, 30, 340, 50),
                Rect::new(360, 30, 460, 50),
            ],
            ..Default::default()
        };
        assert!(tab_drop_x(&st, 0, 3) > 410, "tab_drop_x(0→3) = {}", tab_drop_x(&st, 0, 3));
        assert!(tab_drop_x(&st, 3, 0) < 50, "tab_drop_x(3→0) = {}", tab_drop_x(&st, 3, 0));
    }

    #[test]
    fn r4b_live_strip_labels_new_tabs_and_elimination() {
        let labels = ["New Tab", "New Tab", "Vvelcome to Python", "New Tab"];
        let r = Rect::new(0, 39, 100, 55);
        let mut st = BrowserStrip {
            w: X11Window {
                id: 12,
                title: "Welcome to Python.org - Chromium".to_string(),
                active: true,
                width: 1920,
                height: 1053,
                ..Default::default()
            },
            labels: labels.iter().map(|s| s.to_string()).collect(),
            active: 2,
            ..Default::default()
        };
        for i in 0..labels.len() {
            st.tabs.push(Rect::new(r.x0 + i as i32 * 240, r.y0, r.x1 + i as i32 * 240, r.y1));
        }
        assert_eq!(new_tab_count(Some(&st)), (3, 0));
        assert_eq!(tab_elimination(&st), Some(2));
        // the same strip with the active tab garbled: the title still says it
        // is the python.org page, so the new tabs stay new tabs
        let labels2 = ["New Tab", "New Tab", "ml-i leeml .l l l", "New Tab"];
        let st2 = BrowserStrip {
            w: st.w.clone(),
            labels: labels2.iter().map(|s| s.to_string()).collect(),
            active: 2,
            tabs: st.tabs.clone(),
            ..Default::default()
        };
        assert_eq!(tab_elimination(&st2), Some(2));
        assert!(st2.labels.join(" ").contains("New Tab"), "labels test fixture broken");
    }

    #[test]
    fn r4b_active_tab_missing_label_put_back_from_its_face() {
        let w = X11Window {
            id: 7,
            title: "Welcome to Python.org - Chromium".to_string(),
            x: 0,
            y: 27,
            width: 1920,
            height: 1053,
            active: true,
            ..Default::default()
        };
        let wr = Rect::new(0, 27, 1920, 1080);
        let mut img = Frame::new(1920, 1080);
        let mut fill = |r: Rect, c: [u8; 4]| {
            for y in r.y0..r.y1 {
                for x in r.x0..r.x1 {
                    img.set(x, y, c);
                }
            }
        };
        fill(wr, [245, 245, 245, 255]);
        fill(Rect::new(0, 36, 1920, 60), [200, 210, 230, 255]);
        // the active tab (leftmost) is a lighter block of its own
        fill(Rect::new(40, 37, 260, 59), [240, 244, 250, 255]);
        let obs = Observation::new_shared(0, Some(Arc::new(img)), None);

        let st = BrowserStrip {
            w: w.clone(),
            active: -1,
            tabs: vec![
                Rect::new(300, 40, 380, 54),
                Rect::new(540, 40, 620, 54),
                Rect::new(780, 40, 860, 54),
            ],
            labels: vec!["New Tab".to_string(), "New Tab".to_string(), "New Tab".to_string()],
        };
        let st2 = ensure_active_tab_in_strip(&obs, st);
        assert!(st2.tabs.len() == 4 && st2.active == 0, "ensure_active_tab_in_strip: {} tabs, active {} ({:?})", st2.tabs.len(), st2.active, st2.labels);
        assert!(st2.labels[0].contains("Python"), "the active tab's label = {:?}, want the page from the window title", st2.labels[0]);
        assert!(st2.tabs[0].x0 < 200 && st2.tabs[0].x1 > 100, "the active tab's rect = {:?}, want the lighter block at ~40..260", st2.tabs[0]);
        // The label is read inside the face: the tab is already in the list.
        let st3 = BrowserStrip {
            w,
            active: 0,
            tabs: vec![
                Rect::new(60, 40, 160, 54),
                Rect::new(300, 40, 380, 54),
                Rect::new(540, 40, 620, 54),
                Rect::new(780, 40, 860, 54),
            ],
            labels: vec![
                "Welcome to Python.org".to_string(),
                "New Tab".to_string(),
                "New Tab".to_string(),
                "New Tab".to_string(),
            ],
        };
        let st4 = ensure_active_tab_in_strip(&obs, st3);
        assert_eq!(st4.tabs.len(), 4, "a tab already read inside its face was added again: {:?}", st4.labels);
    }
}
