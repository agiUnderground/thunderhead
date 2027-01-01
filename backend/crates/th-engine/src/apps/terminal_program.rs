//! Programs that run inside a terminal (a TUI: vim, neovim, nano, htop)
//! (port of `terminal_program.go`).
//!
//! A terminal-hosted program is not a window of its own: "open neovim" opens
//! a terminal (or reuses an idle one) and runs `nvim` inside it — the window
//! the window manager lists stays the terminal's ("Terminal - host: /dir",
//! class Xfce4-terminal). What confirms such a program is its own screen, read
//! off the terminal: vim's "VIM - Vi IMproved" and its `~` frame, neovim's
//! "NVIM v0.11.6" / "Nvim is open source", nano's "GNU nano", htop's header
//! and function-key bar — or the terminal's title when the program set it
//! (e.g. "~ - NVIM").

use std::process::Command;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use crate::*;

/// Reports whether a concept is a program that runs inside a terminal window
/// rather than opening a window of its own. The concept space marks it (the
/// seed sets the "terminal" attribute).
pub fn terminal_hosted_program(g: &Graph, id: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    let mut ids = vec![id.to_string()];
    ids.extend(g.lineage(id));
    for cid in ids {
        if let Some(c) = g.get(&cid) {
            if c.attr_bool("terminal") {
                return true;
            }
        }
    }
    false
}

/// The binary's process is running (`pgrep -x`; a process name is one word).
/// Tests replace this through [`set_terminal_program_process_running_fn`].
pub fn terminal_program_process_running(bin: &str) -> bool {
    let f = PROCESS_RUNNING_OVERRIDE.lock().ok().and_then(|g| *g);
    if let Some(f) = f {
        return f(bin);
    }
    if bin.is_empty() {
        return false;
    }
    Command::new("pgrep")
        // Go: `strings.TrimPrefix(bin, "/")` — one leading slash.
        .args(["-x", bin.strip_prefix('/').unwrap_or(bin)])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

type ProcessRunningFn = fn(&str) -> bool;

static PROCESS_RUNNING_OVERRIDE: Mutex<Option<ProcessRunningFn>> = Mutex::new(None);

/// Replace the process check (`terminal_program_process_running`) for tests;
/// `None` restores the real `pgrep -x` lookup.
pub fn set_terminal_program_process_running_fn(f: Option<ProcessRunningFn>) {
    let mut guard = PROCESS_RUNNING_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner());
    *guard = f;
}

impl Runner {
    /// Handles opening and quitting a terminal-hosted program: the command is
    /// typed in a terminal window (an idle one reused) and the program is
    /// confirmed by its screen inside that terminal.
    pub fn terminal_program_step(
        &mut self,
        ctx: &Ctx,
        res: Option<&Resolution>,
    ) -> (bool, anyhow::Result<()>) {
        let Some(res) = res else {
            return (false, Ok(()));
        };
        if self.deps.actuator.is_none() {
            return (false, Ok(()));
        }
        let mut prog = res.act_on.clone();
        if prog.is_empty() {
            prog = res.concept_id.clone();
        }
        if !terminal_hosted_program(self.s.graph(), &prog) {
            return (false, Ok(()));
        }
        match res.action_id.as_str() {
            "act.open" => self.open_terminal_program(ctx, res, &prog),
            "act.close" => self.quit_terminal_program(ctx, res, &prog),
            _ => (false, Ok(())),
        }
    }

