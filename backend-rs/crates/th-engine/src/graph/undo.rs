//! Port of `backend/internal/execution-engine/concept-space/v1/undo.go`.
//!
//! Undo: taking the previous task back. Every action the engine performs
//! remembers what undo needs: what it was for, what it typed, which windows
//! were there before and after, and which window it acted on. "undo" (as a
//! follow-up) walks the previous task's actions backwards and performs each
//! one's inverse — a window opened is closed, one closed is reopened, a moved
//! window is moved back, a resized one is sized back, typed text is erased, a
//! maximized/shaded window is restored — through the same engine (each inverse
//! is resolved, acted and verified like any step).

use crate::*;
use regex::Regex;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use th_core::Ctx;
use std::time::Duration;

fn undo_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^\s*(please\s+)?(undo|revert|take (it|that|this) back|undo (it|that|this|the last (task|action|step|thing))|revert (it|that|this))\s*[.!]?\s*$")
            .expect("valid regex")
    })
}

/// Reports whether a request asks to take the previous task back.
pub fn is_undo(request: &str) -> bool {
    undo_re().is_match(request)
}

/// inverseStep is one undo step: what to do and why. A step is either a
/// request run through the engine (close the window that was opened, erase
/// typed text, move a window back) or a direct file-system inverse (remove a
/// file or folder the task made, rename an entry back).
#[derive(Clone, Debug, Default)]
pub struct InverseStep {
    pub request: String,
    pub why: String,
    /// Typed text to erase: backspaces pressed directly.
    pub erase: i32,
    /// A file or folder the task created: removed on undo.
    pub remove_path: String,
    /// file | folder
    pub remove_kind: String,
    /// A rename the task made: renamed back to rename_to.
    pub rename_from: String,
    pub rename_to: String,
}

