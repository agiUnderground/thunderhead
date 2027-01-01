//! Port of `backend/internal/execution-engine/concept-space/v1/browsertab.go`.
//!
//! ---- Closing a browser tab ---------------------------------------------------
//!
//! A browser tab is closed the way a person does it: the browser window is
//! brought forward, its tab strip is picked, and the tab is closed with its
//! key (Ctrl+W) or its close button. The tab strip is read again from the
//! pixels afterwards: the tab is gone only when the strip shows fewer tabs
//! (or the last tab took the window with it). A click that changed nothing,
//! or a key that did nothing, is never reported as success.

use crate::*;
use chrono::Utc;
use std::sync::Arc;

impl Runner {
    /// Reports whether the request closes a browser tab: the tab concept of a
    /// browser (not a window's tab control and not the window itself), by
    /// "close tab" (act.close-tab) or "close" on the browser tab.
    pub(crate) fn closing_browser_tab(&self, res: &Resolution, act_on: &str) -> bool {
        if res.action_id != "act.close" && res.action_id != "act.close-tab" {
            return false;
        }
        act_on == "browser.tab"
            || act_on == "net.browser-tab"
            || self.s.graph().is_a(act_on, "browser.tab")
    }

    /// Returns the visible browser windows of a frame: the windows the window
    /// manager names as a browser (Firefox, Falkon, Chromium…).
    pub(crate) fn browser_windows(&self, obs: &Observation) -> Vec<X11Window> {
        let mut out = Vec::new();
        for w in x11_windows_of(obs) {
            if !w.app() || w.minimized || w.width < 400 || w.height < 240 {
                continue;
            }
            let name = program_named_by(self.s.graph(), &w);
            if name.is_empty() || !self.s.graph().is_a(&name, "desktop.web-browser") {
                continue;
            }
            out.push(w);
        }
        out
    }

    /// Reads the tab labels of one browser window from a frame's pixels: the
    /// browser chrome prober runs on this observation and the tabs found
    /// inside the window are returned.
    pub(crate) fn browser_tab_rects(
        &self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        wr: Rect,
    ) -> Vec<Rect> {
        if wr.is_empty() {
            return Vec::new();
        }
        let _ = self.s.ensure_evidence(ctx, obs, "browser.tab", 0);
        // The tab strip row, when the prober found it: only labels inside it
        // count as tabs (a stray label elsewhere in the window is not a tab).
        let mut bars: Vec<Rect> = Vec::new();
        for b in obs.evidence("browser.tab-bar") {
            if b.conf >= 0.4 && !b.rect.is_empty() {
                let (cx, cy) = b.rect.center();
                if wr.contains_point(cx, cy) && b.rect.overlaps(&wr) {
                    bars.push(b.rect);
                }
            }
        }
        let in_bars = |r: Rect| -> bool {
            if bars.is_empty() {
                return true;
            }
            let (cx, cy) = r.center();
            bars.iter().any(|b| b.pad(4).contains_point(cx, cy))
        };
        // The browser chrome prober reads the tab strip itself (one label per
        // tab); a text label that merely names "tab" (another prober's
        // reading) is only used when the strip itself was not read.
        let mut ev = obs.evidence("browser.tab");
        let own: Vec<Arc<Evidence>> = ev
            .iter()
            .filter(|e| e.prober_id == "pixel.browser")
            .cloned()
            .collect();
        if !own.is_empty() {
            ev = own;
        }
        let mut rects: Vec<Rect> = Vec::new();
        let mut seen: std::collections::HashSet<(i32, i32, i32, i32)> =
            std::collections::HashSet::new();
        for e in &ev {
            if e.conf < 0.4
                || e.rect.is_empty()
                || seen.contains(&(e.rect.x0, e.rect.y0, e.rect.x1, e.rect.y1))
            {
                continue;
            }
            let (cx, cy) = e.rect.center();
            if !wr.contains_point(cx, cy) || !wr.contains_rect(&e.rect) || !in_bars(e.rect) {
                continue;
            }
            // A reading wider than half the window or taller than a tab is the
            // whole tab row merged into one line (or the window's title bar),
            // not one tab.
            if e.rect.w() > wr.w() / 2 || e.rect.h() > 40 {
                continue;
            }
            seen.insert((e.rect.x0, e.rect.y0, e.rect.x1, e.rect.y1));
            rects.push(e.rect);
        }
        // Two readings of the same tab (the browser prober's tab label and a
        // text label that merely names "tab") overlap: they are one tab.
        // Pieces of one title a few pixels apart ("Search - Wikipedia" read in
        // two) are one tab too — a tab is separated from the next by its close
        // mark and the next tab's favicon.
        rects.sort_by_key(|r| r.x0);
        let mut out: Vec<Rect> = Vec::new();
        for r in rects {
            if let Some(last) = out.last_mut() {
                if r.y0 < last.y1 && r.y1 > last.y0 && r.x0 - last.x1 <= 18 {
                    *last = Rect::new(
                        last.x0.min(r.x0),
                        last.y0.min(r.y0),
                        last.x1.max(r.x1),
                        last.y1.max(r.y1),
                    );
                    continue;
                }
            }
            out.push(r);
        }
        out
    }

