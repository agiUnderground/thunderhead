//! Port of `backend/internal/execution-engine/concept-space/v1/interrupt.go`.
//!
//! Interruptions: the screen changes while the plan runs. Revalidation checks
//! the instance a way is about to act on against a fresh frame; interruption
//! detection finds a dialog or a window the plan did not ask for while waiting
//! for an action's result, records it, dismisses it with Escape (never through
//! its own buttons) and tries the way again against the new state of the
//! screen.

use crate::*;

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;

/// Something on screen the plan did not ask for (Go's `interruption`).
#[derive(Clone, Debug, Default)]
pub struct Interruption {
    pub concept_id: String,
    pub concept: String,
    pub rect: Rect,
    pub source: String,
    pub note: String,
}

impl Runner {
    /// Looks for a dialog or a new window that appeared on the observation
    /// although the expectations do not allow for it. Returns `None` when the
    /// screen holds only what the plan expects (Go's `detectInterruption`).
    pub fn detect_interruption(
        &mut self,
        _ctx: &Ctx,
        obs: &Arc<Observation>,
        exps: &[Arc<ExpectationState>],
    ) -> Option<Interruption> {
        let g = self.s.graph().clone();
        // isDialogExpectation reports whether an expectation allows for a
        // dialog: it names a dialog, or it is a way's declared expectation of
        // the dialog it opens (Optional: the meta "expect" of its means edge —
        // the rename dialog after F2, the delete confirmation, the new-folder
        // name field). A program that has a dialog among its kinds is not one:
        // the applications button is expected to open a menu, and the
        // Application Finder being a program that is also a kind of run dialog
        // must not make every error dialog expected.
        let is_dialog_expectation = |e: &ExpectationState| -> bool {
            if e.concept_id.is_empty() {
                return false;
            }
            if e.concept_id == "desktop.dialog" {
                return true;
            }
            if e.optional && g.is_a(&e.concept_id, "desktop.dialog") {
                return true;
            }
            !g.is_a(&e.concept_id, "program") && g.is_a(&e.concept_id, "desktop.dialog")
        };
        // The plan's own expectation of a dialog is not an interruption: that
        // is what the way was for.
        let expects_dialog = || exps.iter().any(|e| is_dialog_expectation(e));
        // 1. The window manager's list: a dialog window that was not there
        // before the action. The window manager knows a dialog is a dialog
        // even when its pixels look like any other window.
        if !obs.windows().is_empty() {
            for w in x11_windows_of(obs) {
                if !w.app() || w.minimized || w.width <= 0 || w.height <= 0 {
                    continue;
                }
                // A window an expectation is waiting for is what the way
                // wanted, not an interruption: the window manager's name
                // tells.
                let mut expected = false;
                for e in exps {
                    if is_dialog_expectation(e) {
                        expected = true;
                        break;
                    }
                    if self.window_names_program(&w, &e.concept_id) {
                        expected = true;
                        break;
                    }
                    let c = program_named_by(&g, &w);
                    if !c.is_empty() && (c == e.concept_id || g.is_a(&c, &e.concept_id)) {
                        expected = true;
                        break;
                    }
                }
                if self.window_existed_before(&w) || expected {
                    continue;
                }
                if !is_dialog_window(&w) {
                    continue;
                }
                let mut title = w.title.clone();
                if title.chars().count() > 60 {
                    title = title.chars().take(60).collect::<String>() + "…";
                }
                return Some(Interruption {
                    concept_id: "desktop.dialog".to_string(),
                    concept: "dialog".to_string(),
                    rect: w.rect(),
                    source: "x11.windows".to_string(),
                    note: format!(
                        "a dialog the task did not open appeared: {title:?} ({}) at {}",
                        w.class,
                        fmt_rect(w.rect())
                    ),
                });
            }
        }
        // The thing the way acts on itself (a dialog that is the target) is
        // not an interruption.
        if let Some(t) = self.ep.as_ref().and_then(|e| e.target.as_ref()) {
            if g.is_a(&t.concept_id, "desktop.dialog") || t.concept_id == "desktop.dialog" {
                return None;
            }
        }
        if expects_dialog() {
            return None;
        }
        // 2. Pixels: dialog evidence already on the frame that was not there
        // before the action (an x11 dialog entry not parsed above, a prober's
        // finding).
        for ev in obs.evidence("desktop.dialog") {
            if ev.conf < 0.5 || ev.rect.is_empty() || self.existed_before(ev.rect) {
                continue;
            }
            return Some(Interruption {
                concept_id: "desktop.dialog".to_string(),
                concept: "dialog".to_string(),
                rect: ev.rect,
                source: ev.prober_id.clone(),
                note: format!(
                    "a dialog the task did not open appeared at {}",
                    fmt_rect(ev.rect)
                ),
            });
        }
        None
    }

