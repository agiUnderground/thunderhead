//! Port of `backend/internal/execution-engine/concept-space/v1/browserstrip.go`.
//!
//! ---- The tab strip as a whole: which tab is active, picking one tab ---------
//!
//! The strip's labels are read from the pixels (browserTabRects); which of
//! them is the tab shown is read from the strip itself: Chromium draws the
//! active tab as a lighter fill on the tinted strip (Firefox as a white face
//! on the grey one), so the tab whose face is the lightest is the active one;
//! when the faces do not tell (a strip of one colour), the window's title
//! (the active tab's page title) names it.

use crate::*;
use crate::apps::pagebar::PxScan;
use chrono::Utc;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

/// One browser window's tab strip as read from a frame.
#[derive(Clone, Debug, Default)]
pub struct BrowserStrip {
    pub w: X11Window,
    pub tabs: Vec<Rect>,
    pub labels: Vec<String>,
    /// Index of the tab shown, -1 when it could not be told.
    pub active: i32,
}

/// Reads the text of each tab rect from the browser prober's own tab evidence
/// (the label read against the tab's own fill).
pub fn tab_labels(obs: &Observation, tabs: &[Rect]) -> Vec<String> {
    struct Ev {
        r: Rect,
        t: String,
    }
    let mut evs: Vec<Ev> = Vec::new();
    for e in obs.evidence("browser.tab") {
        if e.prober_id == "pixel.browser" && !e.rect.is_empty() {
            evs.push(Ev {
                r: e.rect,
                t: e.detail_string("text"),
            });
        }
    }
    let mut out = vec![String::new(); tabs.len()];
    for (i, r) in tabs.iter().enumerate() {
        let mut parts: Vec<String> = Vec::new();
        for e in &evs {
            if e.r == *r || (r.contains_rect(&e.r) && e.r.area() * 4 >= r.area() / 4) {
                parts.push(e.t.clone());
            }
        }
        out[i] = parts.join(" ");
        if out[i].is_empty() {
            // The rect came from the text prober's own label: read it there.
            for l in obs.evidence("desktop.label") {
                if l.rect == *r {
                    out[i] = l.detail_string("text");
                    break;
                }
            }
        }
    }
    out
}

/// How light a tab's face is: the lightest of the pixels sampled inside the
/// tab around its label (above and below it, near both ends and between
/// them). The lightest, not the average: a favicon or a close glyph the
/// label's box includes is dark on every tab, while the active tab's face —
/// the strip between the glyphs — is the lighter fill.
pub fn tab_face_light(px: &Pixels, r: Rect, wr: Rect) -> (i32, bool) {
    let mut best = -1;
    let (y0, y1) = (r.y0 - 3, r.y1 + 3);
    let xs = [
        r.x0 + 3,
        r.x0 + r.w() / 4,
        r.x0 + r.w() / 2,
        r.x0 + 3 * r.w() / 4,
        r.x1 - 3,
    ];
    let scan = PxScan::new(px);
    for y in [y0, y1, (r.y0 + r.y1) / 2] {
        if y < 0 {
            continue;
        }
        for x in xs {
            if !wr.contains_point(x, y) {
                continue;
            }
            let c = scan.at(x, y);
            let l = (c.r as i32 + c.g as i32 + c.b as i32) / 3;
            if l > best {
                best = l;
            }
        }
    }
    (best, best >= 0)
}

/// Tells which tab of the strip is the one shown: the tab whose face is the
/// lightest, clearly lighter than the next one (the active tab's lighter
/// fill); else the tab whose label the window title names; else -1.
pub fn active_tab_index(
    px: &Pixels,
    wr: Rect,
    tabs: &[Rect],
    labels: &[String],
    title: &str,
) -> i32 {
    if tabs.is_empty() {
        return -1;
    }
    if tabs.len() == 1 {
        return 0;
    }
    struct Lit {
        idx: usize,
        light: i32,
    }
    let mut lights: Vec<Lit> = Vec::new();
    for (i, r) in tabs.iter().enumerate() {
        if let (l, true) = tab_face_light(px, *r, wr) {
            lights.push(Lit { idx: i, light: l });
        }
    }
    if lights.len() == tabs.len() {
        lights.sort_by(|a, b| b.light.cmp(&a.light));
        if lights[0].light - lights[1].light >= 6 {
            return lights[0].idx as i32;
        }
    }
    tab_named_by_title(labels, title) as i32
}

/// The tab whose label the window's title carries (the title is the active
/// tab's page title plus the browser's name): every word of the label is a
/// word of the title, the longest such label wins; -1 when none is.
pub fn tab_named_by_title(labels: &[String], title: &str) -> i32 {
    let t = reader_norm(&browser_title_core(title));
    if t.is_empty() {
        return -1;
    }
    let tw: Vec<&str> = t.split_whitespace().collect();
    let mut best = -1i32;
    let mut best_hits = 0usize;
    let mut best_len = 0usize;
    for (i, l) in labels.iter().enumerate() {
        let ln = reader_norm(l);
        let lw: Vec<&str> = ln.split_whitespace().collect();
        if lw.is_empty() {
            continue;
        }
        let mut hits = 0usize;
        for w in &lw {
            if w.chars().count() < 2 {
                continue;
            }
            for x in &tw {
                if w == x
                    || (w.chars().count() >= 4
                        && x.chars().count() >= 4
                        && edit_distance(w, x) <= 1)
                {
                    hits += 1;
                    break;
                }
            }
        }
        // Most of the label's words in the title (the reader garbles one of
        // them now and then: "Example=main" for "Example Domain"); the
        // label with the most words found wins, the longer one on a tie.
        if hits > 0
            && hits * 10 >= lw.len() * 5
            && (hits > best_hits || (hits == best_hits && lw.len() > best_len))
        {
            best = i as i32;
            best_hits = hits;
            best_len = lw.len();
        }
    }
    best
}

/// Strips the browser's own name from a window title: the part after the last
/// " - " / " — " when it names the browser.
pub fn browser_title_core(title: &str) -> String {
    for sep in [" — ", " - "] {
        if let Some(i) = title.rfind(sep) {
            if i > 0 {
                let tail = title[i + sep.len()..].to_lowercase();
                if tail.contains("chrom")
                    || tail.contains("firefox")
                    || tail.contains("falkon")
                    || tail.contains("brave")
                    || tail.contains("browser")
                    || tail.contains("mozilla")
                {
                    return title[..i].to_string();
                }
            }
        }
    }
    title.to_string()
}

impl Runner {
    /// Reads the tab strip of one browser window from a frame.
    pub(crate) fn browser_strip_of(
        &self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        w: &X11Window,
    ) -> Option<BrowserStrip> {
        let wr = w.rect();
        let tabs = self.browser_tab_rects(ctx, obs, wr);
        if tabs.is_empty() {
            return None;
        }
        let labels = tab_labels(obs, &tabs);
        let px = Pixels::new(Arc::clone(obs), "pixel.browser");
        let active = active_tab_index(&px, wr, &tabs, &labels, &w.title);
        Some(BrowserStrip {
            w: w.clone(),
            tabs,
            labels,
            active,
        })
    }

    /// Reads the strip of the browser window the person is looking at: the
    /// active browser window, else the one with the most tabs.
    pub(crate) fn active_browser_strip(
        &self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
    ) -> Option<BrowserStrip> {
        let wins = self.browser_windows(obs);
        if wins.is_empty() {
            return None;
        }
        let mut best: Option<BrowserStrip> = None;
        for w in &wins {
            let Some(s) = self.browser_strip_of(ctx, obs, w) else {
                continue;
            };
            // The tab shown whose label was not read (a tab at the far left)
            // is put back from its lighter face: every tab action needs its
            // place.
            let s = ensure_active_tab_in_strip(obs, s);
            let better = match &best {
                None => true,
                Some(b) => {
                    (s.w.active && !b.w.active)
                        || (s.w.active == b.w.active && s.tabs.len() > b.tabs.len())
                }
            };
            if better {
                best = Some(s);
            }
        }
        best
    }

    /// Shows the tab at `idx` on the strip by clicking its label and waits
    /// until that tab is the one shown: the window title changed to its page,
    /// or the strip's lightest face moved onto it. The click itself may show
    /// the tab already (the title is read again right after it).
    pub(crate) fn show_tab(
        &mut self,
        ctx: &Ctx,
        st: &BrowserStrip,
        idx: usize,
    ) -> (Option<BrowserStrip>, bool) {
        if self.deps.actuator.is_none() || idx >= st.tabs.len() {
            return (Some(st.clone()), false);
        }
        if self.deps.actuator.is_none() {
            return (Some(st.clone()), false);
        }
        let (cx, cy) = tab_click_point(st.tabs[idx]);
        let _ = self.act_move_to(ctx, cx, cy);
        sleep_ctx(ctx, Duration::from_millis(60));
        if let Err(err) = self.act_click(ctx, cx, cy) {
            self.event(
                "act",
                "browser.tab",
                "",
                &format!("the tab at ({cx},{cy}) could not be clicked: {err}"),
            );
            return (Some(st.clone()), false);
        }
        self.event(
            "act",
            "browser.tab",
            "",
            &format!(
                "clicked the tab {:?} at ({cx},{cy}) to show it",
                st.labels[idx]
            ),
        );
        let title_before = st.w.title.clone();
        let deadline = Utc::now() + scaled_wait(3500);
        let mut last: Option<BrowserStrip> = None;
        while Utc::now() < deadline {
            sleep_ctx(ctx, Duration::from_millis(200));
            let Some(o2) = self.observe(ctx, true) else {
                break;
            };
            let Some(w2) = x11_window_in_obs(&o2, st.w.id) else {
                break;
            };
            if w2.minimized {
                break;
            }
            let Some(s2) = self.browser_strip_of(ctx, &o2, &w2) else {
                continue;
            };
            if s2.tabs.is_empty() {
                continue;
            }
            let hit = s2.active == idx as i32 || (!w2.title.is_empty() && w2.title != title_before);
            last = Some(s2);
            if hit {
                return (last, true);
            }
        }
        (last, false)
    }

    /// Refines a tab picked by its label when the request names a site ("the
    /// tab with example.org") and several tabs read the same ("Example
    /// Domain" is both example.com and example.org; narrow tabs show only the
    /// first words of a title): each candidate is shown and the site in the
    /// address bar is read; the first whose site is the named one is it. The
    /// candidate shown last stays shown when none matched.
    pub(crate) fn tab_by_site(
        &mut self,
        ctx: &Ctx,
        st: &BrowserStrip,
        idx: i32,
        sel: &str,
    ) -> (Option<BrowserStrip>, i32, bool) {
        if !sel.contains('.') || idx < 0 {
            return (Some(st.clone()), idx, false);
        }
        let words: Vec<String> = sel.split_whitespace().map(|s| s.to_string()).collect();
        let score = tab_label_matches(
            st.labels
                .get(idx as usize)
                .map(|s| s.as_str())
                .unwrap_or(""),
            &words,
        );
        if score == 0 {
            return (Some(st.clone()), idx, false);
        }
        let mut cands: Vec<usize> = Vec::new();
        for (i, l) in st.labels.iter().enumerate() {
            if i as i32 != st.active && tab_label_matches(l, &words) >= score {
                cands.push(i);
            }
        }
        if cands.is_empty() {
            return (Some(st.clone()), idx, false);
        }
        if cands.len() > 8 {
            cands.truncate(8);
        }
        let mut cur = st.clone();
        for c in cands {
            let (s2, ok) = self.show_tab(ctx, &cur, c);
            let Some(s2) = s2 else {
                continue;
            };
            if !ok {
                continue;
            }
            cur = s2;
            let Some(o2) = self.observe(ctx, true) else {
                break;
            };
            for ev in o2.evidence("web.site") {
                let site = ev.detail_string("site");
                if !site.is_empty() && site_matches_selector(&site, sel) {
                    self.event(
                        "met",
                        "browser.tab",
                        "pixel.browser",
                        &format!(
                            "the tab {:?} shows {} in its address bar: the tab named",
                            cur.labels.get(c).cloned().unwrap_or_default(),
                            site
                        ),
                    );
                    return (Some(cur), c as i32, true);
                }
            }
        }
        // No candidate shows the site: the tab shown first is shown again.
        if st.active >= 0 && cur.active != st.active && cur.w.id == st.w.id {
            let (back, ok) = self.show_tab(ctx, &cur, st.active as usize);
            if ok {
                if let Some(b) = back {
                    cur = b;
                }
            }
        }
        (Some(cur), idx, false)
    }

