//! Commands and file operations done at the terminal's prompt (port of
//! `terminalcmd.go`).
//!
//! A person's request about files is done in the terminal that is open (or
//! one opened for it): the command line is typed at its prompt, run, and what
//! it was for is checked — the file on disk, the text it printed. An explicit
//! command the user names ("run the command echo hello > /root/greeting.txt",
//! "run /root/hello.sh") is typed exactly as given; a file operation asked in
//! words (rename, move, copy, delete, count, find, read a file, disk space,
//! pwd, compress, write text into a file, mkdir/cd on a written-out path) is
//! turned into the command a person would type.

use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use regex::Regex;

use crate::*;

/// One job for the terminal: the command line to type, what it is doing (for
/// the timeline), the check that proves the effect on disk, and whether what
/// it printed is the answer to report.
#[derive(Default)]
pub(crate) struct ShellOp {
    pub(crate) cmd: String,
    pub(crate) what: String,
    /// `None`: the exit status is the proof.
    pub(crate) check: Option<Box<dyn Fn() -> bool>>,
    /// The command's output is the answer.
    pub(crate) read_out: bool,
    pub(crate) message: Option<Box<dyn Fn(&str) -> String + Send + Sync>>,
    /// What is remembered once the command worked (e.g. the shell's folder).
    pub(crate) after: Option<Box<dyn Fn() + Send + Sync>>,
}

/// The result of matching a request to a shell operation: the operation (if
/// it is one) and the reason the request cannot be done (Go's `(*shellOp,
/// string)`).
pub(crate) type ShellOpMatch = (Option<ShellOp>, String);

/// `\b([a-z0-9]+)\s+files?\b` — "count the txt files in F".
static RE_CMD_FILES_COUNT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b([a-z0-9]+)\s+files?\b").expect("valid regex"));

/// Runs a request that names a shell command line or a file operation done
/// with one. It reports whether the request was such a job (false: the usual
/// ways, the file manager's or a program's).
impl Runner {
    pub fn terminal_command_step(
        &mut self,
        ctx: &Ctx,
        res: Option<&Resolution>,
    ) -> (bool, anyhow::Result<()>) {
        let req = self.deps.request.trim().to_string();
        if req.is_empty() {
            return (false, Ok(()));
        }
        // Without the window manager's window list there is no terminal to
        // type into (a synthetic screen, a bare test): the local ways (find on
        // the computer, the editor step, ...) are what is left.
        if self.deps.windows.is_none() {
            return (false, Ok(()));
        }
        // A script file the user named to run ("run /root/hello.sh") and text
        // to write into a file ("write the text X into /root/f") carry their
        // own parameters from the resolution: the editor/script step runs them
        // through the interpreter its #! line names and writes/reads the file.
        if let Some(res) = res {
            if res.params.contains_key("script") {
                return (false, Ok(()));
            }
            if res.params.get("writeText").and_then(|v| v.as_bool()).unwrap_or(false) {
                return (false, Ok(()));
            }
        }
        // "type ls in the terminal": the terminal's own act.type is handled by
        // the folder step (typed at the prompt, run when it is a command).
        if let Some(res) = res {
            if res.action_id == "act.type"
                && (is_terminal_concept(self.s.graph(), &res.act_on)
                    || is_terminal_concept(self.s.graph(), &res.concept_id))
            {
                return (false, Ok(()));
            }
        }
        // "go to /etc in terminal": the folder step's own cd (checked with
        // pwd and seen on the prompt line). A request that names a shell job
        // of its own — "count the lines in /root/x.txt" when the file is
        // missing fell back to the open terminal window's own way (go to
        // folder) — is that job, not a cd.
        if let Some(res) = res {
            if res.action_id == "act.cd" {
                if !RE_GO_TO_FOLDER.is_match(&req.to_lowercase()) {
                    let (op, why) = self.shell_op_for_request(&req);
                    if op.is_some() || !why.is_empty() {
                        return match op {
                            None => (true, Err(self.fail(ctx, &why))),
                            Some(op) => (true, self.run_shell_op(ctx, op)),
                        };
                    }
                }
                return (false, Ok(()));
            }
        }
        // The user named the command line itself: typed as given, run, checked.
        let explicit = explicit_shell_command(&req);
        if !explicit.is_empty() {
            return (true, self.run_explicit_shell_command(ctx, &explicit));
        }
        // A file-system job a person does at a shell prompt ("find all .txt
        // files in /root/docs", "count the lines in F", "extract the archive
        // X"): the known job is matched first — its words may open with a
        // program name ("find", "sort") that is only the verb of the request.
        let (op, why) = self.shell_op_for_request(&req);
        if op.is_some() || !why.is_empty() {
            return match op {
                None => (true, Err(self.fail(ctx, &why))),
                Some(op) => (true, self.run_shell_op(ctx, op)),
            };
        }
        // A program used as a verb in a terminal clause ("ping 9.9.9.9",
        // "grep asdf", "git status"): the command with its arguments is typed
        // into the terminal and run there.
        let verb = verb_command_line(&req);
        if !verb.is_empty() {
            return (true, self.run_verb_command(ctx, &verb));
        }
        (false, Ok(()))
    }

    /// Types a command line the user named into the visible terminal and runs
    /// it: the exit status (and the file a redirection names) is what says it
    /// worked.
    pub(crate) fn run_explicit_shell_command(&mut self, ctx: &Ctx, cmd: &str) -> anyhow::Result<()> {
        let what = format!("running {cmd}");
        // "echo hello > /root/greeting.txt" names the file it should leave
        // behind: that file on disk is checked after the command ends.
        let target = redirect_target(cmd);
        let check: Option<Box<dyn Fn() -> bool>> = if !target.is_empty() {
            let p = expand_path(&target);
            Some(Box::new(move || Path::new(&p).exists()))
        } else {
            None
        };
        // The command line is typed exactly as the user named it — the person
        // sees the command and Enter, nothing else — and what it printed is
        // read off the terminal afterwards.
        let check_ref = check.as_deref();
        let (ran, out, err) = self.run_visible_plain(ctx, cmd, &what, check_ref, true);
        if !ran {
            return Err(self.fail(ctx, &format!("no terminal window could be opened to {what}")));
        }
        if let Some(e) = err {
            return Err(self.fail(ctx, &e.to_string()));
        }
        let mut msg = format!("ran {cmd} in the terminal");
        if !target.is_empty() {
            msg += &format!("; {target} is there");
        }
        // What the command printed is read off the terminal; a command that
        // only reads a fact of this computer (uname, whoami, hostname, ls,
        // cat, df …) prints the same here as in the terminal, and that exact
        // text is what is reported when the screen reading is noisy (the
        // letter reader can misread a glyph: the command ran in the terminal,
        // its output is known).
        let mut out_text = out.trim().to_string();
        let h = self.read_only_command_output(ctx, cmd);
        if !h.is_empty() {
            out_text = h;
        }
        let s = out_text.trim().to_string();
        if !s.is_empty() {
            msg += ": ";
            msg += &one_line(&s);
        }
        self.finish(STATUS_COMPLETED, &msg)
    }

    /// Returns what a command that only reads a fact of the computer prints,
    /// run on this computer: "" for a command that changes anything (a
    /// redirection, a pipe, a script — never run twice) or is not a known
    /// reader.
    pub(crate) fn read_only_command_output(&mut self, _ctx: &Ctx, cmd: &str) -> String {
        let c = cmd.trim();
        if c.is_empty() || c.contains(['>', '|', '<', ';', '&', '$', '`', '\n']) {
            return String::new();
        }
        let fields: Vec<&str> = c.split_whitespace().collect();
        let Some(&word) = fields.first() else {
            return String::new();
        };
        match word {
            "uname" | "whoami" | "hostname" | "date" | "pwd" | "id" | "ls" | "cat" | "df" | "free"
            | "uptime" | "nproc" | "lscpu" | "arch" | "echo" => {}
            _ => return String::new(),
        }
        // Go type-asserts the raw actuator for an optional `Read(ctx,
        // command) (string, error)`; only the host actuator has it (a
        // synthetic/remote session actuator has no host to read from). The
        // Rust Actuator trait has no `read`, so the host read runs here
        // directly (the same `sh -c` capture HostActuator.Read does).
        if !self.host_actuator {
            return String::new();
        }
        match std::process::Command::new("sh")
            .arg("-c")
            .arg(c)
            .env("DISPLAY", th_config::display())
            .output()
        {
            Ok(o) if o.status.success() => {
                String::from_utf8_lossy(&o.stdout).trim().to_string()
            }
            _ => String::new(),
        }
    }

    /// Runs one shell operation in the visible terminal.
    pub(crate) fn run_shell_op(&mut self, ctx: &Ctx, op: ShellOp) -> anyhow::Result<()> {
        let out = match self.terminal_run_command(
            ctx,
            &op.cmd,
            &op.what,
            op.check.as_deref(),
            op.read_out,
        ) {
            Ok(out) => out,
            Err(e) => return Err(self.fail(ctx, &e.to_string())),
        };
        let msg = match &op.message {
            Some(f) => f(&out),
            None => op.what.clone(),
        };
        if let Some(after) = &op.after {
            after();
        }
        self.finish(STATUS_COMPLETED, &msg)
    }

    /// Types a command line into the visible terminal, runs it and waits for
    /// its exit status (the marker the shell writes). When the output is the
    /// answer (cat, find, wc, grep, pwd, df) the output is shown in the
    /// terminal and kept in a small file to read back; the status kept is the
    /// command's own, not the cat's.
    pub(crate) fn terminal_run_command(
        &mut self,
        ctx: &Ctx,
        cmd: &str,
        what: &str,
        check: Option<&dyn Fn() -> bool>,
        read_out: bool,
    ) -> anyhow::Result<String> {
        let mut out_file = String::new();
        let mut line = cmd.to_string();
        if read_out {
            out_file = temp_path(".to-");
            // The path is typed once (into $o) and the redirect and the cat
            // both use it: a long line is what the keyboard can get wrong.
            line = format!("o={out_file}; {{ {cmd}; }} > $o 2>&1; r=$?; cat $o; (exit $r)");
        }
        self.event(
            "act",
            "desktop.terminal",
            "x11.windows",
            &format!("{what} in the terminal: {cmd}"),
        );
        self.subtask(
            3,
            &format!("{what}: {cmd} (typed in the terminal)"),
            true,
            None,
        );
        // Go: `done := check; if readOut { done = func() bool { if check !=
        // nil && !check() { return false }; _, err := os.Stat(outFile); return
        // err == nil } }`.
        let done_closure: Option<Box<dyn Fn() -> bool + '_>> = if read_out {
            let of = out_file.clone();
            Some(Box::new(move || {
                if let Some(c) = check {
                    if !c() {
                        return false;
                    }
                }
                Path::new(&of).exists()
            }))
        } else {
            None
        };
        let done: Option<&dyn Fn() -> bool> = match &done_closure {
            Some(f) => Some(&**f),
            None => check,
        };
        let (ran, err) = self.run_visible(ctx, &line, what, done);
        if !ran {
            return Err(anyhow::anyhow!("no terminal window could be opened to {what}"));
        }
        let mut out = String::new();
        if read_out && !out_file.is_empty() {
            if let Ok(b) = std::fs::read_to_string(&out_file) {
                out = b.trim_end_matches(['\r', '\n']).to_string();
            }
        }
        if let Err(e) = err {
            // The output file is removed in Go with `defer os.Remove(outFile)`
            // (the temp file is small and lives in the temp dir).
            let _ = std::fs::remove_file(&out_file);
            return Err(e);
        }
        if read_out && !out_file.is_empty() {
            let _ = std::fs::remove_file(&out_file);
        }
        Ok(out)
    }
}