    /// Ends an unexpected dialog the way a person backs out: Escape, never its
    /// own buttons (nothing of it is trusted). It reports whether the dialog
    /// is gone afterwards (Go's `dismissInterruption`).
    pub fn dismiss_interruption(&mut self, ctx: &Ctx, itr: &Interruption) -> bool {
        let Some(a) = self.deps.actuator.clone() else {
            return false;
        };
        // A crash reporter ("GIMP Crash Debug" saying the program crashed with
        // a fatal error) is not a dialog to back out of with Escape: it is
        // closed by its own Close button (never Restart or Send report), the
        // way a person dismisses it, and the task goes on.
        if let Some(cd) = self.crash_reporter_at(ctx, itr.rect) {
            return self.dismiss_crash_reporter(ctx, &cd);
        }
        let _ = a.tap_key(ctx, "esc", None);
        // A dialog takes a moment to go down (a loaded desktop, a big dialog
        // GIMP draws): the screen is looked at for up to two seconds rather
        // than once, so a dialog that closes on Escape is not reported as
        // staying.
        let deadline = scaled_deadline(Duration::from_secs(2));
        loop {
            sleep_ctx(ctx, Duration::from_millis(400));
            let Some(after) = self.observe(ctx, false) else {
                return false;
            };
            let mut still = false;
            // The window manager's list is the surest account of a dialog's
            // life.
            if !after.windows().is_empty() {
                for w in x11_windows_of(&after) {
                    if w.app() && !w.minimized && w.rect().iou(&itr.rect) >= 0.3 {
                        still = true;
                    }
                }
            }
            let ev = self.s.new_evaluator(&after);
            for inst in ev.evaluate(ctx, "desktop.dialog", 4) {
                if inst.identified && inst.rect.iou(&itr.rect) >= 0.3 {
                    still = true;
                }
            }
            if !still || Utc::now() > deadline || ctx.is_done() {
                return !still;
            }
        }
    }