    /// Shows the tab the request names ("switch to the tab with wikipedia",
    /// "go to the next tab", "show the last tab"): the tab is picked on the
    /// strip, its label clicked, and the switch confirmed — the tab is the
    /// one shown (its face is the active one, or the window title names its
    /// page).
    pub(crate) fn switch_browser_tab(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let sel = res
            .params
            .get("select")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let pos = res
            .params
            .get("tabPos")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        self.set_phase(PHASE_OBSERVE);
        let Some(obs) = self.observe(ctx, true) else {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            return Err(self.fail(
                ctx,
                "switch tab did not succeed: the screen could not be captured",
            ));
        };
        self.dismiss_session_dialog(ctx);
        let Some(st) = self.active_browser_strip(ctx, &obs) else {
            return Err(self.fail(
                ctx,
                "switch tab did not succeed: no browser window with a readable tab strip is open",
            ));
        };
        let (mut idx, mut why) = st.pick_tab(sel, pos);
        let mut by_elim = false;
        if idx < 0 && !sel.is_empty() && pos.is_empty() {
            // The labels do not read as the site named: the new-tab pages
            // hold no site, so when one tab is the only page tab that one is
            // it.
            if let Some(i) = tab_elimination(&st) {
                idx = i;
                why = String::new();
                by_elim = true;
            }
        }
        if idx < 0
            && !sel.is_empty()
            && pos.is_empty()
            && (sel.contains('.') || strip_has_empty_page(&st))
        {
            // The labels are all garbled: show the page tabs and read the
            // site each address bar shows (only when the strip has
            // new-tab/blank pages, or the selector is a site address — a
            // strip of named pages never needs a click to look for a tab that
            // is not there).
            let (cur, _i, site, ok) = self.tab_showing_site(ctx, &st, sel);
            if ok {
                let msg = format!(
                    "{}: switched to the tab showing {} — it is the one shown now ({} tab(s) on the strip)",
                    ep_request(self),
                    site,
                    cur.tabs.len()
                );
                self.event("met", "browser.tab", "pixel.browser", &msg);
                self.s
                    .memory()
                    .record_event("goal-met", "browser.tab", "browser tab", &msg, 0);
                return self.finish(STATUS_COMPLETED, &msg);
            }
        }
        if idx < 0 {
            self.event("missed", "browser.tab", "", &why);
            return Err(self.fail(ctx, &format!("switch tab did not succeed: {why}")));
        }
        if idx == st.active {
            if by_elim {
                // The only page tab is the one shown already: confirm by the
                // site its address bar shows (when it can be read).
                let site = self.site_shown_in(ctx, &st.w);
                if !site.is_empty() && !site_matches_selector(&site, sel) {
                    return Err(self.fail(
                        ctx,
                        &format!("switch tab did not succeed: the only page tab on the strip shows {site}, not {sel:?}"),
                    ));
                }
            }
            let mut name = label_at(&st.labels, idx);
            if by_elim {
                name = format!("showing {sel}");
                let site = self.site_shown_in(ctx, &st.w);
                if !site.is_empty() {
                    name = site;
                }
            }
            return self.finish(
                STATUS_COMPLETED,
                &format!(
                    "{}: the tab {:?} is already the one shown ({} tab(s) on the strip)",
                    ep_request(self),
                    name,
                    st.tabs.len()
                ),
            );
        }
        self.event(
            "observe",
            "browser.tab",
            "pixel.browser",
            &format!(
                "the strip shows {} tab(s) ({}); the active one is {:?}; showing {:?}",
                st.tabs.len(),
                st.labels.join(" | "),
                label_at(&st.labels, st.active),
                label_at(&st.labels, idx)
            ),
        );
        self.subtask(
            2,
            &format!("Click the tab {:?} on the strip", label_at(&st.labels, idx)),
            true,
            None,
        );
        self.set_phase(PHASE_ACT);
        let (st_after, idx2, by_site) = self.tab_by_site(ctx, &st, idx, sel);
        if ctx.is_done() {
            return Err(self.cancel(ctx));
        }
        if by_site {
            let st_after = st_after.unwrap_or_else(|| st.clone());
            return self.finish(
                STATUS_COMPLETED,
                &format!(
                    "{}: switched to the tab {:?} (it shows {}) — it is the one shown now ({} tab(s) on the strip)",
                    ep_request(self),
                    label_at(&st_after.labels, idx2),
                    sel,
                    st_after.tabs.len()
                ),
            );
        }
        let mut st = st;
        let (st2, ok): (Option<BrowserStrip>, bool) = match st_after
            .as_ref()
            .filter(|s| s.w.id == st.w.id && s.active == idx)
        {
            Some(s2) => (Some(s2.clone()), true),
            None => {
                if let Some(s2) = st_after.as_ref().filter(|s| s.w.id == st.w.id) {
                    st = s2.clone();
                }
                let r = self.show_tab(ctx, &st, idx as usize);
                (r.0, r.1)
            }
        };
        if ctx.is_done() {
            return Err(self.cancel(ctx));
        }
        if !ok {
            let mut shown = String::new();
            if let Some(s2) = st2.as_ref() {
                if s2.active >= 0 && (s2.active as usize) < s2.labels.len() {
                    shown = format!("; {:?} is shown instead", s2.labels[s2.active as usize]);
                }
            }
            self.event(
                "missed",
                "browser.tab",
                "",
                &format!("the tab did not become the one shown{shown}"),
            );
            return Err(self.fail(
                ctx,
                &format!(
                    "switch tab did not succeed: the tab {:?} was clicked but did not become the one shown{shown}",
                    label_at(&st.labels, idx)
                ),
            ));
        }
        let tabs_now = st2.as_ref().map(|s| s.tabs.len()).unwrap_or(0);
        if by_elim {
            // Confirm the tab picked by elimination by the site in its
            // address bar.
            let site = self.site_shown_in(ctx, &st.w);
            if !site.is_empty() {
                if !site_matches_selector(&site, sel) {
                    self.event(
                        "missed",
                        "browser.tab",
                        "",
                        &format!("the only page tab shows {site}, not {sel:?}"),
                    );
                    return Err(self.fail(
                        ctx,
                        &format!(
                            "switch tab did not succeed: the only page tab on the strip (the tab {:?}) shows {site}, not {sel:?}",
                            label_at(&st.labels, idx)
                        ),
                    ));
                }
                let msg = format!(
                    "{}: switched to the tab showing {} (the only page tab; the others are new tabs) — it is the one shown now ({} tab(s) on the strip)",
                    ep_request(self),
                    site,
                    tabs_now
                );
                self.event("met", "browser.tab", "pixel.browser", &msg);
                self.s
                    .memory()
                    .record_event("goal-met", "browser.tab", "browser tab", &msg, 0);
                return self.finish(STATUS_COMPLETED, &msg);
            }
            let msg = format!(
                "{}: switched to the tab {:?} (the only page tab; the others are new tabs) — it is the one shown now ({} tab(s) on the strip)",
                ep_request(self),
                label_at(&st.labels, idx),
                tabs_now
            );
            self.s
                .memory()
                .record_event("goal-met", "browser.tab", "browser tab", &msg, 0);
            return self.finish(STATUS_COMPLETED, &msg);
        }
        self.s.memory().record_event(
            "goal-met",
            "browser.tab",
            "browser tab",
            &format!("showed the tab {:?}", label_at(&st.labels, idx)),
            0,
        );
        self.finish(
            STATUS_COMPLETED,
            &format!(
                "{}: switched to the tab {:?} — it is the one shown now ({} tab(s) on the strip)",
                ep_request(self),
                label_at(&st.labels, idx),
                tabs_now
            ),
        )
    }

    /// Sends Ctrl+W to the browser window and confirms it on the strip: one
    /// tab fewer (or the window gone with its last tab, or the title naming
    /// another page). Returns the strip now and whether the close was
    /// confirmed, with a reason when it was not.
    pub(crate) fn close_shown_tab(
        &mut self,
        ctx: &Ctx,
        w: &X11Window,
        tabs_before: i32,
        title_before: &str,
    ) -> (Option<BrowserStrip>, bool, String) {
        if self.deps.actuator.is_none() {
            return (None, false, "no actuator".to_string());
        }
        let ctrl = vec!["ctrl".to_string()];
        if let Err(err) = self.act_tap_key(ctx, "w", Some(&ctrl)) {
            return (None, false, format!("ctrl+w could not be sent: {err}"));
        }
        self.s.memory().record_action(
            "browser.tab",
            "browser tab",
            "ctrl+w to close the current tab",
        );
        let deadline = Utc::now() + scaled_wait(3500);
        let mut last: Option<BrowserStrip> = None;
        let mut last_title = title_before.to_string();
        while Utc::now() < deadline {
            sleep_ctx(ctx, Duration::from_millis(220));
            let Some(o2) = self.observe(ctx, true) else {
                break;
            };
            let Some(w2) = x11_window_in_obs(&o2, w.id) else {
                return (
                    Some(BrowserStrip {
                        w: w.clone(),
                        ..Default::default()
                    }),
                    true,
                    "the browser window closed with its last tab".to_string(),
                );
            };
            if w2.minimized {
                return (
                    Some(BrowserStrip {
                        w: w.clone(),
                        ..Default::default()
                    }),
                    true,
                    "the browser window closed with its last tab".to_string(),
                );
            }
            let Some(s2) = self.browser_strip_of(ctx, &o2, &w2) else {
                continue;
            };
            last = Some(s2.clone());
            last_title = w2.title.clone();
            if (s2.tabs.len() as i32) < tabs_before
                || (!w2.title.is_empty() && w2.title != title_before)
            {
                return (Some(s2), true, String::new());
            }
        }
        let now = last
            .as_ref()
            .map(|l| l.tabs.len() as i32)
            .unwrap_or(tabs_before);
        (
            last,
            false,
            format!(
                "the tab did not close (the strip still shows {} tab(s), title {:?})",
                now, last_title
            ),
        )
    }

    /// Closes the tab the request names ("close the tab with kernel", "close
    /// the last tab"): the tab is shown by a click on its label and then
    /// closed with Ctrl+W like the active tab; the strip shows one tab less
    /// afterwards. The tab shown already is closed directly.
    pub(crate) fn close_named_browser_tab(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
    ) -> anyhow::Result<()> {
        let sel = res
            .params
            .get("select")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let pos = res
            .params
            .get("tabPos")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let Some(obs) = self.observe(ctx, true) else {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            return Err(self.fail(
                ctx,
                "close browser tab did not succeed: the screen could not be captured",
            ));
        };
        self.dismiss_session_dialog(ctx);
        let Some(mut st) = self.active_browser_strip(ctx, &obs) else {
            return Err(self.fail(
                ctx,
                "close browser tab did not succeed: no browser window with a readable tab strip is open",
            ));
        };
        let (mut idx, mut why) = st.pick_tab(sel, pos);
        let mut by_elim = false;
        if idx < 0 && !sel.is_empty() && pos.is_empty() {
            // The labels do not read as the site named: the new-tab pages
            // hold no site, so when one tab is the only page tab that one is
            // it.
            if let Some(i) = tab_elimination(&st) {
                idx = i;
                why = String::new();
                by_elim = true;
            }
        }
        if idx < 0
            && !sel.is_empty()
            && pos.is_empty()
            && (sel.contains('.') || strip_has_empty_page(&st))
        {
            let (cur, i, site, ok) = self.tab_showing_site(ctx, &st, sel);
            if ok {
                st = cur;
                idx = i;
                why = String::new();
                by_elim = true;
                self.event(
                    "met",
                    "browser.tab",
                    "pixel.browser",
                    &format!("the tab showing {} is the {} tab", site, sel),
                );
            }
        }
        if idx < 0 {
            self.event("missed", "browser.tab", "", &why);
            return Err(self.fail(ctx, &format!("close browser tab did not succeed: {why}")));
        }
        if idx == st.active {
            if by_elim {
                // Never close a real page by elimination without checking it
                // is the site named: the address bar of the tab shown says
                // which.
                let site = self.site_shown_in(ctx, &st.w);
                if !site.is_empty() && !site_matches_selector(&site, sel) {
                    return Err(self.fail(
                        ctx,
                        &format!(
                            "close browser tab did not succeed: the only page tab on the strip shows {site}, not {sel:?}; nothing was closed"
                        ),
                    ));
                }
            }
            return self.close_browser_tab(ctx, res);
        }
        let before = st.tabs.len() as i32;
        self.event(
            "observe",
            "browser.tab",
            "pixel.browser",
            &format!(
                "the strip shows {} tab(s) ({}); the active one is {:?}; closing the tab named {:?}",
                before,
                st.labels.join(" | "),
                label_at(&st.labels, st.active),
                sel_or_pos(sel, pos)
            ),
        );
        self.subtask(
            2,
            &format!(
                "Show the tab {:?}, then close it (Ctrl+W)",
                sel_or_pos(sel, pos)
            ),
            true,
            None,
        );
        self.set_phase(PHASE_ACT);
        let (st2, idx2, by_site) = self.tab_by_site(ctx, &st, idx, sel);
        if ctx.is_done() {
            return Err(self.cancel(ctx));
        }
        if let Some(s2) = st2.filter(|s| s.w.id == st.w.id) {
            st = s2;
        }
        let mut name = label_at(&st.labels, idx);
        if by_site {
            let _ = idx2;
            name = sel.to_string();
        } else if by_elim && st.active != idx {
            // A tab picked by elimination is shown first (never closed
            // unseen): the site in its address bar is what confirms it is the
            // one named.
            let (_s, ok) = self.show_tab(ctx, &st, idx as usize);
            if !ok {
                return Err(self.fail(
                    ctx,
                    &format!(
                        "close browser tab did not succeed: the tab {:?} could not be shown (the click on its label did not switch to it)",
                        name
                    ),
                ));
            }
        } else if st.active != idx {
            // The tab's own close mark ends it without showing it first: a
            // click on the "x" at the tab's right end. The strip shows one
            // tab less and the tab shown stays as it was.
            let (mark, mark_ok) = tab_close_mark(&obs, &st, idx);
            if mark_ok {
                let (mx, my) = mark.center();
                self.event(
                    "act",
                    "browser.tab",
                    "browser.tab-close",
                    &format!(
                        "clicking the close mark of the tab {:?} at ({mx},{my})",
                        name
                    ),
                );
                if self.deps.actuator.is_some() {
                    let _ = self.act_move_to(ctx, mx, my);
                    sleep_ctx(ctx, Duration::from_millis(80));
                    if self.act_click(ctx, mx, my).is_ok() {
                        sleep_ctx(ctx, Duration::from_millis(200));
                        let (after, ok, why) = self.close_confirm(ctx, &st.w, before, &st.w.title);
                        if ok {
                            let msg = format!(
                                "closed the tab {:?} by its close mark: {}",
                                name,
                                strip_now(after.as_ref(), before)
                            );
                            self.event_nums(
                                "met",
                                "browser.tab",
                                "pixel.browser",
                                &msg,
                                &[150, 3500, 0],
                            );
                            self.s.memory().record_event(
                                "goal-met",
                                "browser.tab",
                                "browser tab",
                                &msg,
                                0,
                            );
                            return self.finish(
                                STATUS_COMPLETED,
                                &format!("{}: {}", ep_request(self), msg),
                            );
                        }
                        self.event(
                            "explore",
                            "browser.tab",
                            "",
                            &format!("the close mark did not close the tab ({why}): the tab is shown and closed with ctrl+w"),
                        );
                    }
                }
            }
            let (_s, ok) = self.show_tab(ctx, &st, idx as usize);
            if !ok {
                return Err(self.fail(
                    ctx,
                    &format!(
                        "close browser tab did not succeed: the tab {:?} could not be shown (the click on its label did not switch to it)",
                        name
                    ),
                ));
            }
        }
        if by_elim {
            // A tab picked by elimination closes only when its address bar
            // shows the site named (or shows no site that can be read).
            let site = self.site_shown_in(ctx, &st.w);
            if !site.is_empty() {
                if !site_matches_selector(&site, sel) {
                    self.event(
                        "missed",
                        "browser.tab",
                        "",
                        &format!("the only page tab shows {site}, not {sel:?}"),
                    );
                    return Err(self.fail(
                        ctx,
                        &format!(
                            "close browser tab did not succeed: the only page tab on the strip shows {site}, not {sel:?}; nothing was closed"
                        ),
                    ));
                }
                name = site;
            } else {
                name = format!("{sel} (the only page tab)");
            }
        }
        sleep_ctx(ctx, Duration::from_millis(150));
        let title_before = st.w.title.clone();
        let act_start = Utc::now();
        let (after, ok, why) = self.close_shown_tab(ctx, &st.w, before, &title_before);
        if ctx.is_done() {
            return Err(self.cancel(ctx));
        }
        if !ok {
            self.event("missed", "browser.tab", "", &why);
            return Err(self.fail(
                ctx,
                &format!("close browser tab did not succeed: the tab {name} was shown but {why}"),
            ));
        }
        let dur = (Utc::now() - act_start).num_milliseconds();
        let msg = format!(
            "closed the tab {:?}: {}",
            name,
            strip_now(after.as_ref(), before)
        );
        self.event_nums(
            "met",
            "browser.tab",
            "pixel.browser",
            &msg,
            &[150, 3500, dur],
        );
        self.s
            .memory()
            .record_event("goal-met", "browser.tab", "browser tab", &msg, dur);
        self.subtask(4, &msg, false, None);
        self.finish(STATUS_COMPLETED, &format!("{}: {}", ep_request(self), msg))
    }