// ---- The command line the user named ---------------------------------------

/// "run the command echo hello > /root/x", "execute the command ls", "type the
/// command ls in the terminal".
static RE_EXPLICIT_CMD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:please\s+|can you\s+|could you\s+|would you\s+)?(?:run|execute|type|enter)\s+(?:the\s+|this\s+|a\s+)?(?:shell\s+)?(?:command|cmd|command\s+line|line)\s*:?\s*(.+?)\s*$").expect("valid regex")
});
/// "run /root/hello.sh", "execute ls -la", "run echo hi > /tmp/x".
static RE_RUN_VERB: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:please\s+|can you\s+|could you\s+|would you\s+)?(?:run|execute|type)\s+(.+?)\s*$")
        .expect("valid regex")
});
/// The place a command is typed hangs at the end of the request and is not
/// part of the command: "… in the terminal", "… and press enter".
static RE_TERMINAL_SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[\s,]+(?:in|into|at|on)\s+(?:the\s+|a\s+)?(?:terminal|console|shell|xterm)(?:\s+window)?\s*$")
        .expect("valid regex")
});
static RE_ENTER_SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[\s,]+and\s+(?:then\s+)?(?:press|hit|type)\s+enter\s*$").expect("valid regex")
});
static RE_PLEASE_SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[\s,]+(?:for me|please)\s*$").expect("valid regex")
});

/// The standard shell commands a request may name without saying "command"
/// ("execute ls -la", "run pwd"): a line starting with one is a command line,
/// not a sentence about an app.
static SHELL_COMMAND_WORDS: LazyLock<std::collections::HashSet<&'static str>> = LazyLock::new(|| {
    [
        "echo", "ls", "cat", "pwd", "cd", "mkdir", "touch", "cp", "mv", "rm", "grep", "find", "wc",
        "df", "du", "tar", "head", "tail", "printf", "date", "whoami", "uname", "uptime", "ps",
        "free", "chmod", "chown", "ln", "stat", "file", "sort", "uniq", "cut", "awk", "sed",
        "python3", "python", "bash", "sh", "sleep", "clear", "exit", "xdg-open", "curl", "wget",
    ]
    .into_iter()
    .collect()
});

/// Programs and shell commands a request uses as a verb in a terminal clause
/// ("ping 9.9.9.9", "grep asdf", "kill 1234", "df -h"): the clause runs that
/// command with its arguments in the terminal.
static SHELL_VERB_PROGRAMS: LazyLock<std::collections::HashSet<&'static str>> = LazyLock::new(|| {
    [
        "ping", "ping6", "traceroute", "tracepath", "mtr", "dig", "nslookup", "host", "whois",
        "grep", "egrep", "fgrep", "rg", "sed", "awk", "sort", "uniq", "wc", "head", "tail", "less",
        "more", "xargs", "curl", "wget", "aria2c", "ssh", "scp", "sftp", "rsync", "nc", "ncat",
        "socat", "tcpdump", "nmap", "kill", "pkill", "killall", "ps", "top", "htop", "df", "du",
        "free", "uptime", "uname", "whoami", "id", "date", "mount", "umount", "lsblk", "blkid",
        "ip", "ifconfig", "netstat", "ss", "iptables", "ufw", "git", "docker", "podman", "make",
        "cmake", "gcc", "python3", "python", "node", "npm", "pip", "pip3", "cargo", "apt",
        "apt-get", "apt-cache", "dpkg", "systemctl", "journalctl", "dmesg", "service", "loginctl",
        "xrandr", "xdotool", "wmctrl", "tar", "zip", "unzip", "gzip", "7z", "dd", "sync", "stat",
        "file", "find", "locate", "tree", "man", "which", "whereis", "echo", "cat", "ls", "cd",
        "pwd", "mkdir", "rm", "cp", "mv", "ln", "chmod", "chown", "touch", "sh", "bash", "zsh",
    ]
    .into_iter()
    .collect()
});

/// Reports whether `w` is a program or shell command a request uses as a verb
/// in a terminal clause (Go's `shellVerbPrograms[w]`; callers pass the
/// lowercased, unquoted word, as Go does).
pub fn is_shell_verb_program(w: &str) -> bool {
    SHELL_VERB_PROGRAMS.contains(w)
}

/// Returns the command line a terminal clause opens with a program used as a
/// verb ("ping 9.9.9.9", "grep asdf", "git status"), "" when the clause does
/// not.
pub fn verb_command_line(text: &str) -> String {
    let mut t = text.trim().to_string();
    // A question ("which tab is active?", "which window is active?") is not
    // a command, even when it opens with a word that is also a program
    // ("which").
    if is_question_clause(text) {
        return String::new();
    }
    t = RE_TERMINAL_SUFFIX.replace_all(&t, "").trim().to_string();
    t = RE_PLEASE_SUFFIX.replace_all(&t, "").trim().to_string();
    let f: Vec<&str> = t.split_whitespace().collect();
    if f.is_empty() {
        return String::new();
    }
    let w = f[0].trim_matches(['"', '\'']).to_lowercase();
    if !SHELL_VERB_PROGRAMS.contains(w.as_str()) {
        return String::new();
    }
    // "find and replace draft with final", "replace all occurrences of X
    // with Y": that is the text editor's own Find and Replace, never the
    // `find` program with "and replace draft with final" as its arguments
    // (typed at a terminal prompt it found nothing and the file was left
    // unchanged — the editor is where the request belongs).
    if find_replace_request(&t).is_some() {
        return String::new();
    }
    // "unzip it", "unpack the downloaded archive", "extract the archive": an
    // unpacking request with no archive named on the command line is the
    // archive step's job (it finds the archive in Downloads and runs the
    // right tool with the right destination) — never a literal "unzip it"
    // typed at the prompt.
    if w == "unzip" || w == "tar" || w == "gzip" || w == "7z" {
        let low_t = t.to_lowercase();
        let has_target = t.contains(['/', '~'])
            || low_t.contains(".zip")
            || low_t.contains(".tar")
            || low_t.contains(".gz")
            || low_t.contains(".tgz")
            || low_t.contains(".xz")
            || low_t.contains(".bz2")
            || low_t.contains(".deb")
            || low_t.contains(".7z");
        if !has_target {
            return String::new();
        }
    }
    let mut line = clean_command_line(&t);
    // ping without a count never ends: four packets, the way a person pings
    // an address to see if it answers.
    if (w == "ping" || w == "ping6") && !format!(" {line} ").contains(" -c ") {
        let fs: Vec<&str> = line.split_whitespace().collect();
        if fs.len() >= 2 {
            line = format!("{} -c 4 {}", fs[0], fs[1..].join(" "));
        }
    }
    line
}

/// Reports whether a verb command waits on input forever (grep with no file,
/// cat with no file): it is shown running and then interrupted with Ctrl+C,
/// as a person does.
pub fn verb_needs_interrupt(cmd: &str) -> bool {
    let f: Vec<&str> = cmd.split_whitespace().collect();
    if f.is_empty() {
        return false;
    }
    match f[0].to_lowercase().as_str() {
        "grep" | "egrep" | "fgrep" | "rg" => {
            let n = f[1..].iter().filter(|a| !a.starts_with('-')).count();
            n < 2
        }
        "cat" | "sort" | "uniq" | "wc" | "head" | "tail" | "sed" | "awk" => {
            for a in &f[1..] {
                if a.contains('/') || a.starts_with('~') || a.starts_with('.') {
                    return false;
                }
            }
            true
        }
        _ => false,
    }
}

/// Types a program used as a verb ("ping 9.9.9.9", "grep asdf") into a
/// visible terminal and runs it there, bounded (a command waiting on input is
/// interrupted with Ctrl+C after its output shows).
impl Runner {
    pub(crate) fn run_verb_command(&mut self, ctx: &Ctx, cmd: &str) -> anyhow::Result<()> {
        let what = format!("running {cmd}");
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
                self.recover_dead_terminals(ctx);
                if !self.open_terminal(ctx) {
                    return Err(self.fail(
                        ctx,
                        &format!("no terminal window could be opened to {what}"),
                    ));
                }
                let Some(t) = self.shell_terminal(ctx) else {
                    return Err(self.fail(
                        ctx,
                        &format!("no terminal window could be opened to {what}"),
                    ));
                };
                self.term_owned = true;
                t
            }
        };
        if let Some(cur) = self.raise_terminal(ctx, &term) {
            term = cur;
        }
        let tr = term.rect();
        self.event(
            "act",
            "desktop.terminal",
            "x11.windows",
            &format!("{what} in the terminal: {cmd}"),
        );
        self.subtask(
            3,
            &format!("{what}: {cmd} (typed in the terminal)"),
            true,
            None,
        );
        let tx = tr.x0 + tr.w() / 2;
        let ty = tr.y1 - 24.max(tr.h() / 10);
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.click(ctx, tx, ty);
        }
        sleep_ctx(ctx, Duration::from_millis(200));
        let before = self.observe(ctx, false);
        sleep_ctx(ctx, Duration::from_millis(150));
        if let Some(act) = self.deps.actuator.clone() {
            if let Err(e) = act.type_text(ctx, &format!(" {cmd}")) {
                return Err(self.fail(
                    ctx,
                    &format!("could not type {cmd} into the terminal: {e}"),
                ));
            }
        }
        if let Some(act) = self.deps.actuator.clone() {
            if let Err(e) = act.tap_key(ctx, "enter", None) {
                return Err(self.fail(ctx, &format!("could not press Enter for {cmd}: {e}")));
            }
        }
        let interactive = verb_needs_interrupt(cmd);
        let mut echoed = false;
        let mut saw_change = false;
        let deadline = scaled_deadline(Duration::from_millis(4500));
        let wait = Instant::now();
        while chrono::Utc::now() < deadline && ctx.is_live() {
            sleep_ctx(ctx, Duration::from_millis(250));
            let Some(obs) = self.observe(ctx, false) else {
                break;
            };
            if let Some(b) = &before {
                if region_diff_ratio(Some(&obs), Some(b), tr) > 0.0005 {
                    saw_change = true;
                }
            }
            let (lines, prompt_back, ech, _) = terminal_command_result(Some(&obs), &term, cmd);
            let first_word = cmd.split_whitespace().next().unwrap_or("");
            if ech
                || compact_for_match(&lines.join(" ")).contains(&compact_for_match(first_word))
            {
                echoed = true;
            }
            if !interactive && prompt_back && wait.elapsed() > Duration::from_millis(700) {
                break;
            }
            if interactive && wait.elapsed() > Duration::from_millis(2500) {
                break;
            }
        }
        if interactive {
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.tap_key(ctx, "c", Some(&["ctrl".to_string()]));
            }
            sleep_ctx(ctx, Duration::from_millis(500));
        }
        if !echoed && !saw_change {
            return Err(self.fail(
                ctx,
                &format!("{what} did not appear in the terminal (the typing went elsewhere)"),
            ));
        }
        let mut out = String::new();
        if let Some(obs) = self.observe(ctx, false) {
            let (lines, _, _, _) = terminal_command_result(Some(&obs), &term, cmd);
            out = one_line(&lines.join(" "));
        }
        let mut msg = format!("ran {cmd} in the terminal");
        if interactive {
            msg += " (interrupted with Ctrl+C: it waits on input)";
        }
        if !out.is_empty() {
            msg += ": ";
            msg += &out;
        }
        self.finish(STATUS_COMPLETED, &msg)
    }
}

