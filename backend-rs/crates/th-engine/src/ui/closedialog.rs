//! Port of `backend/internal/execution-engine/concept-space/v1/closedialog.go`.
//!
//! A program's own close-confirmation dialog. Closing a window whose program
//! still has work running (a terminal with a process in it, an editor with
//! unsaved text) does not close it at once: the program puts up its own dialog
//! — "Warning: Close window? There is still a process running. Closing this
//! window will kill it. [Cancel] [Close Window]". A person reads the dialog and
//! clicks its positive button; the window then closes. The engine does the
//! same: the dialog's words are read off its pixels (the letter reader), its
//! positive button ("Close Window", "Close", "Quit", "Yes", …) is clicked —
//! never the negative answer ("Cancel", "Keep") — and the original window is
//! confirmed gone. When no caption can be read but the dialog plainly asks to
//! close, Enter is pressed (the default button of a close confirmation closes).
//! The dialog itself is never closed as if it were an ordinary window: its own
//! close button cancels the close it asks about.

use crate::*;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use chrono::Utc;

/// One button caption read on a dialog (its rectangle is the caption's own).
/// Go: `dialogAnswer` (savedialog.go).
#[derive(Clone, Debug, Default)]
pub struct DialogAnswer {
    pub rect: Rect,
    pub text: String,
}

/// A program's close-confirmation dialog found on screen: the window the
/// window manager lists, the words read on it, and its positive button.
#[derive(Clone, Debug, Default)]
pub struct CloseDialog {
    pub win: X11Window,
    /// The window the dialog asks about (0 when unknown).
    pub companion: u32,
    pub title: String,
    pub text: String,
    /// The positive button's caption as read.
    pub caption: String,
    /// The caption's own rectangle.
    pub positive: Rect,
    /// The button around the caption (else positive).
    pub button: Rect,
    pub has_btn: bool,
    /// Every button-like caption read on it (a "Save changes?" dialog's
    /// Save / Discard / Cancel).
    pub answers: Vec<DialogAnswer>,
    /// An editor's "Save changes?" question: answered by decision
    /// (saveDialogChoice), never by a blind positive.
    pub save_changes: bool,
}

impl Runner {
    /// Returns the id of the window of the dialog's program the dialog asks
    /// about (the first other non-dialog window of the same program on
    /// screen), 0 when there is none.
    ///
    /// Go: `companionOf`.
    pub fn companion_of(&self, obs: &Observation, d: &X11Window) -> u32 {
        for o in x11_windows_of(obs) {
            if o.id == d.id || !o.app() || o.minimized || confirm_dialog_window(&o) {
                continue;
            }
            if self.same_program_window(&o, d) {
                return o.id;
            }
        }
        0
    }

    /// Reports whether two windows belong to the same program: one transient
    /// for the other, the same WM_CLASS/instance, or the same program concept
    /// the graph names for them.
    ///
    /// Go: `sameProgramWindow`.
    pub fn same_program_window(&self, a: &X11Window, b: &X11Window) -> bool {
        if a.id != 0 && a.id == b.id {
            return true;
        }
        if a.transient_for != 0 && (a.transient_for == b.id || b.transient_for == a.id) {
            return true;
        }
        if !a.class.is_empty() && a.class.eq_ignore_ascii_case(&b.class) {
            return true;
        }
        if !a.instance.is_empty() && a.instance.eq_ignore_ascii_case(&b.instance) {
            return true;
        }
        let g = self.s.graph();
        let pa = program_named_by(g, a);
        let pb = program_named_by(g, b);
        !pa.is_empty() && pa == pb
    }