    /// Closes every tab but the one shown ("close all tabs except the active
    /// one", "close other tabs"): the tabs right of it from the right end,
    /// then the tabs left of it from the left end, each shown and closed with
    /// Ctrl+W, the strip measured again after each — one tab stays.
    pub(crate) fn close_other_browser_tabs(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
    ) -> anyhow::Result<()> {
        let _ = res;
        let Some(obs) = self.observe(ctx, true) else {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            return Err(self.fail(
                ctx,
                "close the other tabs did not succeed: the screen could not be captured",
            ));
        };
        self.dismiss_session_dialog(ctx);
        let Some(st) = self.active_browser_strip(ctx, &obs) else {
            return Err(self.fail(
                ctx,
                "close the other tabs did not succeed: no browser window with a readable tab strip is open",
            ));
        };
        if st.active < 0 {
            return Err(self.fail(
                ctx,
                &format!(
                    "close the other tabs did not succeed: which tab is the active one could not be told (the tabs are: {})",
                    st.labels.join(", ")
                ),
            ));
        }
        if st.tabs.len() == 1 {
            return self.finish(
                STATUS_COMPLETED,
                &format!(
                    "{}: the tab {:?} is the only one on the strip — nothing to close",
                    ep_request(self),
                    st.labels[st.active as usize]
                ),
            );
        }
        let mut keep = st.active;
        let before = st.tabs.len() as i32;
        let kept = st.labels[keep as usize].clone();
        self.event(
            "observe",
            "browser.tab",
            "pixel.browser",
            &format!(
                "the strip shows {} tab(s) ({}); keeping the active one {:?}, closing the other {}",
                before,
                st.labels.join(" | "),
                kept,
                before - 1
            ),
        );
        self.subtask(
            2,
            &format!("Close {} tab(s), keeping {:?}", before - 1, kept),
            true,
            None,
        );
        let mut closed = 0i32;
        let mut why = String::new();
        let w = st.w.clone();
        let mut cur = st;
        for _ in 0..40 {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            let n = cur.tabs.len() as i32;
            if n <= 1 {
                break;
            }
            if keep >= n {
                keep = n - 1;
            }
            let mut target = n - 1;
            if keep == n - 1 {
                target = 0;
            }
            self.set_phase(PHASE_ACT);
            let (st2, ok) = self.show_tab(ctx, &cur, target as usize);
            if !ok {
                why = format!(
                    "the tab {:?} at place {} could not be shown",
                    label_at(&cur.labels, target),
                    target + 1
                );
                break;
            }
            if let Some(s2) = st2.filter(|s| s.w.id == w.id) {
                cur = s2;
            }
            sleep_ctx(ctx, Duration::from_millis(150));
            let title_before = cur.w.title.clone();
            self.event(
                "act",
                "browser.tab",
                "",
                &format!(
                    "sent ctrl+w to close the tab {:?} ({} tab(s) before)",
                    label_at(&cur.labels, target),
                    n
                ),
            );
            let (after, closed_ok, close_why) = self.close_shown_tab(ctx, &w, n, &title_before);
            if !closed_ok {
                why = close_why;
                if let Some(a) = after {
                    cur = a;
                }
                break;
            }
            if let Some(a) = after.filter(|a| !a.tabs.is_empty()) {
                cur = a;
            }
            if target < keep {
                keep -= 1;
            }
            closed += 1;
        }
        if closed == 0 {
            if why.is_empty() {
                why = "no tab closed".to_string();
            }
            self.event("missed", "browser.tab", "", &why);
            return Err(self.fail(ctx, &format!("close the other tabs did not succeed: {why}")));
        }
        let now = cur.tabs.len() as i32;
        let mut msg = format!(
            "closed {} tab(s), {} left on the strip ({} before)",
            closed, now, before
        );
        if now != 1
            || (cur.active >= 0
                && (cur.active as usize) < cur.labels.len()
                && cur.labels[cur.active as usize] != kept)
        {
            msg.push_str("; ");
            msg.push_str(&why);
            self.event("missed", "browser.tab", "", &msg);
            return Err(self.fail(
                ctx,
                &format!("close the other tabs did not fully succeed: {msg}"),
            ));
        }
        self.s
            .memory()
            .record_event("goal-met", "browser.tab", "browser tab", &msg, 0);
        self.finish(
            STATUS_COMPLETED,
            &format!("{}: {} — the tab {:?} stays", ep_request(self), msg, kept),
        )
    }

    /// Reopens the tab closed last ("reopen the closed tab", Ctrl+Shift+T)
    /// and confirms it: the strip shows one tab more, or the window that
    /// closed with its last tab is back.
    pub(crate) fn reopen_browser_tab(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let _ = res;
        let Some(obs) = self.observe(ctx, true) else {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            return Err(self.fail(
                ctx,
                "reopen the closed tab did not succeed: the screen could not be captured",
            ));
        };
        self.dismiss_session_dialog(ctx);
        let wins = self.browser_windows(&obs);
        if wins.is_empty() {
            return Err(self.fail(
                ctx,
                "reopen the closed tab did not succeed: no browser window is open",
            ));
        }
        let mut best: Option<BrowserStrip> = None;
        let mut best_w = wins[0].clone();
        for w in &wins {
            let Some(s) = self.browser_strip_of(ctx, &obs, w) else {
                continue;
            };
            let better = match &best {
                None => true,
                Some(b) => {
                    (s.w.active && !b.w.active)
                        || (s.w.active == b.w.active && s.tabs.len() > b.tabs.len())
                }
            };
            if better {
                best_w = w.clone();
                best = Some(s);
            }
        }
        let before = match &best {
            Some(b) => {
                best_w = b.w.clone();
                b.tabs.len() as i32
            }
            None => 0,
        };
        let best_w = best.map(|b| b.w).unwrap_or(best_w);
        self.focus_browser_window(ctx, &best_w, &[]);
        let act_start = Utc::now();
        if self.deps.actuator.is_none() {
            return Err(self.fail(ctx, "reopen the closed tab did not succeed: no actuator"));
        }
        let mods = vec!["ctrl".to_string(), "shift".to_string()];
        if let Err(err) = self.act_tap_key(ctx, "t", Some(&mods)) {
            return Err(self.fail(
                ctx,
                &format!(
                    "reopen the closed tab did not succeed: ctrl+shift+t could not be sent: {err}"
                ),
            ));
        }
        self.event(
            "act",
            "browser.tab",
            "",
            &format!(
                "sent ctrl+shift+t to {} to reopen the tab closed last ({} tab(s) before)",
                best_w.title, before
            ),
        );
        self.s.memory().record_action(
            "browser.tab",
            "browser tab",
            "ctrl+shift+t to reopen the tab closed last",
        );
        let deadline = Utc::now() + scaled_wait(3500);
        while Utc::now() < deadline {
            sleep_ctx(ctx, Duration::from_millis(220));
            let Some(o2) = self.observe(ctx, true) else {
                break;
            };
            for w2 in self.browser_windows(&o2) {
                let Some(s2) = self.browser_strip_of(ctx, &o2, &w2) else {
                    continue;
                };
                if s2.tabs.is_empty() {
                    continue;
                }
                let back = (w2.id == best_w.id && s2.tabs.len() as i32 > before)
                    || (w2.id != best_w.id && before == 0);
                if back {
                    let dur = (Utc::now() - act_start).num_milliseconds();
                    self.event_nums(
                        "met",
                        "browser.tab",
                        "pixel.browser",
                        &format!(
                            "the tab strip shows {} tab(s) now, {} before: the closed tab is back",
                            s2.tabs.len(),
                            before
                        ),
                        &[150, 3500, dur],
                    );
                    self.s.memory().record_event(
                        "goal-met",
                        "browser.tab",
                        "browser tab",
                        &format!(
                            "reopened the closed tab: {} tab(s) now, {} before",
                            s2.tabs.len(),
                            before
                        ),
                        dur,
                    );
                    let mut shown = String::new();
                    if s2.active >= 0 && (s2.active as usize) < s2.labels.len() {
                        shown = format!("; the tab {:?} is shown", s2.labels[s2.active as usize]);
                    }
                    return self.finish(
                        STATUS_COMPLETED,
                        &format!(
                            "{}: ctrl+shift+t reopened the closed tab — the tab strip shows {} tab(s) now ({} before){}",
                            ep_request(self),
                            s2.tabs.len(),
                            before,
                            shown
                        ),
                    );
                }
            }
        }
        self.event("missed", "browser.tab", "", "no tab came back on the strip");
        Err(self.fail(
            ctx,
            "reopen the closed tab did not succeed: ctrl+shift+t was sent but the tab strip shows no more tab than before",
        ))
    }

    /// Opens another window of the browser open now ("open a new window",
    /// Ctrl+N) and confirms it: the window manager lists one more browser
    /// window.
    pub(crate) fn new_browser_window(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let _ = res;
        let Some(obs) = self.observe(ctx, true) else {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            return Err(self.fail(
                ctx,
                "open a new window did not succeed: the screen could not be captured",
            ));
        };
        self.dismiss_session_dialog(ctx);
        let wins = self.browser_windows(&obs);
        if wins.is_empty() {
            return Err(self.fail(
                ctx,
                "open a new window did not succeed: no browser window is open to open another window of",
            ));
        }
        let mut before: HashMap<u32, bool> = HashMap::new();
        for w in x11_windows_of(&obs) {
            before.insert(w.id, true);
        }
        let mut best = wins[0].clone();
        for w in &wins[1..] {
            if w.active && !best.active {
                best = w.clone();
            }
        }
        self.focus_browser_window(ctx, &best, &[]);
        let act_start = Utc::now();
        if self.deps.actuator.is_none() {
            return Err(self.fail(ctx, "open a new window did not succeed: no actuator"));
        }
        let ctrl = vec!["ctrl".to_string()];
        if let Err(err) = self.act_tap_key(ctx, "n", Some(&ctrl)) {
            return Err(self.fail(
                ctx,
                &format!("open a new window did not succeed: ctrl+n could not be sent: {err}"),
            ));
        }
        self.event(
            "act",
            "browser.window",
            "",
            &format!(
                "sent ctrl+n to {} to open a new window of the browser",
                best.title
            ),
        );
        self.s.memory().record_action(
            "browser.window",
            "browser window",
            "ctrl+n to open a new window of the browser",
        );
        let deadline = Utc::now() + scaled_wait(4000);
        while Utc::now() < deadline {
            sleep_ctx(ctx, Duration::from_millis(250));
            let Some(o2) = self.observe(ctx, true) else {
                break;
            };
            for w2 in self.browser_windows(&o2) {
                if !before.contains_key(&w2.id) {
                    let dur = (Utc::now() - act_start).num_milliseconds();
                    self.event_nums(
                        "met",
                        "browser.window",
                        "x11.windows",
                        &format!("a new browser window is up: {:?}", w2.title),
                        &[150, 4000, dur],
                    );
                    self.s.memory().record_event(
                        "goal-met",
                        "browser.window",
                        "browser window",
                        "a new browser window opened (ctrl+n)",
                        dur,
                    );
                    return self.finish(
                        STATUS_COMPLETED,
                        &format!(
                            "{}: ctrl+n opened a new window of the browser ({:?})",
                            ep_request(self),
                            w2.title
                        ),
                    );
                }
            }
        }
        self.event(
            "missed",
            "browser.window",
            "x11.windows",
            "no new browser window appeared",
        );
        Err(self.fail(
            ctx,
            "open a new window did not succeed: ctrl+n was sent but no new browser window appeared",
        ))
    }

    /// Answers a question about the browser's tabs from its strip: which tab
    /// is active, what tabs are open, how many.
    pub(crate) fn tabs_answer(&mut self, ctx: &Ctx, res: &Resolution, q: &Question) -> String {
        let _ = res;
        let Some(obs) = self.observe(ctx, true) else {
            return String::new();
        };
        if self.browser_windows(&obs).is_empty() {
            return "No browser window is open.".to_string();
        }
        let Some(st) = self.active_browser_strip(ctx, &obs) else {
            return "A browser window is open, but its tab strip could not be read.".to_string();
        };
        if st.tabs.is_empty() {
            return "A browser window is open, but its tab strip could not be read.".to_string();
        }
        let n = st.tabs.len();
        let labels = st.labels.join(", ");
        if q.new_tabs {
            let (new_tabs, unreadable) = new_tab_count(Some(&st));
            if new_tabs == 0 && unreadable == 0 {
                return format!(
                    "No new tab is open in the browser window ({} tab(s): {}){}.",
                    n,
                    labels,
                    active_suffix(&st)
                );
            }
            if unreadable > 0 {
                return format!(
                    "{} new tab(s) are open in the browser window ({} tab(s) in all: {}); {} tab(s) show no readable title{}.",
                    new_tabs,
                    n,
                    labels,
                    unreadable,
                    active_suffix(&st)
                );
            }
            return format!(
                "{} new tab(s) are open in the browser window ({} tab(s) in all: {}){}.",
                new_tabs,
                n,
                labels,
                active_suffix(&st)
            );
        }
        if q.count {
            return format!(
                "{} tab(s) are open in the browser window{}.",
                n,
                active_suffix(&st)
            );
        }
        if q.active {
            if st.active < 0 {
                return format!(
                    "The browser shows {} tab(s) ({}), but which one is active could not be told.",
                    n, labels
                );
            }
            let active_label = st.labels[st.active as usize].clone();
            self.event(
                "met",
                "browser.tab-active",
                "pixel.browser",
                &format!(
                    "the active tab is {:?} ({} tab(s): {})",
                    active_label,
                    n,
                    st.labels.join(" | ")
                ),
            );
            if n == 1 {
                return format!("The active tab is {:?} — the only tab open.", active_label);
            }
            return format!(
                "The active tab is {:?} ({} tab(s) open: {}).",
                active_label, n, labels
            );
        }
        format!("{} tab(s) are open: {}{}.", n, labels, active_suffix(&st))
    }