    /// Gives the browser window keyboard focus before the key is sent: by
    /// clicking a tab of its strip (a tab label is safe — the close "x" is a
    /// small mark of its own) or its title bar, never a window button.
    pub(crate) fn focus_browser_window(&mut self, ctx: &Ctx, w: &X11Window, tabs: &[Rect]) {
        if w.active || self.deps.actuator.is_none() {
            return;
        }
        let wr = w.rect();
        let (mut cx, mut cy) = (wr.x0 + wr.w() / 3, wr.y0 + 14.min(6.max(wr.h() / 16)));
        // The empty strip right of the new-tab "+" focuses the window without
        // switching to whichever tab lies under the pointer.
        if let (bx, by, true) = self.browser_focus_spot(ctx, wr) {
            cx = bx;
            cy = by;
        } else if let Some(last) = tabs.last() {
            (cx, cy) = last.center();
        }
        let Some(act) = self.deps.actuator.clone() else {
            return;
        };
        // The cursor goes into the window first; a click lands where the
        // pointer is.
        let _ = act.move_to(ctx, cx, cy);
        sleep_ctx(ctx, std::time::Duration::from_millis(80));
        if act.click(ctx, cx, cy).is_err() {
            return;
        }
        self.event(
            "act",
            "browser.window",
            "x11.windows",
            &format!("focused the browser window at ({cx},{cy})"),
        );
        sleep_ctx(ctx, std::time::Duration::from_millis(120));
    }