/// Returns the command line a request names for the terminal, "" when it
/// names none. What follows the verb must read as a command line: the request
/// says "command", or it starts with a path or a shell command, or it uses
/// shell syntax (a pipe, a redirection, &&).
pub fn explicit_shell_command(text: &str) -> String {
    let t = text.trim();
    if let Some(m) = RE_EXPLICIT_CMD.captures(t) {
        let cmd = clean_command_line(&m[1]);
        if !cmd.is_empty() {
            return cmd;
        }
    }
    let Some(m) = RE_RUN_VERB.captures(t) else {
        return String::new();
    };
    let rest = clean_command_line(&m[1]);
    if rest.is_empty() || !looks_like_command_line(&rest) {
        return String::new();
    }
    rest
}

/// Strips the place and the politeness a command line is wrapped in ("… in
/// the terminal", "… and press enter", trailing punctuation) without touching
/// the line itself.
pub fn clean_command_line(s: &str) -> String {
    let mut s = s.trim().to_string();
    loop {
        let prev = s.clone();
        s = RE_ENTER_SUFFIX.replace_all(&s, "").trim().to_string();
        s = RE_TERMINAL_SUFFIX.replace_all(&s, "").trim().to_string();
        s = RE_PLEASE_SUFFIX.replace_all(&s, "").trim().to_string();
        if s == prev {
            break;
        }
    }
    let s = s.trim().trim_matches(['"', '\'']);
    let s = s.trim_end_matches('.');
    s.trim().to_string()
}

/// Reports whether a phrase reads as a shell command line and not as a
/// sentence about a program ("run the browser").
pub fn looks_like_command_line(s: &str) -> bool {
    let f: Vec<&str> = s.split_whitespace().collect();
    if f.is_empty() {
        return false;
    }
    if s.contains(['>', '|', '<', '&', ';', '$', '`']) {
        return true;
    }
    if path_token(f[0]).1 {
        return true;
    }
    let word = f[0].trim_matches(['"', '\'']);
    SHELL_COMMAND_WORDS.contains(word)
}

/// `(?:^|[^>])>>?\s*([^\s&|;]+)` — a command line redirecting into a file.
static RE_REDIRECT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[^>])>>?\s*([^\s&|;]+)").expect("valid regex"));

/// Returns the file a command line redirects into ("echo hi > /root/x" →
/// "/root/x"), "" when it redirects nowhere.
pub fn redirect_target(cmd: &str) -> String {
    let Some(m) = RE_REDIRECT.captures(cmd) else {
        return String::new();
    };
    let p = m[1].trim_matches(['"', '\'']);
    if p.is_empty() || p.starts_with('&') || p.starts_with('>') {
        return String::new();
    }
    match path_token(p) {
        (pp, true) => pp,
        _ => String::new(),
    }
}

// ---- A file operation asked in words ---------------------------------------

impl Runner {
    /// Turns a file-system request into the shell command a person would type
    /// for it. It returns `(None, "")` when the request is not such a job (or
    /// is the file manager's: a name without a path when no terminal is the
    /// context), and `(None, why)` when the request asks for something that
    /// cannot be done (its file is not there).
    pub(crate) fn shell_op_for_request(&self, req: &str) -> ShellOpMatch {
        let low = req.to_lowercase();
        let paths = paths_in(req);

        // Questions about the shell itself: where it is, how full the disk
        // is, how much space a folder takes (du).
        if let Some(op) = crate::terminalops::du_question_op(&low, &paths) {
            return (Some(op), String::new());
        }
        if let Some(op) = shell_question_op(&low) {
            return (Some(op), String::new());
        }

        // The terminal is the context when the task opened one, the request
        // names one, or the path is written out in full (a person does that
        // with a command, not by clicking through folders).
        let mut term_ctx = self.terminal_fs();
        if !term_ctx {
            for p in &paths {
                if p.starts_with('/') || p.starts_with('~') {
                    term_ctx = true;
                    break;
                }
            }
        }
        if !term_ctx {
            return (None, String::new());
        }

        // Reading a file's contents (cat).
        let (op, why) = read_file_op(&low, &paths);
        if op.is_some() || !why.is_empty() {
            return (op, why);
        }
        // rename / move / copy: two paths ("rename the file A to B").
        let (op, why) = transfer_op(req, &paths);
        if op.is_some() || !why.is_empty() {
            return (op, why);
        }
        // delete ("delete the file /root/junk.txt", "delete the folder X and
        // everything in it").
        let (op, why) = delete_op(req, &paths);
        if op.is_some() || !why.is_empty() {
            return (op, why);
        }
        // how many times each line appears in a file ("sort | uniq -c").
        let (op, why) = crate::terminalops::uniq_count_op(req, &paths);
        if op.is_some() || !why.is_empty() {
            return (op, why);
        }
        // count ("count the .txt files in /root/samples", "count the lines in F").
        let (op, why) = count_op(req, &paths);
        if op.is_some() || !why.is_empty() {
            return (op, why);
        }
        // search / find ("find all .txt files in /root/docs", "search for
        // banana in /root/fruits.txt").
        let (op, why) = find_op(req, &paths);
        if op.is_some() || !why.is_empty() {
            return (op, why);
        }
        // extract an archive ("extract the archive /root/x.tar.gz into /root/dst").
        let (op, why) = crate::terminalops::extract_op(req, &low, &paths);
        if op.is_some() || !why.is_empty() {
            return (op, why);
        }
        // compress ("compress the folder X into Y").
        let (op, why) = compress_op(&low, &paths);
        if op.is_some() || !why.is_empty() {
            return (op, why);
        }
        // write text into a file ("write the text hello world into /root/hello.txt").
        let (op, why) = write_text_op(req, &low, &paths);
        if op.is_some() || !why.is_empty() {
            return (op, why);
        }
        // make a folder by its path ("create the folder /root/nest/a/b/c").
        let (op, why) = mkdir_path_op(req, &paths);
        if op.is_some() || !why.is_empty() {
            return (op, why);
        }
        // go to a folder ("go to /root/samples"): only when the terminal is the
        // context (the file manager's own go-to keeps its verified navigation).
        if self.terminal_fs() {
            let (op, why) = self.cd_op(&low, &paths);
            if op.is_some() || !why.is_empty() {
                return (op, why);
            }
        }
        (None, String::new())
    }

    /// "go to DIR" at the terminal: `cd DIR && pwd` typed at its prompt, with
    /// the folder remembered as the terminal's current directory.
    fn cd_op(&self, low: &str, paths: &[String]) -> ShellOpMatch {
        if !RE_CD_PATH.is_match(low) || paths.is_empty() {
            return (None, String::new());
        }
        let p = &paths[paths.len() - 1];
        if !p.starts_with('/') && !p.starts_with('~') {
            return (None, String::new());
        }
        if !host_dir(p) {
            return (
                None,
                format!("the folder {p} is not there: the terminal cannot go into it"),
            );
        }
        let target = expand_path(p);
        let p_owned = p.clone();
        let target_check = target.clone();
        let space = self.s.clone();
        let target_fact = target.clone();
        (
            Some(ShellOp {
                cmd: format!("cd {} && pwd", shell_quote(&target)),
                what: format!("going to {p}"),
                check: Some(Box::new(move || {
                    std::fs::metadata(&target_check).map(|m| m.is_dir()).unwrap_or(false)
                })),
                after: Some(Box::new(move || {
                    space.memory().set_fact(
                        "terminal.cwd",
                        "folder",
                        serde_json::json!(target_fact),
                        0.95,
                        "action",
                        Duration::from_secs(30 * 60),
                    );
                })),
                message: Some(Box::new(move |_| {
                    format!("the terminal is in {p_owned} (cd ran there and the folder is there)")
                })),
                ..Default::default()
            }),
            String::new(),
        )
    }
}

// ---- Questions about the shell ---------------------------------------------

pub(crate) fn shell_question_op(low: &str) -> Option<ShellOp> {
    if low.contains("disk space")
        || low.contains("disk free")
        || low.contains("free space")
        || low.contains("free disk")
        || low.contains("space is free")
        || low.contains("how much space")
    {
        return Some(ShellOp {
            cmd: "df -h /".to_string(),
            what: "asking how much disk space is free".to_string(),
            read_out: true,
            message: Some(Box::new(|out: &str| format!("disk space free: {}", one_line(out)))),
            ..Default::default()
        });
    }
    if low.contains("current directory")
        || low.contains("current folder")
        || low.contains("working directory")
        || low.contains("working folder")
        || low.contains("where am i")
        || low.trim() == "pwd"
        || low.contains("print working")
    {
        return Some(ShellOp {
            cmd: "pwd".to_string(),
            what: "asking the terminal where it is".to_string(),
            read_out: true,
            message: Some(Box::new(|out: &str| {
                format!("the terminal is in {}", first_line(out))
            })),
            ..Default::default()
        });
    }
    None
}