impl Space {
    /// Derives the undo of a finished task from its episodes: the steps that
    /// succeeded, reversed, each with its inverse. `skipped` lists what the
    /// task did that cannot be taken back (a deleted file's content is not
    /// kept) so the report says so plainly instead of claiming it is undone.
    pub fn inverse_steps(&self, task_id: &str) -> (Vec<InverseStep>, Vec<String>) {
        let mut steps: Vec<InverseStep> = Vec::new();
        let mut skipped: Vec<String> = Vec::new();
        let eps: Vec<Episode> = {
            let st = self.lock_state();
            st.episodes
                .iter()
                .filter(|rec| rec.task_id == task_id)
                .filter_map(|rec| rec.detail.clone().and_then(|v| serde_json::from_value::<Episode>(v).ok()))
                .collect()
        };
        // The space keeps episodes newest first: walking forward reverses the
        // chain from its last step back to its first.
        for ep in &eps {
            if !ep.outcome.is_empty() && ep.outcome != STATUS_COMPLETED {
                continue; // a step that failed changed nothing to take back
            }
            // What the step changed on disk, last change first: created things
            // are removed, renames are renamed back, deletions are said
            // plainly.
            for ef in ep.effects.iter().rev() {
                match ef.op.as_str() {
                    "create" => {
                        let kind = if ef.kind.is_empty() { "file".to_string() } else { ef.kind.clone() };
                        steps.push(InverseStep {
                            remove_path: ef.path.clone(),
                            remove_kind: kind.clone(),
                            why: format!("removed the {} {} (the task created it)", kind, ef.path),
                            ..Default::default()
                        });
                    }
                    "rename" => {
                        steps.push(InverseStep {
                            rename_from: ef.to.clone(),
                            rename_to: ef.path.clone(),
                            why: format!("renamed {} back to {}", ef.to, ef.path),
                            ..Default::default()
                        });
                    }
                    "delete" => {
                        skipped.push(format!(
                            "{} was deleted and its content is not kept, so it cannot be restored",
                            ef.path
                        ));
                    }
                    _ => {}
                }
            }
            // A file-system step that did not record an effect: read what its
            // target named.
            if ep.effects.is_empty() {
                if let Some(target) = &ep.target {
                    match target.action_id.as_str() {
                        "act.create" => match self.created_path_of(target) {
                            Some((p, kind)) => steps.push(InverseStep {
                                remove_path: p.clone(),
                                remove_kind: kind.clone(),
                                why: format!("removed the {} {} (the task created it)", kind, p),
                                ..Default::default()
                            }),
                            None => skipped.push(format!("what {:?} created could not be found to remove it", ep.request)),
                        },
                        "act.delete" => skipped.push(format!(
                            "{:?} deleted a file, and a deleted file's content is not kept, so it cannot be restored",
                            ep.request
                        )),
                        "act.rename" => {
                            if let Some((from, to)) = self.renamed_paths_of(ep) {
                                steps.push(InverseStep {
                                    why: format!("renamed {} back to {}", to, from),
                                    rename_from: to,
                                    rename_to: from,
                                    ..Default::default()
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
            // Window and typing actions from the attempts, in reverse.
            for att in ep.attempts.iter().rev() {
                match att.goal.as_str() {
                    "act.create" | "act.rename" | "act.delete" => continue, // handled through the file-system effects above
                    _ => {}
                }
                if let Some(st) = inverse_of(ep, att) {
                    steps.push(st);
                }
            }
        }
        (steps, skipped)
    }

    /// Derives the path a create step made from its resolution and the folder
    /// the task was working in. The thing must be on disk.
    fn created_path_of(&self, res: &Resolution) -> Option<(String, String)> {
        let name = clean_entry_name(str_param(&res.params, "name"));
        if name.is_empty() {
            return None;
        }
        let mut dir = str_param(&res.params, "path");
        if dir.is_empty() {
            if let Some(f) = self.memory().get_fact("last.folder") {
                if let Some(p) = f.value.as_str() {
                    dir = p.to_string();
                }
            }
        }
        if dir.is_empty() {
            return None;
        }
        let p = Path::new(&expand_path(&dir)).join(&name);
        let meta = std::fs::metadata(&p).ok()?;
        let kind = if meta.is_dir() { "folder" } else { "file" };
        Some((p.to_string_lossy().into_owned(), kind.to_string()))
    }

    /// Derives the old and new paths of a rename step from its resolution and
    /// request.
    fn renamed_paths_of(&self, ep: &Episode) -> Option<(String, String)> {
        let target = ep.target.as_deref()?;
        let space = self.arc_opt()?;
        let r = Runner::new(RunnerDeps {
            space: Some(space),
            request: ep.request.clone(),
            no_sentinel: true,
            ..Default::default()
        });
        let (old_name, new_name) = r.rename_names(target);
        if old_name.is_empty() || new_name.is_empty() {
            return None;
        }
        let mut dir = r.fs_path(target);
        if dir.is_empty() {
            if let Some(f) = self.memory().get_fact("last.folder") {
                if let Some(p) = f.value.as_str() {
                    dir = p.to_string();
                }
            }
        }
        if dir.is_empty() {
            dir = home_dir();
        }
        let resolve = |n: &str| -> String {
            if Path::new(n).is_absolute() || n.starts_with("~/") {
                clean_path(&expand_path(n))
            } else {
                let base = Path::new(n).file_name().map(|x| x.to_string_lossy().into_owned()).unwrap_or_else(|| n.to_string());
                Path::new(&expand_path(&dir)).join(base).to_string_lossy().into_owned()
            }
        };
        let from = resolve(&old_name);
        let to = resolve(&new_name);
        if std::fs::metadata(&to).is_err() {
            return None;
        }
        Some((from, to))
    }
}

fn clean_path(p: &str) -> String {
    // Go filepath.Clean: lexical cleanup of the path.
    let path = PathBuf::from(p);
    let mut out = PathBuf::new();
    for comp in path.components() {
        use std::path::Component;
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out.to_string_lossy().into_owned()
}

/// inverseOf is the inverse of one successful action, or none.
fn inverse_of(ep: &Episode, att: &Attempt) -> Option<InverseStep> {
    if att.outcome != "met" {
        return None;
    }
    let name = match &ep.target {
        Some(t) => graph_name(t).unwrap_or_else(|| "window".to_string()),
        None => "window".to_string(),
    };
    match att.goal.as_str() {
        "act.open" | "act.run" => {
            let new_ones = diff_ids(&att.windows_after, &att.windows_before);
            if new_ones.is_empty() {
                return None;
            }
            Some(InverseStep {
                request: format!("close {} windows", name),
                why: format!("{} was opened ({} new window); close them", name, new_ones.len()),
                ..Default::default()
            })
        }
        "act.close" => Some(InverseStep {
            request: format!("open {}", name),
            why: format!("{} was closed; open it again", name),
            ..Default::default()
        }),
        "act.move" | "act.drag" => Some(InverseStep {
            request: format!("move {} back to {} {}", name, att.rect.x0, att.rect.y0),
            why: format!("{} was moved from ({},{}); move it back", name, att.rect.x0, att.rect.y0),
            ..Default::default()
        }),
        "act.resize" => Some(InverseStep {
            request: format!("resize {} back to {} by {}", name, att.rect.w(), att.rect.h()),
            why: format!("{} was resized from {}x{}; size it back", name, att.rect.w(), att.rect.h()),
            ..Default::default()
        }),
        "act.maximize" | "act.shade" => {
            let verb = att.goal.strip_prefix("act.").unwrap_or(&att.goal);
            if name == "window" {
                Some(InverseStep {
                    request: "restore the window".to_string(),
                    why: format!("the window was {}ed; restore it", verb),
                    ..Default::default()
                })
            } else {
                Some(InverseStep {
                    request: format!("restore the {}", name),
                    why: format!("{} was {}ed; restore it", name, verb),
                    ..Default::default()
                })
            }
        }
        "act.minimize" => Some(InverseStep {
            request: format!("open {}", name),
            why: format!("{} was minimized; show it again", name),
            ..Default::default()
        }),
        "act.type" => {
            let n = att.text.chars().count();
            if n == 0 {
                return None;
            }
            Some(InverseStep { why: format!("{:?} was typed; erase it", att.text), erase: n as i32, ..Default::default() })
        }
        _ => None,
    }
}

fn graph_name(res: &Resolution) -> Option<String> {
    // The concept's name is in the resolution already (ConceptName).
    if !res.concept_name.is_empty() {
        return Some(res.concept_name.clone());
    }
    None
}

fn diff_ids(after: &[u32], before: &[u32]) -> Vec<u32> {
    let mut seen = std::collections::HashSet::new();
    for id in before {
        seen.insert(*id);
    }
    after.iter().copied().filter(|id| !seen.contains(id)).collect()
}

/// undoPrevious takes the previous task back: its inverse steps are run in
/// order through the engine (each resolved, acted and verified), and the
/// report says what was taken back.
pub fn undo_previous(ctx: &Ctx, task: &Task, deps: &Dependencies, s: &Arc<Space>) -> anyhow::Result<()> {
    let (mut steps, mut skipped) = s.inverse_steps(&task.previous_task_id);
    if steps.is_empty() {
        if !skipped.is_empty() {
            anyhow::bail!("nothing to take back: {}", skipped.join("; "));
        }
        anyhow::bail!("nothing to take back: the previous task left no action that can be undone");
    }
    let chain = ChainReporter::new(deps.reporter.clone());
    let mut cdeps = deps.clone();
    cdeps.reporter = Some(chain.reporter());
    let mut done: Vec<String> = Vec::new();
    let total = steps.len();
    for (i, st) in steps.iter().enumerate() {
        if ctx.is_done() {
            anyhow::bail!("context canceled");
        }
        let what = if st.erase > 0 {
            format!("erase {} character(s)", st.erase)
        } else if !st.remove_path.is_empty() {
            st.why.clone()
        } else if !st.rename_from.is_empty() {
            st.why.clone()
        } else {
            st.request.clone()
        };
        chain.reporter().update_subtask(&task.id, 1, &format!("Undo {} of {}: {}", i + 1, total, what), true, None);
        if !st.remove_path.is_empty() {
            // A created file or folder is taken away directly: a folder that
            // still holds something else is not wiped.
            let res = if st.remove_kind == "folder" {
                std::fs::remove_dir(&st.remove_path)
            } else {
                std::fs::remove_file(&st.remove_path)
            };
            match res {
                Ok(()) => done.push(st.why.clone()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => done.push(st.why.clone()),
                Err(e) => skipped.push(format!("could not remove {}: {}", st.remove_path, e)),
            }
            continue;
        }
        if !st.rename_from.is_empty() {
            match std::fs::rename(&st.rename_from, &st.rename_to) {
                Ok(()) => done.push(st.why.clone()),
                Err(e) => skipped.push(format!("could not rename {} back to {}: {}", st.rename_from, st.rename_to, e)),
            }
            continue;
        }
        if st.erase > 0 {
            let nr = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: task.id.clone(),
                request: what.clone(),
                reporter: Some(chain.reporter()),
                actuator: Some(Arc::new(HostActuator::default()) as Arc<dyn Actuator>),
                no_sentinel: true,
                ..Default::default()
            });
            let mut k = 0;
            while k < st.erase && !ctx.is_done() {
                if let Some(a) = nr.deps.actuator.clone() {
                    let _ = a.tap_key(ctx, "backspace", None);
                }
                sleep_ctx(ctx, Duration::from_millis(40));
                k += 1;
            }
            done.push(st.why.clone());
            continue;
        }
        if let Err(err) = run_one_undo(ctx, task, &cdeps, s, &st.request, i + 1, total, &st.request) {
            chain.reporter().update_task_status(
                &task.id,
                STATUS_BROKEN,
                &format!("undid {}; then could not {} ({}): {}", done.join(", "), st.request, st.why, err),
            );
            return Err(err);
        }
        done.push(st.why.clone());
        sleep_ctx(ctx, Duration::from_millis(200));
    }
    let mut msg = format!("took back the previous task: {}", done.join("; "));
    if !skipped.is_empty() {
        msg.push_str(&format!("; could not undo: {}", skipped.join("; ")));
    }
    chain.reporter().update_task_status(&task.id, STATUS_COMPLETED, &msg);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_request_recognition() {
        for s in ["undo", "Undo.", "please undo", "revert", "take it back", "take that back", "undo the last task", "revert that"] {
            assert!(is_undo(s), "{:?} asks to undo", s);
        }
        for s in ["open the terminal", "undo everything now please", "remove that"] {
            assert!(!is_undo(s), "{:?} does not ask to undo", s);
        }
    }

    #[test]
    fn inverse_of_window_actions() {
        let ep = Episode {
            request: "open the terminal".into(),
            target: Some(Box::new(Resolution { concept_name: "terminal".into(), ..Default::default() })),
            ..Default::default()
        };
        let att = Attempt { goal: "act.open".into(), outcome: "met".into(), windows_before: vec![1], windows_after: vec![1, 2], ..Default::default() };
        let st = inverse_of(&ep, &att).expect("inverse of open");
        assert_eq!(st.request, "close terminal windows");
        assert!(st.why.contains("1 new window"));

        let att = Attempt { goal: "act.move".into(), outcome: "met".into(), rect: Rect::new(10, 20, 110, 220), ..Default::default() };
        let st = inverse_of(&ep, &att).expect("inverse of move");
        assert_eq!(st.request, "move terminal back to 10 20");

        let att = Attempt { goal: "act.close".into(), outcome: "missed".into(), ..Default::default() };
        assert!(inverse_of(&ep, &att).is_none(), "a failed attempt is not undone");

        let att = Attempt { goal: "act.type".into(), outcome: "met".into(), text: "ls".into(), ..Default::default() };
        let st = inverse_of(&ep, &att).expect("inverse of type");
        assert_eq!(st.erase, 2);
    }
    /// Reads a message and keeps what it states (Go's `applyRemember`).
    fn apply_remember(s: &Arc<Space>, text: &str) {
        let frame = parse_semantics(s.graph(), text);
        assert!(
            semantic_only_kind(&frame),
            "{text:?} is not a semantic-only message (kind {})",
            frame.kind
        );
        s.memory().apply_semantics(&frame, "t-remember", "");
    }

    /// The session of a wd-desktop task: the fake desktop's screen and windows
    /// and the actuator given (Go's `wdSession` in memory_recall_test.go).
    struct WdSess {
        d: Arc<crate::test_support::WdDesktop>,
        act: Arc<dyn Actuator>,
    }

    impl Session for WdSess {
        fn capture_screenshot(&self, _ctx: &Ctx) -> anyhow::Result<Arc<Frame>> {
            Ok(self.d.screen())
        }
        fn windows_json(&self, _ctx: &Ctx) -> anyhow::Result<String> {
            Ok(self.d.windows_json())
        }
        fn cursor_position(&self) -> (i32, i32) {
            (0, 0)
        }
        fn task_actuator(&self) -> Option<Arc<dyn Actuator>> {
            Some(self.act.clone())
        }
    }

    /// Runs a request on the fake window-manager desktop `d` (Go `runOnWD`).
    fn run_on_wd(
        s: &Arc<Space>,
        d: &Arc<crate::test_support::WdDesktop>,
        act: Arc<dyn Actuator>,
        request: &str,
    ) -> (Arc<crate::test_support::FakeReporter>, Runner) {
        let rep = crate::test_support::FakeReporter::new();
        let dcap = d.clone();
        let dwin = d.clone();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: format!("wd-{request}"),
            request: request.into(),
            reporter: Some(rep.clone()),
            actuator: Some(act),
            no_sentinel: true,
            capture: Some(Arc::new(move |_ctx: &Ctx| Ok(dcap.screen()))),
            windows: Some(Arc::new(move |_ctx: &Ctx| Ok(dwin.windows_json()))),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(120),
            ..Default::default()
        });
        let _ = r.run(&Ctx::background());
        (rep, r)
    }

    fn terminal_window(id: u32, rect: Rect, active: bool) -> crate::test_support::WdWin {
        crate::test_support::WdWin {
            id,
            title: "Terminal - root@host: ~".into(),
            class: "Xfce4-terminal".into(),
            instance: "xfce4-terminal".into(),
            rect,
            active,
            ..Default::default()
        }
    }

    fn calc_window(id: u32, rect: Rect, active: bool) -> crate::test_support::WdWin {
        crate::test_support::WdWin {
            id,
            title: "calculator".into(),
            class: "Galculator".into(),
            instance: "galculator".into(),
            rect,
            active,
            ..Default::default()
        }
    }

    /// "never close the terminal window" then "close all windows": the
    /// terminal is kept open, the other windows are still closed, and the
    /// report says so (Go `TestCloseAllKeepsConstrainedWindow`).
    #[test]
    fn close_all_keeps_constrained_window() {
        use crate::test_support::{WdActuator, WdDesktop};
        let d = WdDesktop::new();
        d.set_docks(vec![Rect::new(0, 1032, 1920, 1080)]);
        let term = d.add(terminal_window(201, Rect::new(100, 100, 800, 600), false));
        let calc = d.add(calc_window(202, Rect::new(900, 300, 1250, 700), true));
        let s = crate::test_support::new_test_space();
        apply_remember(&s, "never close the terminal window");

        assert!(
            s.memory().constraint_blocks("act.close", "desktop.terminal").is_some(),
            "constraint_blocks should forbid closing the terminal"
        );
        let act: Arc<dyn Actuator> = WdActuator::new(d.clone());
        let (rep, _r) = run_on_wd(&s, &d, act, "close all windows");
        assert_eq!(rep.status(), STATUS_COMPLETED, "status = {} ({})", rep.status(), rep.detail());
        assert!(
            d.by_id(term).is_some(),
            "the terminal was closed although a constraint protects it: {}",
            rep.detail()
        );
        assert!(
            d.by_id(calc).is_none(),
            "the calculator should have been closed (only the terminal is protected): {}",
            rep.detail()
        );
        assert!(
            rep.detail().contains("kept the terminal open"),
            "detail = {:?}, want it to say the terminal was kept open",
            rep.detail()
        );
    }

    /// With only the protected terminal open, "close all windows" leaves it
    /// and says why (Go `TestCloseAllWithOnlyProtectedTerminal`).
    #[test]
    fn close_all_with_only_protected_terminal() {
        use crate::test_support::{WdActuator, WdDesktop};
        let d = WdDesktop::new();
        let term = d.add(terminal_window(201, Rect::new(100, 100, 800, 600), true));
        let s = crate::test_support::new_test_space();
        apply_remember(&s, "never close the terminal window");

        let act: Arc<dyn Actuator> = WdActuator::new(d.clone());
        let (rep, _r) = run_on_wd(&s, &d, act, "close all windows");
        assert_eq!(rep.status(), STATUS_COMPLETED, "status = {} ({})", rep.status(), rep.detail());
        assert!(d.by_id(term).is_some(), "the terminal was closed: {}", rep.detail());
        assert!(
            rep.detail().contains("kept the terminal open")
                && rep.detail().contains("never close the terminal window"),
            "detail = {:?}, want it to say the terminal was kept and why",
            rep.detail()
        );
    }

    /// A protected window that covers another (a maximized terminal with a
    /// calculator behind it) must not swallow the window behind it (Go
    /// `TestCloseAllKeepsMaximizedProtectedWindowAndClosesBehind`).
    #[test]
    fn close_all_keeps_maximized_protected_window_and_closes_behind() {
        use crate::test_support::{WdActuator, WdDesktop};
        let d = WdDesktop::new();
        d.set_docks(vec![Rect::new(0, 1032, 1920, 1080)]);
        let term = d.add(crate::test_support::WdWin {
            maximized: true,
            ..terminal_window(301, Rect::new(0, 27, 1920, 1080), false)
        });
        let calc = d.add(calc_window(302, Rect::new(800, 300, 1150, 700), false));
        let s = crate::test_support::new_test_space();
        apply_remember(&s, "never close the terminal window");

        let act: Arc<dyn Actuator> = WdActuator::new(d.clone());
        let (rep, _r) = run_on_wd(&s, &d, act, "close all windows");
        assert_eq!(rep.status(), STATUS_COMPLETED, "status = {} ({})", rep.status(), rep.detail());
        assert!(
            d.by_id(term).is_some(),
            "the terminal was closed although a constraint protects it: {}",
            rep.detail()
        );
        assert!(
            d.by_id(calc).is_none(),
            "the calculator behind the protected terminal was not closed: {}",
            rep.detail()
        );
    }

    /// "undo that" after "open a terminal" closes the window the task opened:
    /// the attempt records the windows before and after the action, the
    /// inverse is "close terminal windows", and the window is really gone (Go
    /// `TestUndoClosesOpenedTerminal`).
    #[test]
    fn undo_closes_opened_terminal() {
        use crate::test_support::{WdDesktop, WdTermActuator};
        let d = WdDesktop::new();
        let s = crate::test_support::new_test_space();
        let act: Arc<dyn Actuator> = WdTermActuator::new(d.clone());
        let rep = crate::test_support::FakeReporter::new();
        let dcap = d.clone();
        let dwin = d.clone();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "open-1".into(),
            request: "open a terminal".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(Arc::new(move |_ctx: &Ctx| Ok(dcap.screen()))),
            windows: Some(Arc::new(move |_ctx: &Ctx| Ok(dwin.windows_json()))),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(30),
            ..Default::default()
        });
        if let Err(err) = r.run(&Ctx::background()) {
            panic!("open a terminal: {err}");
        }
        assert_eq!(rep.status(), STATUS_COMPLETED, "open status = {} ({})", rep.status(), rep.detail());
        assert_eq!(d.ids().len(), 1, "windows after open = {:?}", d.ids());
        let ep = r.episode().clone();
        assert!(!ep.attempts.is_empty(), "no attempt recorded: undo would have nothing to take back");
        let att = &ep.attempts[0];
        assert!(att.windows_before.is_empty(), "windows_before = {:?}, want none before the terminal opened", att.windows_before);
        assert_eq!(att.windows_after, vec![501], "windows_after = {:?}, want the terminal window 501", att.windows_after);
        let (steps, skipped) = s.inverse_steps("open-1");
        assert!(
            skipped.is_empty()
                && steps.len() == 1
                && steps[0].request.contains("close")
                && steps[0].request.to_lowercase().contains("terminal"),
            "inverse steps = {steps:?} skipped = {skipped:?}"
        );

        let undo_rep = crate::test_support::FakeReporter::new();
        let undo_task = Task {
            id: "undo-1".into(),
            message: "undo that".into(),
            previous_task_id: "open-1".into(),
            ..Default::default()
        };
        let deps = Dependencies {
            reporter: Some(undo_rep.clone()),
            session: Some(Arc::new(WdSess { d: d.clone(), act: act.clone() })),
            ..Default::default()
        };
        if let Err(err) = undo_previous(&Ctx::background(), &undo_task, &deps, &s) {
            panic!("undo: {err}");
        }
        assert_eq!(undo_rep.status(), STATUS_COMPLETED, "undo status = {} ({})", undo_rep.status(), undo_rep.detail());
        assert!(
            undo_rep.detail().contains("terminal"),
            "undo detail = {:?}, want it to say what was taken back",
            undo_rep.detail()
        );
        assert!(d.ids().is_empty(), "the terminal window is still open after undo: {:?}", d.ids());
    }

    /// An explicit "undo that" right after the action is done as asked even
    /// when a standing constraint would otherwise forbid it (Go
    /// `TestUndoIsNotBlockedByStandingConstraint`).
    #[test]
    fn undo_is_not_blocked_by_standing_constraint() {
        use crate::test_support::{WdDesktop, WdTermActuator};
        let d = WdDesktop::new();
        let s = crate::test_support::new_test_space();
        apply_remember(&s, "never close the terminal window");
        let act: Arc<dyn Actuator> = WdTermActuator::new(d.clone());
        let rep = crate::test_support::FakeReporter::new();
        let dcap = d.clone();
        let dwin = d.clone();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "open-2".into(),
            request: "open a terminal".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(Arc::new(move |_ctx: &Ctx| Ok(dcap.screen()))),
            windows: Some(Arc::new(move |_ctx: &Ctx| Ok(dwin.windows_json()))),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(30),
            ..Default::default()
        });
        if let Err(err) = r.run(&Ctx::background()) {
            panic!("open a terminal: {err}");
        }
        assert_eq!(d.ids().len(), 1, "windows after open = {:?}", d.ids());
        let undo_rep = crate::test_support::FakeReporter::new();
        let undo_task = Task {
            id: "undo-2".into(),
            message: "undo that".into(),
            previous_task_id: "open-2".into(),
            ..Default::default()
        };
        let deps = Dependencies {
            reporter: Some(undo_rep.clone()),
            session: Some(Arc::new(WdSess { d: d.clone(), act: act.clone() })),
            ..Default::default()
        };
        if let Err(err) = undo_previous(&Ctx::background(), &undo_task, &deps, &s) {
            panic!("undo: {err}");
        }
        assert!(
            undo_rep.status() == STATUS_COMPLETED && d.ids().is_empty(),
            "undo status={} detail={:?} windows={:?}",
            undo_rep.status(),
            undo_rep.detail(),
            d.ids()
        );
    }

    /// Nothing to undo is reported as such (no action was taken) (Go
    /// `TestUndoSaysNothingToTakeBack`).
    #[test]
    fn undo_says_nothing_to_take_back() {
        let s = crate::test_support::new_test_space();
        let rep = crate::test_support::FakeReporter::new();
        let task = Task {
            id: "undo-3".into(),
            message: "undo that".into(),
            previous_task_id: "no-such-task".into(),
            ..Default::default()
        };
        let deps = Dependencies { reporter: Some(rep), ..Default::default() };
        let err = undo_previous(&Ctx::background(), &task, &deps, &s)
            .expect_err("an undo with nothing to take back must fail");
        assert!(
            err.to_string().contains("nothing to take back"),
            "err = {err}, want nothing to take back"
        );
    }

}

/// Go: `compound_test.go` — undo of a multi-step chain on a fake file-system
/// desktop: the folder and file a chain made are removed in reverse order, a
/// chain with a terminal closes it too, and a deleted file's content is not
/// kept so undo says plainly it cannot be restored.
#[cfg(test)]
mod compound_undo_tests {
    use super::*;
    use crate::apps::terminalfs::test_harness::{
        set_home, FakeFsActuator, FakeFsDesktop, TempDir as HarnessTemp, TextDrawer,
    };
    use crate::test_support::{init_test_scale, new_test_space, FakeReporter};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    /// The session of a fake file-system desktop task: the desktop's screen and
    /// window list and its actuator (Go's `fsSession`).
    struct FsSess {
        d: Arc<Mutex<FakeFsDesktop>>,
    }

