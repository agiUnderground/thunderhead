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
    for k in ["debug-tool", "crashreporter", "crash-reporter", "bug report", "bug-report"] {
        if t.contains(k) {
            return true;
        }
    }
    if t.contains("crash") {
        for k in ["debug", "report", "reporter", "dialog", "handler", "recovery", "recovered", "crashed", "fatal"] {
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
    ["tab crash", "tab crashed", "tab just crashed", "aw, snap", "aw snap"]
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
    for w in ["restart", "report", "send", "copy", "bug", "tracker", "debug", "relaunch", "reopen", "recover"] {
        if n.contains(w) {
            return false;
        }
    }
    matches!(n.as_str(), "close" | "close window" | "close it" | "dismiss" | "ok" | "quit" | "cancel") || n.starts_with("close")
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
    pub fn dialog_labels(&mut self, ctx: &Ctx, obs: &Arc<Observation>, dr: Rect) -> Vec<DialogLabel> {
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
                out.push(DialogLabel { rect: l.rect, text: t });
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
            let text = labels.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ");
            if !named && !crash_reporter_words(&text) {
                continue;
            }
            let mut cd = CrashReporter { win: w, text, close_btn: Rect::default(), has_btn: false };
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
            r.observe(ctx, false).is_some_and(|obs| x11_window_in_obs(&obs, cd.win.id).is_none())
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
                &format!("click Close at ({cx},{cy}) on the crash dialog {:?}", cd.win.title),
            );
            let _ = act.click(ctx, cx, cy);
            if wait_gone(self, Duration::from_millis(3000)) {
                self.event("recover", "crash-dialog", "", "the crash dialog is gone");
                self.s.memory().record_event("recover", "crash-dialog", "crash dialog", "the crash dialog is gone (Close clicked)", 0);
                return true;
            }
        }
        // No caption read as Close (or the click did not take): Escape, then
        // the window manager's own close.
        let _ = act.tap_key(ctx, "esc", None);
        if wait_gone(self, Duration::from_millis(1500)) {
            self.event("recover", "crash-dialog", "", "the crash dialog is gone (Escape)");
            self.s.memory().record_event("recover", "crash-dialog", "crash dialog", "the crash dialog is gone (Escape)", 0);
            return true;
        }
        self.event(
            "act",
            "crash-dialog",
            "x11.windows",
            &format!("close the crash dialog {:?} through the window manager", cd.win.title),
        );
        let _ = close_window_through_wm(ctx, cd.win.id);
        if wait_gone(self, Duration::from_millis(2500)) {
            self.event("recover", "crash-dialog", "", "the crash dialog is gone (closed through the window manager)");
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
        if l.rect.y0 > b.rect.y0 + 2 || ((l.rect.y0 - b.rect.y0).abs() <= 2 && l.rect.x0 > b.rect.x0) {
            best = Some(l);
        }
    }
    let best = best?;
    let mut rect = best.rect;
    for cid in ["desktop.press-button", "desktop.button"] {
        for b in obs.evidence(cid) {
            if b.rect.contains_rect(&best.rect) || b.rect.iou(&best.rect) >= 0.25 {
                if b.rect.w() >= best.rect.w() && b.rect.h() >= best.rect.h() && b.rect.h() <= best.rect.h() * 4 + 8 {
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