    /// Opens a terminal-hosted program: an already-running one is reported
    /// (with its screen as the evidence), a program that is not installed is
    /// left to the usual path (it installs first, then this runs again), and
    /// otherwise its command is typed at an idle terminal's prompt and the
    /// program's screen is awaited.
    pub(crate) fn open_terminal_program(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        prog: &str,
    ) -> (bool, anyhow::Result<()>) {
        // Already running: the terminal's screen (or its title) shows the
        // program.
        if let Some(obs) = self.observe(ctx, false) {
            if let Some((term, ev)) = self.terminal_program_on_screen(&obs, prog) {
                if !self.terminal_at_prompt(&obs, &term) {
                    self.event(
                        "judge",
                        prog,
                        "desktop.output",
                        &format!("{} is open in the terminal already: {ev}", res.concept_name),
                    );
                    {
                        self.s.memory().set_fact(
                            "last.opened",
                            prog,
                            serde_json::json!(res.concept_name),
                            0.95,
                            "action",
                            Duration::ZERO,
                        );
                    }
                    return (
                        true,
                        self.finish(
                            STATUS_COMPLETED,
                            &format!(
                                "{}: the {} editor is open in the terminal already — {ev}",
                                self.deps.request, res.concept_name
                            ),
                        ),
                    );
                }
            }
        }
        // Not installed: the engine's own path installs it first (and runs
        // this step again with the binary now on the computer).
        if !self.any_command_installed(prog) {
            return (false, Ok(()));
        }
        let mut cmd = String::new();
        let tmp_res = Resolution {
            concept_id: prog.to_string(),
            act_on: prog.to_string(),
            action_id: "act.open".to_string(),
            concept_name: res.concept_name.clone(),
            ..Default::default()
        };
        let mut plan = Plan::default();
        plan.command = true;
        for c in self.commands_for(&tmp_res, &plan) {
            if c.is_empty() || c.contains('{') {
                continue;
            }
            let bin = command_binary(&c);
            if !bin.is_empty() && command_works_cached(&bin) {
                cmd = c;
                break;
            }
            if cmd.is_empty() {
                cmd = c;
            }
        }
        if cmd.is_empty() {
            return (false, Ok(()));
        }
        if let Some(p) = res.params.get("path").and_then(|v| v.as_str()) {
            if !p.is_empty() {
                cmd = format!("{} {}", cmd.trim(), shell_quote(&expand_path(p)));
            }
        }
        // An idle terminal is reused (the one a person already has open); a
        // terminal running a program is not a shell, so a fresh one is opened.
        let mut term = self.shell_terminal(ctx);
        if term.is_none() {
            for w in self.terminal_windows(ctx) {
                self.raise_terminal(ctx, &w);
                if let Some(t) = self.shell_terminal(ctx) {
                    term = Some(t);
                    break;
                }
            }
        }
        let mut term = match term {
            Some(t) => t,
            None => {
                if !self.open_terminal(ctx) {
                    return (
                        true,
                        Err(self.fail(
                            ctx,
                            &format!("no terminal window could be opened to run {cmd}"),
                        )),
                    );
                }
                let t = self.shell_terminal(ctx).or_else(|| self.visible_terminal(ctx));
                match t {
                    Some(t) => t,
                    None => {
                        return (
                            true,
                            Err(self.fail(
                                ctx,
                                &format!("the terminal window did not appear to run {cmd}"),
                            )),
                        );
                    }
                }
            }
        };
        if let Some(cur) = self.raise_terminal(ctx, &term) {
            term = cur;
        }
        if let Some(wide) = self.widen_terminal(ctx) {
            if wide.id == term.id {
                term = wide;
            }
        }
        let tr = term.rect();
        let tx = tr.x0 + tr.w() / 2;
        let ty = tr.y1 - 24.max(tr.h() / 10);
        self.event(
            "act",
            "desktop.terminal",
            "desktop.terminal",
            &format!("start {} in the terminal: {cmd}", res.concept_name),
        );
        self.subtask(
            3,
            &format!("type {cmd} in the terminal to open {}", res.concept_name),
            true,
            None,
        );
        self.last_action_at = chrono::Utc::now();
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.click(ctx, tx, ty);
        }
        sleep_ctx(ctx, Duration::from_millis(200));
        if !self.terminal_focused(ctx, tr) {
            if let Some(pt) = self.safe_focus_point(tr) {
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.click(ctx, pt.x, pt.y);
                }
                sleep_ctx(ctx, Duration::from_millis(200));
            }
        }
        if !self.terminal_focused(ctx, tr) {
            return (
                true,
                Err(self.fail(
                    ctx,
                    &format!("the terminal did not take the keyboard focus: {cmd} was not typed"),
                )),
            );
        }
        if let Some(act) = self.deps.actuator.clone() {
            if let Err(e) = act.type_text(ctx, &cmd) {
                return (
                    true,
                    Err(self.fail(ctx, &format!("could not type {cmd} into the terminal: {e}"))),
                );
            }
            if let Err(e) = act.tap_key(ctx, "enter", None) {
                return (
                    true,
                    Err(self.fail(ctx, &format!("could not start {cmd} in the terminal: {e}"))),
                );
            }
        }
        // The program's own screen is the proof: read it from the terminal.
        let deadline = scaled_deadline(Duration::from_secs(15));
        while chrono::Utc::now() < deadline && ctx.is_live() {
            sleep_ctx(ctx, Duration::from_millis(400));
            let Some(obs) = self.observe(ctx, false) else {
                continue;
            };
            let cur = self.terminal_by_id_in(&obs, term.id).unwrap_or_else(|| term.clone());
            if let Some(ev) = self.terminal_program_evidence(&obs, &cur, prog) {
                {
                    self.s.memory().set_fact(
                        "last.opened",
                        prog,
                        serde_json::json!(res.concept_name),
                        0.95,
                        "action",
                        Duration::ZERO,
                    );
                }
                self.subtask(
                    3,
                    &format!("{} is on screen in the terminal", res.concept_name),
                    false,
                    None,
                );
                return (
                    true,
                    self.finish(
                        STATUS_COMPLETED,
                        &format!(
                            "{}: the {} editor is running in the terminal — {ev}",
                            self.deps.request, res.concept_name
                        ),
                    ),
                );
            }
            let lines = terminal_last_lines(&obs, &cur, 3);
            if !lines.is_empty() {
                let last = lines.join(" ").to_lowercase();
                if last.contains("command not found")
                    || last.contains("no such file or directory")
                    || last.contains("cannot execute")
                {
                    return (
                        true,
                        Err(self.fail(
                            ctx,
                            &format!(
                                "{cmd} could not be started: the terminal shows {:?}",
                                lines.join(" ").trim()
                            ),
                        )),
                    );
                }
            }
        }
        let (said, _, _) = self.terminal_tail(ctx, 3);
        (
            true,
            Err(self.fail(
                ctx,
                &format!(
                    "the {} editor did not appear in the terminal within 15s — the terminal shows {:?}",
                    res.concept_name,
                    said.trim()
                ),
            )),
        )
    }

    /// Quits a terminal-hosted program in its terminal ("quit neovim" /
    /// "close vim"): the editor's own quit (`:q`, nano's Ctrl+X, htop's q) is
    /// typed where the program runs and the shell prompt coming back is the
    /// proof it ended. The terminal window is left open.
    pub(crate) fn quit_terminal_program(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        prog: &str,
    ) -> (bool, anyhow::Result<()>) {
        let Some(obs) = self.observe(ctx, false) else {
            return (false, Ok(()));
        };
        let Some((term, _ev)) = self.terminal_program_on_screen(&obs, prog) else {
            self.event(
                "judge",
                prog,
                "",
                &format!("nothing to quit — no {} is running in a terminal", res.concept_name),
            );
            return (
                true,
                self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "{}: nothing to quit — no {} is running in a terminal",
                        self.deps.request, res.concept_name
                    ),
                ),
            );
        };
        if self.terminal_at_prompt(&obs, &term) {
            self.event(
                "judge",
                prog,
                "",
                &format!("nothing to quit — no {} is running in a terminal", res.concept_name),
            );
            return (
                true,
                self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "{}: nothing to quit — no {} is running in a terminal",
                        self.deps.request, res.concept_name
                    ),
                ),
            );
        }
        let mut term = term;
        if let Some(cur) = self.raise_terminal(ctx, &term) {
            term = cur;
        }
        let tr = term.rect();
        let tx = tr.x0 + tr.w() / 2;
        let ty = tr.y1 - 24.max(tr.h() / 10);
        self.last_action_at = chrono::Utc::now();
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.click(ctx, tx, ty);
        }
        sleep_ctx(ctx, Duration::from_millis(200));
        if !self.terminal_focused(ctx, tr) {
            if let Some(pt) = self.safe_focus_point(tr) {
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.click(ctx, pt.x, pt.y);
                }
                sleep_ctx(ctx, Duration::from_millis(200));
            }
        }
        if !self.terminal_focused(ctx, tr) {
            return (
                true,
                Err(self.fail(
                    ctx,
                    &format!(
                        "the terminal did not take the keyboard focus: {} was not quit",
                        res.concept_name
                    ),
                )),
            );
        }
        let (quit_key, quit_mod): (&str, &str) = match prog {
            "app.nano" => ("x", "ctrl"), // nano: Ctrl+X exits
            "app.htop" | "app.btop" => ("q", ""),
            _ => (":q", ""),
        };
        let shown = if quit_mod.is_empty() {
            quit_key.to_string()
        } else {
            format!("ctrl+{quit_key}")
        };
        self.event(
            "act",
            "desktop.terminal",
            "desktop.terminal",
            &format!("quit {} in the terminal: {shown}", res.concept_name),
        );
        if !quit_mod.is_empty() {
            if let Some(act) = self.deps.actuator.clone() {
                if let Err(e) = act.tap_key(ctx, quit_key, Some(&[quit_mod.to_string()])) {
                    return (
                        true,
                        Err(self.fail(
                            ctx,
                            &format!(
                                "could not send {quit_mod}+{quit_key} to quit {}: {e}",
                                res.concept_name
                            ),
                        )),
                    );
                }
            }
        } else {
            if let Some(act) = self.deps.actuator.clone() {
                if let Err(e) = act.type_text(ctx, quit_key) {
                    return (
                        true,
                        Err(self.fail(
                            ctx,
                            &format!("could not type {quit_key} to quit {}: {e}", res.concept_name),
                        )),
                    );
                }
                if let Err(e) = act.tap_key(ctx, "enter", None) {
                    return (
                        true,
                        Err(self.fail(
                            ctx,
                            &format!("could not press Enter to quit {}: {e}", res.concept_name),
                        )),
                    );
                }
            }
        }
        let deadline = scaled_deadline(Duration::from_secs(6));
        while chrono::Utc::now() < deadline && ctx.is_live() {
            sleep_ctx(ctx, Duration::from_millis(300));
            let Some(cur) = self.observe(ctx, false) else {
                continue;
            };
            let Some(w) = self.terminal_by_id_in(&cur, term.id) else {
                return (
                    true,
                    self.finish(
                        STATUS_COMPLETED,
                        &format!(
                            "{}: quit {} — the terminal is back at its shell prompt",
                            self.deps.request, res.concept_name
                        ),
                    ),
                );
            };
            if !terminal_tilde_frame(&cur, &w) {
                let (at, _) = terminal_at_shell_prompt(&cur, &w);
                if at {
                    return (
                        true,
                        self.finish(
                            STATUS_COMPLETED,
                            &format!(
                                "{}: quit {} — the terminal is back at its shell prompt",
                                self.deps.request, res.concept_name
                            ),
                        ),
                    );
                }
            }
        }
        let (said, _, _) = self.terminal_tail(ctx, 2);
        (
            true,
            Err(self.fail(
                ctx,
                &format!(
                    "the {} editor did not quit: the terminal still shows {:?}",
                    res.concept_name,
                    said.trim()
                ),
            )),
        )
    }

    /// Lists the visible terminal windows of an observation.
    pub fn terminal_windows_in(&self, obs: &Observation) -> Vec<X11Window> {
        let (cur_desktop, _) = x11_desktops(obs);
        let mut out = Vec::new();
        for w in self.x11_program_windows(obs, "desktop.terminal") {
            if w.minimized || w.width <= 80 || w.height <= 60 || is_dialog_window(&w) {
                continue; // a dialog of the terminal is not a terminal window
            }
            if cur_desktop >= 0 && w.desktop >= 0 && w.desktop != cur_desktop {
                continue;
            }
            out.push(w);
        }
        out
    }

    /// Finds the terminal window with an id on an observation.
    pub fn terminal_by_id_in(&self, obs: &Observation, id: u32) -> Option<X11Window> {
        if id == 0 {
            return None;
        }
        for w in self.x11_program_windows(obs, "desktop.terminal") {
            if w.id == id && !w.minimized {
                return Some(w);
            }
        }
        None
    }

    /// Finds a terminal window whose own screen (or title) shows the
    /// program's UI, with a description of the evidence.
    pub fn terminal_program_on_screen(
        &mut self,
        obs: &Arc<Observation>,
        prog: &str,
    ) -> Option<(X11Window, String)> {
        for w in self.terminal_windows_in(obs) {
            if let Some(ev) = self.terminal_program_evidence(obs, &w, prog) {
                return Some((w, ev));
            }
        }
        None
    }

    /// Reports whether a terminal window is sitting at a shell prompt (so
    /// nothing is running in it).
    pub fn terminal_at_prompt(&self, obs: &Arc<Observation>, term: &X11Window) -> bool {
        let (at, ok) = terminal_at_shell_prompt(obs, term);
        ok && at
    }

    /// Reports what on a terminal window proves the terminal-hosted program
    /// is running there: the window title it set, its screen text (the
    /// intro/status line), or the editor's `~` frame on screen together with
    /// its process running. A shell prompt at the bottom, an echoed command
    /// line or a "command not found" is never evidence.
    pub fn terminal_program_evidence(
        &self,
        obs: &Arc<Observation>,
        term: &X11Window,
        prog: &str,
    ) -> Option<String> {
        // The program's own screen text: vim's "VIM - Vi IMproved", neovim's
        // "NVIM v0.11.6"/"Nvim is open source", nano's "GNU nano". A shell
        // prompt echoing the typed command ("user@host:/tmp$ nvim") or
        // "command not found" is skipped: it is the shell, not the program's UI.
        for rd in terminal_screen_reads(obs, term, 8) {
            if terminal_line_is_shell_noise(&rd) {
                continue;
            }
            if tui_program_matches(prog, &rd) {
                return Some(format!("the terminal shows {:?}", rd.trim()));
            }
        }
        // An editor opened on a file shows no intro: its screen is the `~`
        // frame down the left edge. With a title naming the program ("~ -
        // NVIM") or the program's process running (pgrep -x), that is the
        // editor on screen. A title alone is not proof (an idle terminal may
        // carry any word).
        if terminal_tilde_frame(obs, term) {
            if tui_program_matches(prog, &term.title) {
                return Some(format!(
                    "the terminal shows the editor's ~ frame and its title says {:?}",
                    term.title
                ));
            }
            if self.terminal_program_process_running_for(prog) {
                return Some(
                    "the terminal shows the editor's ~ frame and its process is running".to_string(),
                );
            }
        }
        None
    }

    /// Reports whether the program's binary is running on this computer.
    pub fn terminal_program_process_running_for(&self, prog: &str) -> bool {
        let g = self.s.graph();
        let mut cids = vec![prog.to_string()];
        cids.extend(g.lineage(prog));
        for cid in cids {
            for e in g.out(&cid, REL_DONE_BY) {
                let cmd = e.meta_string("cmd");
                if cmd.is_empty() || cmd.contains(['{', '}']) || !e.meta_string("action").is_empty() {
                    continue;
                }
                let bin = command_binary(&cmd).to_lowercase();
                if bin.is_empty() || bin.contains(['{', '}', ' ']) {
                    continue;
                }
                if terminal_program_process_running(&bin) {
                    return true;
                }
            }
        }
        false
    }
}