    /// Lists the close-confirmation dialogs open on screen (the windows the
    /// window manager lists whose words ask to close something still running).
    /// When `program_id` is set, only that program's dialogs.
    ///
    /// Go: `closeConfirmDialogsOn`.
    pub fn close_confirm_dialogs_on(&mut self, ctx: &Ctx, obs: &Arc<Observation>, program_id: &str) -> Vec<CloseDialog> {
        let mut out: Vec<CloseDialog> = Vec::new();
        for w in x11_windows_of(obs) {
            if !w.app() || w.minimized || w.width < 80 || w.height < 30 || !confirm_dialog_window(&w) {
                continue;
            }
            if !program_id.is_empty() && !self.window_names_program(&w, program_id) {
                continue;
            }
            if let Some(mut d) = self.close_dialog_text(ctx, obs, &w) {
                d.companion = self.companion_of(obs, &w);
                out.push(d);
            }
        }
        out
    }

    /// Finds the close-confirmation dialog of the window named (`target`) or of
    /// the program being closed (`program_id`); for closing everything (both
    /// empty) the dialog of any program that still has another window open.
    ///
    /// Go: `closeConfirmDialogFor`.
    pub fn close_confirm_dialog_for(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        target: Option<&Instance>,
        program_id: &str,
    ) -> Option<CloseDialog> {
        let ws = x11_windows_of(obs);
        let target_id = target.map(x11_window_id_of).unwrap_or(0);
        let tw: Option<X11Window> = if target_id != 0 { x11_window_by_id(&ws, target_id) } else { None };
        let mut best: Option<CloseDialog> = None;
        for w in &ws {
            if !w.app() || w.minimized || w.width < 80 || w.height < 30 || !confirm_dialog_window(w) {
                continue;
            }
            if target_id != 0 && w.id == target_id {
                continue;
            }
            let ok = if let Some(tw) = &tw {
                self.same_program_window(w, tw)
            } else if !program_id.is_empty() {
                self.window_names_program(w, program_id)
            } else {
                // closing everything: the dialog must accompany another window
                // of the same program on screen
                let mut companion = false;
                for o in &ws {
                    if o.id == w.id || !o.app() || o.minimized {
                        continue;
                    }
                    if self.same_program_window(o, w) {
                        companion = true;
                        break;
                    }
                }
                companion
            };
            if !ok {
                continue;
            }
            if let Some(mut d) = self.close_dialog_text(ctx, obs, w) {
                d.companion = target_id;
                if d.companion == 0 {
                    d.companion = self.companion_of(obs, w);
                }
                best = Some(d); // the last (topmost) dialog wins
            }
        }
        best
    }