    /// Says what the browser's address bar shows: the address and the site,
    /// read from the address bar of the browser window in front.
    pub(crate) fn site_answer(&mut self, ctx: &Ctx) -> String {
        let Some(obs) = self.observe(ctx, true) else {
            return String::new();
        };
        let _ = self.s.ensure_evidence(ctx, &obs, "browser.url-bar", 0);
        let wins = self.browser_windows(&obs);
        if wins.is_empty() {
            return "No browser window is open.".to_string();
        }
        // The address bar of the browser window in front, else of any browser
        // window (the one whose reading is the longest).
        let mut best: Option<Arc<Evidence>> = None;
        let mut best_active = false;
        for e in obs.evidence("browser.url-bar") {
            let (cx, cy) = e.rect.center();
            for w in &wins {
                if !w.rect().contains_point(cx, cy) {
                    continue;
                }
                let better = match &best {
                    None => true,
                    Some(b) => {
                        (w.active && !best_active)
                            || (w.active == best_active
                                && e.detail_string("text").chars().count()
                                    > b.detail_string("text").chars().count())
                    }
                };
                if better {
                    best = Some(e.clone());
                    best_active = w.active;
                }
            }
        }
        let Some(best) = best else {
            return "The browser's address bar could not be read.".to_string();
        };
        let mut text = best.detail_string("text").trim().to_string();
        if text.is_empty() {
            return "The browser's address bar could not be read.".to_string();
        }
        let site = best.detail_string("site");
        if !site.is_empty() && !text.to_lowercase().contains(&site.to_lowercase()) {
            text = format!("{text} ({site})");
        }
        self.event(
            "met",
            "browser.url-bar",
            "pixel.browser",
            &format!("the address bar shows {:?}", text),
        );
        format!("The address bar shows {:?}.", text)
    }

    /// Opens the context menu of the tab the request names ("right click on
    /// the tab with wikipedia"): a right click on its label, the menu
    /// confirmed on the screen (a menu surface by the strip). The tab itself
    /// is not shown; the entries of its menu ("Close tab", "Close other
    /// tabs") are clicked by the menu-entry path afterwards.
    pub(crate) fn right_click_browser_tab(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
    ) -> anyhow::Result<()> {
        let sel = res
            .params
            .get("select")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let pos = res
            .params
            .get("tabPos")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        self.set_phase(PHASE_OBSERVE);
        let Some(obs) = self.observe(ctx, true) else {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            return Err(self.fail(
                ctx,
                "right click on the tab did not succeed: the screen could not be captured",
            ));
        };
        self.dismiss_session_dialog(ctx);
        let Some(st) = self.active_browser_strip(ctx, &obs) else {
            return Err(self.fail(
                ctx,
                "right click on the tab did not succeed: no browser window with a readable tab strip is open",
            ));
        };
        let (idx, why) = st.pick_tab(sel, pos);
        if idx < 0 {
            self.event("missed", "browser.tab", "", &why);
            return Err(self.fail(
                ctx,
                &format!("right click on the tab did not succeed: {why}"),
            ));
        }
        if self.deps.actuator.is_none() {
            return Err(self.fail(ctx, "right click on the tab did not succeed: no actuator"));
        }
        self.event(
            "observe",
            "browser.tab",
            "pixel.browser",
            &format!(
                "the strip shows {} tab(s) ({}); opening the menu of {:?}",
                st.tabs.len(),
                st.labels.join(" | "),
                st.labels[idx as usize]
            ),
        );
        self.subtask(
            2,
            &format!(
                "Right-click the tab {:?} on the strip",
                st.labels[idx as usize]
            ),
            true,
            None,
        );
        self.set_phase(PHASE_ACT);
        let (cx, cy) = tab_click_point(st.tabs[idx as usize]);
        let _ = self.act_move_to(ctx, cx, cy);
        sleep_ctx(ctx, Duration::from_millis(60));
        let menu_before = popup_menus(&x11_windows_of(&obs)).len();
        let menu_rect_before = x11_popup_menus(&obs).len();
        if let Err(err) = self.act_right_click(ctx, cx, cy) {
            return Err(self.fail(
                ctx,
                &format!(
                    "right click on the tab did not succeed: the tab at ({cx},{cy}) could not be right-clicked: {err}"
                ),
            ));
        }
        self.event(
            "act",
            "browser.tab",
            "",
            &format!(
                "right-clicked the tab {:?} at ({cx},{cy})",
                st.labels[idx as usize]
            ),
        );
        self.s.memory().record_action(
            "browser.tab",
            "browser tab",
            "right click on a tab of the strip to open its menu",
        );
        let act_start = Utc::now();
        // The window manager lists a menu as soon as it maps (a cheap look);
        // the pixels are read only when the list shows none (a menu the
        // manager does not name). A right click that opens nothing is sent
        // once more (the pointer may have arrived on the tab in the same
        // instant).
        let deadline = Utc::now() + scaled_wait(4000);
        let mut retried = false;
        while Utc::now() < deadline {
            sleep_ctx(ctx, Duration::from_millis(150));
            let Some(o2) = self.observe(ctx, false) else {
                break;
            };
            let menus = popup_menus(&x11_windows_of(&o2));
            if menus.len() > menu_before {
                let dur = (Utc::now() - act_start).num_milliseconds();
                self.event_nums(
                    "met",
                    "browser.tab-menu",
                    "x11.windows",
                    &format!("the tab's menu is open ({})", menus[menus.len() - 1]),
                    &[80, 4000, dur],
                );
                self.s.memory().record_event(
                    "goal-met",
                    "browser.tab",
                    "browser tab",
                    "the tab's context menu opened",
                    dur,
                );
                return self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "{}: opened the menu of the tab {:?} (right click on its label); its entries (Close, Close other tabs, Reopen closed tab) can be clicked now",
                        ep_request(self),
                        st.labels[idx as usize]
                    ),
                );
            }
            // The host's window list names managed clients only: the menu
            // Chromium opens for a tab is an override-redirect popup the X
            // server's own window tree carries (the same list the menu-entry
            // step falls back to).
            let rects = x11_popup_menus(&o2);
            if rects.len() > menu_rect_before {
                let rect = rects[rects.len() - 1];
                let dur = (Utc::now() - act_start).num_milliseconds();
                self.event_nums(
                    "met",
                    "browser.tab-menu",
                    "x11.windows",
                    &format!(
                        "the tab's menu is open (an override-redirect popup {}x{} at ({},{}))",
                        rect.w(),
                        rect.h(),
                        rect.x0,
                        rect.y0
                    ),
                    &[80, 4000, dur],
                );
                self.s.memory().record_event(
                    "goal-met",
                    "browser.tab",
                    "browser tab",
                    "the tab's context menu opened",
                    dur,
                );
                return self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "{}: opened the menu of the tab {:?} (right click on its label); its entries (Close, Close other tabs, Reopen closed tab) can be clicked now",
                        ep_request(self),
                        st.labels[idx as usize]
                    ),
                );
            }
            let elapsed = Utc::now() - act_start;
            if !retried
                && elapsed > chrono::Duration::from_std(scaled_wait(1200)).unwrap_or_default()
            {
                retried = true;
                let _ = self.act_move_to(ctx, cx + 2, cy);
                sleep_ctx(ctx, Duration::from_millis(120));
                if self.act_right_click(ctx, cx + 2, cy).is_ok() {
                    self.event(
                        "act",
                        "browser.tab",
                        "",
                        &format!(
                            "no menu yet: right-clicked the tab {:?} again at ({},{})",
                            st.labels[idx as usize],
                            cx + 2,
                            cy
                        ),
                    );
                }
            }
        }
        let Some(o2) = self.observe(ctx, true) else {
            return Err(self.fail(
                ctx,
                &format!(
                    "right click on the tab did not succeed: the tab {:?} was right-clicked but no menu opened",
                    st.labels[idx as usize]
                ),
            ));
        };
        let _ = self.s.ensure_evidence(ctx, &o2, C_MENU, 0);
        let menus = menu_rects_of(&o2);
        if !menus.is_empty() {
            let dur = (Utc::now() - act_start).num_milliseconds();
            self.event_nums(
                "met",
                "browser.tab-menu",
                C_MENU,
                &format!("the tab's menu is open ({} menu(s) on screen)", menus.len()),
                &[80, 4000, dur],
            );
            return self.finish(
                STATUS_COMPLETED,
                &format!(
                    "{}: opened the menu of the tab {:?} (right click on its label); its entries (Close, Close other tabs, Reopen closed tab) can be clicked now",
                    ep_request(self),
                    st.labels[idx as usize]
                ),
            );
        }
        self.event(
            "missed",
            "browser.tab-menu",
            C_MENU,
            "no menu opened by the tab",
        );
        Err(self.fail(
            ctx,
            &format!(
                "right click on the tab did not succeed: the tab {:?} was right-clicked but no menu opened",
                st.labels[idx as usize]
            ),
        ))
    }

    /// Measures the strip after a close (the close mark was clicked): one tab
    /// fewer, or the window gone with its last tab, or the title naming
    /// another page (the tab shown was the one closed).
    pub(crate) fn close_confirm(
        &mut self,
        ctx: &Ctx,
        w: &X11Window,
        tabs_before: i32,
        title_before: &str,
    ) -> (Option<BrowserStrip>, bool, String) {
        let deadline = Utc::now() + scaled_wait(3500);
        let mut last: Option<BrowserStrip> = None;
        while Utc::now() < deadline {
            let Some(o2) = self.observe(ctx, true) else {
                break;
            };
            let Some(w2) = x11_window_in_obs(&o2, w.id) else {
                return (
                    Some(BrowserStrip {
                        w: w.clone(),
                        ..Default::default()
                    }),
                    true,
                    "the browser window closed with its last tab".to_string(),
                );
            };
            if w2.minimized {
                return (
                    Some(BrowserStrip {
                        w: w.clone(),
                        ..Default::default()
                    }),
                    true,
                    "the browser window closed with its last tab".to_string(),
                );
            }
            let Some(s2) = self.browser_strip_of(ctx, &o2, &w2) else {
                continue;
            };
            last = Some(s2.clone());
            if (s2.tabs.len() as i32) < tabs_before
                || (!w2.title.is_empty() && w2.title != title_before)
            {
                return (Some(s2), true, String::new());
            }
        }
        let now = last
            .as_ref()
            .map(|l| l.tabs.len() as i32)
            .unwrap_or(tabs_before);
        (last, false, format!("the strip still shows {now} tab(s)"))
    }

    /// Clicks the entry of the tab's own menu a request names, and confirms
    /// the effect on the strip. handled=false when the request does not name
    /// such an entry or the menu shows no such line.
    pub(crate) fn tab_menu_entry_step(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        obs: &Arc<Observation>,
        menus: &[Rect],
    ) -> (bool, anyhow::Result<()>) {
        if self.deps.actuator.is_none() || ctx.is_done() {
            return (false, Ok(()));
        }
        let kind = tab_menu_entry_kind(&res.tokens);
        if kind.is_empty() {
            return (false, Ok(()));
        }
        let Some(st0) = self.active_browser_strip(ctx, obs) else {
            return (false, Ok(()));
        };
        let px = Pixels::new(Arc::clone(obs), "pixel.menu-entry");
        let vocab = self.s.words();
        let mut line = Rect::default();
        let mut found = false;
        let mut read: Vec<String> = Vec::new();
        'outer: for menu in menus {
            for ln in menu_text_lines(&px, *menu) {
                let rd = read_line(&px, ln.pad(2), Some(vocab.as_ref()));
                let txt = rd.text.trim().to_lowercase();
                if txt.is_empty() {
                    continue;
                }
                read.push(txt.clone());
                if tab_menu_line_match(&txt, &kind) {
                    line = ln;
                    found = true;
                    break 'outer;
                }
            }
        }
        if !found {
            let note = format!(
                "the open menu reads {:?}: no {} entry in it",
                read.join(" | "),
                kind
            );
            self.event("explore", &res.concept_id, "pixel.menu", &note);
            return (false, Ok(()));
        }
        let (cx, cy) = line.center();
        if self.deps.actuator.is_none() {
            return (false, Ok(()));
        }
        if let Err(err) = self.act_move_to(ctx, cx, cy) {
            return (
                true,
                Err(self.fail(
                    ctx,
                    &format!("click on the {kind} entry of the tab's menu did not succeed: {err}"),
                )),
            );
        }
        sleep_ctx(ctx, Duration::from_millis(80));
        if let Err(err) = self.act_click(ctx, cx, cy) {
            return (
                true,
                Err(self.fail(
                    ctx,
                    &format!("click on the {kind} entry of the tab's menu did not succeed: {err}"),
                )),
            );
        }
        self.event(
            "act",
            "browser.tab",
            "browser.tab-menu",
            &format!("clicked the {kind} entry of the tab's menu at ({cx},{cy})"),
        );
        let before = st0.tabs.len() as i32;
        let deadline = Utc::now() + scaled_wait(4000);
        let mut last = st0.clone();
        while Utc::now() < deadline {
            sleep_ctx(ctx, Duration::from_millis(200));
            let Some(o2) = self.observe(ctx, true) else {
                break;
            };
            let w2 = x11_window_in_obs(&o2, st0.w.id);
            let gone = w2.as_ref().map(|w| w.minimized).unwrap_or(true);
            if gone {
                if kind == "close" || kind == "close-right" || kind == "close-others" {
                    let msg = format!(
                        "clicked the {kind} entry of the tab's menu: the browser window closed with its last tab"
                    );
                    let dur = (Utc::now() - deadline).num_milliseconds() + 4000;
                    self.event_nums(
                        "met",
                        "browser.tab",
                        "browser.tab-menu",
                        &msg,
                        &[150, 4000, dur],
                    );
                    self.s
                        .memory()
                        .record_event("goal-met", "browser.tab", "browser tab", &msg, 0);
                    return (
                        true,
                        self.finish(STATUS_COMPLETED, &format!("{}: {}", ep_request(self), msg)),
                    );
                }
                break;
            }
            let Some(w2) = w2 else { break };
            let Some(s2) = self.browser_strip_of(ctx, &o2, &w2) else {
                continue;
            };
            let n = s2.tabs.len() as i32;
            let done = match kind.as_str() {
                "close-others" => n <= 1 || n < before,
                "close" | "close-right" => n == before - 1 || n < before,
                "reopen" => n == before + 1 || n > before,
                _ => false,
            };
            last = s2;
            if done {
                let msg = format!(
                    "clicked the {kind} entry of the tab's menu: {}",
                    strip_now(Some(&last), before)
                );
                self.event_nums(
                    "met",
                    "browser.tab",
                    "browser.tab-menu",
                    &msg,
                    &[150, 4000, 0],
                );
                self.s
                    .memory()
                    .record_event("goal-met", "browser.tab", "browser tab", &msg, 0);
                return (
                    true,
                    self.finish(STATUS_COMPLETED, &format!("{}: {}", ep_request(self), msg)),
                );
            }
        }
        let now = last.tabs.len() as i32;
        let why = format!(
            "the {kind} entry of the tab's menu did not change the strip ({before} tab(s) before, {now} now)"
        );
        self.event("missed", "browser.tab-menu", "browser.tab-menu", &why);
        if res
            .params
            .get("menuEntry")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            return (true, Err(self.fail(ctx, &why)));
        }
        (false, Ok(()))
    }
}

