//! A terminal whose child failed (a dead terminal) (port of `terminalrecover.go`).
//!
//! A terminal started with a program that is not on the computer
//! ("xfce4-terminal -e \"www-browser …\"") shows an error dialog of its own —
//! "Failed to execute child / Failed to execute child process \"www-browser\":
//! Failed to execve: No such file or directory [Close]" — and has no shell
//! behind it: dismissing the dialog leaves an empty black window that takes
//! no typing. A terminal with no working shell is cleared away the way a
//! person clears it: the dialog is dismissed (its Close button when its
//! caption reads, Escape otherwise), and a terminal that is still empty is
//! closed through the window manager and a fresh terminal is opened in its
//! place.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::*;

/// Reports whether two window manager windows are windows of the same
/// program: the same WM_CLASS or instance (a terminal and its error dialog
/// share both).
pub fn same_program_class(a: &X11Window, b: &X11Window) -> bool {
    if !a.class.is_empty() && a.class.eq_ignore_ascii_case(&b.class) {
        return true;
    }
    if !a.instance.is_empty() && a.instance.eq_ignore_ascii_case(&b.instance) {
        return true;
    }
    false
}

/// Lists the dialog windows that belong to a terminal window: the window
/// manager lists a dialog as a window of its own, either the terminal's
/// transient or a dialog of the terminal's program. A terminal has no working
/// prompt while one of these sits on it.
pub fn terminal_dialog_windows(obs: &Observation, term: &X11Window) -> Vec<X11Window> {
    if term.id == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for w in x11_windows_of(obs) {
        if w.id == term.id || w.minimized || !w.app() {
            continue;
        }
        if w.transient_for == term.id || (is_dialog_window(&w) && same_program_class(&w, term)) {
            out.push(w);
        }
    }
    out
}

/// Reports whether another application window covers the terminal — the
/// terminal's own dialogs are not "another window": they sit on the terminal
/// and are what the recovery dismisses.
pub fn terminal_covered_by_others(obs: &Observation, w: &X11Window, dialogs: &[X11Window]) -> bool {
    let own: Vec<u32> = dialogs.iter().map(|d| d.id).collect();
    let mut others: Vec<X11Window> = Vec::new();
    for o in x11_windows_of(obs) {
        if own.contains(&o.id) {
            continue;
        }
        others.push(o);
    }
    terminal_covered(w, &others)
}

/// Reports whether the words read off a terminal's dialog say the program the
/// terminal started could not be executed.
pub fn terminal_child_failure_text(text: &str) -> bool {
    let low = text.to_lowercase();
    for s in [
        "failed to execute child",
        "failed to execve",
        "failed to execute",
        "no such file or directory",
        "www-browser",
        "sensible-browser",
    ] {
        if low.contains(s) {
            return true;
        }
    }
    false
}

/// Reports whether the words drawn in the terminal's own area are a
/// failed-child error box ("Failed to execute child process www-browser: ...
/// No such file or directory"): the dialog window may be drawn inside the
/// terminal and not even listed as a window of its own, and either way there
/// is no shell behind it.
pub fn terminal_shows_child_failure(obs: &Arc<Observation>, term: &X11Window) -> bool {
    if term.width <= 0 || term.height <= 0 {
        return false;
    }
    if terminal_covered(term, &x11_windows_of(obs)) {
        return false;
    }
    terminal_child_failure_text(&terminal_last_lines(obs, term, 6).join(" "))
}

/// Reports whether the terminal's content area holds no text at all: no shell
/// prompt, no output — its shell never started, or exited (a terminal whose
/// child program failed to execute is left like this once its dialog is
/// dismissed). A terminal that is covered by another window cannot be read
/// and is not judged.
pub fn terminal_empty_in(obs: &Arc<Observation>, term: &X11Window) -> bool {
    if term.width <= 0 || term.height <= 0 {
        return false;
    }
    if terminal_covered(term, &x11_windows_of(obs)) {
        return false;
    }
    terminal_readable_lines(obs, term, 3).is_empty()
}

