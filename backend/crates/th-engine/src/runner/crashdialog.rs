//! Port of `backend/internal/execution-engine/concept-space/v1/crashdialog.go`.
//!
//! A crash reporter is a dialog a program left on screen when it crashed: it
//! is closed the way a person does — its Close button, never Restart or Send
//! report — before the request is judged, and the task goes on as if the screen
//! had been clean.
//!
//! Status: PARTIAL — `CrashReporter`, `crash_reporter_title`,
//! `tab_crash_page_title`, `crash_reporter_words` are ported; the label
//! reading / button finding / dismissal helpers (`dialog_labels`,
//! `crash_close_button`, `crash_reporters_on`, `crash_reporter_at`,
//! `dismiss_crash_reporter`, `dismiss_stray_crash_reporters`,
//! `named_crash_reporter_window`, `crash_close_label`, `raw_actuator`) are
//! still to be ported (Go crashdialog.go 110-373).

use crate::*;

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;

/// A crash-reporter dialog found on screen: the window the window manager
/// lists, the words read on it, and its Close button.
#[derive(Clone, Debug, Default)]
pub struct CrashReporter {
    pub win: X11Window,
    pub text: String,
    pub close_btn: Rect,
    pub has_btn: bool,
}

/// Whether a window's title, class or instance names it as a crash reporter:
/// GIMP's "GIMP Crash Debug" (class "Gimp-debug-tool-3.2"), a "Crash
/// Reporter"/"Crash dialog"/"Bug report" window, a window that says it crashed.
pub fn crash_reporter_title(w: &X11Window) -> bool {
    let t = format!("{} {} {}", w.title, w.class, w.instance).to_lowercase();
    if t.trim().is_empty() {
        return false;
    }
    // A browser window showing its own tab-crash page IS the browser window:
    // its tab is restored by the crash-page path, and the window itself is
    // never closed as a leftover crash dialog.
    if tab_crash_page_title(&t) {
        return false;
    }
    for k in [
        "debug-tool",
        "crashreporter",
        "crash-reporter",
        "bug report",
        "bug-report",
    ] {
        if t.contains(k) {
            return true;
        }
    }
    if t.contains("crash") {
        for k in [
            "debug",
            "report",
            "reporter",
            "dialog",
            "handler",
            "recovery",
            "recovered",
            "crashed",
            "fatal",
        ] {
            if t.contains(k) {
                return true;
            }
        }
    }
    false
}

/// Whether a window's title/class text names a browser window showing its
/// tab-crash page (Firefox: "Tab crash reporter — Mozilla Firefox";
/// Chrome/Chromium: "Aw, Snap!"). Such a window is the browser itself, not a
/// crash-reporter dialog left behind by a crash.
pub fn tab_crash_page_title(t: &str) -> bool {
    [
        "tab crash",
        "tab crashed",
        "tab just crashed",
        "aw, snap",
        "aw snap",
    ]
    .iter()
    .any(|k| t.contains(k))
}

/// Whether the words read on a dialog describe a program that crashed (the
/// message of a crash reporter, whichever program wrote it).
pub fn crash_reporter_words(text: &str) -> bool {
    let t = text.to_lowercase();
    if t.is_empty() {
        return false;
    }
    [
        "crashed with a fatal error",
        "crashed with",
        "has crashed",
        "application crashed",
        "program crashed",
        "app crashed",
        "crashed unexpectedly",
        "stopped unexpectedly",
        "has stopped working",
        "unexpectedly quit",
        "fatal error: aborted",
        "segmentation fault",
        "crash report",
        "report the crash",
        "report this crash",
        "send a crash report",
        "crash debug",
        "copy bug information",
        "open bug tracker",
        "bug information",
        "restart gimp",
    ]
    .iter()
    .any(|p| t.contains(p))
}

/// Whether a dialog caption is the crash reporter's way out (Close / Close
/// Window / Dismiss / OK) — never Restart, Send report, Copy bug information
/// or Open bug tracker (Go's `crashCloseLabel`).
pub fn crash_close_label(t: &str) -> bool {
    let n = norm_label_text(t);
    if n.is_empty() || n.split_whitespace().count() > 4 {
        return false;
    }
    for w in [
        "restart", "report", "send", "copy", "bug", "tracker", "debug", "relaunch", "reopen",
        "recover",
    ] {
        if n.contains(w) {
            return false;
        }
    }
    matches!(
        n.as_str(),
        "close" | "close window" | "close it" | "dismiss" | "ok" | "quit" | "cancel"
    ) || n.starts_with("close")
}

