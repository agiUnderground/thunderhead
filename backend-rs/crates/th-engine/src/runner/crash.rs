//! Port of `backend/internal/execution-engine/concept-space/v1/crash.go`.
//!
//! A tab can crash while a task runs: the browser replaces the page with its
//! crash page ("Gah. Your tab just crashed.") and a Restore This Tab button.
//! The engine restores the tab the way a person would: click Restore This Tab
//! and wait for the page to come back.

use crate::*;

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;

impl Runner {
    /// Returns the crashed-tab instance identified on the frame and the restore
    /// button of the crash page, when they are there (Go's `crashPageOn`).
    pub fn crash_page_on(&mut self, ctx: &Ctx, obs: &Arc<Observation>) -> (Option<Arc<Instance>>, Option<Arc<Instance>>) {
        let ev = self.s.new_evaluator(obs);
        let mut page: Option<Arc<Instance>> = None;
        for inst in ev.evaluate(ctx, "browser.crash-page", 4) {
            if inst.identified && !inst.rect.is_empty() {
                page = Some(inst);
                break;
            }
        }
        let btn = self.s.crash_restore_button(ctx, &ev, obs);
        if page.is_none() {
            // The crash message alone names the crashed tab ("Gah. Your tab
            // just crashed."), even when the page's own box was not read
            // separately.
            for inst in ev.evaluate(ctx, "browser.tab-crashed", 4) {
                if inst.identified && !inst.rect.is_empty() {
                    page = Some(inst);
                    break;
                }
            }
        }
        if page.is_none() && btn.is_some() {
            // The restore button is the crash page's button: the page is there.
            page = btn.clone();
        }
        (page, btn)
    }

    /// Restores a browser tab that crashed, the way a person would: it clicks
    /// "Restore This Tab" on the browser's crash page and waits for the page
    /// to load again. `obs` is the frame to look at (`None` takes a fresh full
    /// look). It reports whether a crashed tab was seen and restored (Go's
    /// `recoverCrashedTab`).
    pub fn recover_crashed_tab(&mut self, ctx: &Ctx, obs: Option<Arc<Observation>>) -> bool {
        let Some(act) = self.deps.actuator.clone() else {
            return false;
        };
        if self.deps.capture.is_none() || ctx.is_done() {
            return false;
        }
        let obs = match obs {
            Some(o) => Some(o),
            None => self.observe(ctx, true),
        };
        let Some(obs) = obs else {
            return false;
        };
        if ctx.is_done() {
            return false;
        }
        // The page's text is read by the page text prober normally (the letter
        // reader skips the page). A browser crash page is the exception: its
        // words are read by the letter reader, which names the crash page and
        // its Restore button. The page text says whether this is one.
        if !obs.force_letter_page() {
            let _ = self.s.ensure_evidence(ctx, &obs, "web.page", 0);
            let _ = self.s.ensure_prober(ctx, &obs, "pixel.page-text", "web.page.button", "web.page");
            if page_text_is_crash(&obs) {
                obs.set_force_letter_page(true);
            }
        }
        let (page, btn) = self.crash_page_on(ctx, &obs);
        let Some(page) = page else {
            return false;
        };
        self.event(
            "recover",
            "browser.crash-page",
            "pixel.letters",
            &format!(
                "a browser tab crashed (crash page at {}): restoring it the way a person would",
                fmt_rect(page.rect)
            ),
        );
        self.s.memory().record_event(
            "recover",
            "browser.crash-page",
            "crashed tab",
            &format!(
                "a browser tab crashed (crash page at {}); clicking Restore This Tab",
                fmt_rect(page.rect)
            ),
            0,
        );
        if let Some(btn) = &btn {
            let (cx, cy) = btn.rect.center();
            self.event("act", "browser.crash-reload-button", "pixel.letters", &format!("click Restore This Tab at ({cx},{cy})"));
            if let Err(e) = act.click(ctx, cx, cy) {
                self.event("recover", "browser.crash-page", "", &format!("clicking Restore This Tab failed: {e}"));
                return false;
            }
        } else {
            // The restore button was not read as a label (a small or faint
            // button label): the browser's own refresh key reloads a crashed
            // tab.
            self.event(
                "recover",
                "browser.crash-page",
                "",
                "the restore button was not read: reloading the tab with the browser's refresh key",
            );
            match self.crash_refresh_key() {
                Some((key, mods)) => {
                    let m = if mods.is_empty() { None } else { Some(mods.as_slice()) };
                    let _ = act.tap_key(ctx, &key, m);
                }
                None => return false,
            }
        }
        // The page loads again: the box the crash page was in changes (the
        // page is back). A light look is enough to see the pixels change; the
        // crash page being gone is confirmed by a full look at the end.
        let box_ = page.rect.pad(12);
        let mut tries = 0;
        while tries < 10 && ctx.is_live() {
            tries += 1;
            sleep_ctx(ctx, Duration::from_millis(400));
            let Some(after) = self.observe(ctx, false) else {
                break;
            };
            if box_changed(&after, &obs, box_) {
                self.event("recover", "browser.crash-page", "", "the crashed tab is restored: the crash page is gone and the page is back");
                self.s.memory().record_event(
                    "goal-met",
                    "browser.crash-page",
                    "crashed tab",
                    "the crashed tab was restored (Restore This Tab clicked; the crash page is gone)",
                    0,
                );
                return true;
            }
        }
        if let Some(after) = self.observe(ctx, true) {
            if self.crash_page_on(ctx, &after).0.is_none() {
                self.event("recover", "browser.crash-page", "", "the crash page is gone");
                self.s.memory().record_event(
                    "goal-met",
                    "browser.crash-page",
                    "crashed tab",
                    "the crashed tab was restored (Restore This Tab clicked; the crash page is gone)",
                    0,
                );
                return true;
            }
        }
        self.event("recover", "browser.crash-page", "", "the crash page is still on screen after clicking Restore This Tab");
        self.s.memory().record_event(
            "goal-missed",
            "browser.crash-page",
            "crashed tab",
            "the crash page is still on screen after clicking Restore This Tab",
            0,
        );
        false
    }