/// Names the menu windows the window manager lists (override-redirect popups
/// of type menu, or menus the list names by kind).
pub fn popup_menus(ws: &[X11Window]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in ws {
        let t = w.type_.to_lowercase();
        if t == "menu"
            || (w.override_redirect
                && (t == "popup" || t == "dropdown-menu" || t == "context-menu"))
        {
            out.push(format!(
                "{:?} {}x{} at ({},{})",
                w.class, w.width, w.height, w.x, w.y
            ));
        }
    }
    out
}

/// Names the tab a request picked for the report.
pub fn sel_or_pos(sel: &str, pos: &str) -> String {
    if !sel.is_empty() {
        return sel.to_string();
    }
    pos.to_string()
}

/// The label at `i`, "?" when out of range.
pub fn label_at(labels: &[String], i: i32) -> String {
    if i < 0 || (i as usize) >= labels.len() {
        return "?".to_string();
    }
    labels[i as usize].clone()
}

/// The label at `i` in a slice of labels, "?" when out of range (descriptive
/// helper for `usize` indexes).
pub fn label_at_usize(labels: &[String], i: usize) -> String {
    labels.get(i).cloned().unwrap_or_else(|| "?".to_string())
}

/// Where a click on a tab shows it: inside its label, right of the label's
/// start (the previous tab's close mark and the favicon read into the left of
/// a tab's label; a click there is not the title).
pub fn tab_click_point(r: Rect) -> (i32, i32) {
    let mut x = r.x0 + r.w() * 6 / 10;
    if x <= r.x0 + 8 {
        x = r.x0 + r.w() / 2;
    }
    (x, r.y0 + r.h() / 2)
}

/// Scores how well a tab's label reads as the selector words.
pub fn tab_label_matches(label: &str, sel: &[String]) -> usize {
    let mut n = 0usize;
    let hay = reader_norm(label);
    for w in sel {
        let w = reader_norm(w);
        if w.chars().count() >= 2 && word_read_as(&w, &hay) {
            n += 1;
        }
    }
    n
}

impl BrowserStrip {
    /// The tab a request names: by its label's words (select) or by its place
    /// on the strip (tabPos: last, first, nth:N, next, previous, active). -1
    /// and a reason when there is no such tab.
    pub fn pick_tab(&self, sel: &str, pos: &str) -> (i32, String) {
        let n = self.tabs.len() as i32;
        if n == 0 {
            return (-1, "the browser's tab strip could not be read".to_string());
        }
        if !sel.is_empty() {
            let words: Vec<String> = sel.split_whitespace().map(|s| s.to_string()).collect();
            let mut best = -1i32;
            let mut best_score = 0usize;
            for (i, l) in self.labels.iter().enumerate() {
                let s = tab_label_matches(l, &words);
                let longer_smaller = s > 0
                    && s == best_score
                    && best >= 0
                    && l.len() < self.labels[best as usize].len();
                if s > best_score || longer_smaller {
                    best = i as i32;
                    best_score = s;
                }
            }
            if best < 0 {
                return (
                    -1,
                    format!(
                        "no tab on the strip reads as {:?} (the tabs are: {})",
                        sel,
                        self.labels.join(", ")
                    ),
                );
            }
            return (best, String::new());
        }
        match pos {
            "" | "active" => {
                if self.active < 0 {
                    return (
                        -1,
                        format!(
                            "which tab is the active one could not be told (the tabs are: {})",
                            self.labels.join(", ")
                        ),
                    );
                }
                (self.active, String::new())
            }
            "last" => (n - 1, String::new()),
            "first" => (0, String::new()),
            "next" | "previous" => {
                if self.active < 0 {
                    return (
                        -1,
                        format!(
                            "which tab is the active one could not be told, so the {} tab is not known (the tabs are: {})",
                            pos,
                            self.labels.join(", ")
                        ),
                    );
                }
                let mut i = self.active + 1;
                if pos == "previous" {
                    i = self.active - 1;
                }
                if i < 0 || i >= n {
                    let edge = if pos == "previous" { "first" } else { "last" };
                    let rel = if pos == "previous" { "before" } else { "after" };
                    return (
                        -1,
                        format!("the active tab is the {edge} one: there is no tab {rel} it"),
                    );
                }
                (i, String::new())
            }
            _ => {
                if let Some(rest) = pos.strip_prefix("nth:") {
                    if let Ok(k) = rest.parse::<i32>() {
                        if k < 1 || k > n {
                            return (
                                -1,
                                format!(
                                    "the strip has {} tab(s): there is no {} tab",
                                    n,
                                    ordinal_name(k as i64)
                                ),
                            );
                        }
                        return (k - 1, String::new());
                    }
                }
                (-1, format!("the tab {:?} was not understood", pos))
            }
        }
    }
}

/// Finds the close "x" of a tab on the strip: the small mark read as x/×
/// right of the tab's label (within a tab's width of it, before the next
/// tab's label). ok is false when the strip shows none there (a narrow tab
/// hides its close mark until the pointer rests on it).
pub fn tab_close_mark(obs: &Observation, st: &BrowserStrip, idx: i32) -> (Rect, bool) {
    if idx < 0 || (idx as usize) >= st.tabs.len() {
        return (Rect::default(), false);
    }
    let label = st.tabs[idx as usize];
    let mut limit = label.x1 + 150;
    if (idx as usize) + 1 < st.tabs.len() {
        limit = limit.min(st.tabs[(idx as usize) + 1].x0);
    }
    let (_, cy) = label.center();
    let mut best = Rect::default();
    let mut best_x = -1i32;
    for l in obs.evidence("desktop.label") {
        let r = l.rect;
        if r.w() > 14 || r.h() > 14 || r.x0 <= label.x1 - 2 || r.x0 >= limit {
            continue;
        }
        if {
            let (_, my) = r.center();
            abs64(my - cy) > 8
        } {
            continue;
        }
        match l.detail_string("text").trim().to_lowercase().as_str() {
            "x" | "×" | "x)" | "(x" | "✕" | "*" => {}
            _ => continue,
        }
        if best_x < 0 || r.x0 < best_x {
            best = r;
            best_x = r.x0;
        }
    }
    (best, best_x >= 0)
}

/// Phrases the strip's count after a tab closed.
pub fn strip_now(st: Option<&BrowserStrip>, before: i32) -> String {
    match st {
        Some(s) if !s.tabs.is_empty() => {
            format!(
                "the tab strip shows {} tab(s) now ({} before)",
                s.tabs.len(),
                before
            )
        }
        _ => format!("the tab strip shows no tab now ({before} before)"),
    }
}

/// Says which tab is active, for a report about the strip.
pub fn active_suffix(st: &BrowserStrip) -> String {
    if st.active < 0 || (st.active as usize) >= st.labels.len() {
        return String::new();
    }
    format!("; the active one is {:?}", st.labels[st.active as usize])
}

/// The entry of the tab's menu a request names: "reopen", "close-others",
/// "close-right" or "close" ("" when the request does not name one — only a
/// click on one of these entries, with the menu open).
pub fn tab_menu_entry_kind(tokens: &[String]) -> String {
    let mut click = false;
    for t in tokens {
        match t.as_str() {
            "click" | "press" | "tap" | "hit" => click = true,
            _ => {}
        }
    }
    if !click {
        return String::new();
    }
    let has = |want: &[&str]| -> bool {
        for t in tokens {
            for w in want {
                if t == w || (t.starts_with(w) && t.chars().count() <= w.chars().count() + 2) {
                    return true;
                }
            }
        }
        false
    };
    if has(&["reopen", "restore"]) {
        return "reopen".to_string();
    }
    if has(&["close"]) && has(&["other", "others"]) {
        return "close-others".to_string();
    }
    if has(&["close"]) && has(&["right", "rightmost"]) {
        return "close-right".to_string();
    }
    if has(&["close"]) {
        return "close".to_string();
    }
    String::new()
}

/// Reports whether a line read inside the menu is the entry named by kind.
pub fn tab_menu_line_match(txt: &str, kind: &str) -> bool {
    let low = txt.to_lowercase();
    let words: Vec<&str> = WORD_SPLIT.find_iter(&low).map(|m| m.as_str()).collect();
    let has = |want: &str| -> bool { words.iter().any(|w| word_similar(w, want)) };
    // The letter reader sometimes drops the spaces between words ("close
    // other tabs" read "closeothertabs"): the line compacted is checked too.
    let compact = compact_for_match(txt);
    let saw = |want: &str| -> bool { has(want) || compact.contains(want) };
    match kind {
        "close-others" => saw("close") && saw("other"),
        "close-right" => saw("close") && saw("right"),
        "reopen" => saw("reopen"),
        "close" => saw("close") && !saw("other") && !saw("right"),
        _ => false,
    }
}