/// One text line read inside a dialog window (Go's `dialogLabel`).
#[derive(Clone, Debug, Default)]
pub struct DialogLabel {
    pub rect: Rect,
    pub text: String,
}

impl Runner {
    /// Reads the text captions drawn inside a window's rectangle off its
    /// pixels (the letter reader; the same reading the close-confirmation
    /// dialogs use) (Go's `dialogLabels`).
    pub fn dialog_labels(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        dr: Rect,
    ) -> Vec<DialogLabel> {
        if dr.is_empty() {
            return Vec::new();
        }
        let _ = self.s.ensure_evidence(ctx, obs, "desktop.label", 0);
        let px = Pixels::new(obs.clone(), "pixel.letters");
        let vocab = self.s.words();
        let mut out = Vec::new();
        for l in obs.evidence("desktop.label") {
            if l.rect.is_empty() {
                continue;
            }
            if !dr.contains_rect(&l.rect) && dr.containment_of(&l.rect) < 0.75 {
                continue;
            }
            let rd = read_line(&px, l.rect, Some(vocab.as_ref()));
            let t = rd.text.trim().to_string();
            if !t.is_empty() {
                out.push(DialogLabel {
                    rect: l.rect,
                    text: t,
                });
            }
        }
        out
    }

    /// Lists the crash-reporter dialogs on screen: a window the window manager
    /// names as one (its title/class), or a dialog whose words read as a
    /// program's crash (Go's `crashReportersOn`).
    pub fn crash_reporters_on(&mut self, ctx: &Ctx, obs: &Arc<Observation>) -> Vec<CrashReporter> {
        let mut out = Vec::new();
        for w in x11_windows_of(obs) {
            if !w.app() || w.minimized || w.width < 120 || w.height < 60 {
                continue;
            }
            let named = crash_reporter_title(&w);
            if !named && !is_dialog_window(&w) {
                continue;
            }
            let labels = self.dialog_labels(ctx, obs, w.rect());
            let text = labels
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            if !named && !crash_reporter_words(&text) {
                continue;
            }
            let mut cd = CrashReporter {
                win: w,
                text,
                close_btn: Rect::default(),
                has_btn: false,
            };
            if let Some(r) = crash_close_button(obs, &labels) {
                cd.close_btn = r;
                cd.has_btn = true;
            }
            out.push(cd);
        }
        out
    }

    /// Finds the crash reporter whose window is at the given rectangle (an
    /// interruption the wait just saw appear) (Go's `crashReporterAt`).
    pub fn crash_reporter_at(&mut self, ctx: &Ctx, rect: Rect) -> Option<CrashReporter> {
        let obs = self.observe(ctx, false)?;
        for cd in self.crash_reporters_on(ctx, &obs) {
            if rect.is_empty() || cd.win.rect().iou(&rect) >= 0.3 {
                return Some(cd);
            }
        }
        None
    }

    /// The actuator without the per-action dialog guard: a guard's own
    /// dismissal (closing a crash dialog it found) must not re-enter the guard
    /// (Go's `rawActuator`).
    pub fn raw_actuator(&self) -> Option<Arc<dyn Actuator>> {
        match &self.raw {
            Some(r) => Some(r.clone()),
            None => self.deps.actuator.clone(),
        }
    }

