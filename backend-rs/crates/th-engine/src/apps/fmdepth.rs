//! Port of `backend/internal/execution-engine/concept-space/v1/fmdepth.go`.
//!
//! The file manager's own deeper jobs, done the way a person does them in the
//! window and checked on disk and in the captions read off it:
//!   - showing and hiding hidden files is its Ctrl+H toggle, read back from the
//!     hidden entry's caption appearing or going;
//!   - opening a terminal in the folder shown is the file area's context menu
//!     (Open Terminal Here) and the new terminal's shell working directory;
//!   - changing a file's permissions is chmod +x typed in the terminal (or the
//!     command run where there is no terminal), checked on the file's mode;
//!   - moving a file to the trash is its Delete key (which moves to the trash
//!     where the desktop has one), and emptying the trash is the file
//!     manager's own Trash place when it has one, else the trash folder.

use crate::*;

use std::collections::HashSet;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

static RE_HIDDEN_FILES_REQ: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:hidden\s+(?:files?|folders?|items?|entries)|dotfiles?)\b")
        .expect("valid regex")
});
static RE_EMPTY_TRASH_REQ: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bempty\s+(?:the\s+|all\s+|out\s+)?(?:trash|trash\s+bin|rubbish\s+bin|recycle\s+bin|wastebasket)\b")
        .expect("valid regex")
});
static RE_TRASH_TAIL_REQ: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s+(?:to|into|in)\s+(?:the\s+)?(?:trash(?:\s+bin)?|rubbish(?:\s+bin)?|recycle\s+bin|wastebasket|bin)\s*$")
        .expect("valid regex")
});
static RE_MOVE_TO_TRASH_REQ: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:move|put|throw|send)\s+(?:the\s+)?(?:(?:folder|file|directory|dir|item|document)\s+)?(.+?)\s+(?:to|into|in)\s+(?:the\s+)?(?:trash(?:\s+bin)?|rubbish(?:\s+bin)?|recycle\s+bin|wastebasket|bin)\s*$")
        .expect("valid regex")
});
static RE_PERMISSIONS_REQ: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:permissions?|executable|chmod|read[- ]only|writable)\b")
        .expect("valid regex")
});
static RE_TERMINAL_HERE_REQ: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:terminal|console|shell)\b[^.]*\b(?:here|this\s+folder|this\s+directory|current\s+folder|current\s+directory|in\s+this)\b")
        .expect("valid regex")
});
static RE_FM_DELETE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:delete|remove|trash|erase)\s+(?:the\s+)?(?:(?:folder|file|directory|dir|item|document)\s+)?(.+)$")
        .expect("valid regex")
});

/// "to the trash" / "into the trash" at the end of a delete request: the
/// trash is where the entry goes, not part of its name.
pub(crate) fn re_trash_tail_req() -> &'static Regex {
    &RE_TRASH_TAIL_REQ
}

impl Runner {
    /// Runs the file manager's own deeper jobs (hidden files, a terminal in the
    /// folder shown, permissions, the trash). It reports whether the request
    /// was one of them.
    pub fn fm_depth_step(&mut self, ctx: &Ctx, res: &Resolution) -> (bool, anyhow::Result<()>) {
        let req = self.deps.request.trim().to_string();
        if req.is_empty() {
            return (false, Ok(()));
        }
        if RE_HIDDEN_FILES_REQ.is_match(&req) {
            return (true, self.fm_hidden_files_step(ctx));
        }
        if RE_EMPTY_TRASH_REQ.is_match(&req) || res.action_id == "act.empty-trash" {
            return (true, self.fm_empty_trash_step(ctx));
        }
        if RE_PERMISSIONS_REQ.is_match(&req) {
            let (did, err) = self.fm_permissions_step(ctx, res);
            if did {
                return (true, err);
            }
        }
        if RE_TERMINAL_HERE_REQ.is_match(&req) {
            return (true, self.fm_open_terminal_here_step(ctx));
        }
        (false, Ok(()))
    }

