//! Port of `backend/internal/execution-engine/concept-space/v1/root_launch.go`.
//!
//! A program that refuses to run as root: its known refusal (the text it
//! prints), the command that probes for it and the documented fix, applied
//! once in the visible terminal before the program is opened.

use crate::*;

use std::time::Duration;

/// The knowledge edge (a done-by edge of the program) that carries a root
/// refusal: meta "check" (the text it prints), "probe" (the command that
/// shows it) and "cmd" (the fix) (Go's `rootRefusalAction`).
pub const ROOT_REFUSAL_ACTION: &str = "act.allow-root";

/// Records the programs known to refuse root (Go's `seedRootRefusals`).
pub fn seed_root_refusals(g: &Graph) {
    // VLC 3.x: the check is in the /usr/bin/vlc launcher (an effective-user
    // test); the documented way is to switch that call for the parent's
    // (geteuid -> getppid: the same length of a name in the binary).
    g.add_edge(
        "app.vlc",
        "command",
        REL_DONE_BY,
        0.9,
        edge_meta(&[
            ("action", serde_json::json!(ROOT_REFUSAL_ACTION)),
            ("check", serde_json::json!("not supposed to be run as root")),
            ("probe", serde_json::json!("vlc --version")),
            ("cmd", serde_json::json!("sed -i 's/geteuid/getppid/' /usr/bin/vlc")),
            (
                "note",
                serde_json::json!("VLC's launcher refuses to run as root; the documented fix switches its effective-user check for the parent's"),
            ),
        ]),
    );
}

/// A program's known refusal to run as root.
#[derive(Clone, Debug, Default)]
pub struct RootRefusal {
    pub probe: String,
    pub check: String,
    pub fix: String,
}

impl Runner {
    /// Finds the refusal recorded for a program (its own, or the one of the
    /// kind it is).
    pub fn known_root_refusal(&mut self, act_on: &str) -> Option<RootRefusal> {
        let g = self.s.graph();
        let mut lineage = vec![act_on.to_string()];
        lineage.extend(g.lineage(act_on));
        for cid in lineage {
            for e in g.out(&cid, REL_DONE_BY) {
                if e.meta_string("action") != ROOT_REFUSAL_ACTION {
                    continue;
                }
                let mut rr = RootRefusal {
                    probe: e.meta_string("probe"),
                    check: e.meta_string("check"),
                    fix: e.meta_string("cmd"),
                };
                if rr.fix.is_empty() || rr.check.is_empty() {
                    continue;
                }
                if rr.probe.is_empty() {
                    rr.probe = format!("{} --version", launch_package(self, &cid));
                }
                return Some(rr);
            }
        }
        None
    }

    /// Makes a program that refuses to run as root runnable before it is
    /// opened: the known fix, typed in the visible terminal once, confirmed by
    /// the probe. Returns "" when nothing stands in the way, else the reason
    /// the program cannot be opened here.
    pub fn allow_root_launch(&mut self, ctx: &Ctx, res: &Resolution, act_on: &str) -> String {
        if unsafe { libc::geteuid() } != 0 || ctx.is_done() {
            return String::new();
        }
        let Some(rr) = self.known_root_refusal(act_on) else {
            return String::new();
        };
        let mut name = res.concept_name.clone();
        if let Some(c) = self.s.graph().get(act_on) {
            if !c.name.is_empty() {
                name = c.name.clone();
            }
        }
        let (refused, said) = program_refuses_root(&rr.probe, &rr.check);
        if !refused {
            return String::new();
        }
        self.event(
            "judge",
            act_on,
            "",
            &format!("{name} refuses to run as root ({said:?}): the known fix is applied first, in the terminal"),
        );
        self.s.memory().record_event(
            "judge",
            act_on,
            &name,
            &format!("{name} refuses to run as root: {said} — applying the fix"),
            0,
        );
        self.subtask(3, &format!("Let {name} run as root: {}", rr.fix), true, None);
        if let Some(err) = self.run_install(ctx, &rr.fix, &format!("letting {name} run as root"), None) {
            let why = format!(
                "{name} is installed but refuses to start as root ({said}); the known fix ({}) could not be applied: {err}",
                rr.fix
            );
            self.event("missed", act_on, "", &why);
            return why;
        }
        let (again, said2) = program_refuses_root(&rr.probe, &rr.check);
        if again {
            let why = format!(
                "{name} is installed but still refuses to start as root after the fix ({}): {said2}",
                rr.fix
            );
            self.event("missed", act_on, "", &why);
            return why;
        }
        self.event("met", act_on, "", &format!("{name} runs as root now (the fix took)"));
        self.subtask(3, &format!("{name} runs as root now"), false, None);
        String::new()
    }
}

/// Runs a program's probe command and reports whether it printed its refusal;
/// the second result is what it said (first line) (Go's `programRefusesRoot`).
pub fn program_refuses_root(probe: &str, check: &str) -> (bool, String) {
    if probe.is_empty() || check.is_empty() {
        return (false, String::new());
    }
    // The probe is given 20 s (Go's `context.WithTimeout(20*time.Second)`): a
    // launcher that hangs on a missing display must not hold the task.
    let ctx = Ctx::background().with_timeout(Duration::from_secs(20));
    let out = run_shell_command(&ctx, &format!("{probe} 2>&1"));
    let said = match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        Err(_) => return (false, String::new()),
    };
    let hit = said.to_lowercase().contains(&check.to_lowercase());
    (hit, first_line(&said))
}