    /// Closes one crash-reporter dialog the way a person does: its Close
    /// button is clicked (never Restart, Send report or Open bug tracker);
    /// when no Close caption could be read, Escape is pressed and, if the
    /// dialog stays, the window manager closes the window. It reports whether
    /// the dialog is gone afterwards (Go's `dismissCrashReporter`).
    pub fn dismiss_crash_reporter(&mut self, ctx: &Ctx, cd: &CrashReporter) -> bool {
        let Some(act) = self.raw_actuator() else {
            return false;
        };
        if cd.win.id == 0 {
            return false;
        }
        self.event(
            "guard",
            "crash-dialog",
            "x11.windows",
            &format!(
                "a crash-reporter dialog ({:?}) is open at {}{}: closing it (Close — never Restart or Send report)",
                cd.win.title,
                fmt_rect(cd.win.rect()),
                crash_reporter_tail(&cd.text)
            ),
        );
        self.s.memory().record_event(
            "guard",
            "crash-dialog",
            "crash dialog",
            &format!(
                "closed the stray crash dialog {:?} at {}{}",
                cd.win.title,
                fmt_rect(cd.win.rect()),
                crash_reporter_tail(&cd.text)
            ),
            0,
        );
        self.last_action_at = Utc::now();
        let gone = |r: &mut Runner| -> bool {
            r.observe(ctx, false)
                .is_some_and(|obs| x11_window_in_obs(&obs, cd.win.id).is_none())
        };
        let wait_gone = |r: &mut Runner, d: Duration| -> bool {
            let deadline = scaled_deadline(d);
            while Utc::now() < deadline {
                if ctx.is_done() {
                    return false;
                }
                sleep_ctx(ctx, Duration::from_millis(150));
                if gone(r) {
                    return true;
                }
            }
            gone(r)
        };
        if cd.has_btn && !cd.close_btn.is_empty() {
            let (cx, cy) = cd.close_btn.center();
            self.event(
                "act",
                "crash-dialog",
                "pixel.letters",
                &format!(
                    "click Close at ({cx},{cy}) on the crash dialog {:?}",
                    cd.win.title
                ),
            );
            let _ = act.click(ctx, cx, cy);
            if wait_gone(self, Duration::from_millis(3000)) {
                self.event("recover", "crash-dialog", "", "the crash dialog is gone");
                self.s.memory().record_event(
                    "recover",
                    "crash-dialog",
                    "crash dialog",
                    "the crash dialog is gone (Close clicked)",
                    0,
                );
                return true;
            }
        }
        // No caption read as Close (or the click did not take): Escape, then
        // the window manager's own close.
        let _ = act.tap_key(ctx, "esc", None);
        if wait_gone(self, Duration::from_millis(1500)) {
            self.event(
                "recover",
                "crash-dialog",
                "",
                "the crash dialog is gone (Escape)",
            );
            self.s.memory().record_event(
                "recover",
                "crash-dialog",
                "crash dialog",
                "the crash dialog is gone (Escape)",
                0,
            );
            return true;
        }
        self.event(
            "act",
            "crash-dialog",
            "x11.windows",
            &format!(
                "close the crash dialog {:?} through the window manager",
                cd.win.title
            ),
        );
        let _ = close_window_through_wm(ctx, cd.win.id);
        if wait_gone(self, Duration::from_millis(2500)) {
            self.event(
                "recover",
                "crash-dialog",
                "",
                "the crash dialog is gone (closed through the window manager)",
            );
            self.s.memory().record_event(
                "recover",
                "crash-dialog",
                "crash dialog",
                "the crash dialog is gone (window manager closed it)",
                0,
            );
            return true;
        }
        self.event(
            "missed",
            "crash-dialog",
            "",
            &format!("the crash dialog {:?} is still on screen after Close, Escape and the window manager's close", cd.win.title),
        );
        false
    }

    /// Returns the title of a crash reporter the window manager lists right
    /// now ("" when none): a cheap check of the window list alone, without a
    /// screenshot or a prober run — the dialog guard asks it before every
    /// action, even before the engine has looked at the screen (Go's
    /// `namedCrashReporterWindow`).
    pub fn named_crash_reporter_window(&self, ctx: &Ctx) -> String {
        let Some(w) = self.deps.windows.clone() else {
            return String::new();
        };
        if ctx.is_done() {
            return String::new();
        }
        let Ok(raw) = w(ctx) else {
            return String::new();
        };
        if raw.is_empty() {
            return String::new();
        }
        let obs = Observation::new_shared(0, None, None);
        obs.set_windows(raw);
        for win in x11_windows_of(&obs) {
            if win.app() && !win.minimized && crash_reporter_title(&win) {
                return win.title;
            }
        }
        String::new()
    }

    /// Closes crash-reporter dialogs left on screen by a program that crashed
    /// after its task ended (a stray "GIMP Crash Debug" from an earlier
    /// request, a browser's crash reporter). It reports whether any was there
    /// and closed (Go's `dismissStrayCrashReporters`).
    pub fn dismiss_stray_crash_reporters(&mut self, ctx: &Ctx, obs: &Arc<Observation>) -> bool {
        if self.deps.actuator.is_none() {
            return false;
        }
        let mut any = false;
        for cd in self.crash_reporters_on(ctx, obs) {
            if cd.win.id == 0 {
                continue;
            }
            if self.dismiss_crash_reporter(ctx, &cd) {
                any = true;
            }
        }
        any
    }
}

