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
use chrono::Utc;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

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
    pub fn close_confirm_dialogs_on(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        program_id: &str,
    ) -> Vec<CloseDialog> {
        let mut out: Vec<CloseDialog> = Vec::new();
        for w in x11_windows_of(obs) {
            if !w.app()
                || w.minimized
                || w.width < 80
                || w.height < 30
                || !confirm_dialog_window(&w)
            {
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
        let tw: Option<X11Window> = if target_id != 0 {
            x11_window_by_id(&ws, target_id)
        } else {
            None
        };
        let mut best: Option<CloseDialog> = None;
        for w in &ws {
            if !w.app() || w.minimized || w.width < 80 || w.height < 30 || !confirm_dialog_window(w)
            {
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
    pub fn close_dialog_text(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        w: &X11Window,
    ) -> Option<CloseDialog> {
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
                answers.push(DialogAnswer {
                    rect: l.rect,
                    text: t.clone(),
                });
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
                if c.0.y0 > best.0.y0 + 2 || (abs64(c.0.y0 - best.0.y0) <= 2 && c.0.x0 > best.0.x0)
                {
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
                        if b.rect.w() >= pos.w()
                            && b.rect.h() >= pos.h()
                            && b.rect.h() <= pos.h() * 4 + 8
                        {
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
    pub fn count_real_windows(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        ws: &[X11Window],
    ) -> i32 {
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
    for k in [
        "dialog", "warning", "confirm", "close", "quit", "sure", "question", "alert",
    ] {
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
    s = s
        .trim_matches(|c: char| " .!?:;,()[]\"'".contains(c))
        .to_string();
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
    for w in [
        "cancel", "keep", "stay", "abort", "go back", "don't", "dont", "not now",
    ] {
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
        "close window"
        | "close windows"
        | "close"
        | "close it"
        | "close anyway"
        | "close all"
        | "close without saving"
        | "force close"
        | "quit"
        | "quit anyway"
        | "quit without saving"
        | "exit"
        | "yes"
        | "yes close"
        | "discard"
        | "discard changes"
        | "don't save"
        | "dont save" => return true,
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
        "close",
        "clos",
        "quit",
        "exit",
        "kill",
        "process",
        "running",
        "still",
        "leave",
        "terminate",
        "unsaved",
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
            assert!(
                confirm_positive_label(s),
                "{s:?} should read as the positive answer"
            );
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
            assert!(
                !confirm_positive_label(s),
                "{s:?} must not read as the positive answer"
            );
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
            assert!(
                !wants_all_windows(r),
                "{r:?} should not ask for all windows"
            );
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
        let r = Runner::new(RunnerDeps {
            space: Some(s),
            task_id: "t".into(),
            request: "x".into(),
            no_sentinel: true,
            ..Default::default()
        });
        let win = |title: &str, class: &str, instance: &str| X11Window {
            title: title.into(),
            class: class.into(),
            instance: instance.into(),
            ..Default::default()
        };
        let cases = [
            (win("Home - Thunar", "Thunar", "thunar"), "app.thunar", true),
            // A browser page titled after Thunar is the browser's window.
            (
                win("Thunar - Mozilla Firefox", "firefox", "Navigator"),
                "app.thunar",
                false,
            ),
            (
                win("Thunar - Mozilla Firefox", "firefox", "Navigator"),
                "app.firefox",
                true,
            ),
            // A window whose class names no program is still named by its title.
            (win("Thunar", "", ""), "app.thunar", true),
            (
                win(
                    "Terminal - root@host: ~",
                    "xfce4-terminal",
                    "xfce4-terminal",
                ),
                "desktop.terminal",
                true,
            ),
        ];
        for (w, concept, want) in cases {
            assert_eq!(
                r.window_names_program(&w, concept),
                want,
                "windowNamesProgram({:?}/{:?}, {concept})",
                w.title,
                w.class
            );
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
        let r = Runner::new(RunnerDeps {
            space: Some(s),
            no_sentinel: true,
            ..Default::default()
        });
        let w = |class: &str, instance: &str, title: &str| X11Window {
            class: class.into(),
            instance: instance.into(),
            title: title.into(),
            type_: "normal".into(),
            ..Default::default()
        };
        for (concept, win) in [
            (
                "desktop.text-editor",
                w("Mousepad", "mousepad", "Untitled 1 - Mousepad"),
            ),
            (
                "desktop.text-editor",
                w("org.gnome.gedit", "gedit", "Untitled Document 1 - gedit"),
            ),
            (
                "desktop.file-manager",
                w("Thunar", "thunar", "app - Thunar"),
            ),
            (
                "desktop.terminal",
                w(
                    "Xfce4-terminal",
                    "xfce4-terminal",
                    "Terminal - root@host: /app",
                ),
            ),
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
            !r.window_names_program(
                &w("Thunar", "thunar", "app - Thunar"),
                "desktop.text-editor"
            ),
            "a Thunar window must not be a text editor window"
        );
        // A program that is a kind of the job is still its window.
        assert!(
            r.window_names_program(
                &w("firefox", "Navigator", "Mozilla Firefox"),
                "desktop.web-browser"
            ),
            "a Firefox window must be a web browser window"
        );
    }
}

#[cfg(test)]
mod close_scoped_tests {
    use super::*;
    use crate::test_support::*;

    fn close_win(id: i32, title: &str, class: &str, instance: &str, rect: Rect) -> CloseWin {
        CloseWin {
            id,
            title: title.to_string(),
            class: class.to_string(),
            instance: instance.to_string(),
            rect,
            ..CloseWin::default()
        }
    }

    /// "close all thunar instances" closes every Thunar window and no other
    /// window: the browser's window is left alone, untouched.
    ///
    /// Go: `TestCloseAllThunarInstancesClosesOnlyThunarWindows` (close_scoped_test.go).
    #[test]
    fn test_close_all_thunar_instances_closes_only_thunar_windows() {
        for request in [
            "close all thunar instances",
            "close all thunar windows",
            "close every thunar window",
        ] {
            let browser = Rect::new(200, 80, 1100, 780);
            let th1 = Rect::new(60, 320, 660, 900);
            let th2 = Rect::new(1000, 240, 1600, 820);
            let d = FakeDesktop::new(vec![
                close_win(1, "Mozilla Firefox", "firefox", "Navigator", browser),
                close_win(2, "Home - Thunar", "Thunar", "thunar", th1),
                close_win(3, "Downloads - Thunar", "Thunar", "thunar", th2),
            ]);
            let (rep, act) = run_close_request(&d, request);
            assert_eq!(
                rep.status(),
                "completed",
                "{request:?}: status = {} ({})",
                rep.status(),
                rep.detail()
            );
            assert!(
                !d.has(2) && !d.has(3),
                "{request:?}: Thunar windows are still open: {:?} (detail {:?})",
                d.wins(),
                rep.detail()
            );
            assert!(
                d.has(1),
                "{request:?}: the browser window was closed: clicks={:?} keys={:?} commands={:?} detail={:?}",
                act.clicks(),
                act.keys(),
                act.commands(),
                rep.detail()
            );
            for c in act.clicks() {
                assert!(
                    !close_button_rect(browser).pad(2).contains_point(c.0, c.1),
                    "clicked the browser's close button at {c:?} (detail {:?})",
                    rep.detail()
                );
            }
            assert!(
                act.keys().is_empty(),
                "sent keys while closing Thunar: {:?}",
                act.keys()
            );
            assert!(
                act.commands().is_empty(),
                "ran commands while closing Thunar: {:?}",
                act.commands()
            );
        }
    }

    /// A browser page titled after Thunar is still the browser's window: the
    /// window manager's WM_CLASS (not the title) names the program.
    ///
    /// Go: `TestCloseAllThunarInstancesBrowserTitleDoesNotSpoof` (close_scoped_test.go).
    #[test]
    fn test_close_all_thunar_instances_browser_title_does_not_spoof() {
        let d = FakeDesktop::new(vec![
            close_win(
                1,
                "Thunar - Mozilla Firefox",
                "firefox",
                "Navigator",
                Rect::new(200, 80, 1100, 780),
            ),
            close_win(
                2,
                "Home - Thunar",
                "Thunar",
                "thunar",
                Rect::new(60, 320, 660, 900),
            ),
        ]);
        let (rep, act) = run_close_request(&d, "close all thunar instances");
        assert_eq!(
            rep.status(),
            "completed",
            "status = {} ({})",
            rep.status(),
            rep.detail()
        );
        assert!(
            d.has(1),
            "the browser window (titled after Thunar) was closed: clicks={:?} detail={:?}",
            act.clicks(),
            rep.detail()
        );
        assert!(
            !d.has(2),
            "the Thunar window is still open: {:?}",
            rep.detail()
        );
    }

    /// A minimized Thunar window is closed by the window manager by its id:
    /// its saved rectangle is where the browser now is, and nothing may be
    /// clicked there — nor may Thunar be opened from a panel to close it.
    ///
    /// Go: `TestCloseAllThunarInstancesClosesMinimizedWithoutOpening` (close_scoped_test.go).
    #[test]
    fn test_close_all_thunar_instances_closes_minimized_without_opening() {
        let rect = Rect::new(200, 80, 1100, 780);
        let d = FakeDesktop::new(vec![
            close_win(1, "Mozilla Firefox", "firefox", "Navigator", rect),
            // Minimized Thunar windows at the geometry the browser occupies.
            CloseWin {
                minimized: true,
                ..close_win(2, "Home - Thunar", "Thunar", "thunar", rect)
            },
            CloseWin {
                minimized: true,
                ..close_win(
                    3,
                    "Downloads - Thunar",
                    "Thunar",
                    "thunar",
                    Rect::new(120, 60, 1460, 900),
                )
            },
        ]);
        let (rep, act) = run_close_request(&d, "close all thunar instances");
        assert_eq!(
            rep.status(),
            "completed",
            "status = {} ({})",
            rep.status(),
            rep.detail()
        );
        assert!(
            act.clicks().is_empty() && act.keys().is_empty(),
            "clicked or typed to close minimized windows: clicks={:?} keys={:?} detail={:?}",
            act.clicks(),
            act.keys(),
            rep.detail()
        );
        assert!(
            !d.has(2) && !d.has(3),
            "minimized Thunar windows are still open: {:?} commands={:?} detail={:?}",
            d.wins(),
            act.commands(),
            rep.detail()
        );
        assert!(
            d.has(1),
            "the browser window was closed ({:?}): detail={:?}",
            act.commands(),
            rep.detail()
        );
        assert!(
            act.commands().len() >= 2,
            "expected a window-manager close per minimized window, got {:?}",
            act.commands()
        );
        for c in act.commands() {
            assert!(
                re_wmctrl_close().is_match(&c) || re_xdotool_close().is_match(&c),
                "unexpected command while closing minimized windows: {c:?}"
            );
        }
    }

    /// With no Thunar window open there is nothing to close: Thunar is not
    /// opened (nor clicked, nor run) just to be closed.
    ///
    /// Go: `TestCloseAllThunarInstancesDoesNotOpenThunar` (close_scoped_test.go).
    #[test]
    fn test_close_all_thunar_instances_does_not_open_thunar() {
        let d = FakeDesktop::new(vec![close_win(
            1,
            "Mozilla Firefox",
            "firefox",
            "Navigator",
            Rect::new(200, 80, 1100, 780),
        )]);
        let (rep, act) = run_close_request(&d, "close all thunar instances");
        assert_eq!(
            rep.status(),
            "completed",
            "status = {} ({})",
            rep.status(),
            rep.detail()
        );
        let acted = act.clicks().len()
            + act.keys().len()
            + act.double_clicks().len()
            + act.right_clicks().len()
            + act.commands().len();
        assert_eq!(acted, 0, "acted with no Thunar window open");
        assert!(
            d.has(1),
            "the browser window was closed: {:?}",
            rep.detail()
        );
        assert!(
            rep.detail().contains("nothing"),
            "detail should say there was nothing to close: {:?}",
            rep.detail()
        );
    }

    /// "close all windows" still closes every window — the program filter
    /// applies only when the request names a program.
    ///
    /// Go: `TestCloseAllWindowsWithWindowManagerList` (close_scoped_test.go).
    #[test]
    fn test_close_all_windows_with_window_manager_list() {
        let d = FakeDesktop::new(vec![
            close_win(
                1,
                "Mozilla Firefox",
                "firefox",
                "Navigator",
                Rect::new(200, 80, 1100, 780),
            ),
            close_win(
                2,
                "Home - Thunar",
                "Thunar",
                "thunar",
                Rect::new(60, 320, 660, 900),
            ),
        ]);
        let (rep, act) = run_close_request(&d, "close all windows");
        assert_eq!(
            rep.status(),
            "completed",
            "status = {} ({})",
            rep.status(),
            rep.detail()
        );
        assert!(
            d.wins().is_empty(),
            "windows left open: {:?} (clicks={:?} detail={:?})",
            d.wins(),
            act.clicks(),
            rep.detail()
        );
    }

    /// "close all windows at the left side" closes only the left windows,
    /// with the window manager's list present too (a window on the right is
    /// never added to the targets).
    ///
    /// Go: `TestCloseLeftWindowsWithWindowManagerList` (close_scoped_test.go).
    #[test]
    fn test_close_left_windows_with_window_manager_list() {
        let d = FakeDesktop::new(vec![
            close_win(
                1,
                "Home - Thunar",
                "Thunar",
                "thunar",
                Rect::new(40, 80, 520, 440),
            ),
            close_win(
                2,
                "Mozilla Firefox",
                "firefox",
                "Navigator",
                Rect::new(1250, 180, 1820, 760),
            ),
        ]);
        let (rep, act) = run_close_request(&d, "close all windows at the left side of the screen");
        assert_eq!(
            rep.status(),
            "completed",
            "status = {} ({})",
            rep.status(),
            rep.detail()
        );
        assert!(
            !d.has(1),
            "the left window was not closed: clicks={:?} detail={:?}",
            act.clicks(),
            rep.detail()
        );
        assert!(
            d.has(2),
            "the right window was closed: clicks={:?} detail={:?}",
            act.clicks(),
            rep.detail()
        );
        for c in act.clicks() {
            assert!(c.0 < 960, "clicked the right-side window at {c:?}");
        }
    }

    /// Go: `TestWantsAllWindows` (close_scoped_test.go).
    #[test]
    fn test_wants_all_windows() {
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
            assert!(
                !wants_all_windows(r),
                "{r:?} should not ask for all windows"
            );
        }
    }

    /// Go: `TestCloseWindowCountRoutesPrograms` (close_scoped_test.go).
    #[test]
    fn test_close_window_count_routes_programs() {
        let s = new_test_space();
        let g = s.graph();
        let cases: &[(&str, &str, i32, bool)] = &[
            ("close all thunar instances", "app.thunar", 0, true),
            ("close all thunar windows", "app.thunar", 0, true),
            // A request naming only the program closes every window of it (the
            // program is what the person wants gone); a window singled out by a
            // side, a size or the word "window" is one window.
            ("close thunar", "app.thunar", 0, true),
            ("close the file manager", "desktop.file-manager", 0, true),
            ("close the calculator", "app.calculator", 0, true),
            ("close the terminal", "desktop.terminal", 0, true),
            ("close the right calculator", "app.calculator", 1, true),
            ("close the calculator window", "app.calculator", 1, true),
            ("close the window", C_WINDOW, 1, true),
            ("close all the menus", C_MENU, 0, false),
            ("close everything", "display", 0, false),
            ("close the desktop", "desktop", 0, false),
        ];
        for (request, act_on, want, ok) in cases {
            let r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: "t".to_string(),
                request: request.to_string(),
                ..Default::default()
            });
            let got = r.close_window_count(&Resolution::default(), act_on);
            let expected = if *ok { Some(*want) } else { None };
            assert_eq!(
                got, expected,
                "{request:?} on {act_on} → {got:?}, want ({want}, {ok})"
            );
        }
        // "close all windows" names no program: the desktop's windows are all closed.
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "t".to_string(),
            request: "close all windows".to_string(),
            ..Default::default()
        });
        let res = resolve_local(g, "close all windows").expect("close all windows resolves");
        assert_eq!(
            r.close_program_scope(&res),
            "",
            "close all windows program scope, want none"
        );
        let res = resolve_local(g, "close all thunar instances")
            .expect("close all thunar instances resolves");
        assert_eq!(
            r.close_program_scope(&res),
            "app.thunar",
            "close all thunar instances program scope"
        );
    }

    /// Go: `TestWindowNamesProgramUsesClassNotTitle` (close_scoped_test.go).
    #[test]
    fn test_window_names_program_uses_class_not_title() {
        let s = new_test_space();
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "t".to_string(),
            request: "x".to_string(),
            ..Default::default()
        });
        let win = |title: &str, class: &str, instance: &str| X11Window {
            title: title.to_string(),
            class: class.to_string(),
            instance: instance.to_string(),
            ..Default::default()
        };
        let cases: Vec<(X11Window, &str, bool)> = vec![
            (win("Home - Thunar", "Thunar", "thunar"), "app.thunar", true),
            // A browser page titled after Thunar is the browser's window.
            (
                win("Thunar - Mozilla Firefox", "firefox", "Navigator"),
                "app.thunar",
                false,
            ),
            (
                win("Thunar - Mozilla Firefox", "firefox", "Navigator"),
                "app.firefox",
                true,
            ),
            // A window whose class names no program is still named by its title.
            (win("Thunar", "", ""), "app.thunar", true),
            (
                win(
                    "Terminal - root@host: ~",
                    "xfce4-terminal",
                    "xfce4-terminal",
                ),
                "desktop.terminal",
                true,
            ),
        ];
        for (w, concept, want) in &cases {
            let got = r.window_names_program(w, concept);
            assert_eq!(
                got, *want,
                "windowNamesProgram({:?}/{:?}, {concept}) = {got}, want {want}",
                w.title, w.class
            );
        }
    }

    /// Go: `TestReconcileWithX11KeepsProgramFilter` (close_scoped_test.go).
    #[test]
    fn test_reconcile_with_x11_keeps_program_filter() {
        let s = new_test_space();
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "t".to_string(),
            request: "close all thunar instances".to_string(),
            ..Default::default()
        });
        let img = new_synth_screen(1920, 1080)
            .with_panel()
            .with_window(Rect::new(200, 80, 1100, 780))
            .with_window(Rect::new(60, 320, 660, 900))
            .with_window(Rect::new(1000, 240, 1600, 820))
            .img;
        let obs = s.new_observation(
            Some(Arc::new(img)),
            r#"{"windows":[
                {"id":1,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","visible":true,"state":[],"position":{"x":200,"y":80},"size":{"width":900,"height":700},"windowType":"NORMAL"},
                {"id":2,"title":"Home - Thunar","class":"Thunar","instance":"thunar","visible":true,"state":[],"position":{"x":60,"y":320},"size":{"width":600,"height":580},"windowType":"NORMAL"},
                {"id":3,"title":"Downloads - Thunar","class":"Thunar","instance":"thunar","visible":true,"state":[],"position":{"x":1000,"y":240},"size":{"width":600,"height":580},"windowType":"NORMAL"}
            ]}"#,
            Point::new(0, 0),
            true,
            Duration::ZERO,
        );
        // Program-filtered: only the Thunar windows, never the browser.
        let res = Resolution {
            concept_id: "app.thunar".to_string(),
            act_on: "app.thunar".to_string(),
            ..Default::default()
        };
        let out = r.reconcile_with_x11(Vec::new(), &obs, &res, "app.thunar");
        assert_eq!(
            out.len(),
            2,
            "program-filtered reconcile = {} targets {out:?}, want the 2 Thunar windows",
            out.len()
        );
        for o in &out {
            assert!(
                !(o.rect.x0 == 200 && o.rect.y0 == 80),
                "the browser window was added to a Thunar close request: {out:?}"
            );
        }
        // Unfiltered ("close all windows"): every window is reconciled.
        let res = Resolution {
            concept_id: "display".to_string(),
            act_on: "display".to_string(),
            ..Default::default()
        };
        let out = r.reconcile_with_x11(Vec::new(), &obs, &res, "");
        assert_eq!(
            out.len(),
            3,
            "unfiltered reconcile = {} targets, want 3 windows",
            out.len()
        );
    }

    /// Go: `TestRemainingWindowsCountsOnlyRequestedProgram` (close_scoped_test.go).
    #[test]
    fn test_remaining_windows_counts_only_requested_program() {
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "t".to_string(),
            request: "close all thunar instances".to_string(),
            ..Default::default()
        });
        let img = new_synth_screen(1920, 1080)
            .with_panel()
            .with_window(Rect::new(200, 80, 1100, 780))
            .with_window(Rect::new(60, 320, 660, 900))
            .img;
        let obs = s.new_observation(
            Some(Arc::new(img)),
            r#"{"windows":[
                {"id":1,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","visible":true,"state":[],"position":{"x":200,"y":80},"size":{"width":900,"height":700},"windowType":"NORMAL"},
                {"id":2,"title":"Home - Thunar","class":"Thunar","instance":"thunar","visible":true,"state":[],"position":{"x":60,"y":320},"size":{"width":600,"height":580},"windowType":"NORMAL"}
            ]}"#,
            Point::new(0, 0),
            true,
            Duration::ZERO,
        );
        let res = Resolution {
            concept_id: "app.thunar".to_string(),
            act_on: "app.thunar".to_string(),
            ..Default::default()
        };
        let ctx = Ctx::background();
        let n = r.remaining_windows(&ctx, &obs, &res, "app.thunar", "");
        assert_eq!(
            n, 1,
            "remaining Thunar windows = {n}, want 1 (the browser is not Thunar)"
        );
        let n = r.remaining_windows(&ctx, &obs, &res, "", "");
        assert_eq!(
            n, 2,
            "remaining windows = {n}, want 2 when every window was asked"
        );
    }

    /// A window the window manager lists as another program is never
    /// identified as Thunar from the generic "program" anchor every
    /// application window carries (only the program's own evidence names it).
    ///
    /// Go: `TestEvaluateDirectDoesNotIdentifyOtherProgramsAsThunar` (close_scoped_test.go).
    #[test]
    fn test_evaluate_direct_does_not_identify_other_programs_as_thunar() {
        let s = new_test_space();
        let img = new_synth_screen(1920, 1080)
            .with_panel()
            .with_window(Rect::new(200, 80, 1100, 780))
            .img;
        let obs = s.new_observation(
            Some(Arc::new(img)),
            r#"{"windows":[{"id":1,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","visible":true,"state":[],"position":{"x":200,"y":80},"size":{"width":900,"height":700},"windowType":"NORMAL"}]}"#,
            Point::new(0, 0),
            true,
            Duration::ZERO,
        );
        let ctx = Ctx::background();
        for inst in s
            .new_evaluator(&obs)
            .evaluate_direct(&ctx, "app.thunar", 12)
        {
            assert!(
                !inst.identified,
                "a browser window was identified as Thunar from the generic program anchor: {inst:?}"
            );
        }
        // The browser is still identified as itself, and as a browser.
        let ff = s
            .new_evaluator(&obs)
            .evaluate_direct(&ctx, "app.firefox", 12);
        assert!(
            !ff.is_empty() && ff[0].identified,
            "the browser window was not identified as Firefox: {ff:?}"
        );
        let wb = s
            .new_evaluator(&obs)
            .evaluate_direct(&ctx, "desktop.web-browser", 12);
        assert!(
            !wb.is_empty() && wb[0].identified,
            "the browser window was not identified as a web browser: {wb:?}"
        );
    }
}