/// Reports whether text read off a terminal's screen (or its title) is the
/// TUI program's own screen text: vim's "VIM - Vi IMproved", neovim's
/// "NVIM v0.11.6" / "Nvim is open source", nano's "GNU nano", htop's header.
/// "vim" is matched as a word only: "nvim" is Neovim, never Vim.
pub fn tui_program_matches(prog: &str, text: &str) -> bool {
    let l = text.trim().to_lowercase();
    if l.is_empty() {
        return false;
    }
    match prog {
        "app.neovim" => l.contains("nvim") || l.contains("neovim"),
        "app.vim" => word_in_text(&l, "vim") || l.contains("vi improved"),
        "app.nano" => l.contains("gnu nano") || word_in_text(&l, "nano"),
        "app.htop" => {
            word_in_text(&l, "htop") || l.contains("f10quit") || l.contains("cpu[")
        }
        "app.btop" => word_in_text(&l, "btop") || l.contains("f10quit"),
        _ => false,
    }
}

/// Reports whether `word` appears in `low` as a whole word (letters on either
/// side make it part of another word: "vim" inside "nvim" is not vim).
pub fn word_in_text(low: &str, word: &str) -> bool {
    if low.is_empty() || word.is_empty() {
        return false;
    }
    let hay = low.as_bytes();
    let w = word.as_bytes();
    if hay.len() < w.len() {
        return false;
    }
    let mut start = 0usize;
    while start <= hay.len() - w.len() {
        let Some(i) = low[start..].find(word) else {
            return false;
        };
        let i = i + start;
        let before_ok = i == 0 || !tui_is_letter(hay[i - 1]);
        let after = i + w.len();
        let after_ok = after >= hay.len() || !tui_is_letter(hay[after]);
        if before_ok && after_ok {
            return true;
        }
        start = i + 1;
    }
    false
}

fn tui_is_letter(c: u8) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_uppercase()
}

/// Reports whether a line read off the terminal is the shell's own doing —
/// its prompt with the command echoed, or a "command not found" — and not the
/// program's screen: the echoed command names the program
/// ("user@host:/tmp$ nvim") and must never be taken for its UI.
pub fn terminal_line_is_shell_noise(line: &str) -> bool {
    let l = line.trim();
    if l.is_empty() {
        return false;
    }
    let low = l.to_lowercase();
    for s in [
        "command not found",
        "no such file or directory",
        "cannot execute",
        "permission denied",
    ] {
        if low.contains(s) {
            return true;
        }
    }
    // A shell prompt followed by the typed command ("user@host:/tmp$ nvim").
    let bytes = l.as_bytes();
    for i in 0..bytes.len().saturating_sub(1) {
        if bytes[i] != b'$' && bytes[i] != b'#' {
            continue;
        }
        let head = l[..i].trim();
        if head.is_empty() {
            continue;
        }
        if head.contains(['@', ':']) || head.contains('[') {
            if bytes[i + 1] == b' ' {
                return true;
            }
        }
    }
    false
}