    impl Session for FsSess {
        fn capture_screenshot(&self, _ctx: &Ctx) -> anyhow::Result<Arc<Frame>> {
            let img = self.d.lock().unwrap_or_else(|e| e.into_inner()).screen();
            Ok(Arc::new(img))
        }
        fn windows_json(&self, _ctx: &Ctx) -> anyhow::Result<String> {
            Ok(self.d.lock().unwrap_or_else(|e| e.into_inner()).windows_json())
        }
        fn cursor_position(&self) -> (i32, i32) {
            (960, 540)
        }
        fn task_actuator(&self) -> Option<Arc<dyn Actuator>> {
            Some(Arc::new(FakeFsActuator { d: self.d.clone() }))
        }
        fn prepare_artifacts_dir(&self, _task_id: &str) -> anyhow::Result<String> {
            static N: AtomicUsize = AtomicUsize::new(0);
            let n = N.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!("fs-session-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir)?;
            Ok(dir.to_string_lossy().into_owned())
        }
    }

    /// Runs a task through the engine on a fake file-system desktop (Go's
    /// `runFSTask`): the task's error is ignored — the outcome is in the
    /// reporter.
    fn run_fs_task(
        s: &Arc<Space>,
        d: &Arc<Mutex<FakeFsDesktop>>,
        mut task: Task,
    ) -> Arc<FakeReporter> {
        init_test_scale();
        let rep = FakeReporter::new();
        set_default(Some(s.clone()));
        let deps = Dependencies {
            reporter: Some(rep.clone()),
            session: Some(Arc::new(FsSess { d: d.clone() })),
            ..Default::default()
        };
        let _ = Engine::new().run(&Ctx::background(), &mut task, &deps);
        s.stop_sentinel();
        s.stop_crash_watch();
        set_default(None);
        rep
    }

