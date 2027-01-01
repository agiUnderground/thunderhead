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
    pub fn crash_page_on(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
    ) -> (Option<Arc<Instance>>, Option<Arc<Instance>>) {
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
            let _ =
                self.s
                    .ensure_prober(ctx, &obs, "pixel.page-text", "web.page.button", "web.page");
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
            self.event(
                "act",
                "browser.crash-reload-button",
                "pixel.letters",
                &format!("click Restore This Tab at ({cx},{cy})"),
            );
            if let Err(e) = act.click(ctx, cx, cy) {
                self.event(
                    "recover",
                    "browser.crash-page",
                    "",
                    &format!("clicking Restore This Tab failed: {e}"),
                );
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
                    let m = if mods.is_empty() {
                        None
                    } else {
                        Some(mods.as_slice())
                    };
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
                self.event(
                    "recover",
                    "browser.crash-page",
                    "",
                    "the crashed tab is restored: the crash page is gone and the page is back",
                );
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
                self.event(
                    "recover",
                    "browser.crash-page",
                    "",
                    "the crash page is gone",
                );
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
        self.event(
            "recover",
            "browser.crash-page",
            "",
            "the crash page is still on screen after clicking Restore This Tab",
        );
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
    pub fn crash_restore_button(
        &self,
        ctx: &Ctx,
        ev: &Evaluator<'_>,
        obs: &Arc<Observation>,
    ) -> Option<Arc<Instance>> {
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
            buttons
                .iter()
                .any(|b| b.rect.contains_rect(&inst.rect) || b.rect.iou(&inst.rect) >= 0.25)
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
                Some(b) => {
                    inst.rect.area() < b.rect.area()
                        || (inst.rect.area() == b.rect.area() && inst.posterior > b.posterior)
                }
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

/// Go: crash_test.go — crash knowledge, the crash page and its restore button.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;
    use std::time::Duration;

    /// `crashPageScreen` paints the Firefox tab crash page inside a window on
    /// a desktop and returns the frame and the box of the Restore This Tab
    /// label.
    fn crash_page_screen() -> Option<(Frame, Rect)> {
        let raw = crash_page_test_font()?;
        let mut img = new_synth_screen(1920, 1080)
            .with_panel()
            .with_window(Rect::new(100, 100, 1100, 800))
            .img;
        draw_test_line(&mut img, &raw, 28, "Gah. Your tab just crashed.", 160, 300);
        draw_test_line(&mut img, &raw, 18, "We can help!", 160, 380);
        draw_test_line(
            &mut img,
            &raw,
            18,
            "Choose Restore This Tab to reload the page.",
            160,
            430,
        );
        draw_test_line(&mut img, &raw, 20, "Close Tab", 160, 520);
        let restore = draw_test_line(&mut img, &raw, 20, "Restore This Tab", 360, 520);
        Some((img, restore))
    }

    /// `crashedPageLoaded` returns the same screen with the crash page replaced
    /// by a loaded page.
    fn crashed_page_loaded() -> Option<Frame> {
        let (mut img, _) = crash_page_screen()?;
        fill(
            &mut img,
            Rect::new(140, 280, 900, 560),
            [0x20, 0x80, 0xc0, 255],
        );
        Some(img)
    }

    /// The concept space knows that programs — browsers in particular — can
    /// crash, and expects the crash dialog/window a crash shows
    /// (Go: TestCrashKnowledgeConcepts).
    #[test]
    fn crash_knowledge_concepts() {
        let g = seed_graph();
        for id in [
            "state.crashed",
            "crash-dialog",
            "crash-dialog-message",
            "crash-report-button",
            "crash-restart-button",
            "browser.tab-crashed",
            "browser.crash-page",
            "browser.crash-message",
            "browser.crash-reload-button",
            "browser.crash-close-button",
        ] {
            assert!(g.get(id).is_some(), "concept {id:?} missing");
        }
        let has = |from: &str, rel: &str, to: &str| g.out(from, rel).iter().any(|e| e.to == to);
        for (from, rel, to) in [
            ("state.crashed", REL_IS_A, "state"),
            ("program", REL_HAS_STATE, "state.crashed"),
            ("program", REL_EXPECT, "crash-dialog"),
            ("desktop.web-browser", REL_HAS_STATE, "state.crashed"),
            ("desktop.web-browser", REL_EXPECT, "crash-dialog"),
            ("desktop.web-browser", REL_EXPECT, "browser.crash-page"),
            ("app.firefox", REL_EXPECT, "crash-dialog"),
            ("crash-dialog", REL_IS_A, "desktop.dialog"),
            ("crash-dialog", REL_IS_A, "desktop.window"),
            ("crash-dialog", REL_HAS_PART, "crash-dialog-message"),
            ("crash-dialog", REL_HAS_PART, "crash-report-button"),
            ("crash-dialog", REL_HAS_PART, "crash-restart-button"),
            ("crash-dialog", REL_HAS_STATE, "state.crashed"),
            ("crash-dialog-message", REL_IS_A, C_LABEL),
            ("crash-report-button", REL_IS_A, "desktop.button"),
            ("crash-report-button", REL_AFFORDS, "act.click"),
            ("crash-restart-button", REL_IS_A, "desktop.button"),
            ("crash-restart-button", REL_AFFORDS, "act.click"),
        ] {
            assert!(has(from, rel, to), "missing edge {from} -{rel}-> {to}");
        }
        // The crashed-tab state is one part of the tab, not a duplicate edge.
        let n = g
            .out("browser.tab", REL_HAS_STATE)
            .iter()
            .filter(|e| e.to == "browser.tab-crashed")
            .count();
        assert_eq!(
            n, 1,
            "browser.tab has {n} has-state edges to browser.tab-crashed, want 1"
        );
    }

    /// The crash page and its Restore This Tab button are recognized from the
    /// pixels of the words on them (Go: TestCrashPageRecognizedFromPixels).
    #[test]
    fn crash_page_recognized_from_pixels() {
        let Some((img, restore_box)) = crash_page_screen() else {
            return;
        };
        let s = new_test_space();
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        obs.set_read_text(true);
        let ctx = Ctx::background();
        if let Err(e) = s.ensure_prober(
            &ctx,
            &obs,
            "pixel.letters",
            "desktop.label",
            "desktop.label",
        ) {
            panic!("ensureProber: {e}");
        }
        let ev = s.new_evaluator(&obs);
        let page = ev
            .evaluate(&ctx, "browser.crash-page", 4)
            .into_iter()
            .find(|i| i.identified)
            .expect("the crash page was not recognized from its words");
        let c = s
            .graph()
            .get("browser.crash-page")
            .expect("browser.crash-page");
        assert!(
            c.salient,
            "the crash page must be looked for on every full look"
        );
        let btn = s
            .crash_restore_button(&ctx, &ev, &obs)
            .expect("the Restore This Tab button was not recognized");
        assert!(
            btn.rect.iou(&restore_box) >= 0.4,
            "restore button at {:?}, want the Restore This Tab label at {restore_box:?}",
            btn.rect
        );
        assert!(
            page.rect.iou(&btn.rect) <= 0.2,
            "the button must be its own thing, not the page: page {:?} button {:?}",
            page.rect,
            btn.rect
        );
    }

    /// A crashed tab is restored the way a person would: the Restore This Tab
    /// button is clicked and the page loads
    /// (Go: TestRecoverCrashedTabClicksRestore).
    #[test]
    fn recover_crashed_tab_clicks_restore() {
        let (Some((crash_img, restore_box)), Some(page_img)) =
            (crash_page_screen(), crashed_page_loaded())
        else {
            return;
        };
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(crash_img), Arc::new(page_img)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "crash-1".into(),
            request: "restore the tab".into(),
            reporter: Some(rep),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            ..Default::default()
        });
        assert!(
            r.recover_crashed_tab(&Ctx::background(), None),
            "the crashed tab was not restored"
        );
        let clicks = act.clicks();
        assert_eq!(
            clicks.len(),
            1,
            "clicks = {clicks:?}, want one click on Restore This Tab"
        );
        let (cx, cy) = restore_box.center();
        assert!(
            (cx - clicks[0].0).abs() <= restore_box.w() / 2
                && (cy - clicks[0].1).abs() <= restore_box.h() / 2,
            "clicked {:?}, not the Restore This Tab label at {restore_box:?}",
            clicks[0]
        );
    }
}