/// Reads a bounded sample of the text a terminal's screen shows. A TUI's text
/// sits in the middle of the screen (its intro and status lines), not at the
/// left edge where a shell's output starts, so the text bands are taken
/// whole: each band is cut into its runs of ink (words and blocks separated
/// by blank space) and the runs are read with the geometric letter reader.
/// The bands nearest the middle of the screen are read first; at most
/// `max_reads` lines are read, so a poll stays fast.
pub(crate) fn terminal_screen_reads(
    obs: &Arc<Observation>,
    term: &X11Window,
    max_reads: i32,
) -> Vec<String> {
    if max_reads <= 0 {
        return Vec::new();
    }
    let r = term.rect().clamp(obs.w, obs.h);
    if r.w() < 80 || r.h() < 40 {
        return Vec::new();
    }
    let mut px = Pixels::new(Arc::clone(obs), "desktop.output");
    let bg = line_background(&px, r);
    let occ = window_occluders(obs, term);
    if !occ.is_empty() {
        px.hide = occ;
        px.hide_rgb = bg;
    }
    let bands = text_bands(&px, r, bg);
    if bands.is_empty() {
        return Vec::new();
    }
    let mid = (r.y0 + r.y1) / 2;
    let mut order = bands.clone();
    order.sort_by_key(|b| abs_int((b.y0 + b.y1) / 2 - mid));
    let mut out: Vec<String> = Vec::new();
    let mut reads = 0;
    for b in &order {
        if reads >= max_reads {
            break;
        }
        for run in terminal_band_runs(&px, *b, bg) {
            if reads >= max_reads {
                break;
            }
            reads += 1;
            let rd = read_line(&px, run, None);
            if !rd.text.trim().is_empty() {
                out.push(rd.text.trim().to_string());
            }
        }
    }
    out
}

/// The absolute value of `n`.
pub fn abs_int(n: i32) -> i32 {
    if n < 0 { -n } else { n }
}

/// Cuts one text band of a terminal into its runs of ink: a run is a block of
/// glyphs ("NVIM v0.11.6", "Vim is open source and freely distributable")
/// separated from the next by a wide blank gap. A lone `~` at the left edge
/// is a narrow run of its own; the runs are trimmed to the ink so the reader
/// is not handed a full-width sparse band.
pub(crate) fn terminal_band_runs(px: &Pixels, b: Rect, bg: Rgb) -> Vec<Rect> {
    if b.w() < 30 || b.h() < 5 {
        return Vec::new();
    }
    let b = b.clamp(px.obs.w, px.obs.h);
    let cols = b.w();
    if cols <= 0 {
        return Vec::new();
    }
    let mut ink = vec![false; cols as usize];
    for x in 0..cols {
        let mut y = b.y0;
        while y < b.y1 {
            if dist(px.at(b.x0 + x, y), bg) > 48 {
                ink[x as usize] = true;
                break;
            }
            y += 1;
        }
    }
    let max_gap = 10.max(b.h() * 2);
    let mut out: Vec<Rect> = Vec::new();
    let mut start: i32 = -1;
    let mut gap: i32 = 0;
    for x in 0..cols {
        if ink[x as usize] {
            if start < 0 {
                start = x;
            }
            gap = 0;
            continue;
        }
        if start < 0 {
            continue;
        }
        gap += 1;
        if gap > max_gap {
            out.push(terminal_run_rect(b, start, x - gap));
            start = -1;
            gap = 0;
        }
    }
    if start >= 0 {
        out.push(terminal_run_rect(b, start, cols - 1));
    }
    // Text runs only: a single glyph ("~", a cursor) is too narrow to read as
    // a line; a very wide run is read in its left part.
    let mut kept: Vec<Rect> = Vec::new();
    for mut r in out {
        if r.w() < 30 {
            continue;
        }
        if r.w() > 700 {
            r.x1 = r.x0 + 700;
        }
        kept.push(r);
    }
    kept
}

/// The trimmed rect of one run of ink `[a, z]` inside the band `b`.
pub(crate) fn terminal_run_rect(b: Rect, a: i32, z: i32) -> Rect {
    let x0 = b.x0.max(b.x0 + a - 3);
    let x1 = b.x1.min(b.x0 + z + 4);
    Rect { x0, y0: b.y0, x1, y1: b.y1 }
}

/// Reports whether a terminal shows an editor's empty-line frame: a column of
/// short "~" marks down its left edge (vim and neovim draw one per empty
/// line). It is the editor's UI on screen — a shell prompt does not have it —
/// though it does not say which editor; the running process says that.
pub(crate) fn terminal_tilde_frame(obs: &Arc<Observation>, term: &X11Window) -> bool {
    let r = term.rect().clamp(obs.w, obs.h);
    if r.w() < 80 || r.h() < 60 {
        return false;
    }
    let mut px = Pixels::new(Arc::clone(obs), "desktop.output");
    let bg = line_background(&px, r);
    let occ = window_occluders(obs, term);
    if !occ.is_empty() {
        px.hide = occ;
        px.hide_rgb = bg;
    }
    // The content area starts where the window's chrome (title bar, menu bar)
    // ends: the first row mostly in the content background.
    let mut top = r.y0;
    let max_y = r.y0 + (r.h() / 5).min(140);
    let step = 2.max((r.w() - 16) / 40);
    let mut y = r.y0;
    while y < max_y {
        let mut cnt = 0;
        let mut n = 0;
        let mut x = r.x0 + 8;
        while x < r.x1 - 8 {
            n += 1;
            if dist(px.at(x, y), bg) <= 48 {
                cnt += 1;
            }
            x += step;
        }
        if n > 0 && cnt * 100 >= n * 55 {
            top = y;
            break;
        }
        y += 1;
    }
    let scan_x1 = r.x0 + 24.min(8.max(r.w() / 40));
    let mut short = 0;
    let mut run_len = 0;
    let mut in_run = false;
    let mut y = top;
    while y < r.y1 - 2 {
        let mut ink = false;
        let mut x = r.x0 + 1;
        while x < scan_x1 {
            if dist(px.at(x, y), bg) > 48 {
                ink = true;
                break;
            }
            x += 1;
        }
        if ink {
            if !in_run {
                in_run = true;
                run_len = 0;
            }
            run_len += 1;
            y += 1;
            continue;
        }
        if in_run {
            // A "~" is a short mark (a couple of rows); a line of text at the
            // left edge is tall. Only the short marks are counted.
            if (1..=6).contains(&run_len) {
                short += 1;
            }
            in_run = false;
        }
        y += 1;
    }
    short >= 6
}