    /// A fake file-system desktop with a monospace test font, or `None` when
    /// the machine has none (Go's `newFakeFSDesktop`: it skips then).
    fn desktop(home: &str) -> Option<Arc<Mutex<FakeFsDesktop>>> {
        let draw = TextDrawer::new()?;
        Some(FakeFsDesktop::new(home, draw))
    }

    /// "undo that" after a chain that made a folder and a file removes both, in
    /// reverse order, and reports what it removed.
    ///
    /// Go: `TestUndoRemovesCreatedFolderAndFile` (compound_test.go).
    #[test]
    fn undo_removes_created_folder_and_file() {
        let home = HarnessTemp::short();
        let _home_guard = set_home(&home.s());
        let Some(d) = desktop(&home.s()) else { return };
        let s = new_test_space();
        let work = home.join("work");
        let msg = format!(
            "create a folder called work in {}, then create a file called notes.txt in {work}",
            home.s()
        );
        let rep = run_fs_task(
            &s,
            &d,
            Task {
                id: "ch-undo".into(),
                message: msg,
                ..Default::default()
            },
        );
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "chain status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        let notes = std::path::Path::new(&work).join("notes.txt");
        assert!(
            std::fs::metadata(&notes).is_ok(),
            "setup: notes.txt missing"
        );
        let rep = run_fs_task(
            &s,
            &d,
            Task {
                id: "undo-ch-1".into(),
                message: "undo that".into(),
                previous_task_id: "ch-undo".into(),
                ..Default::default()
            },
        );
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "undo status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        assert!(
            std::fs::metadata(&notes).is_err(),
            "notes.txt is still there after undo: {:?}",
            rep.detail()
        );
        assert!(
            std::fs::metadata(&work).is_err(),
            "the folder work is still there after undo: {:?}",
            rep.detail()
        );
        assert!(
            rep.detail().contains("notes.txt") && rep.detail().contains("work"),
            "detail = {:?}, want it to say what was removed",
            rep.detail()
        );
    }

