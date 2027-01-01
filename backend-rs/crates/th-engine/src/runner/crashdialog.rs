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