/// Picks the Close caption of a crash dialog among the captions read on it
/// and the button around it (the same enlargement a close dialog's positive
/// button gets) (Go's `crashCloseButton`).
pub fn crash_close_button(obs: &Observation, labels: &[DialogLabel]) -> Option<Rect> {
    let mut best: Option<&DialogLabel> = None;
    for l in labels {
        if !crash_close_label(&l.text) {
            continue;
        }
        // "Close" itself wins over "Close Window"/"OK"; the bottom-most,
        // right-most otherwise.
        let Some(b) = best else {
            best = Some(l);
            continue;
        };
        let exact = |l: &DialogLabel| norm_label_text(&l.text) == "close";
        if exact(l) != exact(b) {
            if exact(l) {
                best = Some(l);
            }
            continue;
        }
        if l.rect.y0 > b.rect.y0 + 2
            || ((l.rect.y0 - b.rect.y0).abs() <= 2 && l.rect.x0 > b.rect.x0)
        {
            best = Some(l);
        }
    }
    let best = best?;
    let mut rect = best.rect;
    for cid in ["desktop.press-button", "desktop.button"] {
        for b in obs.evidence(cid) {
            if b.rect.contains_rect(&best.rect) || b.rect.iou(&best.rect) >= 0.25 {
                if b.rect.w() >= best.rect.w()
                    && b.rect.h() >= best.rect.h()
                    && b.rect.h() <= best.rect.h() * 4 + 8
                {
                    rect = b.rect;
                }
            }
        }
    }
    Some(rect)
}

/// The quoted tail of the text read on a crash dialog (Go's
/// `crashReporterTail`).
pub fn crash_reporter_tail(text: &str) -> String {
    if text.trim().is_empty() {
        return String::new();
    }
    format!(" ({:?})", clip_text(text, 90))
}

/// Asks the window manager to close a window by its id (EWMH
/// `_NET_CLOSE_WINDOW`), without going through the dialog guard (Go's
/// `closeWindowThroughWM`).
pub fn close_window_through_wm(ctx: &Ctx, id: u32) -> anyhow::Result<()> {
    let cmd = format!("wmctrl -i -c 0x{id:x} 2>/dev/null || xdotool windowclose {id}");
    crate::runner::engine::run_shell_command(ctx, &cmd).map(|_| ())
}