    /// The key that reloads a page: the browser's own refresh (the concept
    /// space's way to act.refresh on a browser window), F5 otherwise (Go's
    /// `crashRefreshKey`).
    fn crash_refresh_key(&self) -> Option<(String, Vec<String>)> {
        for p in self.s.plans("act.refresh", "desktop.web-browser") {
            if p.primitive != "act.key" {
                continue;
            }
            let key = p.params.get("key").and_then(|v| v.as_str()).unwrap_or("");
            if key.is_empty() {
                continue;
            }
            if let Some(km) = normalize_key(key) {
                return Some(km);
            }
        }
        normalize_key("f5")
    }
}

impl Space {
    /// Finds the Restore This Tab button of a crash page among the labels its
    /// words name. The explanation line ("Choose Restore This Tab to reload
    /// the page.") names the same words as the button; the button is the label
    /// that lies in a button (a desktop.button) — else the one that reads like
    /// a button's caption (a few words), never a whole sentence (Go's
    /// `crashRestoreButton`).
    pub fn crash_restore_button(&self, ctx: &Ctx, ev: &Evaluator<'_>, obs: &Arc<Observation>) -> Option<Arc<Instance>> {
        let mut cands: Vec<Arc<Instance>> = Vec::new();
        for inst in ev.evaluate(ctx, "browser.crash-reload-button", 8) {
            if inst.identified && !inst.rect.is_empty() {
                cands.push(inst);
            }
        }
        if cands.is_empty() {
            // The words alone name the button: a label read as "Restore This
            // Tab" is the crash page's restore button even when the shape
            // requirement of a button was not confirmed on this frame (a flat,
            // borderless button). Clicking the middle of its label is clicking
            // the button, which is what a person does.
            for e in obs.evidence("browser.crash-reload-button") {
                if e.rect.is_empty() || e.conf < 0.6 {
                    continue;
                }
                cands.push(Arc::new(Instance {
                    id: "crash-restore".to_string(),
                    concept_id: "browser.crash-reload-button".to_string(),
                    concept_name: "crash reload button".to_string(),
                    rect: e.rect,
                    anchor: Some(e.clone()),
                    posterior: e.conf,
                    evaluated_at: Utc::now(),
                    ..Default::default()
                }));
            }
        }
        if cands.is_empty() {
            return None;
        }
        let buttons = obs.evidence("desktop.button");
        let in_button = |inst: &Instance| -> bool {
            buttons.iter().any(|b| b.rect.contains_rect(&inst.rect) || b.rect.iou(&inst.rect) >= 0.25)
        };
        let words = |inst: &Instance| -> usize {
            match &inst.anchor {
                Some(a) => a.detail_string("text").split_whitespace().count(),
                None => 0,
            }
        };
        let mut best: Option<Arc<Instance>> = None;
        for inst in &cands {
            if in_button(inst) {
                if best.as_ref().is_none_or(|b| inst.posterior > b.posterior) {
                    best = Some(inst.clone());
                }
            }
        }
        if best.is_some() {
            return best;
        }
        // No button evidence (a flat, borderless button): a button's caption
        // is a few words; a sentence naming the button is not the button.
        for inst in &cands {
            if words(inst) > 4 {
                continue;
            }
            let better = match &best {
                None => true,
                Some(b) => inst.rect.area() < b.rect.area() || (inst.rect.area() == b.rect.area() && inst.posterior > b.posterior),
            };
            if better {
                best = Some(inst.clone());
            }
        }
        best
    }
}

/// Whether the text the page text prober read on the browser page is a
/// crashed-tab page ("Gah. Your tab just crashed.", "Aw, Snap!", "Restore This
/// Tab") (Go's `pageTextIsCrash`).
pub fn page_text_is_crash(obs: &Observation) -> bool {
    for cid in ["web.page.text-block", "web.page.button", "web.page.link"] {
        for e in obs.evidence(cid) {
            let t = e.detail_string("text").to_lowercase();
            if t.is_empty() {
                continue;
            }
            if t.contains("tab just crashed")
                || t.contains("aw, snap")
                || t.contains("restore this tab")
                || t.contains("tab crashed")
            {
                return true;
            }
        }
    }
    false
}