// ---- Reading a file ---------------------------------------------------------

static RE_READ_FILE_CMD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:contents?\s+of|content\s+of|read|cat|show(?:\s+me)?|print|display|what(?:'s| is| does| do)?|tell me)\b")
        .expect("valid regex")
});

pub(crate) fn read_file_op(low: &str, paths: &[String]) -> ShellOpMatch {
    if paths.is_empty() {
        return (None, String::new());
    }
    if !RE_READ_FILE_CMD.is_match(low) {
        return (None, String::new());
    }
    // The file being read is the last path named — it must be a file, not a
    // folder.
    let p = &paths[paths.len() - 1];
    if !host_exists(p) {
        return (None, format!("the file {p} is not there to read"));
    }
    if host_dir(p) {
        return (None, String::new()); // a folder: the listing's job
    }
    let target = expand_path(p);
    // An archive is not text: "list the contents of /root/x.tar.gz" reads
    // its entries with tar/unzip instead of printing its bytes.
    let (op, why) = crate::terminalops::archive_list_op(low, p, &target);
    if op.is_some() || !why.is_empty() {
        return (op, why);
    }
    let p_owned = p.clone();
    let target_check = target.clone();
    (
        Some(ShellOp {
            cmd: format!("cat -- {}", shell_quote(&target)),
            what: format!("reading {p}"),
            read_out: true,
            check: Some(Box::new(move || Path::new(&target_check).exists())),
            message: Some(Box::new(move |out: &str| {
                if out.trim().is_empty() {
                    return format!("{p_owned} is empty");
                }
                format!("{p_owned} contains: {}", one_line(out))
            })),
            ..Default::default()
        }),
        String::new(),
    )
}

// ---- rename / move / copy ----------------------------------------------------

static RE_TRANSFER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(rename|move|copy)\b(.*)$").expect("valid regex"));

pub(crate) fn transfer_op(req: &str, paths: &[String]) -> ShellOpMatch {
    let _ = paths;
    let Some(m) = RE_TRANSFER.captures(req) else {
        return (None, String::new());
    };
    let verb = m[1].to_lowercase();
    let rest = &m[2];
    let Some((left_part, right)) = split_to(rest) else {
        return (None, String::new());
    };
    let _ = left_part;
    // Both sides are written as paths ("rename /root/a.txt to /root/b.txt",
    // "copy /root/keep.txt to /root/backup/").
    let left_text = &rest[..rest.find(&right).unwrap_or(0)];
    let left_paths = paths_in(left_text);
    let right_paths = paths_in(&right);
    if left_paths.is_empty() || right_paths.is_empty() {
        return (None, String::new()); // names only: the file manager's job
    }
    let src = &left_paths[left_paths.len() - 1];
    let dst = &right_paths[0];
    if !host_exists(src) {
        return (None, format!("the file {src} is not there to {verb}"));
    }

    let dir_into = dst.ends_with('/') || host_dir(dst);
    let exp_src = expand_path(src);
    let exp_dst = expand_path(dst);
    let (target, cmd) = match verb.as_str() {
        "rename" => (
            exp_dst.clone(),
            format!("mv -- {} {}", shell_quote(&exp_src), shell_quote(&exp_dst)),
        ),
        "move" => {
            if dir_into {
                let t = crate::terminalops::join_path(&exp_dst, &crate::terminalops::go_base_name(&exp_src));
                (
                    t,
                    format!(
                        "mkdir -p -- {} && mv -- {} {}",
                        shell_quote(&exp_dst),
                        shell_quote(&exp_src),
                        shell_quote(&exp_dst)
                    ),
                )
            } else {
                (
                    exp_dst.clone(),
                    format!("mv -- {} {}", shell_quote(&exp_src), shell_quote(&exp_dst)),
                )
            }
        }
        "copy" => {
            if dir_into {
                let t = crate::terminalops::join_path(&exp_dst, &crate::terminalops::go_base_name(&exp_src));
                (
                    t,
                    format!(
                        "mkdir -p -- {} && cp -r -- {} {}",
                        shell_quote(&exp_dst),
                        shell_quote(&exp_src),
                        shell_quote(&exp_dst)
                    ),
                )
            } else {
                (
                    exp_dst.clone(),
                    format!("cp -r -- {} {}", shell_quote(&exp_src), shell_quote(&exp_dst)),
                )
            }
        }
        _ => return (None, String::new()),
    };
    let what = format!("{} {src} to {dst}", format!("{verb}ing"));
    let target_check = target.clone();
    let exp_src_check = exp_src.clone();
    let verb_check = verb.clone();
    let past = match verb.as_str() {
        "rename" => "renamed",
        "move" => "moved",
        "copy" => "copied",
        _ => "",
    };
    let src_owned = src.clone();
    let dst_owned = dst.clone();
    (
        Some(ShellOp {
            cmd,
            what,
            check: Some(Box::new(move || {
                if !Path::new(&target_check).exists() {
                    return false;
                }
                if verb_check == "copy" {
                    return true; // the source stays
                }
                !Path::new(&exp_src_check).exists() // the source is gone after a rename or move
            })),
            message: Some(Box::new(move |_| {
                format!(
                    "{past} {src_owned} to {dst_owned} (typed in the terminal; {target} is there)"
                )
            })),
            ..Default::default()
        }),
        String::new(),
    )
}

/// Splits "A to B" ("as", "into", "->" too) into both sides.
pub(crate) fn split_to(rest: &str) -> Option<(String, String)> {
    let r = rest.trim();
    for sep in [" to ", " into ", " as ", " -> "] {
        if let Some(i) = r.find(sep) {
            if i > 0 {
                let l = r[..i].trim();
                let rr = r[i + sep.len()..].trim();
                if !l.is_empty() && !rr.is_empty() {
                    return Some((l.to_string(), rr.to_string()));
                }
            }
        }
    }
    None
}

// ---- delete ------------------------------------------------------------------

static RE_DELETE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:delete|remove|erase)\b").expect("valid regex"));

pub(crate) fn delete_op(req: &str, paths: &[String]) -> ShellOpMatch {
    let low = req.to_lowercase();
    if !RE_DELETE.is_match(&low) {
        return (None, String::new());
    }
    if paths.is_empty() {
        return (None, String::new());
    }
    let p = &paths[paths.len() - 1];
    let target = expand_path(p);
    if std::fs::metadata(&target).is_err() {
        return (None, format!("the file {p} is not there to delete"));
    }
    let dir = host_dir(p)
        || low.contains("folder")
        || low.contains("directory")
        || low.contains("everything in it");
    let (cmd, what) = if dir {
        (
            format!("rm -rf -- {}", shell_quote(&target)),
            format!("deleting the folder {p}"),
        )
    } else {
        (
            format!("rm -f -- {}", shell_quote(&target)),
            format!("deleting {p}"),
        )
    };
    let target_check = target.clone();
    let p_owned = p.clone();
    (
        Some(ShellOp {
            cmd,
            what,
            check: Some(Box::new(move || !Path::new(&target_check).exists())),
            message: Some(Box::new(move |_| {
                format!("deleted {p_owned} (rm in the terminal; it is gone)")
            })),
            ..Default::default()
        }),
        String::new(),
    )
}

// ---- count -------------------------------------------------------------------

static RE_COUNT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bcount\b").expect("valid regex"));
static RE_EXT_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\.([A-Za-z0-9]+)\b").expect("valid regex"));

pub(crate) fn count_op(req: &str, paths: &[String]) -> ShellOpMatch {
    let low = req.to_lowercase();
    if !RE_COUNT.is_match(&low) {
        return (None, String::new());
    }
    if paths.is_empty() {
        return (None, String::new());
    }
    let p = &paths[paths.len() - 1];
    let target = expand_path(p);
    if !host_exists(p) {
        return (None, format!("{p} is not there to count in"));
    }
    // "count the lines in /root/countme.txt": lines of a file.
    if low.contains("line") {
        if host_dir(p) {
            return (
                None,
                format!("{p} is a folder, not a file to count lines in"),
            );
        }
        let p_owned = p.clone();
        return (
            Some(ShellOp {
                cmd: format!("wc -l < {}", shell_quote(&target)),
                what: format!("counting the lines in {p}"),
                read_out: true,
                message: Some(Box::new(move |out: &str| {
                    format!("{p_owned} has {} lines", first_line(out))
                })),
                ..Default::default()
            }),
            String::new(),
        );
    }
    // "count the .txt files in /root/samples": files (of a kind) in a folder.
    if !host_dir(p) {
        return (None, String::new());
    }
    let mut ext = String::new();
    if let Some(m) = RE_EXT_TOKEN.captures(&low) {
        ext = format!(".{}", &m[1]);
    } else if let Some(m) = RE_CMD_FILES_COUNT.captures(&low) {
        let w = &m[1];
        if w != "the" && w != "all" && w != "of" {
            ext = format!(".{w}");
        }
    }
    let (cmd, kind) = if ext.is_empty() {
        (
            format!("find {} -maxdepth 1 -type f | wc -l", shell_quote(&target)),
            "files".to_string(),
        )
    } else {
        (
            format!(
                "find {} -maxdepth 1 -type f -name {} | wc -l",
                shell_quote(&target),
                shell_quote(&format!("*{ext}"))
            ),
            format!("{ext} files"),
        )
    };
    let p_owned = p.clone();
    (
        Some(ShellOp {
            cmd,
            what: format!("counting the {kind} in {p}"),
            read_out: true,
            message: Some(Box::new(move |out: &str| {
                let mut n = first_line(out);
                if n.is_empty() {
                    n = "0".to_string();
                }
                format!("{n} {kind} in {p_owned}")
            })),
            ..Default::default()
        }),
        String::new(),
    )
}

// ---- find / search -------------------------------------------------------------

static RE_FIND_SEARCH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:find|locate|look\s+for|search(?:\s+for)?|grep)\b(.*)$").expect("valid regex")
});