/// Go: `r5d_fixes_test.go` — "close the calculator" with two calculators open
/// closes both; a side-qualified request closes only that one; and
/// `close_window_count` counts the windows a close request names.
#[cfg(test)]
mod r5d_close_tests {
    use super::*;
    use crate::test_support::{CloseWin, FakeDesktop, new_test_space, run_close_request};

    /// Go: `TestR5dCloseProgramClosesEveryWindow` (the count half).
    #[test]
    fn r5d_close_program_closes_every_window() {
        let s = new_test_space();
        let g = s.graph().clone();
        let cases: &[(&str, &str, i32, bool)] = &[
            ("close the calculator", "app.calculator", 0, true),
            ("close the terminal", "desktop.terminal", 0, true),
            ("minimize the calculator", "app.calculator", 0, true),
            ("close the file manager", "desktop.file-manager", 0, true),
            ("close all calculators", "app.calculator", 0, true),
            ("close the right calculator", "app.calculator", 1, true),
            ("close the left calculator", "app.calculator", 1, true),
            ("close the calculator window", "app.calculator", 1, true),
            ("close one calculator", "app.calculator", 1, true),
            ("close the bigger terminal", "desktop.terminal", 1, true),
            ("close the window", C_WINDOW, 1, true),
            ("close everything", "display", 0, false),
        ];
        for (request, act_on, want_n, want_ok) in cases {
            let r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: "t".into(),
                request: request.to_string(),
                ..Default::default()
            });
            let res = resolve_local(&g, request);
            let params = res.as_ref().map(|r| r.params.clone()).unwrap_or_default();
            let got = r.close_window_count(
                &Resolution {
                    params,
                    ..Default::default()
                },
                act_on,
            );
            let (n, ok) = match got {
                Some(n) => (n, true),
                None => (0, false),
            };
            assert!(
                n == *want_n && ok == *want_ok,
                "{request:?} on {act_on} → ({n}, {ok}), want ({want_n}, {want_ok}) [resolved={res:?}]"
            );
        }
    }

    /// Go: `TestR5dCloseCalculatorTwoWindows` (the fake desktop half).
    #[test]
    fn r5d_close_calculator_two_windows() {
        let left = Rect::new(80, 120, 680, 720);
        let right = Rect::new(1000, 120, 1600, 720);
        let make = || {
            FakeDesktop::new(vec![
                CloseWin {
                    id: 11,
                    title: "Calculator".into(),
                    class: "galculator".into(),
                    instance: "galculator".into(),
                    rect: left,
                    ..Default::default()
                },
                CloseWin {
                    id: 12,
                    title: "Calculator".into(),
                    class: "galculator".into(),
                    instance: "galculator".into(),
                    rect: right,
                    ..Default::default()
                },
            ])
        };
        let d = make();
        let (rep, act) = run_close_request(&d, "close the calculator");
        assert_eq!(
            rep.status(),
            "completed",
            "status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        assert!(
            d.wins().is_empty(),
            "windows left open: {:?} (clicks={:?} keys={:?} detail={:?})",
            d.wins(),
            act.clicks(),
            act.keys(),
            rep.detail()
        );
        assert!(
            rep.detail().contains("closed 2 window(s)"),
            "detail = {:?}, want it to say two windows were closed",
            rep.detail()
        );
        // The side-qualified request closes only the right one.
        let d = make();
        let (rep, _act) = run_close_request(&d, "close the right calculator");
        assert_eq!(
            rep.status(),
            "completed",
            "status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        assert!(
            d.has(11) && !d.has(12),
            "windows = {:?}, want the left calculator kept and the right one closed (detail {:?})",
            d.wins(),
            rep.detail()
        );
        assert!(
            rep.detail().contains("closed 1 window(s)"),
            "detail = {:?}, want one window closed",
            rep.detail()
        );
    }
}