    /// A chain that opened a terminal and made a folder and a file has all
    /// three inverses, reversed: the file, the folder, and closing the
    /// terminal.
    ///
    /// Go: `TestUndoStepsOfChainWithTerminalAndFiles` (compound_test.go).
    #[test]
    fn undo_steps_of_chain_with_terminal_and_files() {
        let home = HarnessTemp::short();
        let _home_guard = set_home(&home.s());
        let Some(d) = desktop(&home.s()) else { return };
        let s = new_test_space();
        let work = home.join("work");
        let msg = format!(
            "open a terminal, create a folder called work in {}, then create a file called notes.txt in {work}",
            home.s()
        );
        let rep = run_fs_task(
            &s,
            &d,
            Task {
                id: "ch-undo2".into(),
                message: msg,
                ..Default::default()
            },
        );
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "chain status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        let notes = std::path::Path::new(&work)
            .join("notes.txt")
            .to_string_lossy()
            .into_owned();
        assert!(
            std::fs::metadata(&notes).is_ok(),
            "setup: notes.txt missing ({:?})",
            rep.detail()
        );
        let (steps, skipped) = s.inverse_steps("ch-undo2");
        assert!(skipped.is_empty(), "skipped = {skipped:?}");
        let mut removes: Vec<String> = Vec::new();
        let mut closes_terminal = false;
        for st in &steps {
            if !st.remove_path.is_empty() {
                removes.push(st.remove_path.clone());
            }
            if st.request.contains("close") && st.request.to_lowercase().contains("terminal") {
                closes_terminal = true;
            }
        }
        assert!(
            removes.len() == 2 && removes[0] == notes && removes[1] == work,
            "removes = {removes:?}, want the file first then the folder (steps {steps:?})"
        );
        assert!(
            closes_terminal,
            "no step closes the terminal the chain opened: {steps:?}"
        );
    }