/// Keeps the `extern` use of `LazyLock`/`Mutex` imports quiet when the
/// process-running override is unused.
const _: Option<LazyLock<()>> = None;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_in_text_matches_whole_words_only() {
        assert!(word_in_text("open vim here", "vim"));
        assert!(!word_in_text("nvim is open", "vim"));
        // Digits are not letters to Go's tuiIsLetter: "vim8" has "vim" as a word.
        assert!(word_in_text("vim8", "vim"));
        assert!(word_in_text("vim", "vim"));
        assert!(word_in_text("use -vim- now", "vim"));
        assert!(!word_in_text("", "vim"));
    }

    #[test]
    fn tui_program_matches_each_editors_intro() {
        assert!(tui_program_matches("app.neovim", "NVIM v0.11.6"));
        assert!(tui_program_matches("app.neovim", "Nvim is open source"));
        assert!(tui_program_matches("app.vim", "VIM - Vi IMproved"));
        assert!(!tui_program_matches("app.vim", "NVIM v0.11.6"));
        assert!(tui_program_matches("app.nano", "GNU nano 8.3"));
        assert!(tui_program_matches("app.htop", "htop 3.3.0"));
        assert!(tui_program_matches("app.htop", "F10Quit  F9Kill"));
        assert!(tui_program_matches("app.btop", "btop++"));
        assert!(!tui_program_matches("app.vim", "user@host:~$ "));
        assert!(!tui_program_matches("app.unknown", "vim"));
    }

    #[test]
    fn terminal_line_is_shell_noise_spots_prompts_and_errors() {
        assert!(terminal_line_is_shell_noise("user@host:/tmp$ nvim"));
        assert!(terminal_line_is_shell_noise("root@box:~# vim"));
        assert!(terminal_line_is_shell_noise("bash: nvim: command not found"));
        assert!(terminal_line_is_shell_noise("bash: ./x: No such file or directory"));
        assert!(!terminal_line_is_shell_noise("NVIM v0.11.6"));
        assert!(!terminal_line_is_shell_noise("Vim is open source and freely distributable"));
        assert!(!terminal_line_is_shell_noise("   "));
        // A dollar sign without a prompt head is not a shell prompt; one
        // after a head with ":" (Go's prompt-head test) is.
        assert!(!terminal_line_is_shell_noise("price $ 5"));
        assert!(terminal_line_is_shell_noise("price: $ 5"));
    }

    #[test]
    fn abs_int_and_run_rect() {
        assert_eq!(abs_int(-7), 7);
        assert_eq!(abs_int(3), 3);
        let b = Rect::new(100, 50, 400, 70);
        let r = terminal_run_rect(b, 10, 60);
        assert_eq!(r, Rect::new(107, 50, 164, 70));
        // Clamped to the band.
        let r = terminal_run_rect(b, 0, 500);
        assert_eq!(r.x0, 100);
        assert_eq!(r.x1, 400);
    }
}

#[cfg(test)]
mod tests_program_knowledge {
    use super::*;

    /// Port of `TestTerminalProgramKnowledge`: Neovim is a program of its own
    /// (its binary is nvim; its package is neovim), Vim is vim, and the two
    /// never resolve to one another. The TUI programs are known to run inside
    /// a terminal (no window of their own).
    #[test]
    fn terminal_program_knowledge() {
        static G: std::sync::OnceLock<Graph> = std::sync::OnceLock::new();
        let g = G.get_or_init(seed_graph);
        for (text, concept, action) in [
            ("open neovim", "app.neovim", "act.open"),
            ("open nvim", "app.neovim", "act.open"),
            ("open vim", "app.vim", "act.open"),
            ("open vi", "app.vim", "act.open"),
            ("open nano", "app.nano", "act.open"),
            ("open htop", "app.htop", "act.open"),
            ("quit neovim", "app.neovim", "act.close"),
            ("close vim", "app.vim", "act.close"),
        ] {
            let res = resolve_local_ctx(g, text, &ResolveContext::default());
            let got = res.as_ref().map(|r| (r.concept_id.as_str(), r.action_id.as_str()));
            assert_eq!(got, Some((concept, action)), "{text:?} resolved to {got:?}");
        }
        // Vim's aliases never name Neovim and the other way round: "open vim"
        // cannot resolve to Neovim (whose screen would then satisfy it), and a
        // browser page titled after one is not the other.
        let vim = g.get("app.vim").expect("app.vim");
        let nvim = g.get("app.neovim").expect("app.neovim");
        for a in std::iter::once(&vim.name).chain(vim.aliases.iter()) {
            let l = a.to_lowercase();
            assert!(
                !l.contains("nvim") && !l.contains("neovim"),
                "app.vim is named {a:?}, which names Neovim"
            );
        }
        for a in std::iter::once(&nvim.name).chain(nvim.aliases.iter()) {
            assert!(a != "vim" && a != "vi", "app.neovim is named {a:?}, which names Vim");
        }
        for id in ["app.vim", "app.neovim", "app.nano", "app.htop"] {
            assert!(terminal_hosted_program(g, id), "{id} is not marked as running inside a terminal");
            for e in g.out(id, REL_EXPECT) {
                assert!(e.to != "desktop.window", "{id} still expects a window of its own");
            }
        }
        for id in ["app.firefox", "app.gedit", "desktop.text-editor"] {
            assert!(!terminal_hosted_program(g, id), "{id} is wrongly marked as a terminal program");
        }
        // Neovim's install names its package (neovim), not its binary (nvim).
        let mut found = false;
        for e in g.out("app.neovim", REL_DONE_BY) {
            if e.meta_string("action") == "act.install" {
                let cmd = e.meta_string("cmd");
                if cmd == "{installer} install -y neovim" {
                    found = true;
                } else if cmd.contains("install") {
                    panic!("neovim install way = {cmd:?}, want the neovim package");
                }
            }
        }
        assert!(found, "no install way naming the neovim package");
    }
}

// ---- End-to-end tests on the fake desktop (port of terminal_program_test.go)

#[cfg(test)]
mod tests_program_runtime {
    use std::sync::Mutex;
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::apps::terminalfs::test_harness::*;

    /// Forces the process check of the evidence to "not running" while alive
    /// (Go's `terminalProgramProcessRunning = func(string) bool { return false }`).
    struct ProcessRunningGuard;

    impl ProcessRunningGuard {
        fn off() -> ProcessRunningGuard {
            set_terminal_program_process_running_fn(Some(|_| false));
            ProcessRunningGuard
        }
    }

    impl Drop for ProcessRunningGuard {
        fn drop(&mut self) {
            set_terminal_program_process_running_fn(None);
        }
    }

    /// Go's `setHostPrograms` pins what the host probes say about a few
    /// editors. The engine has no seam for that yet (`command_works_cached` in
    /// `reason/think.rs` probes the real host), so these tests run only when
    /// the host's own probe agrees with the pinned set and are skipped (with a
    /// note) otherwise.
    fn host_programs_match(binaries: &[(&str, bool)]) -> bool {
        for &(name, want) in binaries {
            if command_works_cached(name) != want {
                return false;
            }
        }
        true
    }

    fn desktop(home: &str) -> Arc<Mutex<FakeFsDesktop>> {
        FakeFsDesktop::new(
            home,
            TextDrawer::new().expect("a monospace test font (DejaVuSansMono or LiberationMono)"),
        )
    }