    /// Reads the words of a dialog window off its pixels and finds its positive
    /// button (a short caption like "Close Window", "Close", "Quit", "Yes"):
    /// `None` when the window does not read like a close confirmation.
    ///
    /// Go: `closeDialogText`.
    pub fn close_dialog_text(&mut self, ctx: &Ctx, obs: &Arc<Observation>, w: &X11Window) -> Option<CloseDialog> {
        if w.width < 80 || w.height < 30 {
            return None;
        }
        let dr = w.rect();
        if dr.intersection(&Rect::new(0, 0, obs.w, obs.h)).is_empty() {
            return None;
        }
        let _ = self.s.ensure_evidence(ctx, obs, "desktop.label", 0);
        let px = Pixels::new(Arc::clone(obs), "pixel.letters");
        let vocab = self.s.words();
        let mut lines: Vec<String> = Vec::new();
        let mut cands: Vec<(Rect, String)> = Vec::new();
        let mut answers: Vec<DialogAnswer> = Vec::new();
        for l in obs.evidence("desktop.label") {
            if l.rect.is_empty() {
                continue;
            }
            if !dr.contains_rect(&l.rect) && dr.containment_of(&l.rect) < 0.75 {
                continue;
            }
            let rd = read_line(&px, l.rect, Some(vocab.as_ref()));
            let t = rd.text.trim().to_string();
            if t.is_empty() {
                continue;
            }
            lines.push(t.clone());
            if button_caption(&t) {
                answers.push(DialogAnswer { rect: l.rect, text: t.clone() });
            }
            if button_caption(&t) && confirm_positive_label(&t) {
                cands.push((l.rect, t));
            }
        }
        // The positive button is the bottom-most (and, on its row, the
        // right-most) caption that reads as a positive answer: a sentence above
        // it ("Close window? There is still a process running.") is the
        // dialog's question, not its button.
        let mut pos: Option<Rect> = None;
        let mut caption = String::new();
        if let Some(best) = cands.first() {
            let mut best = best.clone();
            for c in &cands[1..] {
                if c.0.y0 > best.0.y0 + 2 || (abs64(c.0.y0 - best.0.y0) <= 2 && c.0.x0 > best.0.x0) {
                    best = c.clone();
                }
            }
            pos = Some(best.0);
            caption = best.1.clone();
        }
        let text = lines.join(" ");
        let save_dlg = save_changes_dialog_text(&text, &w.title);
        if text.is_empty() || (!confirm_context_text(&text) && !save_dlg) {
            return None;
        }
        let title_low = w.title.to_lowercase();
        let warn_title = title_low.contains("warn")
            || title_low.contains("confirm")
            || title_low.contains("close")
            || title_low.contains("quit")
            || title_low.contains("sure");
        if pos.is_none() && !warn_title && !save_dlg {
            // no positive caption could be read and the title does not say it
            // is a warning/confirmation: not one to answer blindly
            return None;
        }
        let mut d = CloseDialog {
            win: w.clone(),
            title: w.title.clone(),
            text,
            caption,
            answers,
            save_changes: save_dlg,
            ..Default::default()
        };
        if let Some(pos) = pos {
            d.positive = pos;
            d.button = pos;
            for cid in ["desktop.press-button", "desktop.button"] {
                for b in obs.evidence(cid) {
                    if b.rect.contains_rect(&pos) || b.rect.iou(&pos) >= 0.25 {
                        if b.rect.w() >= pos.w() && b.rect.h() >= pos.h() && b.rect.h() <= pos.h() * 4 + 8 {
                            d.button = b.rect;
                        }
                    }
                }
            }
            d.has_btn = true;
        }
        Some(d)
    }

    /// Answers a close-confirmation dialog the way a person does — clicks its
    /// positive button (or presses Enter when no caption could be read) — and
    /// waits until the dialog and the window it asks about (`target_id`) are
    /// gone. It never clicks the negative answer ("Cancel"/"Keep").
    ///
    /// Go: `confirmCloseDialog`.
    pub fn confirm_close_dialog(&mut self, ctx: &Ctx, d: &CloseDialog, target_id: u32) -> bool {
        if self.deps.actuator.is_none() {
            return false;
        }
        if d.save_changes {
            // "Save changes?": no blind positive answer — the request decides
            return self.answer_save_dialog(ctx, d, target_id);
        }
        let mut d = d.clone();
        let mut target_id = target_id;
        if target_id == 0 {
            target_id = d.companion;
        }
        for _attempt in 0..2 {
            let Some(act) = self.deps.actuator.clone() else {
                return false;
            };
            if d.has_btn && !d.button.is_empty() {
                let (cx, cy) = d.button.center();
                self.event(
                    "act",
                    C_WINDOW,
                    "pixel.letters",
                    &format!(
                        "confirm the {:?} close dialog ({:?}): click {:?} at ({},{})",
                        d.title,
                        clip_text(&d.text, 120),
                        clip_text(&d.caption, 30),
                        cx,
                        cy
                    ),
                );
                if act.click(ctx, cx, cy).is_err() {
                    return false;
                }
            } else {
                self.event(
                    "act",
                    C_WINDOW,
                    "pixel.letters",
                    &format!(
                        "confirm the {:?} close dialog ({:?}): press Enter (its default button closes)",
                        d.title,
                        clip_text(&d.text, 120)
                    ),
                );
                if act.tap_key(ctx, "enter", None).is_err() {
                    return false;
                }
            }
            let deadline = scaled_deadline(Duration::from_millis(2500));
            let mut dialog_gone = false;
            while Utc::now() < deadline {
                if ctx.is_done() {
                    return false;
                }
                sleep_ctx(ctx, Duration::from_millis(120));
                let Some(fresh) = self.observe(ctx, false) else {
                    continue;
                };
                if x11_window_in_obs(&fresh, d.win.id).is_some() {
                    continue; // the dialog is still up
                }
                dialog_gone = true;
                if target_id == 0 || x11_window_in_obs(&fresh, target_id).is_none() {
                    return true;
                }
                break; // the dialog went, the window it asked about is still there
            }
            if !dialog_gone {
                // the dialog may still be up (the click missed its button):
                // read it once more and retry
                let Some(fresh) = self.observe(ctx, true) else {
                    return false;
                };
                let Some(nw) = x11_window_in_obs(&fresh, d.win.id) else {
                    return target_id == 0 || x11_window_in_obs(&fresh, target_id).is_none();
                };
                let Some(d2) = self.close_dialog_text(ctx, &fresh, &nw) else {
                    return false;
                };
                d = d2;
                continue;
            }
            // the dialog went but the window is still open: give it a moment,
            // then fail honestly (the dialog may have been answered
            // negatively)
            sleep_ctx(ctx, Duration::from_millis(250));
            if let Some(fresh) = self.observe(ctx, false) {
                if target_id != 0 && x11_window_in_obs(&fresh, target_id).is_some() {
                    return false;
                }
                return true;
            }
            return false;
        }
        let fresh = self.observe(ctx, false);
        match fresh {
            Some(f) => target_id == 0 || x11_window_in_obs(&f, target_id).is_none(),
            None => false,
        }
    }