/// Finds the rows of text inside a menu: a finer scan than TextLines (every
/// row, a low ink share, narrow bands kept) so that a short entry such as
/// "Close other tabs" — whose ink covers only a few samples of a row — is not
/// skipped.
pub fn menu_text_lines(px: &Pixels, r: Rect) -> Vec<Rect> {
    let r = r.clamp(px.obs().w, px.obs().h);
    if r.w() < 40 || r.h() < 20 {
        return Vec::new();
    }
    let bg = px.rect_estimate(r, 32, 24).color;
    let n = 24;
    let mut ink = vec![0.0f64; r.h() as usize];
    let scan = PxScan::new(px);
    for y in r.y0..r.y1 {
        let mut hits = 0;
        for i in 0..n {
            let x = r.x0 + (2 * i + 1) * r.w() / (2 * n);
            if dist(scan.at(x, y), bg) > 48 {
                hits += 1;
            }
        }
        ink[(y - r.y0) as usize] = hits as f64 / n as f64;
    }
    let mut out: Vec<Rect> = Vec::new();
    let mut start = -1i32;
    let mut last = -1i32;
    let flush = |start: &mut i32, last: &mut i32, out: &mut Vec<Rect>| {
        if *start < 0 {
            return;
        }
        let len = *last - *start + 1;
        if (4..=30).contains(&len) {
            out.push(Rect::new(r.x0 + 4, *start, r.x1 - 4, *last + 1));
        }
        *start = -1;
        *last = -1;
    };
    for (i, v) in ink.iter().enumerate() {
        if *v >= 0.04 {
            if start < 0 {
                start = r.y0 + i as i32;
            }
            last = r.y0 + i as i32;
        } else if start >= 0 && i + 1 < ink.len() && ink[i + 1] >= 0.04 {
            // one blank row inside a line does not end it
        } else if start >= 0 {
            flush(&mut start, &mut last, &mut out);
        }
    }
    flush(&mut start, &mut last, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_named_by_title_and_browser_title_core() {
        let want: Vec<String> = [
            "New Tab",
            "Example Domain",
            "Example Domain",
            "Wikipedia",
            "Kernel",
            "Python",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            tab_named_by_title(&want, "Welcome to Python.org - Chromium"),
            5
        );
        assert_eq!(
            tab_named_by_title(
                &["Example Domain".to_string(), "New Tab".to_string()],
                "New Tab - Chromium"
            ),
            1
        );
        assert_eq!(
            browser_title_core("Example Domain - Chromium"),
            "Example Domain"
        );
        assert_eq!(
            browser_title_core("Wikipedia — Mozilla Firefox"),
            "Wikipedia"
        );
    }

    #[test]
    fn tab_click_point_is_inside_the_title() {
        let (x, y) = tab_click_point(Rect::new(1262, 42, 1374, 54));
        assert!(
            x >= 1262 + 40 && x <= 1374 - 10 && y == 48,
            "click point ({x},{y}) is not inside the title of the tab"
        );
        let (x, _) = tab_click_point(Rect::new(228, 39, 398, 55)); // "x @) Example Domain"
        assert!(
            x >= 228 + 60 && x <= 398 - 10,
            "click point ({x}) is on the close mark / favicon side of the tab"
        );
    }

    #[test]
    fn pick_tab_by_name_and_place() {
        let mut st = BrowserStrip {
            tabs: vec![Rect::default(); 5],
            labels: [
                "New Tab",
                "Example Domain",
                "Wikipedia",
                "kernel.org",
                "Python",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            active: 3,
            ..Default::default()
        };
        for (i, t) in st.tabs.iter_mut().enumerate() {
            *t = Rect::new(i as i32 * 200, 40, i as i32 * 200 + 150, 54);
        }
        for (sel, pos, want) in [
            ("wikipedia", "", 2),
            ("kernel", "", 3),
            ("python.org", "", 4),
            ("example domain", "", 1),
            ("", "last", 4),
            ("", "first", 0),
            ("", "nth:3", 2),
            ("", "active", 3),
            ("", "", 3),
            ("", "next", 4),
            ("", "previous", 2),
        ] {
            let (i, why) = st.pick_tab(sel, pos);
            assert_eq!(
                i, want,
                "pick_tab({sel:?},{pos:?}) = {i} ({why}), want {want}"
            );
        }
        for (sel, pos) in [("gnome", ""), ("", "nth:9"), ("", "nth:0")] {
            let (i, why) = st.pick_tab(sel, pos);
            assert!(
                i == -1 && !why.is_empty(),
                "pick_tab({sel:?},{pos:?}) = {i} ({why:?}), want -1 with a reason"
            );
        }
        // next from the last tab / previous from the first: nothing there.
        let last = BrowserStrip {
            tabs: vec![Rect::default(); 3],
            labels: vec!["a".to_string(), "b".to_string(), "c".to_string()],
            active: 2,
            ..Default::default()
        };
        let (i, why) = last.pick_tab("", "next");
        assert!(
            i == -1 && why.contains("last"),
            "next past the last tab: {i} {why:?}"
        );
        let (i, _) = last.pick_tab("", "previous");
        assert_eq!(i, 1, "previous from the last tab");
        // "kernel" also matches a misread "kemel.org" the way the reader writes it.
        let (i, _) = st.pick_tab("kernet", "");
        assert_eq!(i, 3, "a misread label still picks its tab");
    }

    #[test]
    fn tab_menu_entry_kind_names_the_entry() {
        let toks = |s: &str| {
            s.split_whitespace()
                .map(|w| w.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            tab_menu_entry_kind(&toks("click on close other tabs")),
            "close-others"
        );
        assert_eq!(tab_menu_entry_kind(&toks("click close")), "close");
        assert_eq!(
            tab_menu_entry_kind(&toks("click reopen closed tab")),
            "reopen"
        );
        assert_eq!(tab_menu_entry_kind(&toks("close other tabs")), "");
        assert_eq!(
            tab_menu_entry_kind(&toks("click on close right")),
            "close-right"
        );
    }
}

/// Go: `browserstrip_test.go` — the Chromium tab strip read inside the header
/// band and the tab requests run on the synthetic strip (switch, close,
/// close-others, reopen, answer, new window, right click).
#[cfg(test)]
mod browserstrip_e2e_tests {
    use super::*;
    use crate::test_support::{
        FakeActuator, FakeReporter, FrameSource, crash_page_test_font, draw_page_text_embedded,
        draw_page_text_font, fill, frame_capture, new_synth_screen, new_test_space,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn chromium_x11(title: &str, active: bool) -> String {
        format!(
            r#"{{"windows":[{{"id":31457286,"title":{title:?},"class":"chromium-browser","instance":"chromium-browser","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":{active},"state":[]}}]}}"#
        )
    }

    /// Paints a maximized Chromium window the way Chromium draws it on the
    /// Xfce desktop: the tab strip at the very top of the window, a tinted
    /// strip with the active tab as a lighter face on it, one tab per 238 px
    /// with a favicon, a title and a close mark, the new-tab "+" at the end,
    /// and a toolbar under it (Go: `chromiumStripScreen`).
    fn chromium_strip_screen(tabs: &[&str], active: usize, url: &str) -> (Frame, Vec<Rect>) {
        // Go draws the strip with `crashPageTestFont` (a sans font); the
        // embedded JetBrains Mono is the fallback when none is installed.
        let raw = crash_page_test_font();
        let draw =
            |img: &mut Frame, text: &str, size: f32, color: [u8; 4], x: i32, y: i32| -> Rect {
                match &raw {
                    Some(r) => draw_page_text_font(img, r, text, size, color, x, y),
                    None => draw_page_text_embedded(img, text, size, color, x, y),
                }
            };
        let mut img = new_synth_screen(1920, 1080).with_panel().img;
        fill(&mut img, Rect::new(0, 27, 1920, 1080), [255, 255, 255, 255]);
        // The strip: its top edge a shade darker, the rest tinted.
        fill(&mut img, Rect::new(0, 27, 1920, 34), [181, 195, 217, 255]);
        fill(&mut img, Rect::new(0, 34, 1920, 66), [209, 224, 250, 255]);
        let mut rects: Vec<Rect> = Vec::new();
        let mut x = 0i32;
        for (i, name) in tabs.iter().enumerate() {
            if i == active {
                fill(
                    &mut img,
                    Rect::new(x + 2, 35, x + 236, 66),
                    [252, 252, 252, 255],
                );
            }
            // the favicon: a small, light globe the reader takes for a mark
            fill(
                &mut img,
                Rect::new(x + 57, 45, x + 67, 53),
                [0x8a, 0x8a, 0x8a, 255],
            );
            let r = draw(&mut img, name, 13.0, [0x20, 0x20, 0x20, 255], x + 82, 40);
            rects.push(r);
            // the close mark (an ×) at the right end of the tab
            let mark = [0x50, 0x50, 0x50, 255];
            for d in -4..=4 {
                img.set(x + 207 + d, 45 + d, mark);
                img.set(x + 207 + d, 45 - d, mark);
                img.set(x + 208 + d, 45 + d, mark);
                img.set(x + 208 + d, 45 - d, mark);
            }
            x += 238;
        }
        // the new-tab "+"
        fill(
            &mut img,
            Rect::new(x + 10, 43, x + 18, 44),
            [0x40, 0x40, 0x40, 255],
        );
        fill(
            &mut img,
            Rect::new(x + 14, 39, x + 15, 48),
            [0x40, 0x40, 0x40, 255],
        );
        // the toolbar: the navigation marks at the left, the address pill, the
        // profile mark at the right.
        fill(&mut img, Rect::new(0, 66, 1920, 113), [255, 255, 255, 255]);
        fill(
            &mut img,
            Rect::new(14, 80, 34, 100),
            [0x50, 0x50, 0x50, 255],
        );
        fill(
            &mut img,
            Rect::new(46, 80, 66, 100),
            [0x50, 0x50, 0x50, 255],
        );
        fill(
            &mut img,
            Rect::new(120, 73, 1834, 108),
            [241, 243, 244, 255],
        );
        draw(&mut img, url, 14.0, [0x20, 0x20, 0x20, 255], 160, 82);
        fill(
            &mut img,
            Rect::new(1850, 78, 1872, 100),
            [0x30, 0x90, 0xd8, 255],
        );
        // the page
        draw(
            &mut img,
            "Example Domain",
            20.0,
            [0x10, 0x10, 0x10, 255],
            760,
            300,
        );
        (img, rects)
    }

    /// The tab strip of a Chromium window is at the very top of the window,
    /// inside the header band the header probers find: it is the strip, not a
    /// title bar — its tabs are read (the active one by its lighter face),
    /// never the toolbar's labels under it (Go:
    /// `TestChromiumStripReadInsideHeaderBand`).
    #[test]
    fn chromium_strip_read_inside_header_band() {
        let tabs = [
            "New Tab",
            "Example Domain",
            "Example Domain",
            "Wikipedia",
            "Kernel",
            "Python",
        ];
        let title = "Welcome to Python.org - Chromium";
        let (img, _) = chromium_strip_screen(&tabs, 5, "https://www.python.org/");
        let s = new_test_space();
        let wj = chromium_x11(title, true);
        let obs = s.new_observation(
            Some(Arc::new(img)),
            &wj,
            Point::new(1800, 90),
            true,
            Duration::ZERO,
        );
        // The window manager's header band, as x11.windows and pixel.header
        // report it for a maximized window under the panel.
        obs.add(Evidence {
            concept_id: "desktop.window-header".into(),
            prober_id: "x11.windows".into(),
            conf: 0.85,
            rect: Rect::new(0, 27, 1920, 61),
            ..Default::default()
        });
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        let win = X11Window {
            id: 31457286,
            title: title.into(),
            class: "chromium-browser".into(),
            x: 0,
            y: 27,
            width: 1920,
            height: 1053,
            active: true,
            ..Default::default()
        };
        let st = r
            .browser_strip_of(&Ctx::background(), &obs, &win)
            .unwrap_or_else(|| {
                panic!(
                    "no strip read; tab evidence: {:?}",
                    obs.evidence("browser.tab")
                )
            });
        assert_eq!(
            st.tabs.len(),
            tabs.len(),
            "tabs read = {} ({:?}), want {}",
            st.tabs.len(),
            st.labels,
            tabs.len()
        );
        for (i, tb) in st.tabs.iter().enumerate() {
            let (cx, _) = tb.center();
            assert!(
                cx >= (i as i32) * 238 && cx < ((i as i32) + 1) * 238,
                "tab {i} at {tb:?} is not the {i}-th tab of the strip"
            );
        }
        for (i, l) in st.labels.iter().enumerate() {
            if l.trim().eq_ignore_ascii_case(tabs[i]) {
                continue;
            }
            let fields: Vec<String> = tabs[i].split_whitespace().map(str::to_string).collect();
            assert_ne!(
                tab_label_matches(l, &fields),
                0,
                "tab {i} read {l:?}, want {:?}",
                tabs[i]
            );
        }
        assert_eq!(
            st.active,
            5,
            "active tab = {} ({:?}), want 5 (the lighter face: Python)",
            st.active,
            label_at(&st.labels, st.active)
        );
    }

    /// "switch to the tab with wikipedia": the tab is picked on the strip, its
    /// label clicked, and the switch confirmed by the active face moving onto
    /// it (Go: `TestSwitchToNamedTabClicksItsLabel`).
    #[test]
    fn switch_to_named_tab_clicks_its_label() {
        let tabs = ["Example Domain", "Wikipedia", "kernel.org", "Python"];
        let (before, _) = chromium_strip_screen(&tabs, 3, "https://www.python.org/");
        let (after, _) = chromium_strip_screen(&tabs, 1, "https://www.wikipedia.org/");
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(before), Arc::new(after)]);
        let src_adv = src.clone();
        let act_c = act.clone();
        act.set_advance(move || {
            if !act_c.clicks().is_empty() {
                src_adv.advance();
            }
        });
        let act_w = act.clone();
        let windows = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
            if act_w.clicks().is_empty() {
                Ok(chromium_x11("Welcome to Python.org - Chromium", true))
            } else {
                Ok(chromium_x11("Wikipedia - Chromium", true))
            }
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "sw1".into(),
            request: "switch to the tab with wikipedia".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(4),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(10),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("switch tab");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.message()
        );
        let clicks = act.clicks();
        assert_eq!(
            clicks.len(),
            1,
            "clicks = {clicks:?}, want one click on the tab's label"
        );
        let (cx, cy) = clicks[0];
        assert!(
            (238..476).contains(&cx) && (36..=64).contains(&cy),
            "the click ({cx},{cy}) is not on the second tab's label (238..476, 36..64)"
        );
        assert!(
            act.keys().is_empty(),
            "keys = {:?}, want none (a tab is shown by its click)",
            act.keys()
        );
        let detail = rep.detail();
        assert!(
            detail.contains("switched to the tab") && detail.to_lowercase().contains("wikipedia"),
            "detail = {detail:?}"
        );
    }

    /// Switching to the tab that is shown already is "already so", with no
    /// click (Go: `TestSwitchToShownTabIsAlreadySo`).
    #[test]
    fn switch_to_shown_tab_is_already_so() {
        let tabs = ["Example Domain", "Wikipedia", "kernel.org"];
        let (img, _) = chromium_strip_screen(&tabs, 1, "https://www.wikipedia.org/");
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img.clone()), Arc::new(img)]);
        let src_adv = src.clone();
        act.set_advance(move || src_adv.advance());
        let windows = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
            Ok(chromium_x11("Wikipedia - Chromium", true))
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "sw2".into(),
            request: "switch to the tab with wikipedia".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(4),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("switch tab");
        let detail = rep.detail();
        assert!(
            rep.status() == STATUS_COMPLETED && detail.contains("already"),
            "status = {} ({}), want completed/already so",
            rep.status(),
            rep.message()
        );
        assert!(
            act.clicks().is_empty(),
            "clicks = {:?}, want none for the tab already shown",
            act.clicks()
        );
    }

    /// A tab the request names that is not on the strip is an honest miss: no
    /// click anywhere (Go: `TestSwitchToUnknownTabFailsHonestly`).
    #[test]
    fn switch_to_unknown_tab_fails_honestly() {
        let tabs = ["Example Domain", "Wikipedia", "kernel.org"];
        let (img, _) = chromium_strip_screen(&tabs, 1, "https://www.wikipedia.org/");
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img.clone()), Arc::new(img)]);
        let src_adv = src.clone();
        act.set_advance(move || src_adv.advance());
        let windows = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
            Ok(chromium_x11("Wikipedia - Chromium", true))
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "sw3".into(),
            request: "switch to the tab with gnome".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(4),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        });
        let _ = r.run(&Ctx::background()); // a failed task is reported, not an Err in Go
        assert_ne!(
            rep.status(),
            STATUS_COMPLETED,
            "reported success for a tab that is not there: {}",
            rep.message()
        );
        assert!(
            act.clicks().is_empty() && act.keys().is_empty(),
            "acted on a tab that is not there: clicks={:?} keys={:?}",
            act.clicks(),
            act.keys()
        );
        assert!(
            rep.detail().contains("gnome"),
            "detail = {:?}, want it to name the tab that was not found",
            rep.message()
        );
    }

    /// "close the tab with kernel": a background tab whose close mark is on
    /// the strip is closed by clicking that mark (the tab shown stays); when
    /// the strip shows no close mark there, the tab is shown by a click on its
    /// label and closed with Ctrl+W (Go: `TestCloseNamedTabShowsItThenClosesIt`).
    #[test]
    fn close_named_tab_shows_it_then_closes_it() {
        let tabs = ["Example Domain", "Wikipedia", "kernel.org", "Python"];
        let (shown, _) = chromium_strip_screen(&tabs, 3, "https://www.python.org/");
        let (on_kernel, _) = chromium_strip_screen(&tabs, 2, "https://kernel.org/");
        let (after, _) = chromium_strip_screen(
            &["Example Domain", "Wikipedia", "Python"],
            2,
            "https://www.python.org/",
        );
        let run = |frames: Vec<Frame>| -> (Arc<FakeActuator>, Arc<FakeReporter>) {
            let s = new_test_space();
            let act = FakeActuator::new();
            let rep = FakeReporter::new();
            let nframes = frames.len();
            let src = FrameSource::new(frames.into_iter().map(Arc::new).collect());
            let cur = Arc::new(AtomicUsize::new(0));
            let cur_adv = cur.clone();
            let src_adv = src.clone();
            let act_c = act.clone();
            act.set_advance(move || {
                if !act_c.keys().is_empty() || !act_c.clicks().is_empty() {
                    let i = cur_adv.load(Ordering::SeqCst);
                    if i + 1 < nframes {
                        cur_adv.store(i + 1, Ordering::SeqCst);
                    }
                    src_adv.advance();
                }
            });
            let cur_w = cur.clone();
            let n = nframes;
            let windows = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
                if n == 4 && cur_w.load(Ordering::SeqCst) == 2 {
                    return Ok(chromium_x11("kernel.org - Chromium", true));
                }
                Ok(chromium_x11("Welcome to Python.org - Chromium", true))
            });
            let mut r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: "cl1".into(),
                request: "close the tab with kernel".into(),
                reporter: Some(rep.clone()),
                actuator: Some(act.clone()),
                no_sentinel: true,
                capture: Some(frame_capture(&src)),
                windows: Some(windows),
                poll_base: Duration::from_millis(1),
                poll_max: Duration::from_millis(4),
                retry_delay: Duration::from_millis(1),
                max_time: Duration::from_secs(12),
                ..Default::default()
            });
            r.run(&Ctx::background())
                .expect("close the tab with kernel");
            (act, rep)
        };
        // 1. The close mark on the strip: one click on it, no key, no tab switch.
        let (act, rep) = run(vec![shown.clone(), after.clone()]);
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.message()
        );
        let mut click = (0i32, 0i32);
        for c in act.clicks() {
            if (36..=64).contains(&c.1) {
                click = c;
            }
        }
        // kernel.org is the third tab (476..714): its close mark is at its right end.
        assert!(
            (620..714).contains(&click.0) && (36..=64).contains(&click.1),
            "the tab click {:?} is not the close mark of kernel.org's tab (620..714, 36..64); clicks={:?}",
            click,
            act.clicks()
        );
        assert!(
            act.keys().is_empty(),
            "keys = {:?}, want none (the close mark closes it)",
            act.keys()
        );
        let detail = rep.detail();
        assert!(
            detail.contains("kernel") && detail.contains("3 tab(s) now (4 before)"),
            "detail = {detail:?}, want the named tab and the strip count 4 → 3"
        );
        // 2. No close mark takes effect: the tab is shown by a click on its
        // label and closed with Ctrl+W.
        let (act2, rep2) = run(vec![shown.clone(), shown, on_kernel, after]);
        assert_eq!(
            rep2.status(),
            STATUS_COMPLETED,
            "fallback: status = {} ({})",
            rep2.status(),
            rep2.message()
        );
        assert_eq!(act2.keys(), vec!["ctrl+w".to_string()], "fallback keys");
        let detail = rep2.detail();
        assert!(
            detail.contains("kernel") && detail.contains("3 tab(s) now (4 before)"),
            "fallback detail = {detail:?}, want the named tab and the strip count 4 → 3"
        );
    }

    /// "close all tabs except the active one": the tabs right of the active
    /// one close from the right end, then the ones left of it from the left
    /// end; the active tab stays and is the only one left (Go:
    /// `TestCloseOtherTabsKeepsTheActiveOne`).
    #[test]
    fn close_other_tabs_keeps_the_active_one() {
        let tabs = [
            "New Tab",
            "Example Domain",
            "Wikipedia",
            "Python",
            "kernel.org",
        ];
        // active = 3 (Python): close kernel.org (right), then New Tab,
        // Example Domain, Wikipedia (left of it, from the left).
        let frames: Vec<(Vec<&str>, usize)> = vec![
            (tabs.to_vec(), 3),
            (tabs.to_vec(), 4), // kernel.org shown
            (vec!["New Tab", "Example Domain", "Wikipedia", "Python"], 3),
            (vec!["New Tab", "Example Domain", "Wikipedia", "Python"], 0), // New Tab shown
            (vec!["Example Domain", "Wikipedia", "Python"], 0),
            (vec!["Example Domain", "Wikipedia", "Python"], 0), // Example Domain shown
            (vec!["Wikipedia", "Python"], 0),
            (vec!["Wikipedia", "Python"], 0), // Wikipedia shown
            (vec!["Python"], 0),
        ];
        let mut imgs: Vec<Arc<Frame>> = Vec::new();
        let mut titles: Vec<String> = Vec::new();
        for (ftabs, factive) in &frames {
            let title = format!("{} - Chromium", ftabs[*factive]);
            let (img, _) = chromium_strip_screen(ftabs, *factive, "https://example.com/");
            imgs.push(Arc::new(img));
            titles.push(title);
        }
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(imgs);
        let cur = Arc::new(AtomicUsize::new(0));
        let cur_adv = cur.clone();
        let src_adv = src.clone();
        let act_c = act.clone();
        let last = Arc::new(AtomicUsize::new(0));
        let last_adv = last.clone();
        let n = titles.len();
        act.set_advance(move || {
            // Only a click or a key changes the screen (the pointer move does not).
            let now = act_c.clicks().len() + act_c.keys().len();
            if now != last_adv.load(Ordering::SeqCst) {
                last_adv.store(now, Ordering::SeqCst);
                let i = cur_adv.load(Ordering::SeqCst);
                if i + 1 < n {
                    cur_adv.store(i + 1, Ordering::SeqCst);
                }
                src_adv.advance();
            }
        });
        let titles_w = titles.clone();
        let cur_w = cur.clone();
        let windows = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
            let i = cur_w.load(Ordering::SeqCst).min(titles_w.len() - 1);
            Ok(chromium_x11(&titles_w[i], true))
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "cl2".into(),
            request: "close all tabs except the active one".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(4),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(30),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("close other tabs");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.message()
        );
        assert_eq!(
            act.keys().len(),
            4,
            "keys = {:?}, want 4 × ctrl+w (one per other tab)",
            act.keys()
        );
        let detail = rep.detail();
        assert!(
            detail.contains("closed 4 tab(s)") && detail.contains("Python"),
            "detail = {detail:?}, want 4 closed and Python kept"
        );
        // The click before each close landed on a tab of the strip, never on
        // the kept tab (Python's place at the time of the click).
        for (i, c) in act.clicks().iter().enumerate() {
            assert!(
                (36..=64).contains(&c.1),
                "click {i} at ({},{}) is not on the tab strip",
                c.0,
                c.1
            );
        }
    }

    /// "reopen the closed tab": Ctrl+Shift+T, confirmed by the strip showing
    /// one tab more; the tab still missing is a failure
    /// (Go: `TestReopenClosedTabConfirmsOnTheStrip`).
    #[test]
    fn reopen_closed_tab_confirms_on_the_strip() {
        let (three, _) = chromium_strip_screen(
            &["New Tab", "Wikipedia", "Python"],
            2,
            "https://www.python.org/",
        );
        let (four, _) = chromium_strip_screen(
            &["New Tab", "Wikipedia", "kernel.org", "Python"],
            2,
            "https://kernel.org/",
        );
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(three.clone()), Arc::new(four)]);
        let src_adv = src.clone();
        let act_c = act.clone();
        act.set_advance(move || {
            if !act_c.keys().is_empty() {
                src_adv.advance();
            }
        });
        let act_w = act.clone();
        let windows = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
            if act_w.keys().is_empty() {
                Ok(chromium_x11("Python - Chromium", true))
            } else {
                Ok(chromium_x11("kernel.org - Chromium", true))
            }
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "re1".into(),
            request: "reopen the closed tab".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows.clone()),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(4),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(10),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("reopen the closed tab");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.message()
        );
        assert_eq!(act.keys(), vec!["ctrl+shift+t".to_string()], "keys");
        assert!(
            rep.detail().contains("4 tab(s) now (3 before)"),
            "detail = {:?}",
            rep.detail()
        );
        // Nothing comes back: a failure, never a claimed reopen.
        let act2 = FakeActuator::new();
        let rep2 = FakeReporter::new();
        let src2 = FrameSource::new(vec![Arc::new(three.clone()), Arc::new(three)]);
        let src2_adv = src2.clone();
        let act2_c = act2.clone();
        let act2_w = act2.clone();
        act2.set_advance(move || {
            if !act2_c.keys().is_empty() {
                src2_adv.advance();
            }
        });
        let windows2 = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
            if act2_w.keys().is_empty() {
                Ok(chromium_x11("Python - Chromium", true))
            } else {
                Ok(chromium_x11("kernel.org - Chromium", true))
            }
        });
        let mut r2 = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "re2".into(),
            request: "reopen the closed tab".into(),
            reporter: Some(rep2.clone()),
            actuator: Some(act2.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src2)),
            windows: Some(windows2),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(4),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        });
        let _ = r2.run(&Ctx::background()); // a failed task is reported, not an Err in Go
        assert_ne!(
            rep2.status(),
            STATUS_COMPLETED,
            "claimed a reopen with no tab back: {}",
            rep2.message()
        );
    }

    /// Questions about the tabs are answered from the strip: which tab is
    /// active, what tabs are open, how many (Go: `TestTabsAnswerReadsTheStrip`).
    #[test]
    fn tabs_answer_reads_the_strip() {
        let tabs = [
            "New Tab",
            "Example Domain",
            "Wikipedia",
            "kernel.org",
            "Python",
        ];
        let (img, _) = chromium_strip_screen(&tabs, 4, "https://www.python.org/");
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img.clone()), Arc::new(img)]);
        let src_adv = src.clone();
        act.set_advance(move || src_adv.advance());
        let windows = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
            Ok(chromium_x11("Welcome to Python.org - Chromium", true))
        });
        let run = |request: &str, task: &str| -> Arc<FakeReporter> {
            let mut r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: task.into(),
                request: request.into(),
                reporter: Some(rep.clone()),
                actuator: Some(act.clone()),
                no_sentinel: true,
                capture: Some(frame_capture(&src)),
                windows: Some(windows.clone()),
                poll_base: Duration::from_millis(1),
                poll_max: Duration::from_millis(4),
                retry_delay: Duration::from_millis(1),
                max_time: Duration::from_secs(10),
                ..Default::default()
            });
            r.run(&Ctx::background())
                .unwrap_or_else(|e| panic!("{request}: {e}"));
            rep.clone()
        };
        let rep1 = run("which tab is active?", "qa1");
        assert_eq!(
            rep1.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep1.status(),
            rep1.message()
        );
        let detail = rep1.detail();
        assert!(
            detail.contains("The active tab is \"Python\"") && detail.contains("5 tab(s)"),
            "detail = {detail:?}, want the active tab Python and the tab count"
        );
        // "what tabs are open?" lists them.
        let rep2 = run("what tabs are open?", "qa2");
        let msg = rep2.message();
        for w in [
            "5 tab(s) are open",
            "New",
            "ikipedia",
            "ernel",
            "Python",
            "the active one is \"Python\"",
        ] {
            assert!(msg.contains(w), "detail = {msg:?}, want {w:?}");
        }
        // "how many tabs are open?" counts.
        let rep3 = run("how many tabs are open?", "qa3");
        assert!(
            rep3.message().contains("5 tab(s) are open"),
            "detail = {:?}, want the count",
            rep3.message()
        );
    }

    /// "open a new window" with a browser on screen: Ctrl+N, confirmed by the
    /// window manager listing one more browser window (Go:
    /// `TestNewBrowserWindowConfirmsOnTheWindowList`).
    #[test]
    fn new_browser_window_confirms_on_the_window_list() {
        let (img, _) = chromium_strip_screen(&["Wikipedia"], 0, "https://wikipedia.org/");
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img.clone()), Arc::new(img)]);
        let src_adv = src.clone();
        act.set_advance(move || src_adv.advance());
        let act_w = act.clone();
        let windows = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
            if act_w.keys().is_empty() {
                Ok(chromium_x11("Wikipedia - Chromium", true))
            } else {
                Ok(r#"{"windows":[{"id":31457286,"title":"Wikipedia - Chromium","class":"chromium-browser","instance":"chromium-browser","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":false,"state":[]},{"id":31457287,"title":"New Tab - Chromium","class":"chromium-browser","instance":"chromium-browser","type":"normal","x":100,"y":80,"width":1200,"height":900,"active":true,"state":[]}]}"#.to_string())
            }
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "nw1".into(),
            request: "open a new window".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(4),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(10),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("open a new window");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.message()
        );
        assert_eq!(act.keys(), vec!["ctrl+n".to_string()], "keys");
    }

    /// "right click on the tab with wikipedia": a right click on that tab's
    /// label opens its context menu — confirmed by the window manager listing
    /// the menu window; no left click, no key, and the tab shown is not
    /// changed (Go: `TestRightClickTabOpensItsMenu`).
    #[test]
    fn right_click_tab_opens_its_menu() {
        let tabs = ["Example Domain", "Wikipedia", "kernel.org"];
        let (img, _) = chromium_strip_screen(&tabs, 2, "https://kernel.org/");
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img.clone()), Arc::new(img.clone())]);
        let src_adv = src.clone();
        act.set_advance(move || src_adv.advance());
        let act_w = act.clone();
        let windows = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
            let ws = chromium_x11("kernel.org - Chromium", true);
            if !act_w.right_clicks().is_empty() {
                let base = ws.strip_suffix("]}").unwrap_or(&ws).to_string();
                return Ok(format!(
                    r#"{base},{{"id":31457365,"title":"","class":"chromium-browser","instance":"chromium-browser","type":"menu","x":478,"y":39,"width":410,"height":578,"overrideRedirect":true,"state":[]}}]}}"#
                ));
            }
            Ok(ws)
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "rc1".into(),
            request: "right click on the tab with wikipedia".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows.clone()),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(4),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(10),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("right click on the tab");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.message()
        );
        let rc = act.right_clicks();
        assert!(
            rc.len() == 1 && act.clicks().is_empty() && act.keys().is_empty(),
            "right-clicks={:?} clicks={:?} keys={:?}, want one right click only",
            rc,
            act.clicks(),
            act.keys()
        );
        let (cx, cy) = rc[0];
        assert!(
            (238..476).contains(&cx) && (36..=64).contains(&cy),
            "the right click ({cx},{cy}) is not on the second tab's label (238..476, 36..64)"
        );
        let detail = rep.detail();
        assert!(
            detail.contains("opened the menu of the tab")
                && detail.to_lowercase().contains("wikipedia"),
            "detail = {detail:?}"
        );
        // Without a menu appearing, the right click is not claimed as a success.
        let act2 = FakeActuator::new();
        let rep2 = FakeReporter::new();
        let src2 = FrameSource::new(vec![Arc::new(img.clone()), Arc::new(img)]);
        let src2_adv = src2.clone();
        act2.set_advance(move || src2_adv.advance());
        let windows2 = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
            Ok(chromium_x11("kernel.org - Chromium", true))
        });
        let mut r2 = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "rc2".into(),
            request: "right click on the tab with wikipedia".into(),
            reporter: Some(rep2.clone()),
            actuator: Some(act2.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src2)),
            windows: Some(windows2),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(4),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        });
        let _ = r2.run(&Ctx::background()); // a failed task is reported, not an Err in Go
        assert_ne!(
            rep2.status(),
            STATUS_COMPLETED,
            "claimed the menu opened without one: {}",
            rep2.message()
        );
    }

    /// Live frames of a maximized Chromium window (read off the desktop): the
    /// strip is read tab by tab and the active tab is the one with the lighter
    /// face (Go: `TestLiveChromiumStrips`, needs the recorded screenshots in
    /// `testdata/`; ignored by default).
    #[test]
    #[ignore]
    fn live_chromium_strips() {
        let cases = [
            (
                "testdata/chromium-strip1.png",
                "Example Domain - Chromium",
                1,
                0,
                "Example",
                "Example",
            ),
            (
                "testdata/chromium-strip6.png",
                "Example Domain - Chromium",
                6,
                5,
                "New Tab",
                "Example Domain",
            ),
            (
                "testdata/chromium-strip12.png",
                "Wikipedia - Chromium",
                12,
                11,
                "New Tab",
                "viki wiki",
            ),
        ];
        for (file, title, ntabs, active, first, active_label) in cases {
            let Ok(raw) = std::fs::read(file) else {
                eprintln!("skip {file}: {file} not found");
                continue;
            };
            let Ok(img) = image::load_from_memory(&raw) else {
                panic!("{file}: cannot decode");
            };
            let img = Frame::from_rgba(
                img.to_rgba8().width(),
                img.to_rgba8().height(),
                img.to_rgba8().into_raw(),
            );
            let s = new_test_space();
            let wj = chromium_x11(title, true);
            let obs = s.new_observation(
                Some(Arc::new(img)),
                &wj,
                Point::new(1768, 87),
                true,
                Duration::ZERO,
            );
            let r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                ..Default::default()
            });
            let win = X11Window {
                id: 31457286,
                title: title.into(),
                class: "chromium-browser".into(),
                x: 0,
                y: 27,
                width: 1920,
                height: 1053,
                active: true,
                ..Default::default()
            };
            let Some(st) = r.browser_strip_of(&Ctx::background(), &obs, &win) else {
                panic!("{file}: no strip read");
            };
            assert_eq!(
                st.tabs.len(),
                ntabs,
                "{file}: tabs read = {} ({:?})",
                st.tabs.len(),
                st.labels
            );
            assert_eq!(
                st.active,
                active,
                "{file}: active = {} ({:?}), want {active}",
                st.active,
                label_at(&st.labels, st.active)
            );
            let f: Vec<String> = first.split_whitespace().map(str::to_string).collect();
            assert_ne!(
                tab_label_matches(&st.labels[0], &f),
                0,
                "{file}: first tab reads {:?}",
                st.labels[0]
            );
            let al: Vec<String> = active_label
                .split_whitespace()
                .map(str::to_string)
                .collect();
            assert_ne!(
                tab_label_matches(&st.labels[st.active as usize], &al),
                0,
                "{file}: the active tab reads {:?}",
                st.labels[st.active as usize]
            );
            for (i, tb) in st.tabs.iter().enumerate() {
                assert!(
                    tb.y0 <= 66 && tb.y1 >= 36 && (i == 0 || tb.x0 > st.tabs[i - 1].x0),
                    "{file}: tab {i} at {tb:?} is not in the strip row, in order"
                );
            }
        }
    }
}