/// Go: crashdialog_test.go — crash-reporter detection and dismissal.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;
    use std::time::Duration;

    /// A crash-reporter window is recognized by what the window manager calls
    /// it ("GIMP Crash Debug", class "Gimp-debug-tool-3.2") or by the words it
    /// shows; an ordinary window or dialog is not one
    /// (Go: TestCrashReporterDetection).
    #[test]
    fn crash_reporter_detection() {
        let crash = X11Window {
            title: "GIMP Crash Debug".into(),
            class: "Gimp-debug-tool-3.2".into(),
            instance: "gimp-debug-tool-3.2".into(),
            type_: "dialog".into(),
            width: 782,
            height: 458,
            ..Default::default()
        };
        assert!(
            crash_reporter_title(&crash),
            "GIMP's crash debug dialog must be recognized as a crash reporter"
        );
        for w in [
            X11Window {
                title: "Mozilla Firefox".into(),
                class: "firefox".into(),
                instance: "Navigator".into(),
                ..Default::default()
            },
            X11Window {
                title: "Terminal - root@host: ~".into(),
                class: "Xfce4-terminal".into(),
                instance: "xfce4-terminal".into(),
                ..Default::default()
            },
            X11Window {
                title: "Save As".into(),
                class: "Gimp".into(),
                type_: "dialog".into(),
                ..Default::default()
            },
            X11Window {
                title: "Warning".into(),
                class: "Xfce4-terminal".into(),
                type_: "dialog".into(),
                ..Default::default()
            },
            X11Window {
                title: "Error".into(),
                class: "dialog".into(),
                type_: "dialog".into(),
                ..Default::default()
            },
        ] {
            assert!(
                !crash_reporter_title(&w),
                "{:?} must not be a crash reporter",
                w.title
            );
        }
        for s in [
            "GIMP crashed with a fatal error: fatal error: Aborted",
            "The application crashed unexpectedly",
            "Firefox has stopped working",
            "Send a crash report to the developers",
            "Fatal error: Aborted",
        ] {
            assert!(crash_reporter_words(s), "{s:?} must read as a crash report");
        }
        for s in [
            "Save changes to the image before closing?",
            "Close window? There is still a process running.",
            "Are you sure you want to delete the file?",
        ] {
            assert!(
                !crash_reporter_words(s),
                "{s:?} must not read as a crash report"
            );
        }
        // The way out of a crash dialog is Close: never Restart, Send report,
        // Open Bug Tracker or Copy Bug Information.
        for s in ["Close", "Close Window", "&Close", "Dismiss", "OK"] {
            assert!(
                crash_close_label(s),
                "{s:?} should be the crash reporter's Close"
            );
        }
        for s in [
            "Restart GIMP",
            "Open Bug Tracker",
            "Copy Bug Information",
            "Send Report",
            "Report Crash",
            "Restart",
        ] {
            assert!(!crash_close_label(s), "{s:?} must not be taken for Close");
        }
    }

    /// `crashDialogDesk` is a fake desktop with a terminal and the crash
    /// reporter an earlier task's GIMP left on screen.
    fn crash_dialog_desk() -> (Arc<WdDesktop>, u32, u32) {
        let d = WdDesktop::new();
        d.set_docks(vec![Rect::new(0, 1032, 1920, 1080)]);
        let term = d.add(WdWin {
            id: 63,
            title: "Terminal - root@host: ~".into(),
            class: "Xfce4-terminal".into(),
            instance: "xfce4-terminal".into(),
            rect: Rect::new(10, 85, 827, 568),
            no_buttons: true,
            ..Default::default()
        });
        let crash = d.add(WdWin {
            id: 900,
            title: "GIMP Crash Debug".into(),
            class: "Gimp-debug-tool-3.2".into(),
            instance: "gimp-debug-tool-3.2".into(),
            kind: "dialog".into(),
            rect: Rect::new(574, 341, 1356, 799),
            active: true,
            crash_dialog: true,
            texts: vec![
                WdText {
                    text: "GIMP crashed with a fatal error: fatal error: Aborted".into(),
                    x: 600,
                    y: 380,
                },
                WdText {
                    text:
                        "To help us improve GIMP, you can report the bug with these simple steps:"
                            .into(),
                    x: 600,
                    y: 420,
                },
            ],
            buttons: vec![
                WdButton {
                    label: "Copy Bug Information".into(),
                    rect: Rect::new(590, 730, 750, 770),
                    positive: false,
                },
                WdButton {
                    label: "Open Bug Tracker".into(),
                    rect: Rect::new(770, 730, 920, 770),
                    positive: false,
                },
                WdButton {
                    label: "Close".into(),
                    rect: Rect::new(940, 730, 1050, 770),
                    positive: true,
                },
                WdButton {
                    label: "Restart GIMP".into(),
                    rect: Rect::new(1070, 730, 1230, 770),
                    positive: false,
                },
            ],
            ..Default::default()
        });
        (d, term, crash)
    }

    fn runner_on(d: &Arc<WdDesktop>, request: &str) -> Runner {
        let s = new_test_space();
        let act = WdActuator::new(d.clone());
        let rep = FakeReporter::new();
        let d_cap = d.clone();
        let d_win = d.clone();
        Runner::new(RunnerDeps {
            space: Some(s),
            task_id: "crash".into(),
            request: request.into(),
            reporter: Some(rep),
            actuator: Some(act),
            no_sentinel: true,
            capture: Some(Arc::new(move |_ctx: &Ctx| Ok(d_cap.screen()))),
            windows: Some(Arc::new(move |_ctx: &Ctx| Ok(d_win.windows_json()))),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            ..Default::default()
        })
    }

    /// A crash-reporter dialog left on screen from an earlier task is closed
    /// by its Close button (never Restart GIMP, never the report buttons)
    /// (Go: TestStrayCrashDialogDismissed).
    #[test]
    fn stray_crash_dialog_dismissed() {
        if crash_page_test_font().is_none() {
            return;
        }
        set_wait_scale(0.15);
        let (d, _term, crash) = crash_dialog_desk();
        let mut r = runner_on(&d, "open vlc");
        let obs = r.observe(&Ctx::background(), true).expect("no observation");
        let reps = r.crash_reporters_on(&Ctx::background(), &obs);
        assert_eq!(
            reps.len(),
            1,
            "crash reporters on screen = {reps:?}, want the GIMP Crash Debug dialog"
        );
        assert_eq!(reps[0].win.id, crash, "crash reporter window id");
        assert!(
            reps[0].has_btn,
            "the crash dialog's Close button was not found"
        );
        assert!(
            r.dismiss_stray_crash_reporters(&Ctx::background(), &obs),
            "the stray crash dialog was not dismissed"
        );
        assert!(
            d.by_id(crash).is_none(),
            "the crash dialog is still on screen"
        );
        assert_eq!(
            d.dialog_clicks(),
            vec!["Close".to_string()],
            "dialog buttons clicked, want exactly Close (never Restart GIMP / the report buttons)"
        );
        let found = r
            .episode()
            .timeline
            .iter()
            .find(|ev| ev.kind == "guard" && ev.concept == "crash-dialog");
        let Some(ev) = found else {
            panic!(
                "no guard event for the crash dialog: {:?}",
                r.episode().timeline
            );
        };
        assert!(
            ev.note.contains("GIMP Crash Debug"),
            "guard note = {:?}, want it to name the dialog",
            ev.note
        );
    }

    /// The next task ("maximize the window") is not blocked by the stray crash
    /// dialog: it is closed first, the task completes
    /// (Go: TestStrayCrashDialogDoesNotBlockTheNextTask).
    #[test]
    fn stray_crash_dialog_does_not_block_the_next_task() {
        if crash_page_test_font().is_none() {
            return;
        }
        set_wait_scale(0.15);
        let (d, _term, crash) = crash_dialog_desk();
        let (rep, _act, r) = run_wd(&d, "maximize the window");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?}), want completed despite the stray crash dialog",
            rep.status(),
            rep.detail()
        );
        assert!(
            d.by_id(crash).is_none(),
            "the crash dialog is still on screen after the task"
        );
        let clicks = d.dialog_clicks();
        assert!(
            clicks.iter().any(|c| c == "Close"),
            "dialog buttons clicked = {clicks:?}, want Close on the crash dialog"
        );
        assert!(
            !clicks.iter().any(|c| c == "Restart GIMP"),
            "Restart GIMP must never be clicked on a crash dialog"
        );
        assert!(
            !rep.detail().to_lowercase().contains("did not open"),
            "the task failed for a dialog it did not open: {:?}",
            rep.detail()
        );
        let _ = r;
    }

    /// A crash reporter named after its program ("GIMP Crash Debug") is not
    /// the program open (Go: TestCrashDialogIsNotTheProgramOnScreen).
    #[test]
    fn crash_dialog_is_not_the_program_on_screen() {
        if crash_page_test_font().is_none() {
            return;
        }
        set_wait_scale(0.15);
        let (d, _term, crash_id) = crash_dialog_desk();
        let crash = d.by_id(crash_id).expect("crash window");
        let mut r = runner_on(&d, "open gimp");
        let cw = X11Window {
            id: crash.id,
            title: crash.title.clone(),
            class: crash.class.clone(),
            instance: crash.instance.clone(),
            type_: "dialog".into(),
            width: 782,
            height: 458,
            ..Default::default()
        };
        let got = program_named_by(r.s.graph(), &cw);
        assert_eq!(
            got, "",
            "programNamedBy(crash dialog) = {got:?}, want none: the crash reporter is not the program"
        );
        assert!(
            !r.window_names_program(&cw, "app.gimp"),
            "the crash dialog must not name the program as a window of it"
        );
        let res = Resolution {
            concept_id: "app.gimp".into(),
            act_on: "app.gimp".into(),
            action_id: "act.open".into(),
            concept_name: "GIMP".into(),
            ..Default::default()
        };
        assert!(
            !r.already_so(&Ctx::background(), &res, "app.gimp"),
            "a crash-reporter dialog named after the program must not make open say already so"
        );
        let n = r.program_window_count_now(&Ctx::background(), "app.gimp");
        assert_eq!(
            n, 0,
            "programWindowCountNow(app.gimp) with only a crash dialog on screen"
        );
        // The real thing (a GIMP window) is still counted.
        let gw = X11Window {
            id: 77,
            title: "*[Untitled]-1.0 (RGB color 8-bit non-linear integer, GIMP built-in sRGB, 1 layer) 1920x1080 – GIMP".into(),
            class: "Gimp".into(),
            instance: "gimp".into(),
            type_: "normal".into(),
            width: 1920,
            height: 1053,
            ..Default::default()
        };
        assert!(
            r.window_names_program(&gw, "app.gimp"),
            "a GIMP window must still name GIMP"
        );
    }
}