/// Reports whether a terminal window cannot take a command: a dialog of the
/// terminal sits on it (the failed-child error, a confirmation), or its
/// screen holds no text at all (no shell behind it).
pub fn terminal_dead(obs: &Arc<Observation>, term: &X11Window) -> bool {
    if !terminal_dialog_windows(obs, term).is_empty() {
        return true;
    }
    terminal_empty_in(obs, term)
}

/// Polls the light frame until the window manager no longer lists the window
/// (up to ~2.5 s, or until the context is done).
pub fn wait_window_gone(ctx: &Ctx, r: &mut Runner, id: u32) -> bool {
    let deadline = scaled_deadline(Duration::from_millis(2500));
    while Instant::now() < deadline {
        if ctx.is_done() {
            return false;
        }
        sleep_ctx(ctx, Duration::from_millis(120));
        if let Some(cur) = r.observe(ctx, false) {
            if x11_window_in_obs(&cur, id).is_none() {
                return true;
            }
        }
    }
    false
}

impl Runner {
    /// Reads the words of a dialog window off its pixels (the labels the
    /// letter reader finds inside its rect).
    pub(crate) fn terminal_dialog_words(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        w: &X11Window,
    ) -> String {
        if w.width < 60 || w.height < 30 {
            return String::new();
        }
        let dr = w.rect();
        let _ = self.s.ensure_evidence(ctx, obs, "desktop.label", 0);
        let px = Pixels::new(Arc::clone(obs), "pixel.letters");
        let vocab = self.s.words();
        let mut words: Vec<String> = Vec::new();
        for l in obs.evidence("desktop.label") {
            if l.rect.is_empty()
                || (!dr.contains_rect(&l.rect) && dr.containment_of(&l.rect) < 0.75)
            {
                continue;
            }
            let t = read_line(&px, l.rect, Some(&vocab)).text.trim().to_string();
            if !t.is_empty() {
                words.push(t);
            }
        }
        words.join(" ")
    }

