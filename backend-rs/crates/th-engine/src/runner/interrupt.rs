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
                    note: format!("a dialog the task did not open appeared: {title:?} ({}) at {}", w.class, fmt_rect(w.rect())),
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
                note: format!("a dialog the task did not open appeared at {}", fmt_rect(ev.rect)),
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
    pub fn revalidate_instance(&mut self, ctx: &Ctx, concept_id: &str, inst: &Arc<Instance>) -> (Arc<Instance>, String, bool) {
        let mut concept_id = concept_id.to_string();
        if self.deps.capture.is_none() || self.recog_ref.is_none() || inst.rect.is_empty() {
            return (inst.clone(), String::new(), true);
        }
        if concept_id.is_empty() {
            concept_id = inst.concept_id.clone();
        }
        match concept_id.as_str() {
            "display" | "desktop" | "background" | "desktop.cursor" => return (inst.clone(), String::new(), true),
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
            if best.as_ref().is_none_or(|b| c.rect.iou(&inst.rect) > b.rect.iou(&inst.rect)) {
                best = Some(c);
            }
        }
        let Some(best) = best else {
            return (
                inst.clone(),
                format!("the {} is no longer on screen where it was ({})", inst.concept_name, fmt_rect(inst.rect)),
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
    for kind in ["dialog", "utility", "popup", "notification", "splash", "toolbar"] {
        if t.contains(kind) {
            return true;
        }
    }
    let title = w.title.to_lowercase();
    for word in ["error", "warning", "confirm", "question", "message", "dialog", "permission", "allow", "failed", "problem"] {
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
            if dist(obs.pix[(y * obs.w + x) as usize], reference.pix[(y * reference.w + x) as usize]) > 40 {
                changed += 1;
            }
        }
    }
    total > 0 && changed * 100 >= total * 15
}