    /// Closes a tab of the browser on screen and confirms it: the browser
    /// window is focused, Ctrl+W is sent to it, and the tab strip is measured
    /// again from the pixels until it shows fewer tabs (or the last tab took
    /// the window away). The tab still being there is a failure.
    pub(crate) fn close_browser_tab(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let _ = res;
        self.set_phase(PHASE_OBSERVE);
        self.subtask(2, "Observe the browser's tab strip", true, None);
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
        let wins = self.browser_windows(&obs);
        if wins.is_empty() {
            return Err(self.fail(
                ctx,
                "close browser tab did not succeed: no browser window is open to close a tab in",
            ));
        }
        // The browser to act on: the active one (the browser the person is
        // looking at), else the one with the most tabs on its strip.
        struct Cand {
            w: X11Window,
            tabs: Vec<Rect>,
        }
        let mut best: Option<Cand> = None;
        for w in wins {
            let tabs = self.browser_tab_rects(ctx, &obs, w.rect());
            let c = Cand { w, tabs };
            match &best {
                None => best = Some(c),
                Some(b) => {
                    if c.w.active && !b.w.active {
                        best = Some(c);
                    } else if c.w.active == b.w.active && c.tabs.len() > b.tabs.len() {
                        best = Some(c);
                    }
                }
            }
        }
        let Some(best) = best else {
            return Err(self.fail(
                ctx,
                "close browser tab did not succeed: no browser window is open to close a tab in",
            ));
        };
        let w = best.w;
        let tabs_before = best.tabs;
        let title_before = w.title.clone();
        self.event(
            "observe",
            "browser.tab",
            "pixel.browser",
            &format!(
                "browser window {:?} has {} tab(s) on its strip",
                w.title,
                tabs_before.len()
            ),
        );
        self.subtask(
            2,
            &format!(
                "Close a tab of {} ({} tab(s) on its strip)",
                w.title,
                tabs_before.len()
            ),
            true,
            None,
        );

        // The browser window gets the keyboard focus, then the tab is closed
        // with the key every browser binds to it.
        self.set_phase(PHASE_ACT);
        self.focus_browser_window(ctx, &w, &tabs_before);
        let act_start = Utc::now();
        let Some(act) = self.deps.actuator.clone() else {
            return Err(self.fail(ctx, "close browser tab did not succeed: no actuator"));
        };
        let ctrl = vec!["ctrl".to_string()];
        if let Err(err) = act.tap_key(ctx, "w", Some(&ctrl)) {
            return Err(self.fail(
                ctx,
                &format!("close browser tab did not succeed: ctrl+w could not be sent: {err}"),
            ));
        }
        self.event(
            "act",
            "browser.tab",
            "",
            &format!(
                "sent ctrl+w to {} to close the current tab ({} tab(s) before)",
                w.title,
                tabs_before.len()
            ),
        );
        self.s.memory().record_action(
            "browser.tab",
            "browser tab",
            "ctrl+w to close the current tab",
        );
        self.ep_mut().attempts.push(Attempt {
            index: 1,
            rect: w.rect(),
            action_id: "act.key".to_string(),
            at: act_start,
            plan_edge: "human:ctrl+w".to_string(),
            goal: "act.close-tab".to_string(),
            concept_id: "browser.tab".to_string(),
            ..Default::default()
        });

        let mut exp = ExpectationState {
            concept_id: "browser.tab".to_string(),
            concept_name: "browser tab closed".to_string(),
            relation: "tab-closed".to_string(),
            min_ms: 150,
            max_ms: 4000,
            status: "waiting".to_string(),
            ..Default::default()
        };
        self.ep_mut().expectations = vec![Arc::new(exp.clone())];
        self.event_nums(
            "expect",
            "browser.tab",
            "",
            "browser tab closed (the tab strip shows fewer tabs) in 0.2–4.0s",
            &[exp.min_ms, exp.max_ms, 0],
        );
        self.set_phase(PHASE_VERIFY);
        self.subtask(
            4,
            "Verify the browser tab closed (tab strip re-measured)",
            true,
            None,
        );

        let deadline = scaled_deadline(scaled_wait(exp.max_ms));
        let mut last_count = tabs_before.len() as i32;
        let mut last_title = title_before.clone();
        sleep_ctx(ctx, std::time::Duration::from_millis(250));
        while !ctx.is_done() {
            let Some(obs2) = self.observe(ctx, true) else {
                break;
            };
            let mut cur: Option<X11Window> = None;
            for w2 in x11_windows_of(&obs2) {
                if w2.id == w.id && !w2.minimized {
                    cur = Some(w2);
                    break;
                }
            }
            let Some(cur) = cur else {
                // The last tab closed the window with it: the tab is gone.
                exp.status = "met".to_string();
                exp.actual_ms = (Utc::now() - act_start).num_milliseconds();
                self.ep_mut().expectations = vec![Arc::new(exp.clone())];
                self.event_nums(
                    "met",
                    "browser.tab",
                    "x11.windows",
                    &format!(
                        "the browser window closed with its last tab ({}): the tab is gone",
                        w.title
                    ),
                    &[exp.min_ms, exp.max_ms, exp.actual_ms],
                );
                self.subtask(
                    4,
                    "The browser tab closed (the window closed with its last tab)",
                    false,
                    None,
                );
                self.s.memory().record_event(
                    "goal-met",
                    "browser.tab",
                    "browser tab",
                    "the tab closed with the browser's last tab",
                    exp.actual_ms,
                );
                return self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "close browser tab: ctrl+w closed the tab; the browser window closed with its last tab ({}) after {}ms",
                        w.title, exp.actual_ms
                    ),
                );
            };
            let tabs_after = self.browser_tab_rects(ctx, &obs2, cur.rect());
            last_count = tabs_after.len() as i32;
            last_title = cur.title.clone();
            if !tabs_before.is_empty()
                && !tabs_after.is_empty()
                && tabs_after.len() < tabs_before.len()
            {
                exp.status = "met".to_string();
                exp.actual_ms = (Utc::now() - act_start).num_milliseconds();
                exp.posterior = 0.95;
                self.ep_mut().expectations = vec![Arc::new(exp.clone())];
                self.event_nums(
                    "met",
                    "browser.tab",
                    "pixel.browser",
                    &format!(
                        "the tab strip shows {} tab(s) now, {} before: the tab closed",
                        tabs_after.len(),
                        tabs_before.len()
                    ),
                    &[exp.min_ms, exp.max_ms, exp.actual_ms],
                );
                self.subtask(
                    4,
                    &format!(
                        "The browser tab closed ({} → {} tabs)",
                        tabs_before.len(),
                        tabs_after.len()
                    ),
                    false,
                    None,
                );
                self.s.memory().record_event(
                    "goal-met",
                    "browser.tab",
                    "browser tab",
                    &format!(
                        "tab closed: the tab strip shows {} tab(s) instead of {}",
                        tabs_after.len(),
                        tabs_before.len()
                    ),
                    exp.actual_ms,
                );
                return self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "close browser tab: ctrl+w closed the tab; the tab strip shows {} tab(s) instead of {} after {}ms",
                        tabs_after.len(),
                        tabs_before.len(),
                        exp.actual_ms
                    ),
                );
            }
            if !cur.title.is_empty() && cur.title != title_before {
                // The window title names another page now: the active tab
                // closed and the next one is shown (the strip's own count may
                // miss the active tab's label, which is drawn on the tab's
                // white face).
                exp.status = "met".to_string();
                exp.actual_ms = (Utc::now() - act_start).num_milliseconds();
                exp.posterior = 0.85;
                self.ep_mut().expectations = vec![Arc::new(exp.clone())];
                self.event_nums(
                    "met",
                    "browser.tab",
                    "x11.windows",
                    &format!(
                        "the browser window title changed to {:?} (was {:?}): the active tab closed",
                        cur.title, title_before
                    ),
                    &[exp.min_ms, exp.max_ms, exp.actual_ms],
                );
                self.subtask(
                    4,
                    "The browser tab closed (the window title names another page)",
                    false,
                    None,
                );
                return self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "close browser tab: ctrl+w closed the tab; the browser now shows {:?} after {}ms",
                        cur.title, exp.actual_ms
                    ),
                );
            }
            if Utc::now() > deadline {
                break;
            }
            sleep_ctx(ctx, std::time::Duration::from_millis(250));
        }
        if ctx.is_done() {
            return Err(self.cancel(ctx));
        }
        exp.status = "missed".to_string();
        exp.actual_ms = (Utc::now() - act_start).num_milliseconds();
        self.ep_mut().expectations = vec![Arc::new(exp.clone())];
        let mut why = format!(
            "the browser still shows {} tab(s) after ctrl+w (was {}): the tab did not close",
            last_count,
            tabs_before.len()
        );
        if tabs_before.is_empty() && last_count == 0 {
            why = format!(
                "the browser's tab strip could not be read before or after ctrl+w (window title {:?}): the tab close cannot be confirmed",
                last_title
            );
        }
        self.event_nums(
            "missed",
            "browser.tab",
            "",
            &why,
            &[exp.min_ms, exp.max_ms, exp.actual_ms],
        );
        self.subtask(4, &why, false, None);
        self.event("judge", "browser.tab", "", &what_did_not_happen(&why));
        Err(self.fail(ctx, &format!("close browser tab did not succeed: {why}")))
    }

    /// Closes several tabs of the browser on screen ("close previous three
    /// tabs"): how many tabs the strip has is read from the pixels, then the
    /// tabs are closed one at a time and the strip is measured again after
    /// each close — a tab that does not disappear is a failure, never
    /// reported as closed. "previous" tabs are the ones before the active
    /// tab: the leftmost remaining tab is chosen and closed, keeping the last
    /// one.
    pub(crate) fn close_browser_tabs(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        n: i32,
        previous: bool,
    ) -> anyhow::Result<()> {
        let mut n = n;
        if n < 1 {
            n = 1;
        }
        self.set_phase(PHASE_OBSERVE);
        let Some(obs) = self.observe(ctx, true) else {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            return Err(self.fail(
                ctx,
                "close browser tabs did not succeed: the screen could not be captured",
            ));
        };
        self.dismiss_session_dialog(ctx);
        let wins = self.browser_windows(&obs);
        if wins.is_empty() {
            return Err(self.fail(
                ctx,
                "close browser tabs did not succeed: no browser window is open to close tabs in",
            ));
        }
        let Some(st) = self.active_browser_strip(ctx, &obs) else {
            // The strip could not be read: one tab can still be closed by
            // Ctrl+W.
            return self.close_browser_tab(ctx, res);
        };
        let w = st.w.clone();
        let tabs_before = st.tabs.len() as i32;
        let mut want = n;
        if previous && want > tabs_before - 1 {
            want = tabs_before - 1; // the active tab is not one of the previous ones
        }
        if want > tabs_before {
            want = tabs_before;
        }
        if want < 1 {
            return self.finish(
                STATUS_COMPLETED,
                &format!(
                    "{}: the browser has {} tab(s) on its strip and the active one is the first: no previous tab to close",
                    ep_request(self),
                    tabs_before
                ),
            );
        }
        let kind = if previous { "previous" } else { "active" };
        self.event(
            "observe",
            "browser.tab",
            "pixel.browser",
            &format!(
                "browser window {:?} has {} tab(s) on its strip ({}); the active one is {:?}; closing {} {} tab(s)",
                w.title,
                tabs_before,
                st.labels.join(" | "),
                label_at(&st.labels, st.active),
                want,
                kind
            ),
        );
        self.subtask(
            2,
            &format!(
                "Close {} {} tab(s) of {} ({} tab(s) on its strip)",
                want, kind, w.title, tabs_before
            ),
            true,
            None,
        );
        let mut closed = 0i32;
        let mut why = String::new();
        let mut cur: Option<BrowserStrip> = Some(st);
        for _ in 0..want {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            if cur.as_ref().map(|c| c.tabs.is_empty()).unwrap_or(true) {
                let Some(o) = self.observe(ctx, true) else {
                    why = "the screen could not be read while closing tabs".to_string();
                    break;
                };
                let w2 = x11_window_in_obs(&o, w.id);
                let Some(w2) = w2 else {
                    // The last tab took the window with it: the rest are gone
                    // too.
                    closed = want;
                    break;
                };
                cur = self.browser_strip_of(ctx, &o, &w2);
                if cur.is_none() {
                    why = "the tab strip could not be read".to_string();
                    break;
                }
            }
            let Some(c) = cur.as_ref() else { break };
            if previous && c.tabs.len() <= 1 {
                break; // only the active tab is left
            }
            if previous {
                // The tab before the active one: the one just left of it (the
                // leftmost one when the active tab is not known). It is shown
                // by a click on its label, then closed — the click lands
                // inside the title (a click on the close mark would close it
                // unshown, and Ctrl+W then a second one).
                let mut target = -1i32;
                if c.active > 0 {
                    target = c.active - 1;
                } else if c.active < 0 {
                    target = 0;
                }
                if target < 0 {
                    why = "the active tab is the first one: no previous tab to close".to_string();
                    break;
                }
                let (st2, ok) = self.show_tab(ctx, c, target as usize);
                if !ok {
                    why = format!(
                        "the tab {:?} could not be shown",
                        label_at(&c.labels, target)
                    );
                    break;
                }
                if let Some(s2) = st2.filter(|s| s.w.id == w.id) {
                    cur = Some(s2);
                }
                sleep_ctx(ctx, std::time::Duration::from_millis(150));
            } else {
                let tabs = c.tabs.clone();
                self.focus_browser_window(ctx, &w, &tabs);
            }
            let Some(c) = cur.as_ref() else { break };
            let n = c.tabs.len() as i32;
            let title_before = c.w.title.clone();
            let (after, ok, close_why) = self.close_shown_tab(ctx, &w, n, &title_before);
            self.event(
                "act",
                "browser.tab",
                "",
                &format!(
                    "sent ctrl+w to {} to close a tab ({} tab(s) before)",
                    w.title, n
                ),
            );
            if !ok {
                if after.is_some() {
                    cur = after;
                }
                why = close_why;
                break;
            }
            cur = match after {
                Some(a) if !a.tabs.is_empty() => Some(a),
                _ => None,
            };
            closed += 1;
        }
        if ctx.is_done() {
            return Err(self.cancel(ctx));
        }
        if closed == 0 {
            if why.is_empty() {
                why = "no tab closed".to_string();
            }
            self.event("missed", "browser.tab", "", &why);
            return Err(self.fail(ctx, &format!("close browser tabs did not succeed: {why}")));
        }
        // The strip as it is now, for the report.
        let mut now = "the browser window closed with its last tab".to_string();
        if let Some(c) = cur.as_ref().filter(|c| !c.tabs.is_empty()) {
            now = format!(
                "the tab strip shows {} tab(s) now ({} before)",
                c.tabs.len(),
                tabs_before
            );
        } else if let Some(o) = self.observe(ctx, true) {
            if let Some(w2) = x11_window_in_obs(&o, w.id) {
                if let Some(s2) = self.browser_strip_of(ctx, &o, &w2) {
                    now = format!(
                        "the tab strip shows {} tab(s) now ({} before)",
                        s2.tabs.len(),
                        tabs_before
                    );
                }
            }
        }
        if closed < want {
            let msg = format!("closed {} of {} tabs: {}; {}", closed, want, now, why);
            self.event("missed", "browser.tab", "", &msg);
            return Err(self.fail(ctx, &format!("close browser tabs did not succeed: {msg}")));
        }
        self.subtask(
            4,
            &format!("Closed {} browser tab(s): {}", closed, now),
            false,
            None,
        );
        self.s.memory().record_event(
            "goal-met",
            "browser.tab",
            "browser tab",
            &format!("{} tab(s) closed: {}", closed, now),
            0,
        );
        self.finish(
            STATUS_COMPLETED,
            &format!("{}: closed {} tab(s), {}", ep_request(self), closed, now),
        )
    }
}