#[cfg(test)]
mod closedialog_suite_tests {
    use super::*;
    use crate::test_support::*;

    fn wd_win(id: u32, title: &str, class: &str, instance: &str, rect: Rect) -> WdWin {
        WdWin {
            id,
            title: title.to_string(),
            class: class.to_string(),
            instance: instance.to_string(),
            rect,
            ..WdWin::default()
        }
    }

    /// "close all" with a terminal that asks to confirm its close (the
    /// "Warning: Close window? There is still a process running." dialog):
    /// "close all" answers the dialog with its positive button — never
    /// Cancel, never the dialog's own close button — and both the terminal
    /// and its dialog end up closed.
    ///
    /// Go: `TestCloseAllConfirmsTheProgramsCloseDialog` (closedialog_test.go).
    #[test]
    fn test_close_all_confirms_the_programs_close_dialog() {
        let _scale = WaitScaleGuard::new(0.15); // the fake desktop answers at once: only waits are shortened
        if crash_page_test_font().is_none() {
            eprintln!("skipping: no sans font to render the dialog text");
            return;
        }
        let d = WdDesktop::new();
        d.set_docks(vec![Rect::new(0, 1032, 1920, 1080)]);
        d.add(WdWin {
            confirm_close: true,
            ..wd_win(201, "Terminal - root@host: ~", "Xfce4-terminal", "xfce4-terminal", Rect::new(100, 100, 800, 600))
        });
        d.add(WdWin {
            active: true,
            ..wd_win(202, "calculator", "Galculator", "galculator", Rect::new(900, 300, 1250, 700))
        });
        let (rep, _act, r) = run_wd(&d, "close all");
        if rep.status() != STATUS_COMPLETED {
            let notes: Vec<String> = r
                .episode()
                .timeline
                .iter()
                .filter(|e| matches!(e.kind.as_str(), "act" | "judge" | "broken" | "completed" | "mistake"))
                .map(|e| format!("{}: {}", e.kind, e.note))
                .collect();
            panic!(
                "status = {:?} ({:?}) wins={:?} dialogClicks={:?}\ntimeline:\n  {}",
                rep.status(),
                rep.detail(),
                d.ids(),
                d.dialog_clicks(),
                notes.join("\n  ")
            );
        }
        for id in [201u32, 202u32] {
            assert!(
                d.by_id(id).is_none(),
                "window {id} is still open: {:?} (detail {:?})",
                d.titles(),
                rep.detail()
            );
        }
        for id in d.ids() {
            let w = d.by_id(id).expect("win");
            assert!(
                w.dialog_of == 0,
                "the close dialog is still open: {:?} (detail {:?})",
                w.title,
                rep.detail()
            );
        }
        let mut positive = false;
        let mut cancel = false;
        for c in d.dialog_clicks() {
            if c == "Close Window" {
                positive = true;
            } else if c.to_lowercase().contains("cancel") || c == "(dialog close)" {
                cancel = true;
            }
        }
        assert!(positive, "the dialog's positive button was never clicked: {:?} (detail {:?})", d.dialog_clicks(), rep.detail());
        assert!(!cancel, "the dialog was cancelled instead of confirmed: {:?} (detail {:?})", d.dialog_clicks(), rep.detail());
        assert_eq!(
            visible_app_windows_from_json(&d.windows_json()).len(),
            0,
            "application windows remain in the window manager's list"
        );
    }