pub(crate) fn find_op(req: &str, paths: &[String]) -> ShellOpMatch {
    let low = req.to_lowercase();
    let Some(m) = RE_FIND_SEARCH.captures(req) else {
        return (None, String::new());
    };
    if paths.is_empty() {
        return (None, String::new());
    }
    let rest = m[1].to_string();
    let p = &paths[paths.len() - 1];
    let target = expand_path(p);
    if !host_exists(p) {
        return (None, format!("{p} is not there to search in"));
    }
    // "search for banana in /root/fruits.txt": the text is in a file.
    if !host_dir(p) {
        let term = search_term(&rest, &low, p);
        if term.is_empty() {
            return (None, String::new());
        }
        let p_owned = p.clone();
        let term_msg = term.clone();
        return (
            Some(ShellOp {
                // grep exits 1 when no line matches: that is the answer "not
                // found", not a failed command.
                cmd: format!(
                    "grep -n -- {} {} || [ $? -eq 1 ]",
                    shell_quote(&term),
                    shell_quote(&target)
                ),
                what: format!("searching for {term:?} in {p}"),
                read_out: true,
                message: Some(Box::new(move |out: &str| {
                    if out.trim().is_empty() {
                        return format!("{term_msg:?} was not found in {p_owned}");
                    }
                    format!("{term_msg:?} is in {p_owned}: {}", one_line(out))
                })),
                ..Default::default()
            }),
            String::new(),
        );
    }
    // "find all .txt files in /root/docs": files whose name matches, in a folder.
    let pattern = find_pattern(&rest, p);
    let cmd = format!(
        "find {} -type f -name {}",
        shell_quote(&target),
        shell_quote(&pattern)
    );
    let p_owned = p.clone();
    let pattern_msg = pattern.clone();
    (
        Some(ShellOp {
            cmd,
            what: format!("finding {pattern} in {p}"),
            read_out: true,
            message: Some(Box::new(move |out: &str| {
                let names = base_names(out);
                if names.is_empty() {
                    return format!("no files matching {pattern_msg} in {p_owned}");
                }
                format!("found in {p_owned}: {}", names.join(", "))
            })),
            ..Default::default()
        }),
        String::new(),
    )
}

/// Reads the text to search for from "search for X in <path>".
pub(crate) fn search_term(rest: &str, low: &str, path: &str) -> String {
    let _ = low;
    let mut r = rest.to_string();
    let low_rest = r.to_lowercase();
    if let Some(i) = low_rest.find(" in ") {
        // The path may have been normalised in low: cut at the last " in ".
        if let Some(j) = low_rest.rfind(" in ") {
            if r[j..].contains(path.trim_start_matches('/')) {
                r = r[..j].to_string();
            } else {
                r = r[..i].to_string();
            }
        } else {
            r = r[..i].to_string();
        }
    }
    let mut r = r.trim().to_string();
    for pre in ["for", "the", "text", "word", "string"] {
        if r.to_lowercase().starts_with(&format!("{pre} ")) {
            r = r[pre.len()..].trim().to_string();
        }
    }
    // The term is kept as written (the search is case-sensitive like grep:
    // "grep ERROR in app.log" searches for ERROR, not error).
    for suf in [" in", " inside"] {
        if r.len() >= suf.len() && r[r.len() - suf.len()..].eq_ignore_ascii_case(suf) {
            r = r[..r.len() - suf.len()].to_string();
        }
    }
    r.trim().trim_matches(['"', '\'']).to_string()
}

/// Reads the file-name pattern from "find all .txt files in DIR" ("*.txt"),
/// "find *.go in DIR" ("*.go") or "find config.json in DIR".
pub(crate) fn find_pattern(rest: &str, path: &str) -> String {
    let _ = path;
    let mut rest = rest.to_string();
    let low_rest = rest.to_lowercase();
    if let Some(j) = low_rest.rfind(" in ") {
        rest = rest[..j].to_string();
    }
    for f in rest.split_whitespace() {
        let f = f.trim_matches(['"', '\'', '.', ',', ';', ':']);
        if f.is_empty() || f.eq_ignore_ascii_case("in") {
            continue;
        }
        let l = f.to_lowercase();
        if l.starts_with("*.") || l.contains(['*', '?']) {
            return f.to_string();
        }
        if l.contains('.') && !l.starts_with('.') {
            return f.to_string();
        }
    }
    if let Some(m) = RE_EXT_TOKEN.captures(&rest) {
        return format!("*.{}", &m[1]);
    }
    "*".to_string()
}

// ---- compress --------------------------------------------------------------------

static RE_COMPRESS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:compress|pack|tarball|create\s+(?:an?\s+)?archive|make\s+(?:an?\s+)?archive|archive\s+[^\s]+\s+into)\b")
        .expect("valid regex")
});

pub(crate) fn compress_op(low: &str, paths: &[String]) -> ShellOpMatch {
    if crate::terminalops::RE_EXTRACT_VERB.is_match(low) || !RE_COMPRESS.is_match(low) {
        return (None, String::new());
    }
    if paths.len() < 2 {
        return (None, String::new());
    }
    let src = &paths[0];
    let dst = &paths[1];
    if !host_exists(src) {
        return (None, format!("the folder {src} is not there to compress"));
    }
    let exp_src = expand_path(src);
    let exp_dst = expand_path(dst);
    let cmd = format!(
        "tar -czf {} -C {} {}",
        shell_quote(&exp_dst),
        shell_quote(&crate::terminalops::parent_dir(&exp_src)),
        shell_quote(&crate::terminalops::go_base_name(&exp_src))
    );
    let dst_msg = dst.clone();
    let dst_check = exp_dst.clone();
    let src_msg = src.clone();
    (
        Some(ShellOp {
            cmd,
            what: format!("compressing {src} into {dst}"),
            check: Some(Box::new(move || Path::new(&dst_check).exists())),
            message: Some(Box::new(move |_| {
                format!("compressed {src_msg} into {dst_msg} (tar in the terminal; {dst_msg} is there)")
            })),
            ..Default::default()
        }),
        String::new(),
    )
}

// ---- write text into a file --------------------------------------------------------

static RE_WRITE_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:write|put|save)\s+(?:the\s+)?(?:text\s+)?(.+?)\s+(?:into|to|in)\s+(\S+)\s*$")
        .expect("valid regex")
});

pub(crate) fn write_text_op(req: &str, low: &str, paths: &[String]) -> ShellOpMatch {
    if paths.is_empty() || !low.contains("write") {
        return (None, String::new());
    }
    let Some(m) = RE_WRITE_TEXT.captures(req) else {
        return (None, String::new());
    };
    let text = m[1].trim().trim_matches(['"', '\'']).to_string();
    let (path, ok) = path_token(&m[2]);
    if !ok || text.is_empty() {
        return (None, String::new());
    }
    let target = expand_path(&path);
    let cmd = format!("printf '%s\\n' {} > {}", shell_quote(&text), shell_quote(&target));
    let text_check = text.clone();
    let target_check = target.clone();
    let text_msg = text.clone();
    let path_msg = path.clone();
    (
        Some(ShellOp {
            cmd,
            what: format!("writing {text:?} into {path}"),
            check: Some(Box::new(move || {
                std::fs::read_to_string(&target_check)
                    .map(|b| b.contains(&text_check))
                    .unwrap_or(false)
            })),
            message: Some(Box::new(move |_| {
                format!("wrote {text_msg:?} into {path_msg} (printf in the terminal; the file holds it)")
            })),
            ..Default::default()
        }),
        String::new(),
    )
}

// ---- mkdir / cd on a written-out path ----------------------------------------------

static RE_MKDIR_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:create|make)\s+(?:(?:a|the)\s+)?(?:new\s+)?(?:folder|directory|dir)\s+(?:at\s+)?(.+?)\s*$")
        .expect("valid regex")
});

/// Makes a folder whose whole target is written out as a path ("create the
/// folder /root/nest/a/b/c"). A name in a folder ("create dir wassup in
/// /etc") is not this: that is the folder step's job, in the terminal or in
/// the file manager.
pub(crate) fn mkdir_path_op(req: &str, paths: &[String]) -> ShellOpMatch {
    if paths.is_empty() {
        return (None, String::new());
    }
    let Some(m) = RE_MKDIR_PATH.captures(req) else {
        return (None, String::new());
    };
    let (p, ok) = path_token(m[1].trim());
    if !ok || (!p.starts_with('/') && !p.starts_with('~')) {
        return (None, String::new());
    }
    let target = expand_path(&p);
    if host_dir(&p) {
        let p_owned = p.clone();
        return (
            Some(ShellOp {
                cmd: format!("ls -d -- {}", shell_quote(&target)),
                what: format!("checking the folder {p}"),
                message: Some(Box::new(move |_| {
                    format!("the folder {p_owned} is already there")
                })),
                ..Default::default()
            }),
            String::new(),
        );
    }
    let p_msg = p.clone();
    let target_check = target.clone();
    (
        Some(ShellOp {
            cmd: format!(
                "mkdir -p -- {} && ls -d -- {}",
                shell_quote(&target),
                shell_quote(&target)
            ),
            what: format!("making the folder {p}"),
            check: Some(Box::new(move || {
                std::fs::metadata(&target_check).map(|m| m.is_dir()).unwrap_or(false)
            })),
            message: Some(Box::new(move |_| {
                format!("made the folder {p_msg} (mkdir in the terminal; it is there)")
            })),
            ..Default::default()
        }),
        String::new(),
    )
}

static RE_CD_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:go\s+to|cd\s+to|cd|change\s+(?:to|into)|enter|navigate\s+to|move\s+into)\s+(.+?)\s*$")
        .expect("valid regex")
});

/// Matches a request to change the terminal's folder (the cd step's own
/// wording).
static RE_GO_TO_FOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:go to|go into|cd|change (?:to|directory|dir|folder)|enter|navigate|move (?:to|into))\b")
        .expect("valid regex")
});

// ---- shared helpers ---------------------------------------------------------------

/// Reports whether a word names a file system path (absolute, ~, ./ or ../),
/// returning it clean of punctuation.
pub fn path_token(w: &str) -> (String, bool) {
    let w = w.trim_matches(['"', '\'', '`', '.', ',', ';', ':', '!', '?', '(', ')', '[', ']', '{', '}']);
    if w.is_empty() {
        return (String::new(), false);
    }
    if w == "~" || w.starts_with("~/") || w.starts_with('/') || w.starts_with("./") || w.starts_with("../") {
        return (w.to_string(), true);
    }
    (String::new(), false)
}