    /// A deleted file's content is not kept: undo says clearly it cannot be
    /// restored instead of claiming the task was taken back.
    ///
    /// Go: `TestUndoSaysDeletedFileCannotBeRestored` (compound_test.go).
    #[test]
    fn undo_says_deleted_file_cannot_be_restored() {
        let home = HarnessTemp::short();
        let _home_guard = set_home(&home.s());
        let victim = home.join("gone.txt");
        std::fs::write(&victim, b"important").expect("write victim");
        let Some(d) = desktop(&home.s()) else { return };
        let s = new_test_space();
        let rep = run_fs_task(
            &s,
            &d,
            Task {
                id: "del-1".into(),
                message: format!("delete the file {victim}"),
                ..Default::default()
            },
        );
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "delete status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        let rep = run_fs_task(
            &s,
            &d,
            Task {
                id: "undo-del-1".into(),
                message: "undo the last task".into(),
                previous_task_id: "del-1".into(),
                ..Default::default()
            },
        );
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "undo status = {:?} ({:?}), want completed with what cannot be undone",
            rep.status(),
            rep.detail()
        );
        assert!(
            rep.detail().contains("cannot be restored") || rep.detail().contains("not kept"),
            "detail = {:?}, want it to say the deleted file cannot be restored",
            rep.detail()
        );
    }
}