    /// Checks an instance against a fresh frame before the way acts on it: the
    /// thing may have moved (a person dragged the window), been covered, or
    /// gone since it was recognized. A moved thing is found again where it is
    /// now and returned (so the click lands on it); a thing that is no longer
    /// there answers `ok = false`. A screen that has not changed costs one
    /// capture and one sampled comparison (Go's `revalidateInstance`).
    pub fn revalidate_instance(
        &mut self,
        ctx: &Ctx,
        concept_id: &str,
        inst: &Arc<Instance>,
    ) -> (Arc<Instance>, String, bool) {
        let mut concept_id = concept_id.to_string();
        if self.deps.capture.is_none() || self.recog_ref.is_none() || inst.rect.is_empty() {
            return (inst.clone(), String::new(), true);
        }
        if concept_id.is_empty() {
            concept_id = inst.concept_id.clone();
        }
        match concept_id.as_str() {
            "display" | "desktop" | "background" | "desktop.cursor" => {
                return (inst.clone(), String::new(), true);
            }
            _ => {}
        }
        let Some(cur) = self.observe(ctx, false) else {
            return (inst.clone(), String::new(), true);
        };
        let Some(rref) = self.recog_ref.clone() else {
            return (inst.clone(), String::new(), true);
        };
        if cur.w != rref.w || cur.h != rref.h {
            return (inst.clone(), String::new(), true);
        }
        // The box still looks the same: the thing is where it was.
        if !box_changed(&cur, &rref, inst.rect.pad(6)) {
            return (inst.clone(), String::new(), true);
        }
        // The box changed: look the concept up on the fresh frame.
        let mut best: Option<Arc<Instance>> = None;
        let ev = self.s.new_evaluator(&cur);
        for c in ev.evaluate(ctx, &concept_id, self.s.config().max_anchors) {
            if !c.identified || c.rect.is_empty() {
                continue;
            }
            if best
                .as_ref()
                .is_none_or(|b| c.rect.iou(&inst.rect) > b.rect.iou(&inst.rect))
            {
                best = Some(c);
            }
        }
        let Some(best) = best else {
            return (
                inst.clone(),
                format!(
                    "the {} is no longer on screen where it was ({})",
                    inst.concept_name,
                    fmt_rect(inst.rect)
                ),
                false,
            );
        };
        if best.rect.iou(&inst.rect) >= 0.8 {
            return (best, String::new(), true); // the same place, only repainted (focus ring, hover)
        }
        // The frame the thing was found on is now this one: its parts (a close
        // button, a header) are looked for around the new place.
        self.recog_ref = Some(cur);
        let note = format!(
            "the {} moved from {} to {}; aiming at its new place",
            inst.concept_name,
            fmt_rect(inst.rect),
            fmt_rect(best.rect)
        );
        (best, note, true)
    }
}

/// Whether the window manager's entry describes a dialog, a transient prompt
/// or a notification (something that interrupts) (Go's `isDialogWindow`).
pub fn is_dialog_window(w: &X11Window) -> bool {
    let t = w.type_.to_lowercase();
    for kind in [
        "dialog",
        "utility",
        "popup",
        "notification",
        "splash",
        "toolbar",
    ] {
        if t.contains(kind) {
            return true;
        }
    }
    let title = w.title.to_lowercase();
    for word in [
        "error",
        "warning",
        "confirm",
        "question",
        "message",
        "dialog",
        "permission",
        "allow",
        "failed",
        "problem",
    ] {
        if title.contains(word) {
            return true;
        }
    }
    false
}

/// Whether a box differs enough from the reference frame: an 8x8 grid of
/// samples across the box, a share of them changed (Go's `boxChanged`).
pub fn box_changed(obs: &Observation, reference: &Observation, r: Rect) -> bool {
    if reference.w != obs.w || reference.h != obs.h || r.is_empty() {
        return false;
    }
    let r = r.clamp(obs.w, obs.h);
    if r.w() < 4 || r.h() < 4 {
        return false;
    }
    const GRID: i32 = 8;
    let (mut changed, mut total) = (0i32, 0i32);
    for gy in 0..GRID {
        let y = r.y0 + (gy * 2 + 1) * r.h() / (GRID * 2);
        for gx in 0..GRID {
            let x = r.x0 + (gx * 2 + 1) * r.w() / (GRID * 2);
            total += 1;
            if dist(
                obs.pix[(y * obs.w + x) as usize],
                reference.pix[(y * reference.w + x) as usize],
            ) > 40
            {
                changed += 1;
            }
        }
    }
    total > 0 && changed * 100 >= total * 15
}

#[cfg(test)]
mod interrupt_unit_tests {
    use super::*;