    /// Counts the windows still open, not counting a program's own
    /// close-confirmation dialog as one more window when the window it asks
    /// about is among them: the dialog is part of that window (not a second
    /// independent window to fail on).
    ///
    /// Go: `countRealWindows`.
    pub fn count_real_windows(&mut self, ctx: &Ctx, obs: &Arc<Observation>, ws: &[X11Window]) -> i32 {
        if ws.is_empty() {
            return 0;
        }
        let mut dialogs: HashSet<u32> = HashSet::new();
        for w in ws {
            if confirm_dialog_window(w) && self.close_dialog_text(ctx, obs, w).is_some() {
                dialogs.insert(w.id);
            }
        }
        let mut n = 0;
        for w in ws {
            if dialogs.contains(&w.id) {
                let mut companion = false;
                for o in ws {
                    if o.id != w.id && !dialogs.contains(&o.id) && self.same_program_window(o, w) {
                        companion = true;
                        break;
                    }
                }
                if companion {
                    continue;
                }
            }
            n += 1;
        }
        n
    }
}

/// Reports whether a window the window manager lists can be a
/// close-confirmation dialog at all (a dialog, an owned transient, or a window
/// whose title says warning/close/confirm): a cheap filter before its text is
/// read.
///
/// Go: `confirmDialogWindow`.
pub fn confirm_dialog_window(w: &X11Window) -> bool {
    let t = format!("{} {}", w.type_, w.title).to_lowercase();
    for k in ["dialog", "warning", "confirm", "close", "quit", "sure", "question", "alert"] {
        if t.contains(k) {
            return true;
        }
    }
    w.transient_for != 0
}

/// Lower-cases a button caption and strips punctuation and mnemonics so
/// "Close &Window" and "Close Window" read the same.
///
/// Go: `normLabelText`.
pub fn norm_label_text(s: &str) -> String {
    let mut s = s.trim().to_lowercase();
    s = s.replace('&', "");
    s = s.replace('_', " "); // GTK mnemonics ("_Save")
    s = s.trim_matches(|c: char| " .!?:;,()[]\"'".contains(c)).to_string();
    while s.contains("  ") {
        s = s.replace("  ", " ");
    }
    s.trim().to_string()
}