/// Go: `r3v_fixes_test.go` — the Chromium tab strip drawn on a gradient (light
/// blue, lighter at the bottom rows) reads every tab.
#[cfg(test)]
mod r3v_gradient_tests {
    use super::*;
    use crate::test_support::{
        crash_page_test_font, draw_page_text_embedded, draw_page_text_font, fill, new_synth_screen,
        new_test_space,
    };
    use std::time::Duration;

    fn browser_x11_json(id: u32, title: &str, class: &str, active: bool, w: Rect) -> String {
        format!(
            r#"{{"windows":[{{"id":{id},"title":{title:?},"class":{class:?},"instance":{class:?},"type":"normal","x":{},"y":{},"width":{},"height":{},"active":{active},"state":[]}}]}}"#,
            w.x0,
            w.y0,
            w.w(),
            w.h()
        )
    }

    /// Go: `TestBrowserTabStripOnGradientReadsEveryTab`.
    #[test]
    fn browser_tab_strip_on_gradient_reads_every_tab() {
        let raw = crash_page_test_font();
        let draw = |img: &mut Frame, text: &str, size: f32, x: i32, y: i32| match &raw {
            Some(r) => {
                let _ = draw_page_text_font(img, r, text, size, [20, 20, 20, 255], x, y);
            }
            None => {
                let _ = draw_page_text_embedded(img, text, size, [20, 20, 20, 255], x, y);
            }
        };
        let mut img = new_synth_screen(1920, 1080).with_panel().img;
        let wr = Rect::new(0, 27, 1920, 1080);
        let strip = Rect::new(0, 27, 1920, 60);
        // The Chromium strip: light blue, lighter at the bottom rows.
        for y in strip.y0..strip.y1 {
            let f = (y - strip.y0) as f64 / strip.h() as f64;
            let c = [
                (174.0 + f * 37.0) as u8,
                (187.0 + f * 40.0) as u8,
                (208.0 + f * 45.0) as u8,
                255,
            ];
            fill(&mut img, Rect::new(0, y, 1920, y + 1), c);
        }
        // Inactive tab 1: title far left; its close x at the right end; a thin
        // tall separator between the tabs.
        draw(&mut img, "Example Domain", 14.0, 74, 40);
        draw(&mut img, "x", 12.0, 250, 41);
        fill(&mut img, Rect::new(274, 40, 277, 54), [160, 178, 205, 255]);
        // The active tab is a lighter block with its own title and close x.
        fill(&mut img, Rect::new(282, 33, 514, 60), [237, 242, 250, 255]);
        draw(&mut img, "Wikipedia", 14.0, 312, 40);
        draw(&mut img, "x", 12.0, 490, 41);
        // The new-tab "+", then the toolbar with the address bar, then the page.
        draw(&mut img, "+", 12.0, 526, 41);
        fill(&mut img, Rect::new(60, 70, 1820, 100), [255, 255, 255, 255]);
        draw(&mut img, "wikipedia.org", 14.0, 160, 78);
        fill(
            &mut img,
            Rect::new(0, 109, 1920, 1080),
            [250, 250, 250, 255],
        );

        let s = new_test_space();
        let wj = browser_x11_json(7, "Wikipedia - Chromium", "chromium", true, wr);
        let obs = s.new_observation(
            Some(Arc::new(img)),
            &wj,
            Point::new(1600, 900),
            true,
            Duration::ZERO,
        );
        obs.set_read_text(true);
        let ctx = Ctx::background();
        for cid in ["desktop.panel", "desktop.label", "browser.tab"] {
            let _ = s.ensure_evidence(&ctx, &obs, cid, 0);
        }
        let tabs = obs.evidence("browser.tab");
        assert_eq!(
            tabs.len(),
            2,
            "tabs read on the gradient strip = {} ({:?}), want 2 (the inactive tab and the active one)",
            tabs.len(),
            tabs.iter().map(|t| t.rect).collect::<Vec<_>>()
        );
    }
}