    fn with_d<T>(d: &Arc<Mutex<FakeFsDesktop>>, f: impl FnOnce(&mut FakeFsDesktop) -> T) -> T {
        let mut g = d.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut g)
    }

    /// The window list of a desktop holding one terminal window (id 2, rect
    /// `r`) (Go's `terminalProgramTestWindows`).
    fn terminal_program_test_windows(r: Rect) -> String {
        json!({
            "windows": [{
                "id": 2,
                "title": "Terminal - user@host: /tmp",
                "class": "Xfce4-terminal",
                "instance": "xfce4-terminal",
                "visible": true,
                "active": true,
                "type": "NORMAL",
                "windowType": "NORMAL",
                "position": {"x": r.x0, "y": r.y0},
                "size": {"width": r.w(), "height": r.h()}
            }]
        })
        .to_string()
    }

    /// Paints a terminal window on a synthetic screen: the editor's `~` column
    /// down the left edge and the program's own text where it draws it (Go's
    /// `drawTerminalUI`).
    fn draw_terminal_ui(d: &TextDrawer, r: Rect, tui: &str) -> Arc<Observation> {
        let mut img = Frame::new(1920, 1080);
        fill_frame(&mut img, Rect::new(0, 0, 1920, 1080), [30, 34, 40, 255]);
        fill_frame(&mut img, r, [24, 24, 24, 255]);
        let white = [232, 232, 232, 255];
        match tui {
            "vim" | "nvim" => {
                for i in 0..9 {
                    d.draw(&mut img, r.x0 + 8, r.y0 + 60 + i * 46, "~", [90, 110, 200, 255]);
                }
                let cx = r.x0 + r.w() / 2;
                if tui == "nvim" {
                    d.draw(&mut img, cx - 60, r.y0 + 240, "NVIM v0.11.6", white);
                    d.draw(
                        &mut img,
                        cx - 230,
                        r.y0 + 280,
                        "Nvim is open source and freely distributable",
                        white,
                    );
                } else {
                    d.draw(&mut img, cx - 70, r.y0 + 240, "VIM - Vi IMproved", white);
                    d.draw(&mut img, cx - 100, r.y0 + 280, "version 9.1.2141", white);
                    d.draw(
                        &mut img,
                        cx - 220,
                        r.y0 + 320,
                        "Vim is open source and freely distributable",
                        white,
                    );
                }
            }
            "shell" => {
                d.draw(&mut img, r.x0 + 16, r.y0 + 40, "user@host:/tmp$ vim", white);
                d.draw(&mut img, r.x0 + 16, r.y0 + 62, "user@host:/tmp$ nvim", white);
                d.draw(&mut img, r.x0 + 16, r.y0 + 84, "bash: nvim: command not found", white);
                d.draw(&mut img, r.x0 + 16, r.y0 + 106, "user@host:/tmp$", white);
            }
            _ => {}
        }
        let obs = Observation::new(1, Some(Arc::new(img)), None);
        obs.set_windows(terminal_program_test_windows(r));
        Arc::new(obs)
    }

    /// Port of `TestTerminalProgramEvidence`.
    #[test]
    fn terminal_program_evidence_distinguishes_editors_from_a_shell() {
        let Some(drawer) = TextDrawer::new() else {
            eprintln!("skipped: no monospace test font");
            return;
        };
        let s = new_test_space();
        let r = Runner::new(RunnerDeps { space: Some(s.clone()), ..Default::default() });
        let rect = Rect::new(40, 200, 1900, 880);
        let term = X11Window {
            id: 2,
            title: "Terminal - user@host: /tmp".to_string(),
            class: "Xfce4-terminal".to_string(),
            instance: "xfce4-terminal".to_string(),
            x: rect.x0,
            y: rect.y0,
            width: rect.w(),
            height: rect.h(),
            ..Default::default()
        };
        // In the unit test the host may not be running the editor: the
        // process step of the evidence is stubbed (the screen text is the
        // proof here).
        let _proc = ProcessRunningGuard::off();

        let vim_obs = draw_terminal_ui(&drawer, rect, "vim");
        assert!(
            r.terminal_program_evidence(&vim_obs, &term, "app.vim").is_some(),
            "vim's own screen (VIM - Vi IMproved) was not recognized as Vim"
        );
        assert!(
            r.terminal_program_evidence(&vim_obs, &term, "app.neovim").is_none(),
            "vim's screen was taken for Neovim"
        );
        let nvim_obs = draw_terminal_ui(&drawer, rect, "nvim");
        assert!(
            r.terminal_program_evidence(&nvim_obs, &term, "app.neovim").is_some(),
            "neovim's own screen (NVIM v0.11.6) was not recognized as Neovim"
        );
        assert!(
            r.terminal_program_evidence(&nvim_obs, &term, "app.vim").is_none(),
            "neovim's screen was taken for Vim (nvim is not vim)"
        );
        let shell_obs = draw_terminal_ui(&drawer, rect, "shell");
        for prog in ["app.vim", "app.neovim"] {
            assert!(
                r.terminal_program_evidence(&shell_obs, &term, prog).is_none(),
                "a shell prompt echoing {prog} was taken for the program running"
            );
        }
        // A window title that names the program ("~ - NVIM") is evidence when
        // the terminal is not at a shell prompt.
        assert!(
            tui_program_matches("app.neovim", "~ - NVIM") && !tui_program_matches("app.vim", "~ - NVIM"),
            "title matching mixes vim and neovim"
        );
        assert!(
            tui_program_matches("app.vim", "VIM - Vi IMproved")
                && tui_program_matches("app.neovim", "NVIM v0.11.6"),
            "intro text matching failed"
        );
        assert!(
            !tui_program_matches("app.vim", "Nvim is open source and freely distributable"),
            "\"nvim\" matched the word \"vim\""
        );
    }

    /// Port of `TestBrowserWindowIsNotEditorAlreadySo`: a browser window — even
    /// one whose title carries "vim" or "neovim" — is not the editor on screen,
    /// and neither is a terminal sitting at a shell prompt.
    #[test]
    fn browser_window_is_not_editor_already_so() {
        let s = new_test_space();
        let img = crate::test_support::new_synth_screen(1920, 1080).img;
        let wj = |title: &str, class: &str| -> String {
            format!(
                r#"{{"windows":[{{"id":7,"title":"{title}","class":"{class}","instance":"{class}","type":"NORMAL","windowType":"NORMAL","visible":true,"active":true,"x":0,"y":0,"width":1200,"height":800}}]}}"#
            )
        };
        let mk = |title: &str, class: &str| -> Runner {
            let img = img.clone();
            let wj = wj(title, class);
            Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: "t-1".to_string(),
                request: "open neovim".to_string(),
                capture: Some(Arc::new(move |_ctx: &Ctx| Ok(Arc::new(img.clone())))),
                windows: Some(Arc::new(move |_ctx: &Ctx| Ok(wj.clone()))),
                no_sentinel: true,
                poll_base: Duration::from_millis(1),
                poll_max: Duration::from_millis(5),
                retry_delay: Duration::from_millis(1),
                ..Default::default()
            })
        };
        for (title, class) in [
            ("neovim - Google Search", "chromium-browser"),
            ("vim - Google Search", "chromium-browser"),
            ("Vim", "Thunar"),
            ("nvim", "Xfce4-terminal"), // a terminal at a shell prompt whose title has the word
        ] {
            let mut r = mk(title, class);
            for prog in ["app.neovim", "app.vim"] {
                let mut res = Resolution {
                    concept_id: prog.to_string(),
                    concept_name: "Neovim".to_string(),
                    action_id: "act.open".to_string(),
                    act_on: prog.to_string(),
                    ..Default::default()
                };
                if prog == "app.vim" {
                    res.concept_name = "Vim".to_string();
                }
                assert!(
                    !r.already_so(&Ctx::background(), &res, prog),
                    "window {title:?} ({class}) counted as {prog} on screen already"
                );
            }
        }
    }

    /// Port of `TestOpenVimInTerminal`: "open vim" on a desktop with a terminal
    /// already open types vim at its prompt and confirms it from the editor's
    /// own screen — not from a window titled after it, and never as "already
    /// so".
    #[test]
    fn open_vim_in_terminal() {
        // Go pins: {"vim": true, "vi": true, "Vim": true, "nvim": false, ...}
        if !host_programs_match(&[("vim", true), ("vi", true), ("nvim", false), ("neovim", false)]) {
            eprintln!("skipped: the host's editors differ from the pinned set (needs Go's setHostPrograms seam in reason/think.rs)");
            return;
        }
        let _proc = ProcessRunningGuard::off();
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let (mut r, rep) = runner(&d, &s, "open vim", false);
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            r.episode().outcome,
            STATUS_COMPLETED,
            "outcome = {:?} ({})",
            r.episode().outcome,
            rep.detail()
        );
        let tui = with_d(&d, |d| d.term.as_ref().map(|t| t.tui.clone()).unwrap_or_default());
        assert_eq!(
            tui,
            "vim",
            "vim is not running in the terminal (typed {:?})",
            with_d(&d, |d| d.typed.clone())
        );
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(typed.contains("vim"), "vim was not typed at the terminal prompt: {typed:?}");
        let detail = rep.detail();
        assert!(
            !detail.to_lowercase().contains("already so"),
            "detail claims already so: {detail:?}"
        );
        let low = detail.to_lowercase();
        assert!(
            low.contains("vim") && !low.contains("neovim"),
            "detail = {detail:?}, want vim (not neovim)"
        );
    }

    /// Port of `TestOpenNeovimReusesTerminalThenQuit`.
    #[test]
    fn open_neovim_reuses_terminal_then_quit() {
        // Go pins: {"nvim": true, "vim": false, "vi": false, ...}
        if !host_programs_match(&[("nvim", true), ("vim", false), ("vi", false)]) {
            eprintln!("skipped: the host's editors differ from the pinned set (needs Go's setHostPrograms seam in reason/think.rs)");
            return;
        }
        let _proc = ProcessRunningGuard::off();
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let (mut r, rep) = runner(&d, &s, "open neovim", false);
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            r.episode().outcome,
            STATUS_COMPLETED,
            "outcome = {:?} ({})",
            r.episode().outcome,
            rep.detail()
        );
        let tui = with_d(&d, |d| d.term.as_ref().map(|t| t.tui.clone()).unwrap_or_default());
        assert_eq!(
            tui,
            "nvim",
            "nvim is not running in the terminal (typed {:?})",
            with_d(&d, |d| d.typed.clone())
        );
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(typed.contains("nvim"), "nvim was not typed at the terminal prompt: {typed:?}");
        let low = rep.detail().to_lowercase();
        assert!(
            low.contains("neovim") && !low.contains("already so"),
            "detail = {:?}, want the Neovim screen as confirmation",
            rep.detail()
        );
        // The terminal already open was reused: no second terminal was started.
        let n = with_d(&d, |d| d.commands.iter().filter(|c| c.contains("terminal")).count());
        assert_eq!(
            n, 0,
            "a new terminal was opened for open neovim over an idle one: {:?}",
            with_d(&d, |d| d.commands.clone())
        );

        // Quitting the editor: :q is typed in its terminal; the terminal stays
        // open at its shell prompt.
        let (mut r2, rep2) = runner(&d, &s, "quit neovim", false);
        if let Err(e) = r2.run(&Ctx::background()) {
            panic!("quit run: {e}");
        }
        assert_eq!(
            r2.episode().outcome,
            STATUS_COMPLETED,
            "quit outcome = {:?} ({})",
            r2.episode().outcome,
            rep2.detail()
        );
        let tui = with_d(&d, |d| d.term.as_ref().map(|t| t.tui.clone()).unwrap_or_default());
        assert!(tui.is_empty(), "nvim is still running in the terminal: {tui:?}");
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(typed.contains(":q"), ":q was not typed to quit nvim: {typed:?}");
        assert!(
            rep2.detail().to_lowercase().contains("neovim"),
            "quit detail = {:?}",
            rep2.detail()
        );
    }

    /// Port of `TestTerminalRunningEditorIsNotAShell`: a terminal running an
    /// editor is not a shell to type into: "open neovim" with vim open in the
    /// only terminal opens a second terminal instead of typing into vim.
    #[test]
    fn terminal_running_editor_is_not_a_shell() {
        // Go pins: {"nvim": true, "vim": true, "vi": true, ...}
        if !host_programs_match(&[("nvim", true), ("vim", true), ("vi", true)]) {
            eprintln!("skipped: the host's editors differ from the pinned set (needs Go's setHostPrograms seam in reason/think.rs)");
            return;
        }
        let _proc = ProcessRunningGuard::off();
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| {
            d.open_terminal(&home.s());
            if let Some(t) = d.term.as_mut() {
                t.tui = "vim".to_string();
            }
            d.new_terminal_on_run = true;
        });
        let ctx = Ctx::background();
        let (mut r, _rep) = runner(&d, &s, "open neovim", false);
        if let Some(term) = r.shell_terminal(&ctx) {
            panic!("a terminal running vim was taken for a shell: {term:?}");
        }
        let (mut r2, rep2) = runner(&d, &s, "open neovim", false);
        if let Err(e) = r2.run(&ctx) {
            panic!("run: {e}");
        }
        assert_eq!(
            r2.episode().outcome,
            STATUS_COMPLETED,
            "outcome = {:?} ({})",
            r2.episode().outcome,
            rep2.detail()
        );
        let tui = with_d(&d, |d| d.term.as_ref().map(|t| t.tui.clone()).unwrap_or_default());
        assert_eq!(
            tui,
            "nvim",
            "the new terminal's nvim is not running (typed {:?})",
            with_d(&d, |d| d.typed.clone())
        );
    }

    /// Port of `TestOpenNeovimWithoutBinaryIsLeftToInstall`: "open neovim" when
    /// nvim is not installed leaves the engine's own path to install it first
    /// (the neovim package), rather than running a missing binary in a
    /// terminal.
    #[test]
    fn open_neovim_without_binary_is_left_to_install() {
        // Go pins: {"nvim": false, "neovim": false, "Neovim": false}
        if !host_programs_match(&[("nvim", false), ("neovim", false)]) {
            eprintln!("skipped: the host's editors differ from the pinned set (needs Go's setHostPrograms seam in reason/think.rs)");
            return;
        }
        let _proc = ProcessRunningGuard::off();
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        let (mut r, _rep) = runner(&d, &s, "open neovim", false);
        let res = resolve_local_ctx(s.graph(), "open neovim", &ResolveContext::default())
            .expect("open neovim resolves");
        assert_eq!(res.act_on, "app.neovim", "resolve = {res:?}");
        let (did, err) = r.terminal_program_step(&Ctx::background(), Some(&res));
        assert!(
            !did && err.is_ok(),
            "terminal_program_step = ({did}, {:?}), want (false, Ok) so the install path runs",
            err.err()
        );
    }
}