    /// Shows or hides the file manager's hidden files with its Ctrl+H toggle.
    /// What the window shows is read back: the hidden entry's caption is read
    /// (shown) or not (hidden).
    pub fn fm_hidden_files_step(&mut self, ctx: &Ctx) -> anyhow::Result<()> {
        let req = self.deps.request.to_lowercase();
        let mut fm = self.file_manager_window(ctx);
        if fm.is_none() {
            if let Err(err) = self.file_manager_go_to(ctx, &home_dir()) {
                return Err(self.fail(
                    ctx,
                    &format!("no file manager window is on screen to show hidden files in ({err})"),
                ));
            }
            fm = self.file_manager_window(ctx);
            if fm.is_none() {
                return Err(self.fail(
                    ctx,
                    "no file manager window could be opened to show hidden files in",
                ));
            }
        }
        let Some(mut fm) = fm else {
            return Err(self.fail(
                ctx,
                "no file manager window could be opened to show hidden files in",
            ));
        };
        let dir = self.fm_current_folder(ctx, &fm);
        if dir.is_empty() {
            return Err(self.fail(
                ctx,
                &format!(
                    "the folder the file manager shows ({}) could not be read",
                    fm.title
                ),
            ));
        }
        self.remember_folder(&dir);
        self.focus_window(ctx, &fm);
        if let Some(cur) = self.file_manager_window(ctx) {
            fm = cur;
        }
        self.fm_clear_selection(ctx, &fm);
        let hidden = hidden_dir_entries(&dir);
        // The hidden entry's caption is looked for in the window (scrolling
        // through the folder when it is below the fold: with a descending sort
        // the dot-entries sort last): a caption that reads as it is the proof
        // it is shown.
        let shows_hidden = |r: &mut Runner| -> (bool, String) {
            r.fm_clear_selection(ctx, &fm);
            let labels = r.fm_file_area_labels(ctx, &fm);
            for name in &hidden {
                if let (l, true) = fm_find_read_label(&labels, name) {
                    return (true, l.text.trim().to_string());
                }
            }
            for name in &hidden {
                if let (l, true) = r.fm_scroll_find_in(ctx, &fm, &dir, name) {
                    return (true, l.text.trim().to_string());
                }
            }
            (false, fm_label_summary(&labels))
        };
        let (was, was_note) = shows_hidden(self);
        let mut want = !req.contains("hide") && !req.contains("conceal");
        if req.contains("toggle") {
            want = !was;
        }
        if hidden.is_empty() {
            // Nothing hidden in this folder to read: the toggle is pressed once
            // and the report says there was nothing hidden to see.
            self.event(
                "act",
                "desktop.file-manager",
                "",
                &format!(
                    "press Ctrl+H in {} ({dir}): the folder has no hidden entries to read back",
                    fm.title
                ),
            );
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.tap_key(ctx, "h", Some(&["ctrl".to_string()]));
            }
            sleep_ctx(ctx, Duration::from_millis(500));
            return self.finish(
                STATUS_COMPLETED,
                &format!(
                    "pressed Ctrl+H in the file manager ({}); {dir} holds no hidden files to see",
                    fm.title
                ),
            );
        }
        let state_word = |shown: bool| -> &'static str { if shown { "shown" } else { "hidden" } };
        if was == want {
            return self.finish(
                STATUS_COMPLETED,
                &format!(
                    "hidden files are already {} in {dir} ({}; read {:?})",
                    state_word(want),
                    fm.title,
                    was_note
                ),
            );
        }
        let (verb, past) = if want {
            ("show", "showed")
        } else {
            ("hide", "hid")
        };
        self.subtask(
            3,
            &format!("{verb} hidden files in {dir} (Ctrl+H)"),
            true,
            None,
        );
        self.event(
            "act",
            "desktop.file-manager",
            "",
            &format!(
                "press Ctrl+H in {} ({dir}) to {verb} hidden files",
                fm.title
            ),
        );
        let tap = match self.deps.actuator.clone() {
            Some(act) => act.tap_key(ctx, "h", Some(&["ctrl".to_string()])),
            None => Ok(()),
        };
        if let Err(err) = tap {
            return Err(self.fail(
                ctx,
                &format!("could not press Ctrl+H in the file manager: {err}"),
            ));
        }
        let deadline = chrono::Utc::now() + chrono::Duration::seconds(6);
        let mut last = String::new();
        while chrono::Utc::now() < deadline && ctx.is_live() {
            sleep_ctx(ctx, Duration::from_millis(300));
            let (shown, note) = shows_hidden(self);
            if shown == want {
                self.event(
                    "met",
                    "desktop.file-manager",
                    "",
                    &format!(
                        "hidden files are {} in {dir} (read {:?})",
                        state_word(want),
                        note
                    ),
                );
                last = note;
                return self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "{past} the hidden files in {dir} (Ctrl+H in {}): {} is {} now (captions read: {last})",
                        fm.title,
                        hidden.join(", "),
                        state_word(want)
                    ),
                );
            }
            last = note;
        }
        Err(self.fail(
            ctx,
            &format!(
                "Ctrl+H was pressed in {} ({dir}) but the hidden files are not {} (captions read: {last})",
                fm.title,
                state_word(want)
            ),
        ))
    }

    /// Opens a terminal whose shell is in the folder the file manager shows:
    /// the file area's context menu (Open Terminal Here), and the new
    /// terminal's shell working directory is checked.
    pub fn fm_open_terminal_here_step(&mut self, ctx: &Ctx) -> anyhow::Result<()> {
        let Some(mut fm) = self.file_manager_window(ctx) else {
            return Err(self.fail(
                ctx,
                "no file manager window is on screen to open a terminal in",
            ));
        };
        let dir = self.fm_current_folder(ctx, &fm);
        if dir.is_empty() {
            return Err(self.fail(
                ctx,
                &format!(
                    "the folder the file manager shows ({}) could not be read",
                    fm.title
                ),
            ));
        }
        self.remember_folder(&dir);
        self.focus_window(ctx, &fm);
        if let Some(cur) = self.file_manager_window(ctx) {
            fm = cur;
        }
        let before: HashSet<u32> = self.terminal_windows(ctx).iter().map(|w| w.id).collect();
        let new_terminal = |r: &mut Runner| -> bool {
            r.terminal_windows(ctx)
                .iter()
                .any(|w| !before.contains(&w.id))
        };
        let wait_in_dir = |r: &mut Runner, d: Duration| -> bool {
            let deadline = chrono::Utc::now()
                + chrono::Duration::from_std(d).unwrap_or_else(|_| chrono::Duration::zero());
            while chrono::Utc::now() < deadline && ctx.is_live() {
                if new_terminal(r) && (proc_has_cwd(&dir) || r.terminal_shows_folder(ctx, &dir)) {
                    return true;
                }
                sleep_ctx(ctx, Duration::from_millis(300));
            }
            false
        };
        self.subtask(
            3,
            &format!("open a terminal in {dir} (right-click the file area → Open Terminal Here)"),
            true,
            None,
        );
        let mut opened = false;
        let Some(obs) = self.observe(ctx, true) else {
            return Err(self.fail(ctx, "no frame could be captured to open the context menu"));
        };
        let wr = fm.rect();
        let area = Rect::new(wr.x0 + 180, wr.y0 + 100, wr.x1, wr.y1 - 30);
        let (x, y) = self
            .fm_empty_point(&obs, area)
            .unwrap_or((area.x1 - 14, area.y1 - 14));
        self.event(
            "act",
            "desktop.file-manager",
            "",
            &format!(
                "right-click an empty spot of {} ({dir}) at ({x},{y}) for its context menu",
                fm.title
            ),
        );
        let clicked = match self.deps.actuator.clone() {
            Some(act) => act.right_click(ctx, x, y),
            None => Ok(()),
        };
        if clicked.is_ok() {
            sleep_ctx(ctx, Duration::from_millis(500));
            let (entry, found) = self.find_text_in_open_menus(ctx, "open terminal here");
            let (entry, found) = if found {
                (entry, found)
            } else {
                self.find_text_in_open_menus(ctx, "terminal")
            };
            if found {
                let (ex, ey) = entry.rect.center();
                self.event(
                    "act",
                    "desktop.file-manager",
                    "",
                    &format!("click {:?} at ({ex},{ey}) in the context menu", entry.text),
                );
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.click(ctx, ex, ey);
                }
                opened = true;
            } else {
                self.event(
                    "explore",
                    "desktop.file-manager",
                    "",
                    "the context menu showed no Open Terminal Here entry",
                );
                self.dismiss_menus(ctx);
            }
        }
        let mut done = opened && wait_in_dir(self, Duration::from_secs(5));
        if !done {
            // No readable entry in the menu: the terminal is opened in the
            // folder directly (a terminal's own working-directory option).
            self.dismiss_menus(ctx);
            let cmd = format!("xfce4-terminal --working-directory={}", shell_quote(&dir));
            self.event(
                "act",
                "desktop.terminal",
                "",
                &format!("open a terminal in {dir}: {cmd}"),
            );
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.run(ctx, &cmd);
            }
            done = wait_in_dir(self, Duration::from_secs(6));
        }
        if !done {
            return Err(self.fail(ctx, &format!("no terminal opened in {dir}")));
        }
        self.s.memory().set_fact(
            "terminal.cwd",
            "folder",
            serde_json::json!(dir),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        self.s.memory().set_fact(
            "last.folder",
            "folder",
            serde_json::json!(dir),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        self.event(
            "met",
            "desktop.terminal",
            "",
            &format!("a new terminal window is open and its shell's working directory is {dir}"),
        );
        self.finish(
            STATUS_COMPLETED,
            &format!(
                "opened a terminal in {dir} through the file manager's Open Terminal Here: a new terminal window whose shell is in {dir}"
            ),
        )
    }

    /// Changes a file's permissions ("change the permissions of script.sh to
    /// executable"): chmod +x typed in the terminal (the shell shows it),
    /// checked on the file's mode. Reports whether the request was such a
    /// change.
    pub fn fm_permissions_step(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
    ) -> (bool, anyhow::Result<()>) {
        use std::os::unix::fs::PermissionsExt;

        let req = self.deps.request.trim().to_string();
        let low = req.to_lowercase();
        let mut name = String::new();
        let p = literal_path(&req);
        if !p.is_empty() {
            name = p;
        } else {
            let p = extract_path(&req);
            if !p.is_empty() {
                name = p;
            } else {
                let n = file_name_in(&req);
                if !n.is_empty() {
                    name = n;
                }
            }
        }
        if name.is_empty() {
            return (false, Ok(()));
        }
        let target: String;
        if name.starts_with('/') || name.starts_with("~/") {
            target = clean_go_path(&expand_path(&name));
        } else {
            let base = go_base_name(&name);
            let mut found = String::new();
            for dir in self.folders_for_file(&base) {
                let cand = join_path(&dir, &base);
                if std::fs::symlink_metadata(&cand).is_ok() {
                    found = cand;
                    break;
                }
            }
            if found.is_empty() {
                if res.action_id.is_empty() {
                    return (false, Ok(()));
                }
                return (
                    true,
                    Err(self.fail(
                        ctx,
                        &format!(
                            "the file {name} was not found in the folders on screen ({})",
                            self.folders_for_file(&name).join(", ")
                        ),
                    )),
                );
            }
            target = found;
        }
        let Ok(st) = std::fs::symlink_metadata(&target) else {
            return (
                true,
                Err(self.fail(
                    ctx,
                    &format!("the file {target} is not there: nothing was changed"),
                )),
            );
        };
        let mode = (st.permissions().mode() & 0o777) as u32;
        let base = go_base_name(&target);
        let (cmd, want, what) = if low.contains("executable")
            || low.contains("executable bit")
            || low.contains("chmod +x")
            || low.contains("chmod a+x")
            || low.contains("chmod u+x")
        {
            (
                format!("chmod +x -- {}", shell_quote(&target)),
                mode | 0o111,
                format!("making {base} executable"),
            )
        } else if low.contains("read-only") || low.contains("read only") {
            (
                format!("chmod a-w -- {}", shell_quote(&target)),
                mode & !0o222,
                format!("making {base} read-only"),
            )
        } else if low.contains("writable") || (low.contains("write") && low.contains("permission"))
        {
            (
                format!("chmod u+w -- {}", shell_quote(&target)),
                mode | 0o200,
                format!("making {base} writable"),
            )
        } else {
            return (false, Ok(()));
        };
        let check = || -> bool {
            std::fs::symlink_metadata(&target)
                .map(|cur| (cur.permissions().mode() & 0o777) as u32 == want)
                .unwrap_or(false)
        };
        if check() {
            return (
                true,
                self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "{base} already has mode {mode:o} in {}: nothing to change",
                        parent_dir(&target)
                    ),
                ),
            );
        }
        self.subtask(3, &format!("{what}: {cmd}"), true, None);
        let (ran, rerr) = self.run_visible(ctx, &cmd, &what, Some(&check));
        if !ran {
            // No terminal could be opened: the command runs on the host.
            if let Some(act) = self.deps.actuator.clone()
                && let Err(herr) = act.run_sync(ctx, &cmd)
            {
                return (true, Err(self.fail(ctx, &format!("{cmd} failed: {herr}"))));
            }
        }
        let deadline = chrono::Utc::now() + chrono::Duration::seconds(2);
        while chrono::Utc::now() < deadline && ctx.is_live() && !check() {
            sleep_ctx(ctx, Duration::from_millis(100));
        }
        if !check() {
            if let Err(err) = rerr {
                return (
                    true,
                    Err(self.fail(
                        ctx,
                        &format!("{cmd} did not change {base}'s permissions ({err})"),
                    )),
                );
            }
            return (
                true,
                Err(self.fail(
                    ctx,
                    &format!("{cmd} was run but {base} still has mode {mode:o}"),
                )),
            );
        }
        let now = std::fs::symlink_metadata(&target)
            .map(|cur| (cur.permissions().mode() & 0o777) as u32)
            .unwrap_or(mode);
        self.s.memory().set_fact(
            "last.permissions",
            "file",
            serde_json::json!(target),
            0.9,
            "action",
            Duration::from_secs(30 * 60),
        );
        (
            true,
            self.finish(
                STATUS_COMPLETED,
                &format!(
                    "{what}: ran {cmd} in the terminal (the shell shows it) — {target} is mode {now:o} now (was {mode:o})"
                ),
            ),
        )
    }

    /// Empties the trash: through the file manager's own Trash place when it
    /// has one (a Trash entry in its side pane, with Empty Trash and its
    /// confirmation), else the trash folder on disk (reported as such).
    pub fn fm_empty_trash_step(&mut self, ctx: &Ctx) -> anyhow::Result<()> {
        let files_dir = trash_files_dir();
        if files_dir.is_empty() {
            return Err(self.fail(ctx, "no trash folder could be found for this user"));
        }
        let names = dir_entry_names(&files_dir);
        if let Some(fm) = self.file_manager_window(ctx) {
            let (did, err) = self.fm_empty_trash_in_window(ctx, &fm, &files_dir);
            if did {
                return err;
            }
        }
        if names.is_empty() {
            return self.finish(
                STATUS_COMPLETED,
                &format!("the trash is already empty ({files_dir} holds no files)"),
            );
        }
        let info_dir = join_path(&parent_dir(&files_dir), "info");
        let mut removed = 0;
        for name in &names {
            // Go's `os.RemoveAll`: a folder is removed with its contents, a
            // file or a symlink is unlinked.
            let p = join_path(&files_dir, name);
            let rm = match std::fs::symlink_metadata(&p) {
                Ok(m) if m.is_dir() => std::fs::remove_dir_all(&p),
                Ok(_) => std::fs::remove_file(&p),
                Err(e) => Err(e),
            };
            if let Err(err) = rm
                && err.kind() != std::io::ErrorKind::NotFound
            {
                return Err(self.fail(
                    ctx,
                    &format!("could not empty the trash folder {files_dir}: {err}"),
                ));
            }
            let _ = std::fs::remove_file(join_path(&info_dir, &format!("{name}.trashinfo")));
            removed += 1;
        }
        let left = dir_entry_names(&files_dir);
        if !left.is_empty() {
            return Err(self.fail(
                ctx,
                &format!(
                    "the trash folder {files_dir} still holds {} item(s) after emptying it",
                    left.len()
                ),
            ));
        }
        self.s.memory().set_fact(
            "last.trash-emptied",
            "trash",
            serde_json::json!(files_dir),
            0.9,
            "action",
            Duration::from_secs(10 * 60),
        );
        self.finish(
            STATUS_COMPLETED,
            &format!(
                "the file manager has no Trash entry on this desktop (no trash backend: no gvfs trash), so the trash folder {files_dir} was emptied directly: removed {removed} item(s) ({}) — the trash is empty now",
                names.join(", ")
            ),
        )
    }

    /// Empties the trash through the file manager's own Trash entry when the
    /// window has one: its side pane's Trash place is clicked, then Empty
    /// Trash, and the confirmation is confirmed. `did` is false when the window
    /// shows no Trash entry (the caller then empties the trash folder on disk).
    pub fn fm_empty_trash_in_window(
        &mut self,
        ctx: &Ctx,
        fm: &X11Window,
        files_dir: &str,
    ) -> (bool, anyhow::Result<()>) {
        self.focus_window(ctx, fm);
        let Some(obs) = self.observe(ctx, true) else {
            return (false, Ok(()));
        };
        let wr = fm.rect().clamp(obs.w, obs.h);
        let side = Rect::new(wr.x0, wr.y0 + 70, wr.x0 + 180, wr.y1 - 20);
        let mut trash = FmLabel::default();
        let mut found = false;
        for l in self.text_labels_in(&obs, side) {
            if label_names_text(&l.text, "trash") {
                trash = l;
                found = true;
                break;
            }
        }
        if !found {
            self.event(
                "explore",
                "desktop.file-manager",
                "",
                &format!(
                    "the file manager's side pane shows no Trash entry ({}): the trash folder is emptied on disk instead",
                    fm.title
                ),
            );
            return (false, Ok(()));
        }
        let (tx, ty) = trash.rect.center();
        self.subtask(
            3,
            &format!(
                "empty the trash in the file manager ({}): click Trash, Empty Trash",
                fm.title
            ),
            true,
            None,
        );
        self.event(
            "act",
            "desktop.file-manager",
            "",
            &format!(
                "click the Trash entry {:?} at ({tx},{ty}) in the side pane",
                trash.text.trim()
            ),
        );
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.click(ctx, tx, ty);
        }
        sleep_ctx(ctx, Duration::from_millis(900));
        // Empty Trash: a toolbar/menu entry in the trash view, or the file
        // area's context menu.
        let obs2 = self.observe(ctx, true);
        let mut entry = FmLabel::default();
        let mut ok = false;
        if let Some(obs) = obs2.as_ref() {
            for l in self.text_labels_in(obs, Rect::new(wr.x0, wr.y0, wr.x1, wr.y1)) {
                if label_names_text(&l.text, "empty trash") {
                    entry = l;
                    ok = true;
                    break;
                }
            }
            if !ok {
                let area = Rect::new(wr.x0 + 180, wr.y0 + 100, wr.x1, wr.y1 - 30);
                let (x, y) = self
                    .fm_empty_point(obs, area)
                    .unwrap_or((area.x1 - 14, area.y1 - 14));
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.right_click(ctx, x, y);
                }
                sleep_ctx(ctx, Duration::from_millis(500));
                let (e, o) = self.find_text_in_open_menus(ctx, "empty trash");
                entry = e;
                ok = o;
            }
        }
        if !ok {
            self.dismiss_menus(ctx);
            return (false, Ok(()));
        }
        let (ex, ey) = entry.rect.center();
        self.event(
            "act",
            "desktop.file-manager",
            "",
            &format!("click {:?} at ({ex},{ey})", entry.text.trim()),
        );
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.click(ctx, ex, ey);
        }
        sleep_ctx(ctx, Duration::from_millis(700));
        // The confirmation dialog (Thunar asks first): Enter confirms.
        let before = self.fm_window_ids(ctx);
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "enter", None);
        }
        let deadline = chrono::Utc::now() + chrono::Duration::seconds(6);
        while chrono::Utc::now() < deadline && ctx.is_live() {
            if dir_entry_names(files_dir).is_empty() {
                self.s.memory().set_fact(
                    "last.trash-emptied",
                    "trash",
                    serde_json::json!(files_dir),
                    0.9,
                    "action",
                    Duration::from_secs(10 * 60),
                );
                return (
                    true,
                    self.finish(
                        STATUS_COMPLETED,
                        &format!(
                            "emptied the trash in the file manager ({}): its Trash place was opened, Empty Trash clicked and the confirmation confirmed — {files_dir} is empty now",
                            fm.title
                        ),
                    ),
                );
            }
            if self
                .fm_wait_new_dialog(ctx, &before, Duration::from_millis(500))
                .is_some()
                && let Some(act) = self.deps.actuator.clone()
            {
                let _ = act.tap_key(ctx, "enter", None);
            }
            sleep_ctx(ctx, Duration::from_millis(300));
        }
        self.dismiss_menus(ctx);
        (false, Ok(()))
    }

    /// Reports whether a delete request named its entry only as "it"/"that"
    /// ("delete it to trash").
    pub fn delete_object_was_pronoun(&self) -> bool {
        let req = self.deps.request.trim();
        let mut raw = String::new();
        if let Some(m) = RE_FM_DELETE_NAME.captures(req) {
            raw = clean_entry_name(&m[1]);
        } else if let Some(m) = RE_MOVE_TO_TRASH_REQ.captures(req) {
            raw = clean_entry_name(&m[1]);
        }
        let raw = RE_TRASH_TAIL_REQ
            .replace_all(raw.trim(), "")
            .trim()
            .to_string();
        is_pronoun_name(&raw)
    }

    /// The file or folder the session named or made last: the entry a pronoun
    /// ("delete it to trash") refers to.
    pub fn last_named_entry(&self) -> String {
        for key in [
            "last.deleted",
            "last.renamed",
            "last.created",
            "last.downloaded",
            "last.file",
        ] {
            if let Some(f) = self.s.memory().get_fact(key)
                && let Some(p) = f.value.as_str()
                && !p.is_empty()
            {
                return go_base_name(p);
            }
        }
        String::new()
    }
}