/// Reports whether a caption is the dialog's negative answer ("Cancel",
/// "Keep", "No", …): clicking it leaves the window open.
///
/// Go: `confirmNegativeLabel`.
pub fn confirm_negative_label(t: &str) -> bool {
    if t.is_empty() {
        return false;
    }
    if t == "no" || t.starts_with("no ") || t.starts_with("no,") {
        return true;
    }
    for w in ["cancel", "keep", "stay", "abort", "go back", "don't", "dont", "not now"] {
        if t.contains(w) {
            return true;
        }
    }
    false
}

/// Reports whether a caption is a close confirmation's positive answer ("Close
/// Window", "Close", "Quit", "Yes", …).
///
/// Go: `confirmPositiveLabel`.
pub fn confirm_positive_label(text: &str) -> bool {
    let t = norm_label_text(text);
    if t.is_empty() || t.split_whitespace().count() > 6 {
        return false;
    }
    if t.contains("ask me again") || t.contains("do not ask") || t.contains("don't ask") {
        return false;
    }
    if confirm_negative_label(&t) {
        return false;
    }
    match t.as_str() {
        "close window" | "close windows" | "close" | "close it" | "close anyway" | "close all"
        | "close without saving" | "force close" | "quit" | "quit anyway" | "quit without saving" | "exit"
        | "yes" | "yes close" | "discard" | "discard changes" | "don't save" | "dont save" => return true,
        _ => {}
    }
    for p in ["close window", "close", "quit"] {
        if t.starts_with(p) {
            return true;
        }
    }
    false
}

/// Reports whether a text reads like a button's caption and not a sentence: a
/// few words, no sentence punctuation at the end.
///
/// Go: `buttonCaption`.
pub fn button_caption(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return false;
    }
    if matches!(t.as_bytes()[t.len() - 1], b'.' | b'?' | b'!' | b',') {
        return false;
    }
    t.split_whitespace().count() <= 4
}

/// Reports whether a dialog's words are about closing or leaving something
/// that is still running or unsaved.
///
/// Go: `confirmContextText`.
pub fn confirm_context_text(t: &str) -> bool {
    let t = t.to_lowercase();
    for w in [
        "close", "clos", "quit", "exit", "kill", "process", "running", "still", "leave", "terminate", "unsaved",
    ] {
        if t.contains(w) {
            return true;
        }
    }
    false
}