// ---- open_slowstart_test.go + lockscreen_test.go (unlock then continue) -----

#[cfg(test)]
mod tests_engine_scenarios {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::apps::terminalfs::test_harness::{fill_frame, set_env, test_scale};
    use crate::test_support::{
        FakeActuator, FakeReporter, FrameSource, FreshPath, WaitScaleGuard, new_synth_screen,
        new_test_space,
    };

    /// The one program whose process is reported running by [`ProcGuard`].
    static PROC_BIN: std::sync::Mutex<Option<&'static str>> = std::sync::Mutex::new(None);

    fn proc_running(bin: &str) -> bool {
        let g = PROC_BIN.lock().unwrap_or_else(|e| e.into_inner());
        (*g).map(|n| n == bin).unwrap_or(false)
    }

    /// Makes the program's process check answer `bin == <name>` until dropped
    /// (Go: `terminalProgramProcessRunning = func(bin string) bool { return bin == "firefox" }`).
    struct ProcGuard;

    impl ProcGuard {
        fn only(bin: &'static str) -> ProcGuard {
            *PROC_BIN.lock().unwrap_or_else(|e| e.into_inner()) = Some(bin);
            set_terminal_program_process_running_fn(Some(proc_running));
            ProcGuard
        }
    }

    impl Drop for ProcGuard {
        fn drop(&mut self) {
            *PROC_BIN.lock().unwrap_or_else(|e| e.into_inner()) = None;
            set_terminal_program_process_running_fn(None);
        }
    }