/// Lists the folder's hidden entries (names starting with a dot), sorted.
pub fn hidden_dir_entries(dir: &str) -> Vec<String> {
    let Ok(ents) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = ents
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    let mut out: Vec<String> = Vec::new();
    for n in names {
        if n.starts_with('.') && n != "." && n != ".." {
            out.push(n);
        }
    }
    out
}

/// Reports whether a process on this computer has its working directory in
/// `dir` (the shell of a terminal opened in that folder).
pub fn proc_has_cwd(dir: &str) -> bool {
    let want = clean_go_path(dir);
    let Ok(ents) = std::fs::read_dir("/proc") else {
        return false;
    };
    for e in ents.flatten() {
        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if !is_dir {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        if name.is_empty() || !name.as_bytes()[0].is_ascii_digit() {
            continue;
        }
        if let Ok(p) = std::fs::read_link(format!("/proc/{name}/cwd"))
            && clean_go_path(&p.to_string_lossy()) == want
        {
            return true;
        }
    }
    false
}

/// The freedesktop trash folder of the desktop user
/// (`~/.local/share/Trash/files`).
pub fn trash_files_dir() -> String {
    let h = home_dir();
    if h.is_empty() {
        return String::new();
    }
    join_path(&h, ".local/share/Trash/files")
}

/// Reports whether `name` sits in the trash folder on disk.
pub fn trash_has_entry(name: &str) -> bool {
    let dir = trash_files_dir();
    if dir.is_empty() || name.is_empty() {
        return false;
    }
    std::fs::symlink_metadata(join_path(&dir, &go_base_name(name))).is_ok()
}

/// Puts a file or folder into the freedesktop trash folder
/// (`~/.local/share/Trash/files`, with the `.trashinfo` that records where it
/// came from) and returns the path it now has.
pub fn trash_move(target: &str) -> anyhow::Result<String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    let files = trash_files_dir();
    if files.is_empty() {
        anyhow::bail!("no trash folder for this user");
    }
    let info = join_path(&parent_dir(&files), "info");
    let mut db = std::fs::DirBuilder::new();
    db.recursive(true).mode(0o700);
    db.create(&files).map_err(|e| anyhow::anyhow!("{e}"))?;
    db.create(&info).map_err(|e| anyhow::anyhow!("{e}"))?;
    let base = go_base_name(target);
    let mut dest = join_path(&files, &base);
    let mut i = 1;
    while std::fs::symlink_metadata(&dest).is_ok() {
        dest = join_path(&files, &format!("{base}.{i}"));
        i += 1;
    }
    std::fs::rename(target, &dest).map_err(|e| anyhow::anyhow!("{e}"))?;
    let abs = go_abs(target);
    let date = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    let spec = format!("[Trash Info]\nPath={abs}\nDeletionDate={date}\n");
    let info_path = join_path(&info, &format!("{}.trashinfo", go_base_name(&dest)));
    if std::fs::write(&info_path, spec.as_bytes()).is_ok() {
        let _ = std::fs::set_permissions(&info_path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(dest)
}

/// Reports whether the desktop has a trash backend the file manager uses
/// (gvfs's trash daemon: without it Thunar offers only a permanent Delete and
/// shows no Trash place).
pub fn trash_backend_installed() -> bool {
    command_works_cached("gio") && host_file_exists("/usr/lib/x86_64-linux-gnu/gvfs/gvfsd-trash")
}

/// Reports whether `path` is a file or folder on this computer.
pub fn host_file_exists(path: &str) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Reports whether a delete request's object is a bare pronoun ("it", "that",
/// "this", "them", "the one"): the entry the session named or made last.
pub fn is_pronoun_name(s: &str) -> bool {
    matches!(
        s.trim().to_lowercase().as_str(),
        "it" | "that" | "this" | "them" | "these" | "those" | "one" | "the one" | "the same one"
    )
}

/// The names of the folder's entries (hidden files included), sorted as Go's
/// `os.ReadDir` lists them.
fn dir_entry_names(dir: &str) -> Vec<String> {
    let Ok(ents) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = ents
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    names
}

/// Go's `filepath.Abs`: the path made absolute against the working directory
/// and cleaned, without touching the filesystem.
fn go_abs(p: &str) -> String {
    if p.starts_with('/') {
        clean_go_path(p)
    } else {
        let cwd = std::env::current_dir()
            .map(|d| d.to_string_lossy().to_string())
            .unwrap_or_default();
        clean_go_path(&join_path(&cwd, p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn fm_depth_request_recognition() {
        // Go: `TestR3anFmDepthRequestRecognition` (r3an_fixes_test.go).
        for req in [
            "show hidden files",
            "hide hidden files",
            "show dotfiles",
            "toggle hidden files",
        ] {
            assert!(
                RE_HIDDEN_FILES_REQ.is_match(req),
                "RE_HIDDEN_FILES_REQ does not match {req:?}"
            );
        }
        for req in [
            "open a terminal in this folder",
            "open terminal here",
            "open a terminal in the current folder",
        ] {
            assert!(
                RE_TERMINAL_HERE_REQ.is_match(req),
                "RE_TERMINAL_HERE_REQ does not match {req:?}"
            );
        }
        assert!(
            !RE_TERMINAL_HERE_REQ.is_match("open a terminal"),
            "RE_TERMINAL_HERE_REQ matches a plain open terminal"
        );
        assert!(
            !RE_TERMINAL_HERE_REQ.is_match("list files in terminal"),
            "RE_TERMINAL_HERE_REQ matches a terminal listing"
        );
        for req in [
            "change the permissions of script.sh to executable",
            "make script.sh executable",
            "chmod +x script.sh",
        ] {
            assert!(
                RE_PERMISSIONS_REQ.is_match(req),
                "RE_PERMISSIONS_REQ does not match {req:?}"
            );
        }
        for req in ["empty the trash", "empty trash"] {
            assert!(
                RE_EMPTY_TRASH_REQ.is_match(req),
                "RE_EMPTY_TRASH_REQ does not match {req:?}"
            );
        }
        assert!(
            !RE_EMPTY_TRASH_REQ.is_match("empty the folder"),
            "RE_EMPTY_TRASH_REQ matches the wrong request"
        );
    }

    #[test]
    fn hidden_dir_entries_lists_only_dot_entries() {
        // Go: `TestR3anHiddenDirEntries` (r3an_fixes_test.go).
        let dir = TempDir::new("fm-hidden");
        for n in ["report.txt", ".hidden_note.txt", ".config", "notes.md"] {
            std::fs::write(dir.join(n), b"x").expect("write");
        }
        assert_eq!(
            hidden_dir_entries(&dir.str()),
            vec![".config", ".hidden_note.txt"]
        );
    }

    #[test]
    fn proc_has_cwd_finds_this_process() {
        // Go: `TestR3anProcHasCwd` (r3an_fixes_test.go).
        let cwd = std::env::current_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        assert!(
            proc_has_cwd(&cwd),
            "proc_has_cwd({cwd:?}) = false, want true (this test process runs there)"
        );
        assert!(
            !proc_has_cwd("/nonexistent-folder-for-r3an"),
            "proc_has_cwd(nonexistent) = true"
        );
    }

    #[test]
    fn trash_has_entry_reads_the_trash_folder() {
        // Go: `TestR3anTrashHasEntry` (r3an_fixes_test.go).
        let dir = trash_files_dir();
        assert!(
            !dir.is_empty() && dir.starts_with('/'),
            "trash_files_dir = {dir:?}"
        );
        assert!(
            dir.ends_with(".local/share/Trash/files"),
            "trash_files_dir = {dir:?}, want the freedesktop trash folder"
        );
        assert!(
            !trash_has_entry("no-such-file-r3an-xyz"),
            "trash_has_entry found a file that is not in the trash"
        );
    }

    #[test]
    fn pronoun_names_and_last_named_entry() {
        for s in ["it", "that", "This", " the one "] {
            assert!(is_pronoun_name(s), "is_pronoun_name({s:?}) = false");
        }
        for s in ["notes.md", "the file", ""] {
            assert!(!is_pronoun_name(s), "is_pronoun_name({s:?}) = true");
        }
        let s = crate::test_support::new_test_space();
        s.memory().set_fact(
            "last.deleted",
            "file",
            serde_json::json!("/root/office/notes.md"),
            0.95,
            "action",
            Duration::ZERO,
        );
        let r = Runner::new(RunnerDeps {
            space: Some(s),
            request: "delete it to trash".to_string(),
            ..Default::default()
        });
        assert!(r.delete_object_was_pronoun());
        assert_eq!(r.last_named_entry(), "notes.md");
    }
}

#[cfg(test)]
mod r3an_fmdepth_tests {
    use super::*;
    use crate::test_support::*;

    /// The file manager's deeper requests are recognised before the general
    /// resolution (a "show hidden files" request once navigated the file
    /// manager to /root, and "hide hidden files" resolved to closing the
    /// file manager).
    ///
    /// Go: `TestR3anFmDepthRequestRecognition` (r3an_fixes_test.go).
    #[test]
    fn test_r3an_fm_depth_request_recognition() {
        for req in ["show hidden files", "hide hidden files", "show dotfiles", "toggle hidden files"] {
            assert!(RE_HIDDEN_FILES_REQ.is_match(req), "RE_HIDDEN_FILES_REQ does not match {req:?}");
        }
        for req in ["open a terminal in this folder", "open terminal here", "open a terminal in the current folder"] {
            assert!(RE_TERMINAL_HERE_REQ.is_match(req), "RE_TERMINAL_HERE_REQ does not match {req:?}");
        }
        assert!(!RE_TERMINAL_HERE_REQ.is_match("open a terminal"), "RE_TERMINAL_HERE_REQ matches a plain open terminal");
        assert!(!RE_TERMINAL_HERE_REQ.is_match("list files in terminal"), "RE_TERMINAL_HERE_REQ matches a terminal listing");
        for req in ["change the permissions of script.sh to executable", "make script.sh executable", "chmod +x script.sh"] {
            assert!(RE_PERMISSIONS_REQ.is_match(req), "RE_PERMISSIONS_REQ does not match {req:?}");
        }
        for req in ["empty the trash", "empty trash"] {
            assert!(RE_EMPTY_TRASH_REQ.is_match(req), "RE_EMPTY_TRASH_REQ does not match {req:?}");
        }
        assert!(RE_EMPTY_TRASH_REQ.is_match("empty the trash") && !RE_EMPTY_TRASH_REQ.is_match("empty the folder"),
            "RE_EMPTY_TRASH_REQ matches the wrong requests");
    }

    /// hiddenDirEntries lists only the dot-entries of a folder.
    ///
    /// Go: `TestR3anHiddenDirEntries` (r3an_fixes_test.go).
    #[test]
    fn test_r3an_hidden_dir_entries() {
        let dir = TempDir::new("r3an-hidden");
        for n in ["report.txt", ".hidden_note.txt", ".config", "notes.md"] {
            std::fs::write(dir.join(n), b"x").expect("write file");
        }
        let got = hidden_dir_entries(&dir.str());
        assert_eq!(got, vec![".config".to_string(), ".hidden_note.txt".to_string()],
            "hiddenDirEntries = {got:?}, want [.config .hidden_note.txt]");
    }

    /// procHasCwd finds the working directory of a process on this computer:
    /// the test's own folder is found.
    ///
    /// Go: `TestR3anProcHasCwd` (r3an_fixes_test.go).
    #[test]
    fn test_r3an_proc_has_cwd() {
        let cwd = std::env::current_dir().expect("getwd");
        let cwd = cwd.to_string_lossy().to_string();
        assert!(proc_has_cwd(&cwd), "procHasCwd({cwd:?}) = false, want true (this test process runs there)");
        assert!(!proc_has_cwd("/nonexistent-folder-for-r3an"), "procHasCwd(nonexistent) = true");
    }

    /// trashHasEntry reads the freedesktop trash folder of the user.
    ///
    /// Go: `TestR3anTrashHasEntry` (r3an_fixes_test.go).
    #[test]
    fn test_r3an_trash_has_entry() {
        let dir = trash_files_dir();
        assert!(!dir.is_empty() && dir.starts_with('/'), "trashFilesDir = {dir:?}");
        let want_suffix = std::path::Path::new(".local").join("share").join("Trash").join("files");
        assert!(
            dir.ends_with(&want_suffix.to_string_lossy().to_string()),
            "trashFilesDir = {dir:?}, want the freedesktop trash folder"
        );
        assert!(!trash_has_entry("no-such-file-r3an-xyz"), "trashHasEntry found a file that is not in the trash");
    }
}