    fn win(type_: &str, title: &str) -> X11Window {
        X11Window {
            type_: type_.to_string(),
            title: title.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn is_dialog_window_recognizes_dialogs_and_prompts() {
        assert!(is_dialog_window(&win("dialog", "Save")));
        assert!(is_dialog_window(&win("_NET_WM_WINDOW_TYPE_UTILITY", "")));
        assert!(is_dialog_window(&win("normal", "Error while saving")));
        assert!(is_dialog_window(&win("popup", "Permission required")));
        assert!(!is_dialog_window(&win("normal", "Terminal - root@host: ~")));
    }

    #[test]
    fn box_changed_needs_a_share_of_the_samples() {
        let a = Observation::new_shared(
            0,
            Some(Arc::new(Frame::filled(40, 40, [200, 0, 0, 255]))),
            None,
        );
        let b = Observation::new_shared(
            1,
            Some(Arc::new(Frame::filled(40, 40, [0, 0, 200, 255]))),
            None,
        );
        assert!(box_changed(&a, &b, Rect::new(5, 5, 25, 25)));
        assert!(
            !box_changed(&a, &a, Rect::new(5, 5, 25, 25)),
            "an unchanged box is not changed"
        );
        // A tiny box (below 4x4) is never reported changed.
        assert!(!box_changed(&a, &b, Rect::new(5, 5, 8, 8)));
    }
}

/// Go: interrupt_test.go — revalidation, expected dialogs and interrupts.
#[cfg(test)]
mod interrupt_tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    /// revalidateInstance: a window moved by hand while the way is being
    /// planned is found again where it went; a window that vanished stops the
    /// attempt instead of clicking where it was
    /// (Go: TestRevalidateMovedWindow).
    #[test]
    fn revalidate_moved_window() {
        let s = new_test_space();
        let old_rect = Rect::new(400, 200, 1200, 800);
        let new_rect = Rect::new(600, 320, 1400, 920);
        let img_old = new_synth_screen(1920, 1080).with_window(old_rect).img;
        let img_new = new_synth_screen(1920, 1080).with_window(new_rect).img;
        let img_gone = new_synth_screen(1920, 1080).img;
        let src = FrameSource::new(vec![
            Arc::new(img_old),
            Arc::new(img_new),
            Arc::new(img_gone),
        ]);
        let act = FakeActuator::new();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "reval".into(),
            request: "close the window".into(),
            reporter: Some(FakeReporter::new()),
            actuator: Some(act),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            ..Default::default()
        });
        let obs0 = s.new_observation(
            Some(Arc::new(
                new_synth_screen(1920, 1080).with_window(old_rect).img,
            )),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        r.recog_ref = Some(obs0.clone());
        let ctx = Ctx::background();
        let mut inst: Option<Arc<Instance>> = None;
        for c in s.new_evaluator(&obs0).evaluate(&ctx, C_WINDOW, 8) {
            if c.identified && inst.as_ref().is_none_or(|i| c.posterior > i.posterior) {
                inst = Some(c);
            }
        }
        let inst = inst.expect("window not recognized");
        assert!(
            inst.rect.iou(&old_rect) >= 0.7,
            "window not recognized: {:?}",
            inst.rect
        );

        // Nothing changed: the same instance, no note.
        let (fresh, note, ok) = r.revalidate_instance(&ctx, C_WINDOW, &inst);
        assert!(
            ok && note.is_empty(),
            "unchanged screen: ok={ok} note={note:?} rect={:?}",
            fresh.rect
        );
        assert!(
            fresh.rect.iou(&old_rect) >= 0.7,
            "unchanged screen rect = {:?}",
            fresh.rect
        );

        // The window was moved: the instance follows it.
        src.advance();
        let (fresh, note, ok) = r.revalidate_instance(&ctx, C_WINDOW, &inst);
        assert!(ok, "moved window reported gone: {note:?}");
        assert!(
            note.contains("moved"),
            "moved window not followed: note={note:?} rect={:?}",
            fresh.rect
        );
        assert!(
            fresh.rect.iou(&new_rect) >= 0.7,
            "moved window rect = {:?}",
            fresh.rect
        );

        // The window is gone: the attempt must stop, not click where it was.
        src.advance();
        let (_f, note, ok) = r.revalidate_instance(&ctx, C_WINDOW, &fresh);
        assert!(
            !ok && note.contains("no longer on screen"),
            "vanished window: ok={ok} note={note:?}"
        );
    }