    /// "close the terminal" on a terminal that asks to confirm its close: the
    /// dialog is answered with its positive button and the terminal closes.
    ///
    /// Go: `TestCloseTerminalConfirmsItsCloseDialog` (closedialog_test.go).
    #[test]
    fn test_close_terminal_confirms_its_close_dialog() {
        let _scale = WaitScaleGuard::new(0.15);
        if crash_page_test_font().is_none() {
            eprintln!("skipping: no sans font to render the dialog text");
            return;
        }
        let d = WdDesktop::new();
        d.set_docks(vec![Rect::new(0, 1032, 1920, 1080)]);
        d.add(WdWin {
            confirm_close: true,
            active: true,
            ..wd_win(211, "Terminal - root@host: ~", "Xfce4-terminal", "xfce4-terminal", Rect::new(100, 100, 800, 600))
        });
        d.add(wd_win(212, "calculator", "Galculator", "galculator", Rect::new(900, 300, 1250, 700)));
        let (rep, _, _) = run_wd(&d, "close the terminal");
        assert_eq!(rep.status(), STATUS_COMPLETED, "status = {:?} ({:?})", rep.status(), rep.detail());
        assert!(
            d.by_id(211).is_none(),
            "the terminal is still open: {:?} (detail {:?})",
            d.titles(),
            rep.detail()
        );
        assert!(
            d.by_id(212).is_some(),
            "the calculator (another program) was closed: {:?}",
            d.titles()
        );
        let mut found = false;
        for c in d.dialog_clicks() {
            if c == "Close Window" {
                found = true;
            }
            assert!(!c.to_lowercase().contains("cancel"), "the dialog was cancelled: {:?}", d.dialog_clicks());
        }
        assert!(found, "the close dialog's positive button was not clicked: {:?} (detail {:?})", d.dialog_clicks(), rep.detail());
    }