#[cfg(test)]
mod r3ai_tab_tests {
    use super::*;
    use crate::test_support::*;

    /// A website address in a request about a tab ("right click on the tab
    /// with example.com", ...) names that tab — the strip's tab, not a page
    /// to open.
    ///
    /// Go: `TestTabRequestWithDomainNamesTheTab` (r3ai_tab_fixes_test.go).
    #[test]
    fn test_tab_request_with_domain_names_the_tab() {
        let s = new_test_space();
        let g = s.graph();
        let rc = ResolveContext {
            site: "example.org".to_string(),
            on_screen: Some(Arc::new(|id: &str| {
                id == "browser.tab" || id == "web.page" || id == "desktop.web-browser"
            })),
            ..Default::default()
        };
        for (text, action, sel) in [
            ("right click on the tab with example.com", "act.right-click", "example.com"),
            ("right click on the tab with wikipedia", "act.right-click", "wikipedia"),
            ("switch to the tab with python.org", "act.click", "python.org"),
            ("close the tab with kernel.org", "act.close-tab", "kernel.org"),
            ("close the tab with example.com", "act.close-tab", "example.com"),
        ] {
            let Some(res) = resolve_local_ctx(g, text, &rc) else {
                panic!("{text:?} resolved to nil");
            };
            assert_eq!(res.concept_id, "browser.tab", "{text:?} -> concept {}, want browser.tab", res.concept_id);
            assert_eq!(res.action_id, action, "{text:?} -> action {}, want {action}", res.action_id);
            let got = param_str(&res, "select");
            assert_eq!(got, sel, "{text:?} -> select {got:?}, want {sel:?}");
        }
        // Navigation to a site is still navigation.
        for text in ["go to example.com", "open a new tab and go to example.com", "open example.com in a new tab"] {
            match resolve_local_ctx(g, text, &rc) {
                Some(res) if res.concept_id == "web.site" && param_str(&res, "domain") == "example.com" => {}
                other => panic!("{text:?} -> {other:?}, want the site to open"),
            }
        }
    }

    /// A page link that happens to share a tab's name is not what "click on
    /// the tab with wikipedia" wants: the words name a tab of the strip.
    ///
    /// Go: `TestPageLinkNeverTakesATabRequest` (r3ai_tab_fixes_test.go).
    #[test]
    fn test_page_link_never_takes_a_tab_request() {
        let s = new_test_space();
        let g = s.graph();
        let rc = ResolveContext {
            site: "en.wikipedia.org".to_string(),
            on_screen: Some(Arc::new(|_id: &str| true)),
            ..Default::default()
        };
        match resolve_local_ctx(g, "click on the tab with wikipedia", &rc) {
            Some(res) if res.concept_id == "browser.tab" => {}
            other => panic!("click on the tab with wikipedia -> {other:?}, want browser.tab"),
        }
    }

    /// A tab-row label read whole (it swallowed two tab titles) is not a tab
    /// of its own — the titles it swallowed are the tabs, so a strip of three
    /// tabs reads as three.
    ///
    /// Go: `TestMergedTabRowLabelDoesNotSwallowTheTitles` (r3ai_tab_fixes_test.rs).
    #[test]
    fn test_merged_tab_row_label_does_not_swallow_the_titles() {
        let mk = |r: Rect, text: &str| -> Arc<Evidence> {
            let mut e = Evidence::new("desktop.label", "pixel.text", 0.7, r);
            e.set_detail("text", text);
            Arc::new(e)
        };
        let labels: Vec<Arc<Evidence>> = vec![
            mk(Rect::new(72, 41, 137, 56), "wikipedia"),
            mk(Rect::new(144, 41, 231, 56), "the free encyclopedia"),
            mk(Rect::new(310, 41, 422, 56), "Example Domain"),
            mk(Rect::new(550, 42, 716, 51), "The Linux Kernel Archives"),
            // the whole row read as one label, one pixel shorter than the titles
            mk(Rect::new(11, 39, 422, 55), "wikipedia. the free ency x ( Example Domain"),
        ];
        let labels_for_read = labels.clone();
        let read_text = move |r: Rect| -> String {
            for l in &labels_for_read {
                if l.rect == r {
                    return l.detail_string("text");
                }
            }
            String::new()
        };
        let (_, tabs, _, _) = browser_chrome_rows(
            &labels,
            &[],
            Rect::new(0, 27, 1920, 1080),
            None,
            Some(&read_text),
        );
        // "wikipedia" and "the free encyclopedia" sit next to each other and
        // are one tab's title read in two: three tabs, none of them the whole row.
        assert_eq!(tabs.len(), 3, "tabs = {} ({:?}), want 3", tabs.len(), tabs.iter().map(|t| t.detail_string("text")).collect::<Vec<_>>());
        for tb in &tabs {
            assert!(tb.rect.w() <= 200, "a merged label stayed a tab: {:?} {:?}", tb.rect, tb.detail_string("text"));
        }
    }

    /// "click on Close other tabs" with the tab's menu open names that menu's
    /// entry; the entry's line is matched even when the letter reader dropped
    /// the spaces ("closeothertabs") or misread a letter.
    ///
    /// Go: `TestTabMenuEntryNamedAndMatched` (r3ai_tab_fixes_test.go).
    #[test]
    fn test_tab_menu_entry_named_and_matched() {
        for (text, want) in [
            ("click on Close other tabs", "close-others"),
            ("click on Close", "close"),
            ("click on Reopen closed tab", "reopen"),
            ("click on Close tabs to right", "close-right"),
            ("close the tab with kernel", ""), // no click: the strip's own tab
            ("what tabs are open?", ""),
        ] {
            let got = tab_menu_entry_kind(&tokenize(text));
            assert_eq!(got, want, "tabMenuEntryKind({text:?}) = {got:?}, want {want:?}");
        }
        for (txt, want) in [
            ("close other tabs", "close-others"),
            ("closeothertabs", "close-others"),
            ("Close other tabs", "close-others"),
            ("close tabs to the right", "close-right"),
            ("close tabs to the r1ght", "close-right"),
            ("Close", "close"),
            ("clos", "close"),
            ("Reopen closed tab", "reopen"),
        ] {
            assert!(tab_menu_line_match(txt, want), "tabMenuLineMatch({txt:?}, {want}) = false");
        }
        assert!(!tab_menu_line_match("New tab to the right", "close"), "new tab to the right matched the close entry");
    }
}