    /// A dialog the task did not open appears while the result of an action is
    /// awaited: it is detected, dismissed with Escape (never clicked),
    /// recorded, and the same way is retried against the fresh screen
    /// (Go: TestUnexpectedDialogInterruptedAndRetried).
    #[test]
    fn unexpected_dialog_interrupted_and_retried() {
        let s = new_test_space();
        let before = new_synth_screen(1920, 1080)
            .with_panel()
            .with_applications_button()
            .with_systray()
            .img;
        let with_menu = new_synth_screen(1920, 1080)
            .with_panel()
            .with_applications_button()
            .with_systray()
            .with_menu()
            .img;
        let src = FrameSource::new(vec![
            Arc::new(before.clone()),
            Arc::new(before.clone()),
            Arc::new(before),
            Arc::new(with_menu),
        ]);
        let act = FakeActuator::new();
        let acted = Arc::new(AtomicUsize::new(0));
        act.set_advance({
            let src = src.clone();
            let acted = acted.clone();
            move || {
                acted.fetch_add(1, Ordering::SeqCst);
                src.advance();
            }
        });
        let rep = FakeReporter::new();
        let dialog_json = r#"{"windows":[{"id":7,"title":"Error","class":"dialog","type":"dialog","x":600,"y":300,"width":420,"height":180}]}"#;
        let a2 = acted.clone();
        let windows: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> =
            Arc::new(move |_ctx: &Ctx| {
                if a2.load(Ordering::SeqCst) == 1 {
                    return Ok(dialog_json.to_string());
                }
                Ok(r#"{"windows":[]}"#.to_string())
            });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "intr".into(),
            request: "open applications menu".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            windows: Some(windows),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(15),
            ..Default::default()
        });
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("{e}");
        }
        assert_eq!(
            rep.status(),
            "completed",
            "status = {} ({})",
            rep.status(),
            rep.detail()
        );
        // Escape was pressed for the unexpected dialog (never a click on it),
        // and the way was tried again: the applications button is clicked twice.
        assert!(
            act.keys().iter().any(|k| k == "esc"),
            "the unexpected dialog was not dismissed: keys = {:?}",
            act.keys()
        );
        assert_eq!(
            act.clicks().len(),
            2,
            "clicks = {:?}, want two (one before the dialog, one after dismissing it)",
            act.clicks()
        );
        // The interruption is in the timeline and in working memory.
        let found = r
            .episode()
            .timeline
            .iter()
            .any(|ev| ev.kind == "interrupt" || ev.kind == "recover");
        assert!(
            found,
            "no interrupt/recover event in the timeline: {:?}",
            r.episode().timeline
        );
        let fact = s
            .memory()
            .get_fact("interrupt.last")
            .expect("interruption fact not remembered");
        assert_eq!(
            fact.concept_id, "desktop.dialog",
            "interruption fact concept"
        );
    }

    /// A dialog the way expects is not an interruption
    /// (Go: TestExpectedDialogIsNotInterruption).
    #[test]
    fn expected_dialog_is_not_interruption() {
        let s = new_test_space();
        let dialog_json = r#"{"windows":[{"id":7,"title":"Rename \"drafts\"","class":"Thunar","instance":"thunar","type":"dialog","x":805,"y":448,"width":310,"height":159,"modal":true}]}"#;
        let obs = s.new_observation(
            Some(Arc::new(new_synth_screen(1920, 1080).img)),
            dialog_json,
            Point::default(),
            false,
            Duration::ZERO,
        );
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "intr-dlg".into(),
            request: "rename the folder drafts to finals".into(),
            no_sentinel: true,
            ..Default::default()
        });
        let ctx = Ctx::background();
        // No expectation allows for a dialog: the rename dialog is unexpected.
        let unexpected = vec![Arc::new(ExpectationState {
            concept_id: "change".into(),
            concept_name: "change".into(),
            status: "waiting".into(),
            ..Default::default()
        })];
        assert!(
            r.detect_interruption(&ctx, &obs, &unexpected).is_some(),
            "an unexpected rename dialog must be detected as an interruption"
        );
        // The way's own expectation of the dialog (Optional) makes it what the
        // way was for.
        let mut expected = unexpected.clone();
        expected.push(Arc::new(ExpectationState {
            concept_id: "fm.rename-dialog".into(),
            concept_name: "rename dialog".into(),
            group: "dialog".into(),
            optional: true,
            status: "optional".into(),
            ..Default::default()
        }));
        assert!(
            r.detect_interruption(&ctx, &obs, &expected).is_none(),
            "the expected rename dialog was taken for an interruption"
        );
        // An optional expectation is never waited for and never fails the
        // verdict; an awaited one still is.
        let p = pending_expectations(&expected);
        assert!(
            p.len() == 1 && p[0].concept_id == "change",
            "pending = {p:?}, want only the awaited change"
        );
        assert!(
            !all_met(&expected),
            "allMet must still require the awaited change"
        );
        let mut met = expected.clone();
        met[0] = Arc::new(ExpectationState {
            status: "met".into(),
            ..(*expected[0]).clone()
        });
        assert!(
            all_met(&met),
            "an optional dialog expectation must not keep an otherwise met action unmet"
        );
    }

    /// A way whose means edge declares a dialog plans with that expectation
    /// (Go: TestRenameWayDeclaresItsDialog).
    #[test]
    fn rename_way_declares_its_dialog() {
        let s = new_test_space();
        let res =
            resolve_local(s.graph(), "rename the folder drafts to finals").expect("resolution");
        assert_eq!(res.action_id, "act.rename", "resolution = {res:?}");
        let plans = s.plans("act.rename", &res.act_on);
        assert!(!plans.is_empty(), "no way to rename");
        let mut got = String::new();
        for p in &plans {
            let ds = plan_expected_dialogs(p);
            if !ds.is_empty() {
                got = ds[0].clone();
                assert_eq!(plan_expect_group(p), "dialog", "expect group");
                break;
            }
        }
        assert_eq!(
            got, "fm.rename-dialog",
            "the F2 rename way declares no expected dialog: {plans:?}"
        );
        assert!(
            s.graph().is_a("fm.rename-dialog", "desktop.dialog"),
            "fm.rename-dialog must be a desktop.dialog"
        );
        assert!(
            s.graph().is_a("fm.delete-confirmation", "desktop.dialog"),
            "fm.delete-confirmation must be a desktop.dialog"
        );
    }

    /// A program that has a dialog among its kinds is not an expected dialog
    /// (Go: TestProgramWithDialogKindIsNotExpectedDialog).
    #[test]
    fn program_with_dialog_kind_is_not_expected_dialog() {
        let s = new_test_space();
        let dialog_json = r#"{"windows":[{"id":7,"title":"Error","class":"dialog","type":"dialog","x":600,"y":300,"width":420,"height":180}]}"#;
        let obs = s.new_observation(
            Some(Arc::new(new_synth_screen(1920, 1080).img)),
            dialog_json,
            Point::default(),
            false,
            Duration::ZERO,
        );
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "intr-apps".into(),
            request: "open applications menu".into(),
            no_sentinel: true,
            ..Default::default()
        });
        let exps = vec![
            Arc::new(ExpectationState {
                concept_id: "desktop.applications-menu".into(),
                group: "applications-button-opens".into(),
                status: "waiting".into(),
                ..Default::default()
            }),
            Arc::new(ExpectationState {
                concept_id: "de.appfinder".into(),
                group: "applications-button-opens".into(),
                status: "waiting".into(),
                ..Default::default()
            }),
        ];
        assert!(
            r.detect_interruption(&Ctx::background(), &obs, &exps)
                .is_some(),
            "an error dialog must stay an interruption when a menu or the Application Finder is awaited"
        );
    }
}