    /// The program's own close-confirmation dialog is part of the window it
    /// asks about: the remaining-windows check counts the pair as one window,
    /// not two.
    ///
    /// Go: `TestRemainingWindowsCountsTheConfirmDialogAsPartOfItsWindow` (closedialog_test.go).
    #[test]
    fn test_remaining_windows_counts_the_confirm_dialog_as_part_of_its_window() {
        if crash_page_test_font().is_none() {
            eprintln!("skipping: no sans font to render the dialog text");
            return;
        }
        let d = WdDesktop::new();
        d.set_docks(vec![Rect::new(0, 1032, 1920, 1080)]);
        d.add(WdWin {
            confirm_close: true,
            active: true,
            ..wd_win(221, "Terminal - root@host: ~", "Xfce4-terminal", "xfce4-terminal", Rect::new(100, 100, 800, 600))
        });
        d.open_close_dialog(221);
        let s = new_test_space();
        let act = WdActuator::new(d.clone());
        let cap: CaptureFn = {
            let d = d.clone();
            Arc::new(move |_ctx: &Ctx| Ok(d.screen()))
        };
        let wins: TestWindowsFn = {
            let d = d.clone();
            Arc::new(move |_ctx: &Ctx| Ok(d.windows_json()))
        };
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "rem".to_string(),
            request: "close all".to_string(),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(cap),
            windows: Some(wins),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            ..Default::default()
        });
        let ctx = Ctx::background();
        let obs = r.observe(&ctx, true).expect("observation");
        let n = visible_app_windows_from_json(&d.windows_json()).len();
        assert_eq!(n, 2, "the fake desktop should list the terminal and its dialog, got {n}");
        let res = Resolution {
            concept_id: "display".to_string(),
            action_id: "act.close".to_string(),
            act_on: "display".to_string(),
            ..Default::default()
        };
        let n = r.remaining_windows(&ctx, &obs, &res, "", "");
        assert_eq!(n, 1, "remaining windows = {n}, want 1 (the dialog is part of the terminal it asks about)");
        let res_t = Resolution {
            concept_id: "desktop.terminal".to_string(),
            action_id: "act.close".to_string(),
            act_on: "desktop.terminal".to_string(),
            ..Default::default()
        };
        let n = r.remaining_windows(&ctx, &obs, &res_t, "desktop.terminal", "");
        assert_eq!(n, 1, "remaining terminal windows = {n}, want 1 (not the dialog as a second one)");
        // With the terminal closed the dialog alone is still one thing open —
        // never reported as nothing left while a dialog stands on screen.
        d.remove(221);
        let obs2 = r.observe(&ctx, true).expect("observation 2");
        let n = r.remaining_windows(&ctx, &obs2, &res, "", "");
        assert_eq!(n, 1, "remaining windows with only the dialog = {n}, want 1");
    }
}