    /// Go: `TestSlowStartingProgramIsWaitedFor` (open_slowstart_test.go) — a
    /// program that is slow to put up its window (a cold start after its
    /// install) is waited for while its process is running: the open is not
    /// counted a miss and the next way is not tried while it starts.
    #[test]
    fn slow_starting_program_is_waited_for() {
        test_scale();
        let _scale = WaitScaleGuard::new(0.15);
        // A fresh computer with only sh, apt-get and firefox on its PATH, no
        // desktop entries and an empty home (Go: freshToolsOnPath(t,
        // "apt-get", "firefox=/bin/true")).
        let Some(_fresh) = FreshPath::new(&["apt-get", "firefox=/bin/true"]) else {
            eprintln!("skipped: no firefox on this machine to put on the fresh PATH");
            return;
        };
        let _proc = ProcGuard::only("firefox");

        let s = new_test_space();
        let before = Arc::new(
            new_synth_screen(1920, 1080)
                .with_panel()
                .with_applications_button()
                .img,
        );
        let after = Arc::new(
            new_synth_screen(1920, 1080)
                .with_panel()
                .with_applications_button()
                .with_window(Rect::new(100, 100, 1100, 800))
                .img,
        );
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        const WIN_JSON: &str = r#"{"windows":[{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","state":["_NET_WM_STATE_MAXIMIZED_VERT","_NET_WM_STATE_MAXIMIZED_HORZ"],"x":100,"y":100,"width":1920,"height":1053}]}"#;
        let start = Instant::now();
        // The window comes up long after the usual look (8 s, scaled): the
        // program is slow to start, not failing.
        let up: Arc<dyn Fn() -> bool + Send + Sync> = {
            let act = act.clone();
            Arc::new(move || !act.commands().is_empty() && start.elapsed() >= Duration::from_millis(3500))
        };
        let capture = {
            let up = up.clone();
            Arc::new(move |_ctx: &Ctx| -> anyhow::Result<Arc<Frame>> {
                Ok(if up() { after.clone() } else { before.clone() })
            })
        };
        let windows = {
            let up = up.clone();
            Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
                Ok(if !up() {
                    r#"{"windows":[]}"#.to_string()
                } else {
                    WIN_JSON.to_string()
                })
            })
        };
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "slow-start".to_string(),
            request: "open a browser".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(capture),
            windows: Some(windows),
            poll_base: Duration::from_millis(50),
            poll_max: Duration::from_millis(100),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(30),
            ..Default::default()
        });
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("open a browser: {e}");
        }
        if rep.status() != STATUS_COMPLETED {
            let mut notes: Vec<String> = Vec::new();
            for ev in &r.episode().timeline {
                if ev.kind != "observe" {
                    notes.push(format!("{} {}: {}", ev.kind, ev.concept, ev.note));
                }
            }
            panic!(
                "status = {} ({}), want completed after the slow start\n{}",
                rep.status(),
                rep.detail(),
                notes.join("\n")
            );
        }
        assert_eq!(
            act.commands().len(),
            1,
            "commands = {:?}, want the browser's command run once (no second launch while it starts)",
            act.commands()
        );
        let waited = r.episode().timeline.iter().any(|ev| {
            ev.kind == "explore" && ev.note.contains("process is running but its window is not up yet")
        });
        assert!(
            waited,
            "the slow start was not waited for: {:?}",
            r.episode().timeline
        );
    }

    fn locked_screen_image() -> Frame {
        let mut img = new_synth_screen(1920, 1080).img;
        fill_frame(&mut img, Rect::new(0, 0, 1920, 1080), [0x2c, 0x4a, 0x3a, 255]);
        img
    }

    fn locked_x11_json() -> &'static str {
        r#"{"windows":[{"id":9,"title":"kscreenlocker_greet","class":"kscreenlocker_greet","instance":"kscreenlocker_greet","type":"normal","x":0,"y":0,"width":1920,"height":1080,"active":true,"state":[]}]}"#
    }

    fn unlocked_x11_json() -> &'static str {
        r#"{"windows":[{"id":3,"title":"Desktop","class":"plasmashell","instance":"plasmashell","type":"desktop","x":0,"y":0,"width":1920,"height":1080,"active":false,"state":[]}]}"#
    }

    /// Go: `TestUnlockScreenThenContinuesTask` (lockscreen_test.go) — the
    /// engine unlocks a locked screen (password + Enter), verifies it is gone,
    /// and CONTINUES the task that was asked for.
    #[test]
    fn unlock_screen_then_continues_task() {
        let _lock = crate::test_support::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        test_scale();
        let _pw = set_env("DESKTOP_PASSWORD", "secret");
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let locked = Arc::new(locked_screen_image());
        let unlocked = Arc::new(new_synth_screen(1920, 1080).with_panel().img);
        let src = FrameSource::new(vec![locked, unlocked]);
        {
            let src = src.clone();
            let act_for_advance = act.clone();
            act.set_advance(move || {
                if act_for_advance.keys().iter().any(|k| k == "enter") {
                    src.advance();
                }
            });
        }
        let windows = {
            let src = src.clone();
            Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
                Ok(if src.acted_count() == 0 {
                    locked_x11_json().to_string()
                } else {
                    unlocked_x11_json().to_string()
                })
            })
        };
        let capture = {
            let src = src.clone();
            Arc::new(move |ctx: &Ctx| src.capture(ctx))
        };
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "lock1".to_string(),
            request: "show time".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(capture),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        });
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("show time on a locked screen: {e}");
        }
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({}), want completed after unlocking",
            rep.status(),
            rep.detail()
        );
        assert!(
            act.typed().iter().any(|t| t == "secret"),
            "typed = {:?}, want the desktop password typed into the greeter",
            act.typed()
        );
        assert!(
            rep.detail().contains("current time"),
            "detail = {:?}, want the task to continue after unlocking",
            rep.detail()
        );
    }
}