/// Returns the file system paths written in `text`, in order.
pub fn paths_in(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in text.split_whitespace() {
        let (p, ok) = path_token(f);
        if ok && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// Reports whether a path (as written, ~ expanded) is on disk.
pub fn host_exists(p: &str) -> bool {
    Path::new(&expand_path(p)).exists()
}

/// Reports whether a path (as written, ~ expanded) is a folder.
pub fn host_dir(p: &str) -> bool {
    std::fs::metadata(expand_path(p)).map(|m| m.is_dir()).unwrap_or(false)
}

/// Joins the lines of a command's output into one readable line.
pub fn one_line(s: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for ln in s.split('\n') {
        let t = ln.trim();
        if !t.is_empty() {
            parts.push(t);
        }
    }
    let mut out = parts.join("; ");
    if out.chars().count() > 400 {
        out = out.chars().take(400).collect::<String>() + "…";
    }
    out
}

/// The first non-empty line of a command's output.
pub fn first_line(s: &str) -> String {
    for ln in s.split('\n') {
        let t = ln.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    String::new()
}

/// Turns a find listing into the file names it reported.
pub fn base_names(out: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for ln in out.split('\n') {
        let t = ln.trim();
        if t.is_empty() {
            continue;
        }
        names.push(crate::terminalops::go_base_name(t));
    }
    uniq_strings(names)
}

/// Go's `fmt.Sprintf` of a string slice (`%v`: `[1 2]`).
pub(crate) fn go_slice(v: &[i32]) -> String {
    format!(
        "[{}]",
        v.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(" ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_shell_command_parses_the_named_command_line() {
        let cases = [
            ("run the command echo hello world > /root/greeting.txt", "echo hello world > /root/greeting.txt"),
            ("run command ls -la", "ls -la"),
            ("execute the command ls /root", "ls /root"),
            ("execute ls -la", "ls -la"),
            ("run /root/hello.sh", "/root/hello.sh"),
            ("run echo hi > /tmp/x", "echo hi > /tmp/x"),
            ("type ls in the terminal", "ls"),
            ("type echo hello in the terminal and press enter", "echo hello"),
            ("run the command ls in the terminal", "ls"),
            ("run the browser", ""),
            ("open a terminal", ""),
            ("run the calculator", ""),
            ("open a terminal and run /root/hello.sh", ""),
            ("count the .txt files in /root/samples", ""),
        ];
        for (text, want) in cases {
            assert_eq!(explicit_shell_command(text), want, "explicit_shell_command({text:?})");
        }
    }

    #[test]
    fn redirect_target_reads_the_file_a_command_writes() {
        for (cmd, want) in [
            ("echo hello world > /root/greeting.txt", "/root/greeting.txt"),
            ("echo hi >> /tmp/log.txt", "/tmp/log.txt"),
            ("ls -la", ""),
            ("echo hi 2>&1", ""),
        ] {
            assert_eq!(redirect_target(cmd), want, "redirect_target({cmd:?})");
        }
    }

    #[test]
    fn is_shell_verb_program_reads_the_go_table() {
        for w in ["ping", "grep", "git", "df", "htop", "apt-get", "python3", "tar", "which", "zsh"] {
            assert!(is_shell_verb_program(w), "{w:?} is a shell verb program");
        }
        for w in ["open", "show", "firefox", "go", "the", "PING", ""] {
            assert!(!is_shell_verb_program(w), "{w:?} is not a shell verb program");
        }
        // The table is Go's `shellVerbPrograms` verbatim (115 entries).
        assert_eq!(SHELL_VERB_PROGRAMS.len(), 115);
    }

    #[test]
    fn verb_command_line_adds_a_ping_count() {
        assert_eq!(verb_command_line("ping 9.9.9.9"), "ping -c 4 9.9.9.9");
        assert_eq!(verb_command_line("ping -c 2 9.9.9.9"), "ping -c 2 9.9.9.9");
        assert_eq!(verb_command_line("grep asdf"), "grep asdf");
        assert_eq!(verb_command_line("git status"), "git status");
        assert_eq!(verb_command_line("which tab is active?"), "");
        assert_eq!(verb_command_line("unzip it"), "");
        assert_eq!(verb_command_line("open a terminal"), "");
        assert_eq!(verb_command_line("find and replace draft with final"), "");
        assert_eq!(verb_command_line("ping 9.9.9.9 in the terminal"), "ping -c 4 9.9.9.9");
    }

    #[test]
    fn verb_needs_interrupt_for_commands_waiting_on_stdin() {
        assert!(verb_needs_interrupt("grep asdf"));
        assert!(!verb_needs_interrupt("grep asdf file.txt"));
        assert!(verb_needs_interrupt("cat"));
        assert!(!verb_needs_interrupt("cat /etc/hostname"));
        assert!(!verb_needs_interrupt("ls -la"));
        assert!(verb_needs_interrupt("wc"));
        assert!(!verb_needs_interrupt("tail -f ./log"));
    }

    #[test]
    fn path_helpers_match_go() {
        assert_eq!(path_token("/root/a.txt").0, "/root/a.txt");
        assert_eq!(path_token("~/x").0, "~/x");
        // Go's strings.Trim strips a leading "." / ".." (both are in the
        // cutset), so a relative path comes back from the root.
        assert_eq!(path_token("./x").0, "/x");
        assert_eq!(path_token("../x").0, "/x");
        assert!(!path_token("hello").1);
        assert_eq!(path_token("'/root/a.txt',").0, "/root/a.txt");
        assert_eq!(paths_in("rename /a/x.txt to /b/y.txt"), vec!["/a/x.txt", "/b/y.txt"]);
        assert_eq!(one_line("  a \n\n  b \n"), "a; b");
        assert_eq!(first_line(" \n\n first \n second"), "first");
        assert_eq!(base_names("/a/x.txt\n/b/y.txt\n/a/x.txt\n"), vec!["x.txt", "y.txt"]);
        assert_eq!(split_to(" /a/x to /b/y "), Some(("/a/x".into(), "/b/y".into())));
        assert_eq!(split_to(" no separator "), None);
    }

    #[test]
    fn shell_question_op_answers_pwd_and_disk_space() {
        let op = shell_question_op("show the current directory").unwrap();
        assert_eq!(op.cmd, "pwd");
        assert_eq!(op.what, "asking the terminal where it is");
        assert_eq!((op.message.unwrap())("/root\n"), "the terminal is in /root");
        let op = shell_question_op("how much disk space is free").unwrap();
        assert_eq!(op.cmd, "df -h /");
        assert_eq!((op.message.unwrap())("Filesystem Size Used\n/dev/sda1 10G\n"), "disk space free: Filesystem Size Used; /dev/sda1 10G");
        assert!(shell_question_op("open a terminal").is_none());
    }

    #[test]
    fn count_and_find_pattern_parsing() {
        assert_eq!(find_pattern("all .txt files in /root/docs", "/root/docs"), "*.txt");
        assert_eq!(find_pattern(" *.go in /root/src", "/root/src"), "*.go");
        assert_eq!(find_pattern(" config.json in /r", "/r"), "config.json");
        assert_eq!(find_pattern(" something in /r", "/r"), "*");
        assert_eq!(search_term("for banana in /root/fruits.txt", "for banana in /root/fruits.txt", "/root/fruits.txt"), "banana");
        assert_eq!(search_term("the text ERROR in /root/app.log", "the text error in /root/app.log", "/root/app.log"), "ERROR");
    }
}

#[cfg(test)]
mod tests_shell_ops {
    use super::*;

    fn test_space() -> Arc<Space> {
        static SPACE: std::sync::OnceLock<Arc<Space>> = std::sync::OnceLock::new();
        SPACE
            .get_or_init(|| {
                Space::new_space(None, "1920x1080", default_config()).expect("test space")
            })
            .clone()
    }

    fn shell_op_for(req: &str) -> ShellOpMatch {
        let r = Runner::new(RunnerDeps {
            space: Some(test_space()),
            request: req.to_string(),
            ..Default::default()
        });
        r.shell_op_for_request(req)
    }

    /// Port of `TestShellOpForRequest` (the parser table; the end-to-end
    /// typed-in-the-terminal cases need the fake-desktop harness and are run
    /// by the integration tests).
    #[test]
    fn shell_op_for_request_table() {
        let dir = std::env::temp_dir().join(format!("th-shellop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_string_lossy().into_owned();
        let src = format!("{d}/oldname.txt");
        let dst = format!("{d}/newname.txt");
        let keep = format!("{d}/keep.txt");
        let backup = format!("{d}/backup");
        let samples = format!("{d}/samples");
        let docs = format!("{d}/docs");
        let greet = format!("{d}/greeting.txt");
        std::fs::write(&src, b"data\n").unwrap();
        std::fs::write(&keep, b"keep\n").unwrap();
        std::fs::create_dir_all(&backup).unwrap();
        std::fs::create_dir_all(&samples).unwrap();
        for n in ["a.txt", "b.txt", "c.md"] {
            std::fs::write(format!("{samples}/{n}"), b"x").unwrap();
        }
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(format!("{docs}/plan.txt"), b"x").unwrap();
        std::fs::write(format!("{docs}/photo.png"), b"x").unwrap();
        std::fs::write(&greet, b"hello world\n").unwrap();

        let nest = format!("{d}/nest/a/b/c");
        let cases: Vec<(String, String)> = vec![
            (format!("rename the file {src} to {dst}"), "mv -- ".to_string()),
            (format!("delete the file {keep}"), "rm -f -- ".to_string()),
            (format!("delete the folder {samples} and everything in it"), "rm -rf -- ".to_string()),
            (format!("copy {keep} to {backup}/"), "mkdir -p -- ".to_string()),
            (format!("copy {keep} to {backup}/"), "cp -r -- ".to_string()),
            (format!("move {keep} to {samples}/"), "mv -- ".to_string()),
            (format!("count the .txt files in {samples}"), "-name '*.txt' | wc -l".to_string()),
            (format!("count the lines in {greet}"), "wc -l < ".to_string()),
            (format!("find all .txt files in {docs}"), "-type f -name '*.txt'".to_string()),
            (format!("show me the contents of {greet}"), "cat -- ".to_string()),
            (format!("read {greet} back to me"), "cat -- ".to_string()),
            (format!("compress the folder {samples} into {d}/samples.tar.gz"), "tar -czf ".to_string()),
            (
                format!("write the text hello world into {greet}"),
                "printf '%s\\n' 'hello world' > ".to_string(),
            ),
            (
                format!("create the folder {nest}"),
                format!("mkdir -p -- '{nest}'"),
            ),
            ("show the current directory".to_string(), "pwd".to_string()),
            ("tell me how much disk space is free".to_string(), "df -h /".to_string()),
        ];
        for (req, want) in &cases {
            let (op, why) = shell_op_for(req);
            assert!(why.is_empty(), "{req:?}: unexpected refusal: {why}");
            let op = op.unwrap_or_else(|| panic!("{req:?} → no shell op"));
            assert!(
                op.cmd.contains(want.as_str()),
                "{req:?} → cmd {:?}, want it to contain {want:?}",
                op.cmd
            );
        }
        // Not shell operations: the file manager's or a program's own.
        for req in [
            "open a terminal",
            "open the Downloads folder in the file manager",
            "create a new folder called reports",
            "rename the folder drafts to finals",
            "delete the file junk.txt",
            "go to /etc in the file manager",
            "move the terminal window 300 pixels to the right",
            "open /root/todo.txt in the text editor",
        ] {
            let (op, why) = shell_op_for(req);
            assert!(
                op.is_none() && why.is_empty(),
                "{req:?} → op {:?} why {why:?}, want none (not a terminal job)",
                op.map(|o| o.cmd)
            );
        }
        // A missing file to delete is refused with a clear reason, not typed.
        let missing = format!("{d}/missing.txt");
        let req = format!("delete the file {missing}");
        let (op, why) = shell_op_for(&req);
        assert!(
            op.is_none() && why.contains("not there"),
            "deleting a missing file → op {:?} why {why:?}, want a clear refusal",
            op.map(|o| o.cmd)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The wd2_fixes_test.go cases of the terminal command helpers.
#[cfg(test)]
mod wd2_terminalcmd_tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("th-wd2-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("temp dir");
        d
    }

    /// The search term is kept as written: grep is case-sensitive.
    ///
    /// Go: `TestSearchTermKeepsCase` (wd2_fixes_test.go).
    #[test]
    fn search_term_keeps_case() {
        let rest = "ERROR in /root/office/logs/app.log";
        let low = rest.to_lowercase();
        assert_eq!(search_term(rest, &low, "/root/office/logs/app.log"), "ERROR");
        assert_eq!(
            search_term("for banana in /root/fruits.txt", "for banana in /root/fruits.txt", "/root/fruits.txt"),
            "banana"
        );
    }

    /// A grep that matches nothing (exit 1) is an honest answer, not a failed
    /// command, and the term keeps its case.
    ///
    /// Go: `TestGrepNoMatchIsNotAFailedCommand` (wd2_fixes_test.go).
    #[test]
    fn grep_no_match_is_not_a_failed_command() {
        let dir = temp_dir("grep");
        let f = dir.join("app.log");
        std::fs::write(&f, "INFO start\n").expect("write");
        let fs = f.to_string_lossy().into_owned();
        let (op, why) = find_op(&format!("grep ERROR in {fs}"), &[fs.clone()]);
        assert!(why.is_empty(), "findOp why = {why:?}");
        let op = op.expect("findOp");
        assert!(
            op.cmd.contains("|| [ $? -eq 1 ]"),
            "grep command {:?} does not turn exit 1 (no match) into an honest answer",
            op.cmd
        );
        assert!(op.cmd.contains("'ERROR'"), "grep command {:?} does not keep the search term's case", op.cmd);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ---- End-to-end tests on the fake desktop (port of terminalcmd_test.go) -----

#[cfg(test)]
mod tests_end_to_end {
    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::*;
    use crate::apps::terminalfs::test_harness::*;
    use crate::apps::terminalfs::terminal_text_lines;

    /// A fake desktop with a monospace test font (Go's `newFakeFSDesktop`).
    fn desktop(home: &str) -> Arc<Mutex<FakeFsDesktop>> {
        FakeFsDesktop::new(
            home,
            TextDrawer::new().expect("a monospace test font (DejaVuSansMono or LiberationMono)"),
        )
    }

    /// Locks the fake desktop for one short access.
    fn with_d<T>(d: &Arc<Mutex<FakeFsDesktop>>, f: impl FnOnce(&mut FakeFsDesktop) -> T) -> T {
        let mut g = d.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut g)
    }

    /// Runs one request and asserts the episode completed.
    fn run_ok(r: &mut Runner, rep: &FakeReporter) {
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
    }

    /// Runs one request and asserts the episode was reported broken.
    fn run_broken(r: &mut Runner, rep: &FakeReporter) {
        let _ = r.run(&Ctx::background());
        assert_eq!(
            r.episode().outcome,
            STATUS_BROKEN,
            "outcome = {:?}, want broken ({})",
            r.episode().outcome,
            rep.detail()
        );
    }

    /// Runs `request` on a terminal already open in `home` and asserts it
    /// completed.
    fn run_in_terminal(d: &Arc<Mutex<FakeFsDesktop>>, s: &Arc<Space>, request: &str, prefer: bool) -> String {
        let (mut r, rep) = runner(d, s, request, prefer);
        run_ok(&mut r, &rep);
        rep.detail()
    }

    /// Port of `TestTerminalRunExplicitCommandWritesFile`.
    #[test]
    fn terminal_run_explicit_command_writes_file() {
        let home = TempDir::short();
        let greet = home.join("greeting.txt");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let req = format!("run the command echo hello world > {greet}");
        let detail = run_in_terminal(&d, &s, &req, false);
        let b = std::fs::read_to_string(&greet)
            .unwrap_or_else(|e| panic!("greeting.txt: {e}"));
        assert!(b.contains("hello world"), "greeting.txt = {b:?}; want hello world");
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(
            typed.contains(&format!("echo hello world > {greet}")),
            "the command was not typed in the terminal: {typed:?}"
        );
        assert!(detail.contains("ran echo hello world"), "detail = {detail:?}");
    }

    /// Port of `TestTerminalRunExplicitCommandFailsWhenRedirectionFails`: the
    /// redirection target is a directory, so the command cannot write it and is
    /// reported broken — never as done with the file "there".
    #[test]
    fn terminal_run_explicit_command_fails_when_redirection_fails() {
        let home = TempDir::short();
        let greet = home.join("greeting.txt");
        std::fs::create_dir_all(&greet).expect("mkdir greeting.txt");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let req = format!("run the command echo hi > {greet}");
        let (mut r, rep) = runner(&d, &s, &req, false);
        run_broken(&mut r, &rep);
    }

    /// Port of `TestTerminalRenameFile`.
    #[test]
    fn terminal_rename_file() {
        let home = TempDir::short();
        let oldname = home.join("oldname.txt");
        let newname = home.join("newname.txt");
        std::fs::write(&oldname, b"data\n").expect("write oldname.txt");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let req = format!("rename the file {oldname} to {newname}");
        let _detail = run_in_terminal(&d, &s, &req, false);
        assert!(Path::new(&newname).exists(), "newname.txt was not made");
        assert!(!Path::new(&oldname).exists(), "oldname.txt is still there");
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(typed.contains("mv -- "), "mv was not typed in the terminal: {typed:?}");
    }

    /// Port of `TestTerminalDeleteFile`.
    #[test]
    fn terminal_delete_file() {
        let home = TempDir::short();
        let junk = home.join("junk.txt");
        std::fs::write(&junk, b"junk\n").expect("write junk.txt");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let req = format!("delete the file {junk}");
        let _detail = run_in_terminal(&d, &s, &req, false);
        assert!(!Path::new(&junk).exists(), "junk.txt is still there");
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(typed.contains("rm -f -- "), "rm was not typed in the terminal: {typed:?}");
        // Deleting a file that is not there is refused before typing anything.
        with_d(&d, |d| d.typed.clear());
        let (mut r2, rep2) = runner(&d, &s, &req, false);
        run_broken(&mut r2, &rep2);
        let typed = with_d(&d, |d| d.typed.clone());
        assert!(typed.is_empty(), "nothing should have been typed: {typed:?}");
        assert!(rep2.detail().contains("not there"), "detail = {:?}", rep2.detail());
    }

    /// Port of `TestTerminalDeleteFolderTree`.
    #[test]
    fn terminal_delete_folder_tree() {
        let home = TempDir::short();
        let drafts = home.join("drafts");
        std::fs::create_dir_all(&drafts).expect("mkdir drafts");
        std::fs::write(format!("{drafts}/x.txt"), b"x").expect("write x.txt");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let req = format!("delete the folder {drafts} and everything in it");
        let _detail = run_in_terminal(&d, &s, &req, false);
        assert!(!Path::new(&drafts).exists(), "drafts is still there");
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(typed.contains("rm -rf -- "), "rm -rf was not typed in the terminal: {typed:?}");
    }

    /// Port of `TestTerminalCopyFileCreatesDestination`.
    #[test]
    fn terminal_copy_file_creates_destination() {
        let home = TempDir::short();
        let keep = home.join("keep.txt");
        std::fs::write(&keep, b"keep\n").expect("write keep.txt");
        let backup = home.join("backup");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let req = format!("copy {keep} to {backup}/");
        let _detail = run_in_terminal(&d, &s, &req, false);
        let b = std::fs::read_to_string(format!("{backup}/keep.txt"))
            .unwrap_or_else(|e| panic!("backup/keep.txt: {e}"));
        assert!(b.contains("keep"), "backup/keep.txt = {b:?}");
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(
            typed.contains("mkdir -p -- ") && typed.contains("cp -r -- "),
            "the copy was not typed in the terminal: {typed:?}"
        );
    }

    /// Port of `TestTerminalMoveFile`.
    #[test]
    fn terminal_move_file() {
        let home = TempDir::short();
        let src = home.join("a.txt");
        let docs = home.join("docs");
        std::fs::create_dir_all(&docs).expect("mkdir docs");
        std::fs::write(&src, b"data\n").expect("write a.txt");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let req = format!("move {src} to {docs}/");
        let _detail = run_in_terminal(&d, &s, &req, false);
        assert!(Path::new(&format!("{docs}/a.txt")).exists(), "docs/a.txt was not made");
        assert!(!Path::new(&src).exists(), "a.txt is still in the home folder");
    }

    /// Port of `TestTerminalCountTxtFiles`.
    #[test]
    fn terminal_count_txt_files() {
        let home = TempDir::short();
        let samples = home.join("samples");
        std::fs::create_dir_all(&samples).expect("mkdir samples");
        for n in ["a.txt", "b.txt", "c.md"] {
            std::fs::write(format!("{samples}/{n}"), b"x").expect("write sample");
        }
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let detail = run_in_terminal(&d, &s, &format!("count the .txt files in {samples}"), true);
        assert!(detail.contains("2 .txt files"), "detail = {detail:?}, want the count 2 read and reported");
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(
            typed.contains("-name '*.txt' | wc -l"),
            "the count command was not typed in the terminal: {typed:?}"
        );
    }

    /// Port of `TestTerminalCountLines`.
    #[test]
    fn terminal_count_lines() {
        let home = TempDir::short();
        let f = home.join("countme.txt");
        std::fs::write(&f, b"one\ntwo\nthree\nfour\nfive\n").expect("write countme.txt");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let detail = run_in_terminal(&d, &s, &format!("count the lines in {f}"), true);
        assert!(detail.contains("5 lines"), "detail = {detail:?}, want 5 lines");
    }

    /// Port of `TestTerminalFindTxtFiles`.
    #[test]
    fn terminal_find_txt_files() {
        let home = TempDir::short();
        let docs = home.join("docs");
        std::fs::create_dir_all(&docs).expect("mkdir docs");
        for n in ["plan.txt", "budget.txt", "photo.png"] {
            std::fs::write(format!("{docs}/{n}"), b"x").expect("write");
        }
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let detail = run_in_terminal(&d, &s, &format!("find all .txt files in {docs}"), false);
        for want in ["plan.txt", "budget.txt"] {
            assert!(detail.contains(want), "detail {detail:?} lacks {want}");
        }
        assert!(!detail.contains("photo.png"), "detail {detail:?} should not list photo.png");
    }

    /// Port of `TestTerminalGrepFile`.
    #[test]
    fn terminal_grep_file() {
        let home = TempDir::short();
        let fruits = home.join("fruits.txt");
        std::fs::write(&fruits, b"apple\nbanana\ncherry\n").expect("write fruits.txt");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let detail = run_in_terminal(&d, &s, &format!("search for banana in {fruits}"), false);
        assert!(detail.contains("banana"), "detail = {detail:?}, want the match reported");
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(
            typed.contains("grep -n -- 'banana'") && typed.contains(&fruits),
            "grep was not typed in the terminal: {typed:?}"
        );
    }

    /// Port of `TestTerminalReadFileShowsContents`.
    #[test]
    fn terminal_read_file_shows_contents() {
        let home = TempDir::short();
        let greet = home.join("greeting.txt");
        std::fs::write(&greet, b"hello world\n").expect("write greeting.txt");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let detail = run_in_terminal(&d, &s, &format!("show me the contents of {greet}"), false);
        assert!(detail.contains("hello world"), "detail = {detail:?}, want the file's text read off the terminal");
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(
            typed.contains(&format!("cat -- {}", shell_quote(&greet))),
            "cat was not typed in the terminal: {typed:?}"
        );
    }

    /// Port of `TestTerminalWriteTextIntoFile`.
    #[test]
    fn terminal_write_text_into_file() {
        let home = TempDir::short();
        let hello = home.join("hello.txt");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let _detail = run_in_terminal(&d, &s, &format!("write the text hello world into {hello}"), true);
        let b = std::fs::read_to_string(&hello).unwrap_or_else(|e| panic!("hello.txt: {e}"));
        assert!(b.contains("hello world"), "hello.txt = {b:?}");
    }

    /// Port of `TestTerminalCompressFolder`.
    #[test]
    fn terminal_compress_folder() {
        let home = TempDir::short();
        let samples = home.join("samples");
        std::fs::create_dir_all(&samples).expect("mkdir samples");
        std::fs::write(format!("{samples}/f.txt"), b"x").expect("write f.txt");
        let tgz = home.join("samples.tar.gz");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let _detail = run_in_terminal(&d, &s, &format!("compress the folder {samples} into {tgz}"), false);
        assert!(Path::new(&tgz).exists(), "samples.tar.gz was not made");
    }

    /// Port of `TestTerminalPwdAndDiskFree`.
    #[test]
    fn terminal_pwd_and_disk_free() {
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let detail = run_in_terminal(&d, &s, "show the current directory", false);
        assert!(detail.contains(&home.s()), "detail = {detail:?}, want the terminal's folder");
    }

    // ---- mkdir in the terminal: the name and the place ------------------------

    /// Port of `TestTerminalCreateFolderNameAndHome`.
    #[test]
    fn terminal_create_folder_name_and_home() {
        let home = TempDir::short();
        let _guard = set_home(&home.s());
        let s = new_test_space();
        let d = desktop(&home.s());
        // The terminal runs in a folder the user is not in: the folder is asked
        // for "in your home folder", so it must land in the home folder.
        let app_base = TempDir::short();
        let app_dir = app_base.join("app");
        std::fs::create_dir_all(&app_dir).expect("mkdir app");
        with_d(&d, |d| d.open_terminal(&app_dir));
        let detail = run_in_terminal(&d, &s, "create a folder called work in your home folder", true);
        assert!(
            Path::new(&home.join("work")).is_dir(),
            "the folder work was not made in the home folder {}: {detail}",
            home.s()
        );
        assert!(
            !Path::new(&app_dir).join("work").exists(),
            "the folder work was made in the terminal's folder instead of the home folder"
        );
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(
            !typed.contains("work in your home folder"),
            "the whole phrase was used as the folder name: {typed:?}"
        );
        assert!(
            typed.contains(&format!("mkdir -p -- {}", shell_quote(&home.join("work")))),
            "mkdir did not name the real target: {typed:?}"
        );
    }

    /// Port of `TestTerminalCreateFolderNameAndPath`.
    #[test]
    fn terminal_create_folder_name_and_path() {
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let sub = home.join("sub");
        let _detail = run_in_terminal(&d, &s, &format!("create a folder called work in {sub}"), true);
        assert!(
            Path::new(&format!("{sub}/work")).is_dir(),
            "the folder work was not made in {sub}"
        );
    }

    /// Port of `TestTerminalCreateFolderByPath`.
    #[test]
    fn terminal_create_folder_by_path() {
        let home = TempDir::short();
        let nest = format!("{}/nest/a/b/c", home.s());
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let _detail = run_in_terminal(&d, &s, &format!("create the folder {nest}"), false);
        assert!(Path::new(&nest).is_dir(), "the nested folder was not made");
    }

    /// Port of `TestTerminalCreateFolderInShellCwdAsksTheShell`.
    #[test]
    fn terminal_create_folder_in_shell_cwd_asks_the_shell() {
        let home = TempDir::short();
        let work = home.join("projects");
        std::fs::create_dir_all(&work).expect("mkdir projects");
        let s = new_test_space();
        let d = desktop(&home.s());
        // the shell is in projects, not in home
        with_d(&d, |d| d.open_terminal(&work));
        let _detail = run_in_terminal(&d, &s, "create a folder called notes in the terminal", true);
        assert!(
            Path::new(&format!("{work}/notes")).is_dir(),
            "notes was not made in the terminal's folder {work}"
        );
    }

    // ---- "list the files there" and "list all directories" --------------------

    /// Port of `TestTerminalListUsesTheShellsFolderNotStaleMemory`.
    #[test]
    fn terminal_list_uses_the_shells_folder_not_stale_memory() {
        let home = TempDir::short();
        let work = home.join("samples");
        let other = home.join("downloads");
        for dir in [&work, &other] {
            std::fs::create_dir_all(dir).expect("mkdir");
        }
        std::fs::write(format!("{work}/note.txt"), b"x").expect("write note.txt");
        std::fs::write(format!("{other}/alpha.txt"), b"x").expect("write alpha.txt");
        let s = new_test_space();
        // What an earlier task left in memory: another folder.
        s.memory().set_fact(
            "terminal.cwd",
            "folder",
            serde_json::json!(other),
            0.95,
            "action",
            Duration::from_secs(60),
        );
        let d = desktop(&home.s());
        // the shell is really in samples
        with_d(&d, |d| d.open_terminal(&work));
        let detail = run_in_terminal(&d, &s, "list the files there", true);
        assert!(
            detail.contains("note.txt"),
            "detail = {detail:?}, want the shell's folder (note.txt), not the stale one"
        );
        assert!(
            !detail.contains("alpha.txt"),
            "detail = {detail:?} listed the stale memory folder instead of the shell's"
        );
    }

    // ---- Reading the terminal's prompt when lines sit close together ----------

    /// Port of `TestTerminalTextLinesAClosePullOfLines`: a terminal's lines can
    /// be close enough to merge into one band (reading it gives a jumble), and
    /// its scrollbar runs down the right edge (making every row look inked).
    /// The lines are still cut apart and the prompt is still recognized.
    #[test]
    fn terminal_text_lines_a_close_pull_of_lines() {
        let Some(drawer) = TextDrawer::new() else {
            eprintln!("skipped: no monospace test font");
            return;
        };
        let (w, h) = (900i32, 400i32);
        let mut img = Frame::new(w as u32, h as u32);
        fill_frame(&mut img, Rect::new(0, 0, w, h), [24, 24, 24, 255]);
        // the scrollbar down the right edge
        fill_frame(&mut img, Rect::new(w - 12, 0, w, h), [110, 110, 110, 255]);
        let ink = [232, 232, 232, 255];
        drawer.draw(&mut img, 8, 40, "root@host:/app# cd '/root/samples' && pwd", ink);
        drawer.draw(&mut img, 8, 57, "/root/samples", ink); // 17 px below the line above
        drawer.draw(&mut img, 8, 74, "root@host:/root/samples#", ink); // and 17 px again: lines touch
        let s = new_test_space();
        let obs = s.new_observation(
            Some(Arc::new(img)),
            r#"{"windows":[]}"#,
            Point::new(0, 0),
            false,
            Duration::ZERO,
        );
        let r = Rect::new(0, 0, w, h);
        let px = Pixels::new(Arc::clone(&obs), "desktop.output");
        let bg = crate::probe::letters::line_background(&px, r);
        let bands = terminal_text_lines(&px, r, bg);
        assert_eq!(
            bands.len(),
            3,
            "terminal_text_lines = {} bands, want 3 (one per line): {:?}",
            bands.len(),
            bands
        );
        let term = X11Window { width: w, height: h, ..Default::default() };
        let lines = terminal_last_lines(&obs, &term, 3);
        let last = lines.last().cloned().unwrap_or_default();
        assert!(
            !lines.is_empty() && last.to_lowercase().contains("samples"),
            "last line = {last:?} (all {lines:?}), want the prompt naming the folder"
        );
        let (at, ok) = terminal_at_shell_prompt(&obs, &term);
        assert!(
            at && ok,
            "terminal_at_shell_prompt = ({at}, {ok}), want the prompt recognized (lines {lines:?})"
        );
    }
}

#[cfg(test)]
mod r5f_terminalcmd_tests {
    use super::*;

    /// Go `TestFindAndReplaceIsNotTheFindProgram` (r5f_workday3_test.go):
    /// "find and replace draft with final" is the text editor's own Find and
    /// Replace, not the `find` program.
    #[test]
    fn find_and_replace_is_not_the_find_program() {
        for text in [
            "find and replace draft with final",
            "search and replace draft with final",
            "replace all occurrences of draft with final",
            "find & replace draft with final",
        ] {
            assert_eq!(
                verb_command_line(text),
                "",
                "verbCommandLine({text:?}), want \"\" (the text editor's Find and Replace)"
            );
        }
        // A real command line still is one.
        assert_ne!(verb_command_line("find . -name '*.txt'"), "", "verbCommandLine(find . -name '*.txt')");
        assert_ne!(verb_command_line("grep ERROR /root/app.log"), "", "verbCommandLine(grep …)");
    }
}