/// Phrases a failed tab close: nothing is claimed to have closed when the tab
/// strip still shows the tabs.
pub fn what_did_not_happen(why: &str) -> String {
    format!("the tab is still there: {why}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame of `w`×`h` with the given solid rectangles painted on black.
    fn solid_frame(w: u32, h: u32, fills: &[(Rect, [u8; 4])]) -> Frame {
        let mut f = Frame::new(w, h);
        for (r, c) in fills {
            for y in r.y0..r.y1 {
                for x in r.x0..r.x1 {
                    f.set(x, y, *c);
                }
            }
        }
        f
    }

    #[test]
    fn browser_tab_rects_merges_split_titles() {
        let s = match Space::new_space(None, "", Config::default()) {
            Ok(s) => s,
            Err(_) => return, // the seeded space is unavailable (stub build)
        };
        let img = solid_frame(1920, 1080, &[]);
        let wr = Rect::new(0, 27, 1920, 1080);
        let obs = Observation::new_shared(0, Some(Arc::new(img)), None);
        obs.add(Evidence::new(
            "browser.tab-bar",
            "pixel.browser",
            0.75,
            Rect::new(2, 35, 1918, 60),
        ));
        for r in [
            Rect::new(72, 41, 128, 53),  // a tab
            Rect::new(300, 39, 420, 55), // a second tab
            Rect::new(500, 41, 560, 53), // "Search"
            Rect::new(575, 41, 660, 53), // "Wikipedia" — same tab, a few pixels apart
        ] {
            obs.add(Evidence::new("browser.tab", "pixel.browser", 0.75, r));
        }
        // A text label naming "tab" from another prober: not used while the
        // strip itself was read.
        obs.add(Evidence::new(
            "browser.tab",
            "pixel.letters",
            0.9,
            Rect::new(0, 27, 1920, 61),
        ));
        let r = Runner::new(RunnerDeps {
            space: Some(s),
            ..Default::default()
        });
        let ctx = Ctx::background();
        let tabs = r.browser_tab_rects(&ctx, &obs, wr);
        assert_eq!(
            tabs.len(),
            3,
            "tabs = {tabs:?}, want 3 (two tabs and the split title as one)"
        );
    }
}

/// Go: `browsertab_test.go` — closing a browser's tab: the resolution, the
/// tab strip read from pixels, and the close verified (Ctrl+W sent, strip
/// measured again).
#[cfg(test)]
mod browsertab_tests {
    use super::*;
    use crate::test_support::{
        FakeActuator, FakeReporter, FrameSource, crash_page_test_font, draw_page_text_embedded,
        draw_page_text_font, fill, frame_capture, new_synth_screen, new_test_space,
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

    /// Draws a browser window with a title bar, a tab strip of real-text tab
    /// labels (the letter reader reads them) and a toolbar with the address
    /// bar (Go: `paintBrowserScreen`).
    fn paint_browser_screen(tabs: &[&str], title: &str, url: &str) -> Frame {
        // Go draws the screen with `crashPageTestFont` (a sans font); the
        // embedded JetBrains Mono is the fallback when none is installed.
        let raw = crash_page_test_font();
        let draw = |img: &mut Frame, text: &str, size: f32, x: i32, y: i32| -> Rect {
            let color = [20, 20, 20, 255];
            match &raw {
                Some(r) => draw_page_text_font(img, r, text, size, color, x, y),
                None => draw_page_text_embedded(img, text, size, color, x, y),
            }
        };
        let mut img = new_synth_screen(1920, 1080).img;
        let win = Rect::new(200, 100, 1700, 900);
        fill(&mut img, win, [0xf2, 0xf2, 0xf2, 255]);
        fill(
            &mut img,
            Rect::new(win.x0, win.y0, win.x1, win.y0 + 28),
            [0xc8, 0xc8, 0xc8, 255],
        );
        draw_page_text_embedded(
            &mut img,
            title,
            16.0,
            [20, 20, 20, 255],
            win.x0 + win.w() / 2 - 60,
            win.y0 + 5,
        );
        let mut x = win.x0 + 24;
        for name in tabs {
            let r = draw(&mut img, name, 16.0, x, win.y0 + 36);
            x = r.x1 + 70;
            draw(&mut img, "x", 12.0, x, win.y0 + 40);
            x += 90;
        }
        draw_page_text_embedded(
            &mut img,
            url,
            14.0,
            [20, 20, 20, 255],
            win.x0 + 400,
            win.y0 + 72,
        );
        fill(
            &mut img,
            Rect::new(win.x0 + 10, win.y0 + 100, win.x1 - 10, win.y1 - 10),
            [0xfa, 0xfa, 0xfa, 255],
        );
        img
    }

    /// "close browser tab" (and "close the tab" with a browser open) is the
    /// browser's own tab, closed as a tab (act.close-tab) — never the generic
    /// desktop tab and never the browser window (Go:
    /// `TestCloseBrowserTabResolvesToTheBrowsersTab`).
    #[test]
    fn close_browser_tab_resolves_to_the_browsers_tab() {
        let g = crate::seed_graph();
        let browser_on_screen = ResolveContext {
            on_screen: Some(Arc::new(|id: &str| {
                matches!(
                    id,
                    "browser.tab" | "browser.tab-bar" | "desktop.web-browser"
                )
            })),
            ..Default::default()
        };
        let site = ResolveContext {
            site: "kernel.org".into(),
            ..Default::default()
        };
        let empty = ResolveContext::default();
        for req in [
            "close browser tab",
            "close the browser tab",
            "close the tab",
            "close this tab",
            "close tab",
        ] {
            for rc in [&browser_on_screen, &site, &empty] {
                let res =
                    resolve_local_ctx(&g, req, rc).unwrap_or_else(|| panic!("{req:?} -> nil"));
                assert!(
                    res.concept_id == "browser.tab" || g.is_a(&res.concept_id, "browser.tab"),
                    "{req:?} resolved to {}, want the browser's tab",
                    res.concept_id
                );
                assert_eq!(
                    res.action_id, "act.close-tab",
                    "{req:?} resolved to action {}, want act.close-tab (closing the tab, not the window)",
                    res.action_id
                );
            }
        }
        // The browser tab has its own aliases and its own way: Ctrl+W.
        let c = g
            .get("browser.tab")
            .unwrap_or_else(|| panic!("browser.tab missing"));
        assert!(
            c.aliases.iter().any(|a| a == "browser tab"),
            "browser.tab must be named by its own words: {c:?}"
        );
        assert!(
            !g.out("act.close-tab", REL_MEANS).is_empty(),
            "browser.tab has no way to close a tab (act.close-tab)"
        );
    }

    /// The browser chrome prober reads the tab strip from the pixels: one tab
    /// per tab label, not the toolbar row, not the window title, not the close
    /// marks (Go: `TestBrowserTabStripReadFromPixels`).
    #[test]
    fn browser_tab_strip_read_from_pixels() {
        let img2 = paint_browser_screen(
            &["Example Domain", "Wikipedia"],
            "Wikipedia - Falkon",
            "https://example.com/",
        );
        let img1 =
            paint_browser_screen(&["Wikipedia"], "Wikipedia - Falkon", "https://example.com/");
        let s = new_test_space();
        let wr = Rect::new(200, 100, 1700, 900);
        let wj = browser_x11_json(7, "Wikipedia - Falkon", "falkon", true, wr);
        let obs2 = s.new_observation(
            Some(Arc::new(img2)),
            &wj,
            Point::new(960, 540),
            true,
            Duration::ZERO,
        );
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        let tabs2 = r.browser_tab_rects(&Ctx::background(), &obs2, wr);
        assert_eq!(
            tabs2.len(),
            2,
            "tabs read = {} ({tabs2:?}), want 2",
            tabs2.len()
        );
        let obs1 = s.new_observation(
            Some(Arc::new(img1)),
            &wj,
            Point::new(960, 540),
            true,
            Duration::ZERO,
        );
        let tabs1 = r.browser_tab_rects(&Ctx::background(), &obs1, wr);
        assert_eq!(
            tabs1.len(),
            1,
            "tabs read = {} ({tabs1:?}), want 1",
            tabs1.len()
        );
        // The tab strip itself is on screen: the browser's context for "close the tab".
        assert!(
            !obs2.evidence("browser.tab-bar").is_empty(),
            "no tab strip evidence"
        );
    }

    /// Closing a browser tab: the browser is focused if needed, Ctrl+W is sent,
    /// and the tab strip is measured again — 2 tabs becoming 1 confirms it
    /// (Go: `TestCloseBrowserTabClosesAndVerifies`).
    #[test]
    fn close_browser_tab_closes_and_verifies() {
        let wr = Rect::new(200, 100, 1700, 900);
        let img2 = paint_browser_screen(
            &["Example Domain", "Wikipedia"],
            "Wikipedia - Falkon",
            "https://example.com/",
        );
        let img1 =
            paint_browser_screen(&["Wikipedia"], "Wikipedia - Falkon", "https://example.com/");
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img2), Arc::new(img1)]);
        let src_adv = src.clone();
        act.set_advance(move || src_adv.advance());
        let act_w = act.clone();
        let windows = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
            if act_w.keys().is_empty() {
                return Ok(browser_x11_json(
                    7,
                    "Wikipedia - Falkon",
                    "falkon",
                    true,
                    wr,
                ));
            }
            Ok(browser_x11_json(
                7,
                "Example Domain - Falkon",
                "falkon",
                true,
                wr,
            ))
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "tab1".into(),
            request: "close the tab".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(10),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("close the tab");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({}), want completed",
            rep.status(),
            rep.message()
        );
        assert_eq!(
            act.keys(),
            vec!["ctrl+w".to_string()],
            "keys = {:?}, want [ctrl+w]",
            act.keys()
        );
        assert!(
            act.clicks().is_empty(),
            "the active browser needs no focus click: clicks = {:?}",
            act.clicks()
        );
        let ep = r.episode();
        assert!(
            ep.expectations
                .iter()
                .any(|e| e.relation == "tab-closed" && e.status == "met"),
            "expectations = {:?}, want the tab-closed expectation met",
            ep.expectations
        );
        assert!(
            rep.detail().contains("1 tab(s) instead of 2"),
            "detail = {:?}, want the tab strip count 2 → 1",
            rep.detail()
        );
    }

    /// A Ctrl+W that changes nothing (the tab is still there) is a failure:
    /// the engine must never report the tab closed when the strip still shows
    /// it (Go: `TestCloseBrowserTabFailsWhenTheTabStays`).
    #[test]
    fn close_browser_tab_fails_when_the_tab_stays() {
        let wr = Rect::new(200, 100, 1700, 900);
        let img = paint_browser_screen(
            &["Example Domain", "Wikipedia"],
            "Wikipedia - Falkon",
            "https://example.com/",
        );
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img.clone()), Arc::new(img)]);
        let src_adv = src.clone();
        act.set_advance(move || src_adv.advance());
        let windows = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
            Ok(browser_x11_json(
                7,
                "Wikipedia - Falkon",
                "falkon",
                true,
                wr,
            ))
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "tab2".into(),
            request: "close the tab".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(4),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(6),
            ..Default::default()
        });
        let _ = r.run(&Ctx::background()); // a failed task is reported, not an Err in Go
        assert_ne!(
            rep.status(),
            STATUS_COMPLETED,
            "the tab is still on screen but the task reported {}: {}",
            rep.status(),
            rep.message()
        );
        assert_eq!(
            rep.status(),
            STATUS_BROKEN,
            "status = {}, want broken",
            rep.status()
        );
        assert!(
            rep.detail().contains("still shows 2 tab(s)"),
            "detail = {:?}, want it to say the tab did not close",
            rep.detail()
        );
        // The engine must not have sent Escape or another key that tries to
        // "close" the browser window in place of the tab.
        for k in act.keys() {
            assert_eq!(k, "ctrl+w", "unexpected key {k:?}");
        }
    }

    /// An inactive browser window is focused first (the pointer goes into its
    /// tab strip / title bar), then Ctrl+W closes the tab (Go:
    /// `TestCloseBrowserTabFocusesInactiveBrowser`).
    #[test]
    fn close_browser_tab_focuses_inactive_browser() {
        let wr = Rect::new(200, 100, 1700, 900);
        let img2 = paint_browser_screen(
            &["Example Domain", "Wikipedia"],
            "Wikipedia - Falkon",
            "https://example.com/",
        );
        let img1 =
            paint_browser_screen(&["Wikipedia"], "Wikipedia - Falkon", "https://example.com/");
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img2), Arc::new(img1)]);
        let src_adv = src.clone();
        let act_c = act.clone();
        act.set_advance(move || {
            if !act_c.keys().is_empty() {
                src_adv.advance();
            }
        });
        let windows = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
            Ok(browser_x11_json(
                7,
                "Wikipedia - Falkon",
                "falkon",
                false,
                wr,
            ))
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "tab3".into(),
            request: "close browser tab".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("close browser tab");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.message()
        );
        let clicks = act.clicks();
        assert!(
            !clicks.is_empty(),
            "the inactive browser was not focused: clicks = {clicks:?}"
        );
        let (cx, cy) = clicks[0];
        assert!(
            wr.contains_point(cx, cy),
            "focus click ({cx},{cy}) is outside the browser window {wr:?}"
        );
        assert_eq!(act.keys(), vec!["ctrl+w".to_string()], "keys");
    }

    /// When no browser window is open, closing a browser tab fails honestly
    /// (Go: `TestCloseBrowserTabWithoutBrowserFails`).
    #[test]
    fn close_browser_tab_without_browser_fails() {
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let img = new_synth_screen(1920, 1080).img;
        let src = FrameSource::new(vec![Arc::new(img)]);
        let src_adv = src.clone();
        act.set_advance(move || src_adv.advance());
        let windows = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
            Ok(r#"{"windows":[]}"#.to_string())
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "tab4".into(),
            request: "close browser tab".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            ..Default::default()
        });
        let _ = r.run(&Ctx::background()); // a failed task is reported, not an Err in Go
        assert_ne!(
            rep.status(),
            STATUS_COMPLETED,
            "reported success with no browser open: {}",
            rep.message()
        );
        assert!(
            rep.detail().contains("no browser window"),
            "detail = {:?}",
            rep.detail()
        );
        assert!(
            act.keys().is_empty(),
            "keys sent without a browser: {:?}",
            act.keys()
        );
    }
}