/// Shortens a text for an event note (one line, clipped).
///
/// Go: `clipText`.
pub fn clip_text(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > n {
        // Go clips by bytes: a multi-byte character cut in half is dropped at
        // the nearest boundary here instead of producing invalid UTF-8.
        let cut: String = s.chars().take(n).collect();
        return format!("{cut}…");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words a close-confirmation dialog shows are read as its positive and
    /// negative answers: "Close Window"/"Close"/"Quit" are the positive answer,
    /// "Cancel"/"Keep"/"No" the negative one, and "Do not ask me again" is
    /// never an answer.
    ///
    /// Go: `TestCloseDialogCaptionReading` (closedialog_test.go).
    #[test]
    fn close_dialog_caption_reading() {
        for s in [
            "Close Window",
            "Close",
            "close",
            "&Close",
            "Quit",
            "Yes",
            "Close anyway",
            "Close without saving",
        ] {
            assert!(confirm_positive_label(s), "{s:?} should read as the positive answer");
        }
        for s in [
            "Cancel",
            "cancel",
            "Keep",
            "No",
            "Don't close",
            "Not now",
            "Do not ask me again",
            "Don't ask me again",
            "There is still a process running.",
            "Close window? There is still a process running.",
        ] {
            assert!(!confirm_positive_label(s), "{s:?} must not read as the positive answer");
        }
        for s in ["Cancel", "Keep", "No", "No, go back", "Don't"] {
            assert!(
                confirm_negative_label(&norm_label_text(s)),
                "{s:?} should read as the negative answer"
            );
        }
    }

    /// "close all thunar instances" and friends ask for all windows of the
    /// thing; a single window is named by a side, a size or the word "window".
    ///
    /// Go: `TestWantsAllWindows` (close_scoped_test.go); exercises
    /// `wants_all_windows` (think.rs).
    #[test]
    fn wants_all_windows_cases() {
        for r in [
            "close all thunar instances",
            "close all thunar windows",
            "close every thunar window",
            "minimize all thunar windows",
            "close both terminal windows",
        ] {
            assert!(wants_all_windows(r), "{r:?} should ask for all windows");
        }
        for r in [
            "close thunar",
            "close the file manager",
            "close the right terminal window",
            "close the window",
            "close 2 windows",
        ] {
            assert!(!wants_all_windows(r), "{r:?} should not ask for all windows");
        }
    }

    /// A window is named for a program by its WM_CLASS, not by its title: a
    /// browser page titled after Thunar is the browser's window.
    ///
    /// Go: `TestWindowNamesProgramUsesClassNotTitle` (close_scoped_test.go);
    /// exercises `window_names_program` (think.rs).
    #[test]
    fn window_names_program_uses_class_not_title() {
        let s = Space::new_space_with(None, "", Config::default(), false).expect("seeded space");
        let r = Runner::new(RunnerDeps { space: Some(s), task_id: "t".into(), request: "x".into(), no_sentinel: true, ..Default::default() });
        let win = |title: &str, class: &str, instance: &str| X11Window {
            title: title.into(),
            class: class.into(),
            instance: instance.into(),
            ..Default::default()
        };
        let cases = [
            (win("Home - Thunar", "Thunar", "thunar"), "app.thunar", true),
            // A browser page titled after Thunar is the browser's window.
            (win("Thunar - Mozilla Firefox", "firefox", "Navigator"), "app.thunar", false),
            (win("Thunar - Mozilla Firefox", "firefox", "Navigator"), "app.firefox", true),
            // A window whose class names no program is still named by its title.
            (win("Thunar", "", ""), "app.thunar", true),
            (win("Terminal - root@host: ~", "xfce4-terminal", "xfce4-terminal"), "desktop.terminal", true),
        ];
        for (w, concept, want) in cases {
            assert_eq!(r.window_names_program(&w, concept), want, "windowNamesProgram({:?}/{:?}, {concept})", w.title, w.class);
        }
    }

    /// A window a desktop job's own command opens is the job's window: the
    /// window manager names it after the program ("Untitled - Mousepad"), not
    /// after the job; another program's window is not the job, while a program
    /// that is a kind of the job (Firefox is a web browser) still is.
    ///
    /// Go: `TestDesktopJobsAreTheirPrograms` (software_programs_test.go).
    #[test]
    fn desktop_jobs_are_their_programs() {
        let s = Space::new_space_with(None, "", Config::default(), false).expect("seeded space");
        let r = Runner::new(RunnerDeps { space: Some(s), no_sentinel: true, ..Default::default() });
        let w = |class: &str, instance: &str, title: &str| X11Window {
            class: class.into(),
            instance: instance.into(),
            title: title.into(),
            type_: "normal".into(),
            ..Default::default()
        };
        for (concept, win) in [
            ("desktop.text-editor", w("Mousepad", "mousepad", "Untitled 1 - Mousepad")),
            ("desktop.text-editor", w("org.gnome.gedit", "gedit", "Untitled Document 1 - gedit")),
            ("desktop.file-manager", w("Thunar", "thunar", "app - Thunar")),
            ("desktop.terminal", w("Xfce4-terminal", "xfce4-terminal", "Terminal - root@host: /app")),
        ] {
            assert!(
                r.window_names_program(&win, concept),
                "window {:?} ({}) is not recognised as {concept}",
                win.title,
                win.class
            );
        }
        // Another program's window is not the text editor.
        assert!(
            !r.window_names_program(&w("Thunar", "thunar", "app - Thunar"), "desktop.text-editor"),
            "a Thunar window must not be a text editor window"
        );
        // A program that is a kind of the job is still its window.
        assert!(
            r.window_names_program(&w("firefox", "Navigator", "Mozilla Firefox"), "desktop.web-browser"),
            "a Firefox window must be a web browser window"
        );
    }
}