    /// Ends a dialog sitting on a terminal the way a person does: its own
    /// Close button when the caption reads off its pixels, Escape otherwise
    /// (a GtkDialog takes the keyboard focus — and if it does not have it, it
    /// is raised and Escape pressed again). It reports whether the dialog
    /// went away.
    pub(crate) fn dismiss_terminal_dialog(&mut self, ctx: &Ctx, d: &X11Window) -> bool {
        if self.deps.actuator.is_none() || ctx.is_done() {
            return false;
        }
        let Some(obs) = self.observe(ctx, false) else {
            return false;
        };
        if x11_window_in_obs(&obs, d.id).is_none() {
            return true;
        }
        // 1. Its own Close button: the caption read off the dialog's pixels.
        if let Some(cd) = self.close_dialog_text(ctx, &obs, d) {
            if cd.has_btn && !cd.button.is_empty() {
                let (cx, cy) = cd.button.center();
                self.event(
                    "act",
                    C_WINDOW,
                    "pixel.letters",
                    &format!(
                        "dismiss the terminal dialog ({:?}): click {:?} at ({cx},{cy})",
                        clip_text(&cd.text, 120),
                        clip_text(&cd.caption, 30)
                    ),
                );
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.click(ctx, cx, cy);
                }
                if wait_window_gone(ctx, self, d.id) {
                    return true;
                }
            }
        }
        // 2. Escape: the dialog has the keyboard focus when it is put up.
        self.event(
            "act",
            C_WINDOW,
            "x11.windows",
            &format!("dismiss the terminal dialog {:?} with Escape", clip_text(&d.title, 40)),
        );
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "esc", None);
        }
        if wait_window_gone(ctx, self, d.id) {
            return true;
        }
        // 3. The dialog may not have the focus: raise it, then Escape again.
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.run(
                ctx,
                &format!(
                    "wmctrl -i -a 0x{:x} 2>/dev/null || xdotool windowactivate {}",
                    d.id, d.id
                ),
            );
        }
        sleep_ctx(ctx, Duration::from_millis(180));
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "esc", None);
        }
        wait_window_gone(ctx, self, d.id)
    }

    /// Clears away terminals that cannot take a command: the dialog on a
    /// terminal is dismissed, and a terminal left without a shell (its child
    /// program failed to start) is closed through the window manager so a
    /// fresh terminal can be opened in its place. A terminal that turns out to
    /// have its shell behind the dialog is left as it is. It reports how many
    /// dead terminals were cleared.
    pub fn recover_dead_terminals(&mut self, ctx: &Ctx) -> i32 {
        if self.deps.windows.is_none() || self.deps.actuator.is_none() || ctx.is_done() {
            return 0;
        }
        let Some(obs) = self.observe(ctx, false) else {
            return 0;
        };
        let mut cleared = 0;
        for w in self.terminal_windows_in(&obs) {
            let dialogs = terminal_dialog_windows(&obs, &w);
            if terminal_covered_by_others(&obs, &w, &dialogs) {
                continue; // its pixels are another program's window
            }
            let empty = terminal_empty_in(&obs, &w);
            if dialogs.is_empty() && !empty {
                continue;
            }
            let mut note = String::new();
            for d in &dialogs {
                let words = self.terminal_dialog_words(ctx, &obs, d);
                if terminal_child_failure_text(&words) {
                    note = clip_text(&words, 140);
                }
            }
            if !dialogs.is_empty() {
                if !note.is_empty() {
                    self.event(
                        "recover",
                        "desktop.terminal",
                        "pixel.letters",
                        &format!(
                            "a terminal shows a failed child (\"{note}\"): dismissing the dialog"
                        ),
                    );
                } else {
                    self.event(
                        "recover",
                        "desktop.terminal",
                        "x11.windows",
                        &format!(
                            "the terminal {:?} has a dialog on it: dismissing it",
                            clip_text(&w.title, 40)
                        ),
                    );
                }
                for d in &dialogs {
                    self.dismiss_terminal_dialog(ctx, d);
                }
                sleep_ctx(ctx, Duration::from_millis(200));
            }
            let Some(cur) = self.observe(ctx, false) else {
                return cleared;
            };
            if ctx.is_done() {
                return cleared;
            }
            let Some(t) = x11_window_in_obs(&cur, w.id) else {
                cleared += 1;
                continue;
            };
            let (at_prompt, _) = terminal_at_shell_prompt(&cur, &t);
            if at_prompt || terminal_shows_program_prompt(&cur, &t) {
                continue; // the shell (or a program) was there all along: the dialog only covered it
            }
            // The terminal still shows no shell: its child did not start (or
            // exited). Close it through the window manager so the fresh
            // terminal is the only one on the desktop.
            self.event(
                "recover",
                "desktop.terminal",
                "x11.windows",
                &format!(
                    "the terminal {:?} has no working shell (its child did not start): closing it for a fresh terminal",
                    clip_text(&t.title, 60)
                ),
            );
            if self.close_window_by_id(ctx, w.id) {
                self.event(
                    "recover",
                    "desktop.terminal",
                    "",
                    &format!(
                        "the dead terminal (id {}) is closed; a fresh terminal is opened in its place",
                        w.id
                    ),
                );
            }
            cleared += 1;
        }
        cleared
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(id: u32, class: &str, instance: &str) -> X11Window {
        X11Window {
            id,
            class: class.to_string(),
            instance: instance.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn same_program_class_matches_class_or_instance_case_insensitively() {
        let a = win(1, "Xfce4-terminal", "xfce4-terminal");
        let b = win(2, "xfce4-TERMINAL", "other");
        assert!(same_program_class(&a, &b));
        let c = win(3, "thunar", "Xfce4-terminal");
        assert!(same_program_class(&a, &c));
        let d = win(4, "thunar", "thunar");
        assert!(!same_program_class(&a, &d));
        // Empty class/instance never match.
        let e = win(5, "", "");
        let f = win(6, "", "");
        assert!(!same_program_class(&e, &f));
    }

    #[test]
    fn child_failure_text_matches_the_error_dialog_words() {
        assert!(terminal_child_failure_text("Failed to execute child process \"www-browser\": No such file or directory"));
        assert!(terminal_child_failure_text("FAILED TO EXECVE"));
        assert!(!terminal_child_failure_text("user@host:~$ ls"));
        assert!(terminal_child_failure_text("sensible-browser"));
    }
}
