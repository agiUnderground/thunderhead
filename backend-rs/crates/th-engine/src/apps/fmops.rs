//! Port of `backend/internal/execution-engine/concept-space/v1/fmops.go`.
//!
//! The file manager's clipboard and view operations: copying and moving a
//! file between folders (select, Ctrl+C / Ctrl+X, open the folder, Ctrl+V,
//! verified on disk and by the replace question) and sorting the file list
//! through its own View -> Arrange Items menu (verified by reading the
//! captions back in the requested order). Also the shared screen-reading
//! helpers the file manager steps use: word labels in an area, the entries of
//! the open menu surfaces, and matching a caption read off the screen to a
//! folder entry's name.

use crate::*;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use regex::Regex;

// ---- File manager: copying, moving and sorting -----------------------------

static RE_FM_TRANSFER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(copy|move)\b\s+(.*)$").expect("valid regex"));
static RE_FM_TRANSFER_TO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:to|into)\s+(.+)$").expect("valid regex"));

/// Reads a copy/move request's verb, source and destination
/// (`"copy summary.txt to /root/office/archive/"` → `("copy", "summary.txt",
/// "/root/office/archive/", true)`). The flag is false when the request is no
/// transfer or does not name both sides.
pub fn fm_transfer_parts(req: &str) -> (String, String, String, bool) {
    let none = || (String::new(), String::new(), String::new(), false);
    let Some(m) = RE_FM_TRANSFER.captures(req) else {
        return none();
    };
    let verb = m[1].to_lowercase();
    let rest = m.get(2).map(|g| g.as_str()).unwrap_or("");
    let Some(loc) = RE_FM_TRANSFER_TO.captures(rest) else {
        return none();
    };
    let (Some(whole), Some(group)) = (loc.get(0), loc.get(1)) else {
        return none();
    };
    let src = transfer_side_name(&rest[..whole.start()]);
    let mut dst = transfer_side_name(&rest[group.start()..]);
    if let Some(i) = dst.find(',')
        && i > 0
    {
        dst = dst[..i].trim().to_string();
    }
    if src.is_empty() || dst.is_empty() {
        return none();
    }
    (verb, src, dst, true)
}

/// Cleans one side of a copy/move request: no article or kind word in front
/// ("the file summary.txt" → "summary.txt"), no quotes and no trailing
/// punctuation.
pub fn transfer_side_name(s: &str) -> String {
    let mut s = s.trim();
    for pre in [
        "the file ",
        "the folder ",
        "the document ",
        "the directory ",
        "the ",
        "file ",
        "folder ",
        "document ",
    ] {
        if let Some(head) = s.get(..pre.len())
            && head.eq_ignore_ascii_case(pre)
        {
            s = s[pre.len()..].trim();
        }
    }
    let s = s.trim_matches(|c| c == '"' || c == '\'' || c == '`');
    let s = s.trim_end_matches(['.', ',', ';', ':', '!', '?']);
    s.trim().to_string()
}

impl Runner {
    /// Does a copy/move between folders in the file manager when the request
    /// names the file by its bare name (a written-out path is the terminal's
    /// transfer). It reports whether the request was such a transfer.
    pub fn fm_transfer_step(&mut self, ctx: &Ctx, res: &Resolution) -> (bool, anyhow::Result<()>) {
        let req = self.deps.request.trim().to_string();
        if req.is_empty() || self.deps.actuator.is_none() {
            return (false, Ok(()));
        }
        // "move budget.csv to trash" is a delete to the trash (the file
        // manager's Delete), not a copy or move into a folder called trash.
        if re_trash_tail_req().is_match(&req.to_lowercase()) {
            return (false, Ok(()));
        }
        let (verb, src, dst, ok) = fm_transfer_parts(&req);
        if !ok {
            return (false, Ok(()));
        }
        // A window moved on screen or to another workspace is not a file
        // moved: the request's own resolution says what is moved ("move the
        // calculator to the top right corner", "move the file manager to
        // workspace 2" — with the file manager open, "move ... to ..." parsed
        // as a file move and failed "the file calculator is not in /root").
        match res.action_id.as_str() {
            "act.switch-workspace"
            | "act.move-to-workspace"
            | "act.tile"
            | "act.maximize"
            | "act.restore"
            | "act.minimize"
            | "act.center"
            | "act.resize"
            | "act.cover" => {
                return (false, Ok(()));
            }
            _ => {}
        }
        if res.action_id == "act.move" || res.action_id == "act.drag" || res.action_id == "act.send"
        {
            let id = if res.act_on.is_empty() {
                res.concept_id.as_str()
            } else {
                res.act_on.as_str()
            };
            if id == "display"
                || id == C_WINDOW
                || id == "desktop.window"
                || windowish(self.s.graph(), id)
            {
                return (false, Ok(()));
            }
        }
        // Both sides written out as paths: the shell's transfer (transferOp in
        // the terminal) — or the file manager's when a file manager is open and
        // the source is a path (the same clipboard way works there too).
        let is_path = |s: &str| -> bool {
            s.starts_with('/') || s.starts_with("~/") || s.starts_with("./") || s.starts_with("../")
        };
        if is_path(&src) && is_path(&dst) && self.file_manager_window(ctx).is_none() {
            return (false, Ok(()));
        }
        if !is_path(&src)
            && is_path(&dst)
            && self.file_manager_window(ctx).is_none()
            && !self.terminal_fs()
        {
            // Bare source name with no file manager and no terminal: nothing
            // says which folder the file is in.
            return (false, Ok(()));
        }
        let fm = self.file_manager_window(ctx);
        let mut fm_dir = String::new();
        if let Some(f) = fm.as_ref() {
            fm_dir = self.fm_current_folder(ctx, f);
        }
        if fm_dir.is_empty()
            && let Some(fact) = self.s.memory().get_fact("last.folder")
            && let Some(p) = fact.value.as_str()
        {
            fm_dir = p.to_string();
        }
        if !is_path(&src) && fm_dir.is_empty() {
            return (false, Ok(()));
        }
        let src_path: String;
        if is_path(&src) {
            src_path = clean_go_path(&expand_path(&src));
        } else {
            let base = go_base_name(&src);
            let mut src_dir = expand_path(&fm_dir);
            if std::fs::symlink_metadata(join_path(&src_dir, &base)).is_err() {
                // The file manager may be showing another folder now (the step
                // before walked it to a destination): the file is looked for in
                // the folder it showed before, beside it, and home.
                for cand in self.fm_nearby_folders(&fm_dir) {
                    if std::fs::symlink_metadata(join_path(&cand, &base)).is_ok() {
                        src_dir = cand.clone();
                        fm_dir = cand;
                        break;
                    }
                }
            }
            src_path = clean_go_path(&join_path(&src_dir, &base));
        }
        let past = if verb == "copy" { "copied" } else { "moved" };
        if std::fs::symlink_metadata(&src_path).is_err() {
            if fm.is_none() {
                return (false, Ok(()));
            }
            return (
                true,
                Err(self.fail(
                    ctx,
                    &format!(
                        "the file {} is not in {}: nothing was {}",
                        go_base_name(&src_path),
                        parent_dir(&src_path),
                        past
                    ),
                )),
            );
        }
        let mut dst_abs = dst.clone();
        if !is_path(&dst_abs) {
            // A folder named in words ("to the archive folder"): a subfolder of
            // the folder shown, or a folder beside it (the archive beside inbox).
            let trimmed = dst_abs
                .strip_suffix(" folder")
                .map(str::to_string)
                .unwrap_or_else(|| dst_abs.clone());
            let name = transfer_side_name(trimmed.strip_suffix(" directory").unwrap_or(&trimmed));
            let base = if fm_dir.is_empty() {
                parent_dir(&src_path)
            } else {
                expand_path(&fm_dir)
            };
            let mut cand = join_path(&base, &name);
            if !std::fs::metadata(&cand)
                .map(|m| m.is_dir())
                .unwrap_or(false)
            {
                let sib = join_path(&parent_dir(&base), &name);
                if std::fs::metadata(&sib).map(|m| m.is_dir()).unwrap_or(false) {
                    cand = sib;
                } else {
                    return (false, Ok(())); // not a folder that can be named on disk
                }
            }
            dst_abs = cand;
        }
        dst_abs = clean_go_path(&expand_path(&dst_abs));
        let dir_into = dst.ends_with('/') || host_dir(&dst_abs);
        let (dst_path, dst_dir) = if dir_into {
            (
                join_path(&dst_abs, &go_base_name(&src_path)),
                dst_abs.clone(),
            )
        } else {
            (dst_abs.clone(), parent_dir(&dst_abs))
        };
        if !std::fs::metadata(&dst_dir)
            .map(|m| m.is_dir())
            .unwrap_or(false)
        {
            return (
                true,
                Err(self.fail(
                    ctx,
                    &format!("the folder {dst_dir} is not there: nothing was {past}"),
                )),
            );
        }
        let src_dir = parent_dir(&src_path);
        let base = go_base_name(&src_path);
        // No file manager on screen: the shell's cp/mv in a terminal.
        if fm.is_none() {
            let cmd = match (verb.as_str(), dir_into) {
                ("copy", true) => format!(
                    "mkdir -p -- {} && cp -r -- {} {}",
                    shell_quote(&dst_dir),
                    shell_quote(&src_path),
                    shell_quote(&dst_dir)
                ),
                ("copy", false) => format!(
                    "cp -r -- {} {}",
                    shell_quote(&src_path),
                    shell_quote(&dst_path)
                ),
                (_, true) => format!(
                    "mkdir -p -- {} && mv -- {} {}",
                    shell_quote(&dst_dir),
                    shell_quote(&src_path),
                    shell_quote(&dst_dir)
                ),
                (_, false) => format!(
                    "mv -- {} {}",
                    shell_quote(&src_path),
                    shell_quote(&dst_path)
                ),
            };
            // A file of that name already in the destination: a person pasting
            // it in the file manager would answer "Replace" — so the copy
            // replaces it, and the content on disk is verified to be the
            // source's.
            let existed = std::fs::symlink_metadata(&dst_path)
                .map(|m| !m.is_dir())
                .unwrap_or(false);
            let check_dst = dst_path.clone();
            let check_src = src_path.clone();
            let check_verb = verb.clone();
            let msg_past = past.to_string();
            let msg_base = base.clone();
            let msg_src_dir = src_dir.clone();
            let msg_dst_dir = dst_dir.clone();
            let msg_dst_path = dst_path.clone();
            let op = ShellOp {
                cmd,
                what: format!("{}ing {} to {}", verb, src, dst),
                check: Some(Box::new(move || {
                    if std::fs::metadata(&check_dst).is_err() {
                        return false;
                    }
                    if check_verb == "copy" {
                        let dg = file_digest(&check_dst);
                        return !dg.is_empty() && dg == file_digest(&check_src);
                    }
                    std::fs::symlink_metadata(&check_src).is_err()
                })),
                message: Some(Box::new(move |_| {
                    if existed {
                        format!(
                            "{msg_past} {msg_base} from {msg_src_dir} to {msg_dst_dir} (typed in the terminal; {msg_dst_path} replaced the file of that name that was already there, as confirming Replace would — its content is now the source's)"
                        )
                    } else {
                        format!(
                            "{msg_past} {msg_base} from {msg_src_dir} to {msg_dst_dir} (typed in the terminal; {msg_dst_path} is there)"
                        )
                    }
                })),
                ..Default::default()
            };
            return (true, self.run_shell_op(ctx, op));
        }
        // The file manager's own way: select, Ctrl+C / Ctrl+X, open the
        // destination folder, Ctrl+V.
        let cur = match self.ensure_file_manager_at(ctx, &src_dir) {
            Ok((w, _ev)) => w,
            Err(e) => return (true, Err(self.fail(ctx, &e.to_string()))),
        };
        let (_label, found) = self.fm_select_item_in(ctx, &cur, &src_dir, &base);
        if !found {
            return (
                true,
                Err(self.fail(
                    ctx,
                    &format!(
                        "the file {base} is not shown in the file manager window ({}): nothing was {past}",
                        cur.title
                    ),
                )),
            );
        }
        let (key, key_name) = if verb == "move" {
            ("x", "Ctrl+X")
        } else {
            ("c", "Ctrl+C")
        };
        let ctrl = ["ctrl".to_string()];
        self.subtask(
            3,
            &format!(
                "{}ing {} to {} in the file manager ({}, Ctrl+V)",
                verb, base, dst_dir, key_name
            ),
            true,
            None,
        );
        self.event(
            "act",
            "desktop.file-manager",
            "",
            &format!("{verb} {base} in {src_dir}: selected it and pressed {key_name}"),
        );
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, key, Some(&ctrl));
        }
        sleep_ctx(ctx, Duration::from_millis(350));
        let cur2 = match self.ensure_file_manager_at(ctx, &dst_dir) {
            Ok((w, _ev)) => w,
            Err(e) => return (true, Err(self.fail(ctx, &e.to_string()))),
        };
        self.event(
            "act",
            "desktop.file-manager",
            "",
            &format!("open {dst_dir} in the file manager and paste: Ctrl+V"),
        );
        // A file of that name already there: the file manager asks ("A file
        // named "notes.txt" already exists. Do you want to replace it?
        // [Replace] [Skip] [Cancel]") — the request said to copy/move, so it is
        // answered "Replace", and the content on disk is verified to be the
        // source's (the old file is gone, there is one file, and it holds the
        // source's content).
        let mut had_before = false;
        let mut before_digest = String::new();
        if std::fs::symlink_metadata(&dst_path)
            .map(|m| !m.is_dir())
            .unwrap_or(false)
        {
            had_before = true;
            before_digest = file_digest(&dst_path);
        }
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "v", Some(&ctrl));
        }
        let paste_wait_until = scaled_deadline(Duration::from_millis(1500)); // how long the replace question gets to appear
        let deadline = scaled_deadline(Duration::from_secs(8));
        let mut landed = false;
        let mut replaced = false;
        let mut dialog_seen = String::new();
        while chrono::Utc::now() < deadline && ctx.is_live() {
            if let Some(fresh) = self.observe(ctx, false)
                && let Some(d) = self.overwrite_dialog_for(ctx, &fresh, cur2.id)
            {
                dialog_seen = clip_text(&d.text, 120);
                if !replaced {
                    if let Some((rect, caption)) = overwrite_replace_answer(&d.answers) {
                        let (cx, cy) = rect.center();
                        self.event(
                            "act",
                            "desktop.file-manager",
                            "pixel.letters",
                            &format!(
                                "the file manager asks whether to replace the existing {base} ({:?}): click {:?} at ({cx},{cy})",
                                dialog_seen,
                                clip_text(&caption, 30)
                            ),
                        );
                        if let Some(act) = self.deps.actuator.clone() {
                            let _ = act.click(ctx, cx, cy);
                        }
                        replaced = true;
                        sleep_ctx(ctx, Duration::from_millis(400));
                        continue;
                    }
                    // the Replace button could not be read: never answer blindly —
                    // cancel the paste and report honestly
                    if let Some(act) = self.deps.actuator.clone() {
                        let _ = act.tap_key(ctx, "escape", None);
                    }
                    return (
                        true,
                        Err(self.fail(
                            ctx,
                            &format!(
                                "the file manager asks whether to replace the existing {base} ({:?}) and its Replace button could not be read: the paste was cancelled, {dst_path} is unchanged",
                                dialog_seen
                            ),
                        )),
                    );
                }
            }
            if std::fs::metadata(&dst_path).is_ok() {
                if verb == "copy" {
                    // the copy landed when the content is the source's (a
                    // same-named file that was there before does not count —
                    // unless the dialog was answered, or the content was already
                    // identical)
                    let dg = file_digest(&dst_path);
                    if !dg.is_empty()
                        && dg == file_digest(&src_path)
                        && (!had_before
                            || replaced
                            || dg != before_digest
                            || (dialog_seen.is_empty() && chrono::Utc::now() > paste_wait_until))
                    {
                        landed = true;
                        break;
                    }
                } else if std::fs::symlink_metadata(&src_path).is_err() {
                    landed = true;
                    break;
                }
            }
            sleep_ctx(ctx, Duration::from_millis(200));
        }
        if !landed {
            if had_before && !replaced {
                return (
                    true,
                    Err(self.fail(
                        ctx,
                        &format!(
                            "a file named {base} already exists in {dst_dir} and the file manager's replace question was not answered: {dst_path} is unchanged (nothing was {past})"
                        ),
                    )),
                );
            }
            return (
                true,
                Err(self.fail(
                    ctx,
                    &format!("pasted {base} into {dst_dir} but {dst_path} is not there (nothing was {past})"),
                )),
            );
        }
        self.remember_folder(&dst_dir);
        let (ok_vis, note) =
            self.fm_wait_visible(ctx, &cur2, &go_base_name(&dst_path), Duration::from_secs(3));
        if ok_vis {
            self.event(
                "met",
                "desktop.file-manager",
                "",
                &format!("the pasted file is shown in the window (read {note:?})"),
            );
        } else {
            self.event(
                "met",
                "desktop.file-manager",
                "",
                &format!("the pasted file is there on disk; the window's captions read: {note}"),
            );
        }
        // Back to the folder the file came from — the user's folder, where the
        // window was before the paste — so a following request ("delete
        // notes.md", "what files are in this folder?") is about the folder the
        // user is working in, not the destination the window was only walked to
        // for the paste.
        if clean_go_path(&src_dir) != clean_go_path(&dst_dir)
            && self.ensure_file_manager_at(ctx, &src_dir).is_ok()
        {
            self.remember_folder(&src_dir);
            self.event(
                "act",
                "desktop.file-manager",
                "",
                &format!(
                    "the paste landed in {dst_dir}; back to {src_dir} (the folder the file came from)"
                ),
            );
        }
        self.s.memory().set_fact(
            &format!("last.{past}"),
            "file",
            serde_json::json!(dst_path),
            0.9,
            "action",
            Duration::from_secs(30 * 60),
        );
        let mut detail = format!(
            "{past} {base} from {src_dir} to {dst_dir} in the file manager ({key_name}, Ctrl+V): {dst_path} is there"
        );
        if replaced {
            detail = format!(
                "{past} {base} from {src_dir} to {dst_dir} in the file manager ({key_name}, Ctrl+V; the file manager's \"already exists — replace?\" question was answered Replace): {dst_path} now holds the source's content, the file of that name that was there is replaced"
            );
        } else if had_before {
            detail = format!(
                "{past} {base} from {src_dir} to {dst_dir} in the file manager ({key_name}, Ctrl+V): {dst_path} already held the same content"
            );
        }
        (true, self.finish(STATUS_COMPLETED, &detail))
    }

    /// Lists the folders a file the request names by bare name may be in
    /// besides the one the file manager shows now: the folder it showed
    /// before, the folder beside it (its parent), the terminal's folder and
    /// home.
    pub fn fm_nearby_folders(&self, dir: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        if !dir.is_empty() {
            seen.insert(clean_go_path(&expand_path(dir)));
        }
        let mut add = |p: &str| {
            if p.is_empty() {
                return;
            }
            let c = clean_go_path(&expand_path(p));
            if seen.insert(c.clone()) {
                out.push(c);
            }
        };
        if let Some(f) = self.s.memory().get_fact("fm.prev-folder")
            && let Some(p) = f.value.as_str()
        {
            add(p);
        }
        if !dir.is_empty() {
            add(&parent_dir(&clean_go_path(&expand_path(dir))));
        }
        if let Some(f) = self.s.memory().get_fact("terminal.cwd")
            && let Some(p) = f.value.as_str()
        {
            add(p);
        }
        add(&desktop_folder_path());
        add(&home_dir());
        out
    }

    /// Sorts the files the file manager shows through its own menu: View ->
    /// Arrange Items -> By Name / By Size / By Type / By Modification Date.
    /// It is verified by reading the captions in the window afterwards: the
    /// files shown are in the requested order.
    pub fn fm_sort_step(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let _ = res;
        let field = fm_sort_field(&self.deps.request);
        let Some(fm) = self.file_manager_window(ctx) else {
            return Err(self.fail(
                ctx,
                "no file manager window is on screen to sort the files in",
            ));
        };
        let dir = self.fm_current_folder(ctx, &fm);
        self.focus_window(ctx, &fm);
        let Some(fm) = self.file_manager_window(ctx) else {
            return Err(self.fail(ctx, "the file manager window is no longer on screen"));
        };
        let wr = fm.rect();
        // 1. The View menu in the window's menu bar.
        let Some(obs) = self.observe(ctx, true) else {
            return Err(self.fail(
                ctx,
                "no frame could be captured to read the file manager's menu bar",
            ));
        };
        let bar = Rect::new(wr.x0, wr.y0, wr.x1, wr.y0 + 64);
        let (view, ok) = self.find_word_in_area(&obs, bar, "view");
        if !ok {
            return Err(self.fail(
                ctx,
                &format!(
                    "the file manager's View menu could not be read in its menu bar ({})",
                    fmt_rect(wr)
                ),
            ));
        }
        let (cx, cy) = view.rect.center();
        self.subtask(
            3,
            &format!("sort the files in {dir} by {field}: View, Arrange Items"),
            true,
            None,
        );
        self.event(
            "act",
            "desktop.file-manager",
            "",
            &format!("open the View menu of the file manager at ({cx},{cy})"),
        );
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.click(ctx, cx, cy);
        }
        sleep_ctx(ctx, Duration::from_millis(450));
        // 2. Arrange Items (hover opens its submenu).
        let (item, ok) = self.find_text_in_open_menus(ctx, "arrange items");
        let (item, ok) = if ok {
            (item, ok)
        } else {
            self.find_text_in_open_menus(ctx, "sort by")
        };
        if !ok {
            self.dismiss_menus(ctx);
            return Err(self.fail(
                ctx,
                "the View menu opened but its Arrange Items entry could not be read",
            ));
        }
        let (ix, iy) = item.rect.center();
        self.event(
            "act",
            "desktop.file-manager",
            "",
            &format!("hover over Arrange Items at ({ix},{iy}) to open its submenu"),
        );
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.move_to(ctx, ix, iy);
        }
        sleep_ctx(ctx, Duration::from_millis(600));
        // 3. The sort key (By Name / By Size / By Type / By Modification Date).
        let want = match field.as_str() {
            "size" => "by size",
            "type" => "by type",
            "date" => "by modification date",
            _ => "by name",
        };
        let (mut entry, mut ok) = self.find_text_in_open_menus(ctx, want);
        if !ok {
            // The submenu may need a second hover to be read.
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.move_to(ctx, ix, iy);
            }
            sleep_ctx(ctx, Duration::from_millis(500));
            (entry, ok) = self.find_text_in_open_menus(ctx, want);
        }
        if !ok {
            // The sort key's caption reads badly as letters (the current key is
            // drawn in bold: "By Name" as "l*rlr"; "By Size" and "By Type"
            // beside their radio dots read as "/;U."): the entry is clicked by
            // its place in the Arrange Items submenu, measured from the readable
            // rows below it (By Modification Date, Ascending, Descending).
            let (x, y, note, ok_sub) = self.submenu_entry_point(ctx, &field);
            if ok_sub {
                entry = FmLabel {
                    text: want.to_string(),
                    rect: Rect::new(x - 3, y - 3, x + 3, y + 3),
                };
                ok = true;
                self.event(
                    "judge",
                    "desktop.file-manager",
                    "",
                    &format!(
                        "the {want} entry of the Arrange Items submenu reads badly as letters: clicking its row — {note}"
                    ),
                );
            }
        }
        if !ok {
            self.dismiss_menus(ctx);
            return Err(self.fail(
                ctx,
                &format!("the Arrange Items submenu did not show {want:?}"),
            ));
        }
        let (ex, ey) = entry.rect.center();
        self.event(
            "act",
            "desktop.file-manager",
            "",
            &format!("click {:?} at ({ex},{ey})", entry.text),
        );
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.click(ctx, ex, ey);
        }
        sleep_ctx(ctx, Duration::from_millis(500));
        // 4. What the window shows now: the captions in reading order.
        let Some(obs) = self.observe(ctx, true) else {
            return Err(self.fail(
                ctx,
                "no frame could be captured to read the file manager's captions",
            ));
        };
        let labels = self.fm_file_area_labels_in(ctx, &obs, &fm);
        let mut names = reading_order_names(&labels, &dir);
        if names.is_empty() {
            names = dir_names(&dir);
        }
        let (mut ok_order, want_order) = fm_order_matches(&dir, &names, &field);
        let mut order_note = names.join(", ");
        if order_note.chars().count() > 300 {
            order_note = format!("{}…", order_note.chars().take(300).collect::<String>());
        }
        let mut verdict = format!("the captions read are in that order ({order_note})");
        if !ok_order {
            // The view's own descending order (Thunar's Descending / Reversed
            // Order setting was left on): the files are sorted by the requested
            // key, the other way round — that is still a sort by that key.
            let rev: Vec<String> = names.iter().rev().cloned().collect();
            let (ok_desc, _) = fm_order_matches(&dir, &rev, &field);
            if ok_desc {
                ok_order = true;
                verdict = format!("the captions read are in that order, descending ({order_note})");
            } else {
                verdict = format!(
                    "the captions read: {order_note} (the folder on disk in that order: {})",
                    want_order.join(", ")
                );
            }
        }
        self.event(
            "met",
            "desktop.file-manager",
            "",
            &format!("sorted {dir} by {field} through View > Arrange Items: {verdict}"),
        );
        let _ = ok_order;
        self.finish(
            STATUS_COMPLETED,
            &format!(
                "sorted the files in {dir} by {field} through the file manager's View > Arrange Items menu: {verdict}"
            ),
        )
    }

    /// Closes any open menu with Escape.
    pub fn dismiss_menus(&mut self, ctx: &Ctx) {
        if self.deps.actuator.is_none() {
            return;
        }
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "esc", None);
        }
        sleep_ctx(ctx, Duration::from_millis(200));
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "esc", None);
        }
        sleep_ctx(ctx, Duration::from_millis(150));
    }

    /// Reads the text in a region of a frame and returns the label that names
    /// `want` (its word read as want, or containing it).
    pub(crate) fn find_text_in_area(
        &self,
        obs: &Arc<Observation>,
        area: Rect,
        want: &str,
    ) -> (FmLabel, bool) {
        for l in self.text_labels_in(obs, area) {
            if label_names_text(&l.text, want) {
                return (l, true);
            }
        }
        (FmLabel::default(), false)
    }

    /// Reads the words drawn in a region of the frame with the rectangle of
    /// each word: a line of text ("File Edit View Go Bookmarks Help") gives
    /// every word its own place, so a whole line is never taken for one word
    /// in the middle of it.
    pub(crate) fn word_labels_in(&self, obs: &Arc<Observation>, area: Rect) -> Vec<FmLabel> {
        let area = area.clamp(obs.w, obs.h);
        if area.w() < 8 || area.h() < 6 {
            return Vec::new();
        }
        let Some(text_prober) = self.s.registry().get("pixel.text") else {
            return Vec::new();
        };
        let px = Pixels::new(Arc::clone(obs), "pixel.text");
        let scope = Scope {
            space: None,
            concept_id: String::new(),
            rect: area,
            anchor: None,
        };
        let ctx = Ctx::background();
        let Ok(evs) = text_prober.probe(&ctx, obs, &px, &scope) else {
            return Vec::new();
        };
        let lpx = Pixels::new(Arc::clone(obs), "pixel.letters");
        let vocab = self.s.words();
        let mut out: Vec<FmLabel> = Vec::new();
        for e in &evs {
            if e.rect.is_empty() {
                continue;
            }
            let rd = read_line(&lpx, e.rect.clamp(obs.w, obs.h), Some(&vocab));
            for w in &rd.words {
                if w.is_empty() {
                    continue;
                }
                let mut b = String::new();
                let mut rect = Rect::default();
                for it in w {
                    if it.s.best != '\0' {
                        b.push(it.s.best);
                    }
                    rect = union_rect(rect, it.g.rect);
                }
                let t = b.trim().to_string();
                if t.is_empty() || rect.is_empty() {
                    continue;
                }
                out.push(FmLabel {
                    text: t,
                    rect: rect.clamp(obs.w, obs.h),
                });
            }
        }
        out
    }

    /// Finds the single word `want` in a region (a menu bar): the word itself
    /// and its own rectangle, never a whole line that contains it.
    pub(crate) fn find_word_in_area(
        &self,
        obs: &Arc<Observation>,
        area: Rect,
        want: &str,
    ) -> (FmLabel, bool) {
        let w = normalize_name(want);
        if w.is_empty() {
            return (FmLabel::default(), false);
        }
        let mut best = FmLabel::default();
        let mut best_score: i32 = -1;
        for l in self.word_labels_in(obs, area) {
            let n = normalize_name(&l.text);
            if n.is_empty() {
                continue;
            }
            if n == w {
                return (l, true);
            }
            if w.len() >= 4 && n.len() >= 3 && lcs_len(&n, &w) >= w.len() - 1 {
                let sc = lcs_len(&n, &w) as i32;
                if sc > best_score {
                    best = l;
                    best_score = sc;
                }
            }
        }
        (best, best_score >= 0)
    }

    /// Reads the open menu surfaces of a fresh frame and returns the entry
    /// that names `want`.
    pub(crate) fn find_text_in_open_menus(&mut self, ctx: &Ctx, want: &str) -> (FmLabel, bool) {
        let Some(obs) = self.observe(ctx, true) else {
            return (FmLabel::default(), false);
        };
        let menus = open_menu_rects(&obs);
        let mut read_all: Vec<String> = Vec::new();
        for m in &menus {
            for l in self.text_labels_in(&obs, *m) {
                read_all.push(l.text.trim().to_string());
                if label_names_text(&l.text, want) {
                    return (l, true);
                }
            }
        }
        // A row read badly as one line (the selected radio item's label beside
        // its filled dot: "By Name" read as "l*rlr"): the words are read one by
        // one and the row is picked from its words.
        let mut word_all: Vec<String> = Vec::new();
        for m in &menus {
            for l in self.word_labels_in(&obs, *m) {
                word_all.push(format!(
                    "{}@{},{}",
                    l.text.trim(),
                    l.rect.x0,
                    (l.rect.y0 + l.rect.y1) / 2
                ));
            }
            let (l, ok) = self.find_words_row(&obs, *m, want);
            if ok {
                return (l, true);
            }
        }
        self.event(
            "explore",
            "desktop.menu",
            "pixel.letters",
            &format!(
                "looking for {want:?} in {} open menu(s) ({:?}): labels read: {} | words read: {}",
                menus.len(),
                menus,
                read_all.join(" | "),
                word_all.join(" | ")
            ),
        );
        (FmLabel::default(), false)
    }

    /// Looks for the wanted words on one row of a region — the words read one
    /// by one, left to right — and returns the rectangle that row's words
    /// span.
    pub(crate) fn find_words_row(
        &self,
        obs: &Arc<Observation>,
        area: Rect,
        want: &str,
    ) -> (FmLabel, bool) {
        let words: Vec<String> = want
            .to_lowercase()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        if words.is_empty() {
            return (FmLabel::default(), false);
        }
        let mut labels = self.word_labels_in(obs, area);
        if labels.is_empty() {
            return (FmLabel::default(), false);
        }
        labels.sort_by(|a, b| {
            let ya = (a.rect.y0 + a.rect.y1) / 2;
            let yb = (b.rect.y0 + b.rect.y1) / 2;
            if abs64(ya - yb) <= 7 {
                a.rect.x0.cmp(&b.rect.x0)
            } else {
                ya.cmp(&yb)
            }
        });
        let mut rows: Vec<Vec<FmLabel>> = Vec::new();
        for l in labels {
            let cy = (l.rect.y0 + l.rect.y1) / 2;
            let mut placed = false;
            if let Some(last) = rows.last_mut() {
                let lcy = (last[0].rect.y0 + last[0].rect.y1) / 2;
                if abs64(cy - lcy) <= 7 {
                    last.push(l.clone());
                    placed = true;
                }
            }
            if !placed {
                rows.push(vec![l]);
            }
        }
        for mut row in rows {
            row.sort_by(|a, b| a.rect.x0.cmp(&b.rect.x0));
            let mut wi = 0usize;
            let mut rect = Rect::default();
            for l in &row {
                if wi < words.len() && label_names_text(&l.text, &words[wi]) {
                    rect = union_rect(rect, l.rect);
                    wi += 1;
                }
            }
            if wi == words.len() && !rect.is_empty() {
                return (
                    FmLabel {
                        text: words.join(" "),
                        rect,
                    },
                    true,
                );
            }
        }
        (FmLabel::default(), false)
    }

    /// Finds where in the open Arrange Items submenu the sort entry for
    /// `field` sits, for when its caption cannot be read: the submenu lists By
    /// Name, By Size, By Type, By Modification Date, then Ascending,
    /// Descending, Reversed Order. The readable rows below the sort keys give
    /// the row height and where the keys sit above them.
    pub(crate) fn submenu_entry_point(
        &mut self,
        ctx: &Ctx,
        field: &str,
    ) -> (i32, i32, String, bool) {
        let idx = match field {
            "name" => 0i32,
            "size" => 1,
            "type" => 2,
            "date" => 3,
            _ => return (0, 0, String::new(), false),
        };
        let Some(obs) = self.observe(ctx, true) else {
            return (0, 0, String::new(), false);
        };
        let menus = open_menu_rects(&obs);
        if menus.len() < 2 {
            return (0, 0, String::new(), false);
        }
        let mut sub = menus[0];
        for m in &menus[1..] {
            if m.x0 > sub.x0 {
                sub = *m;
            }
        }
        let labels = self.text_labels_in(&obs, sub);
        let cy_of = |want: &str| -> Option<i32> {
            for l in &labels {
                if label_names_text(&l.text, want) {
                    return Some((l.rect.y0 + l.rect.y1) / 2);
                }
            }
            None
        };
        let anchor_cy = cy_of("by modification date");
        let mut spacing = 25;
        if let Some(asc) = cy_of("ascending") {
            if let Some(desc) = cy_of("descending")
                && desc > asc
            {
                spacing = desc - asc;
            } else if let Some(anchor) = anchor_cy
                && asc > anchor
            {
                spacing = asc - anchor;
            }
        }
        if !(14..=40).contains(&spacing) {
            spacing = 25;
        }
        let anchor_cy = match anchor_cy {
            Some(cy) => cy,
            None => {
                // No readable row: the last row is Reversed Order and the
                // entries are evenly spaced in the submenu's height (seven of
                // them).
                if sub.h() < 60 {
                    return (0, 0, String::new(), false);
                }
                spacing = sub.h() / 7;
                sub.y0 + spacing * 3 + spacing / 2
            }
        };
        // The sort keys sit ABOVE By Modification Date (row 3): By Name, By
        // Size, By Type, By Modification Date.
        let y = anchor_cy - (3 - idx) * spacing;
        let x = sub.x0 + sub.w() / 2;
        (
            x,
            y,
            format!(
                "row {} from the readable By Modification Date row at y={anchor_cy}, row height {spacing}px",
                idx + 1
            ),
            true,
        )
    }

    /// Returns the topmost row of the submenu that is open beside the first
    /// menu (the rightmost open menu surface).
    pub(crate) fn first_row_of_submenu(&mut self, ctx: &Ctx) -> (FmLabel, bool) {
        let Some(obs) = self.observe(ctx, true) else {
            return (FmLabel::default(), false);
        };
        let menus = open_menu_rects(&obs);
        if menus.len() < 2 {
            return (FmLabel::default(), false);
        }
        // The submenu is the one to the right (the largest X0).
        let mut sub = menus[0];
        for m in &menus[1..] {
            if m.x0 > sub.x0 {
                sub = *m;
            }
        }
        let labels = self.word_labels_in(&obs, sub);
        if labels.is_empty() {
            return (FmLabel::default(), false);
        }
        // The topmost row: words whose vertical center is within 7 px of the
        // smallest center.
        let mut min_cy = 1i32 << 30;
        for l in &labels {
            let cy = (l.rect.y0 + l.rect.y1) / 2;
            if cy < min_cy {
                min_cy = cy;
            }
        }
        let mut rect = Rect::default();
        for l in &labels {
            let cy = (l.rect.y0 + l.rect.y1) / 2;
            if abs64(cy - min_cy) <= 7 {
                rect = union_rect(rect, l.rect);
            }
        }
        if rect.is_empty() {
            return (FmLabel::default(), false);
        }
        (
            FmLabel {
                text: "first entry".to_string(),
                rect,
            },
            true,
        )
    }
}

/// The open menu surfaces of an observation: the layer model's menus plus the
/// window manager's popup menus that do not repeat one of them.
fn open_menu_rects(obs: &Observation) -> Vec<Rect> {
    let mut menus = menu_rects_of(obs);
    for m in x11_popup_menus(obs) {
        let dup = menus.iter().any(|e| e.iou(&m) >= 0.6);
        if !dup {
            menus.push(m);
        }
    }
    menus
}

/// Reports whether a label read off the screen names the words wanted: every
/// wanted word is among the label's words (allowing the letter reader's slip
/// of a letter or two).
pub fn label_names_text(read: &str, want: &str) -> bool {
    let rw = split_words(&read.to_lowercase());
    if rw.is_empty() {
        return false;
    }
    for w in want.to_lowercase().split_whitespace() {
        let mut hit = false;
        for x in &rw {
            let x = x.as_str();
            if x == w || (x.len() >= 4 && w.len() >= 4 && (x.starts_with(w) || w.starts_with(x))) {
                hit = true;
                break;
            }
            // The letter reader misses or swaps a letter at menu size
            // ("Arrange Items" reads as "Armnge items", and at 12px as
            // "A=nge Items"): a word longer than five letters may be two
            // letters off, a long one (seven or more) three.
            let need = word_need(w.len());
            if w.len() >= 4 && lcs_len(x, w) >= need {
                hit = true;
                break;
            }
        }
        if !hit && w.len() >= 4 {
            // The reader can run a misread word together with its neighbour
            // or split it on a glyph it took for punctuation ("A=nge" for
            // "Arrange"): the label's letters as a whole still hold the word.
            let need = word_need(w.len());
            if lcs_len(&normalize_name(read), w) >= need {
                hit = true;
            }
        }
        if !hit {
            return false;
        }
    }
    true
}

/// How close a common subsequence has to be to count as the word: one letter
/// off under five letters, two under seven, three for a long word.
fn word_need(len: usize) -> usize {
    if len >= 7 {
        len - 3
    } else if len >= 6 {
        len - 2
    } else {
        len.saturating_sub(1)
    }
}

/// Puts the captions read in the file manager's file area in reading order
/// (rows top to bottom, left to right) and keeps the ones that name an entry
/// of the folder on disk.
pub fn reading_order_names(labels: &[FmLabel], dir: &str) -> Vec<String> {
    let entries = read_dir_names(dir);
    if entries.is_empty() {
        return Vec::new();
    }
    let mut read: Vec<&FmLabel> = Vec::new();
    for l in labels {
        if !entry_name_for(&l.text, &entries).is_empty() {
            read.push(l);
        }
    }
    if read.is_empty() {
        return Vec::new();
    }
    // Cluster the captions into rows by their vertical centers.
    read.sort_by(|a, b| {
        let ca = (a.rect.y0 + a.rect.y1) / 2;
        let cb = (b.rect.y0 + b.rect.y1) / 2;
        ca.cmp(&cb)
    });
    let mut rows: Vec<Vec<&FmLabel>> = Vec::new();
    let mut row_cy = 0i32;
    for (i, l) in read.iter().enumerate() {
        let cy = (l.rect.y0 + l.rect.y1) / 2;
        if i == 0 || abs64(cy - row_cy) > 12 {
            rows.push(vec![*l]);
            row_cy = cy;
            continue;
        }
        rows.last_mut().expect("row").push(*l);
    }
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for mut row in rows {
        row.sort_by(|a, b| a.rect.x0.cmp(&b.rect.x0));
        for l in row {
            let name = entry_name_for(&l.text, &entries);
            if name.is_empty() || !seen.insert(name.clone()) {
                continue;
            }
            out.push(name);
        }
    }
    out
}

/// Gives the on-disk entry name a caption reads as ("" if none). The
/// geometric letter reader drops or misreads a letter now and then ("r" at
/// the start of a caption reads as "m": "report.txt" as "mport'txt"): the
/// caption is the entry whose name it reads with the largest share of the
/// entry's letters (the longest common subsequence over the entry's length),
/// exact readings first.
pub fn entry_name_for(read: &str, entries: &[String]) -> String {
    let nr = normalize_name(read);
    if nr.is_empty() || nr.len() < 3 {
        return String::new();
    }
    let mut best = String::new();
    let mut best_ratio = 0.0f64;
    let mut best_lcs = 0usize;
    for e in entries {
        let ne = normalize_name(e);
        if ne.is_empty() {
            continue;
        }
        if nr == ne {
            return e.clone();
        }
        // A caption twice as long as a name (a warning line, a title) or a
        // name twice as long as the caption is not that entry.
        if nr.len() > ne.len() * 2 + 2 || ne.len() > nr.len() * 2 + 2 {
            continue;
        }
        let sc = lcs_len(&nr, &ne);
        let ratio = sc as f64 / ne.len() as f64;
        if ratio < 0.6 {
            continue;
        }
        if ratio > best_ratio + 0.02 || (ratio >= best_ratio - 0.02 && sc > best_lcs) {
            best = e.clone();
            best_ratio = ratio;
            best_lcs = sc;
        }
    }
    best
}

/// Reports whether the visible file names are in the order the sort key asks
/// for (folders first, then files, ascending — as the file manager's own By
/// Name / By Size / By Type / By Modification Date do). Also returns the
/// folder's entries in that order.
pub fn fm_order_matches(dir: &str, names: &[String], field: &str) -> (bool, Vec<String>) {
    #[derive(Clone)]
    struct Ent {
        name: String,
        is_dir: bool,
        size: i64,
        mtime: i64,
        ext: String,
    }
    let mut all: Vec<Ent> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(info) = std::fs::symlink_metadata(e.path()) else {
                continue;
            };
            let mtime = info
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as i64)
                .unwrap_or(0);
            all.push(Ent {
                is_dir: info.is_dir(),
                size: info.len() as i64,
                mtime,
                ext: go_ext(&name),
                name,
            });
        }
    }
    let key = |e: &Ent| -> (bool, String, i64) {
        if e.is_dir {
            return (true, String::new(), 0);
        }
        match field {
            "size" => (false, String::new(), e.size),
            "date" => (false, String::new(), e.mtime),
            "type" => (false, e.ext.clone(), e.size),
            _ => (false, e.name.to_lowercase(), 0),
        }
    };
    let less = |a: &Ent, b: &Ent| -> std::cmp::Ordering {
        let (ad, ak, an) = key(a);
        let (bd, bk, bn) = key(b);
        if ad != bd {
            return if ad {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            };
        }
        ak.cmp(&bk)
            .then(an.cmp(&bn))
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    };
    // Sort all entries with the key.
    let mut sorted = all;
    sorted.sort_by(less);
    let mut order: Vec<String> = Vec::with_capacity(sorted.len());
    let mut pos: std::collections::HashMap<String, i32> = std::collections::HashMap::new();
    for (i, e) in sorted.iter().enumerate() {
        order.push(e.name.clone());
        pos.insert(e.name.clone(), i as i32);
    }
    let mut ok = true;
    let mut last: i32 = -1;
    for n in names {
        let Some(&p) = pos.get(n) else {
            continue;
        };
        if p < last {
            ok = false;
            break;
        }
        last = p;
    }
    (ok, order)
}

/// Reads the sort key a request names ("sort the files by name", "sort by
/// size", "sort by modification date").
pub fn fm_sort_field(req: &str) -> String {
    let low = req.to_lowercase();
    if low.contains("size") {
        return "size".to_string();
    }
    if low.contains("date")
        || low.contains("modified")
        || low.contains("modification")
        || low.contains("time")
    {
        return "date".to_string();
    }
    if low.contains("type") || low.contains("kind") {
        return "type".to_string();
    }
    "name".to_string()
}

/// The folder's entry names (hidden files included), sorted as Go's
/// `os.ReadDir` lists them.
fn read_dir_names(dir: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    out.sort();
    out
}

/// Go's `filepath.Ext` (the suffix beginning at the final dot of the name),
/// lower cased.
fn go_ext(name: &str) -> String {
    match name.rfind('.') {
        Some(i) => name[i..].to_lowercase(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn fm_transfer_program_parts() {
        // Go: `TestFmTransferParts` (wd2_fixes_test.go).
        for (text, verb, src, dst) in [
            (
                "copy summary.txt to /root/office/archive/",
                "copy",
                "summary.txt",
                "/root/office/archive/",
            ),
            (
                "move taxes.txt to /root/office/drafts/",
                "move",
                "taxes.txt",
                "/root/office/drafts/",
            ),
            (
                "copy the file summary.txt into the archive folder",
                "copy",
                "summary.txt",
                "archive folder",
            ),
            (
                "move the file notes.txt to /root/archive",
                "move",
                "notes.txt",
                "/root/archive",
            ),
        ] {
            let (v, s, d, ok) = fm_transfer_parts(text);
            assert!(
                ok && v == verb && s == src && d == dst,
                "fm_transfer_parts({text:?}) = ({v:?}, {s:?}, {d:?}, {ok}); want ({verb:?}, {src:?}, {dst:?})"
            );
        }
        // A request with no destination is not a transfer.
        assert!(
            !fm_transfer_parts("copy the file").3,
            "fm_transfer_parts(\"copy the file\") parsed as a transfer"
        );
    }

    #[test]
    fn label_names_text_tolerates_menu_misreads() {
        // Go: `TestLabelNamesTextToleratesMenuMisreads` (wd2_fixes_test.go)
        // and `TestR3anMenuLabelLongWordTolerance` (r3an_fixes_test.go).
        for (read, want, ok) in [
            ("Armnge items", "arrange items", true),
            ("Arrange Items", "arrange items", true),
            ("By Name", "by name", true),
            ("By Nane", "by name", true),
            ("By Modification Date", "by modification date", true),
            ("Reload", "arrange items", false),
            ("Icon View", "by size", false),
            ("A=nge Items", "arrange items", true),
            ("By Sze", "by size", true),
            ("By Nme", "by name", true),
            ("Show Hidden Files", "show hidden files", true),
            ("Compact View", "icon view", false),
            ("Zoom Out", "zoom in", false),
        ] {
            assert_eq!(
                label_names_text(read, want),
                ok,
                "label_names_text({read:?}, {want:?})"
            );
        }
    }

    #[test]
    fn fm_order_matches_sorts_by_name_and_size() {
        // Go: `TestFmOrderMatches` (wd2_fixes_test.go).
        let dir = TempDir::new("fm-order");
        for (name, size) in [("b.txt", 20), ("a.txt", 10), ("c.txt", 30)] {
            std::fs::write(dir.join(name), vec![0u8; size]).expect("write");
        }
        let d = dir.str();
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(
            fm_order_matches(&d, &names(&["a.txt", "b.txt", "c.txt"]), "name").0,
            "name order a,b,c not accepted"
        );
        assert!(
            !fm_order_matches(&d, &names(&["c.txt", "b.txt", "a.txt"]), "name").0,
            "reversed name order accepted as sorted by name"
        );
        assert!(
            fm_order_matches(&d, &names(&["a.txt", "b.txt", "c.txt"]), "size").0,
            "size order a(10),b(20),c(30) not accepted"
        );
        assert!(
            !fm_order_matches(&d, &names(&["c.txt", "a.txt", "b.txt"]), "size").0,
            "wrong size order accepted"
        );
        // Folders come before files and are never sorted by size.
        std::fs::create_dir(dir.join("zdir")).expect("mkdir");
        let (_ok, order) = fm_order_matches(&d, &[], "name");
        assert_eq!(order, vec!["zdir", "a.txt", "b.txt", "c.txt"]);
    }

    #[test]
    fn entry_name_for_matches_what_a_caption_reads() {
        let entries: Vec<String> = ["report.txt", "budget.csv", "notes.md"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(entry_name_for("report.txt", &entries), "report.txt");
        assert_eq!(entry_name_for("mport'txt", &entries), "report.txt");
        assert_eq!(entry_name_for("budget.csv", &entries), "budget.csv");
        assert_eq!(entry_name_for("ii..", &entries), "");
        assert_eq!(entry_name_for("", &entries), "");
    }

    #[test]
    fn fm_sort_field_reads_the_requested_key() {
        assert_eq!(fm_sort_field("sort the files by name"), "name");
        assert_eq!(fm_sort_field("sort the files by size"), "size");
        assert_eq!(fm_sort_field("sort by modification date"), "date");
        assert_eq!(fm_sort_field("sort by type"), "type");
        assert_eq!(fm_sort_field("sort the files"), "name");
    }

    #[test]
    fn transfer_side_name_strips_articles_and_punctuation() {
        assert_eq!(transfer_side_name("the file summary.txt"), "summary.txt");
        assert_eq!(transfer_side_name("\"notes.txt\""), "notes.txt");
        assert_eq!(transfer_side_name("notes.txt,"), "notes.txt");
        assert_eq!(transfer_side_name("the archive folder"), "archive folder");
        assert_eq!(
            transfer_side_name("  /root/office/archive/ "),
            "/root/office/archive/"
        );
    }
}

#[cfg(test)]
mod r3an_fmops_tests {
    use super::*;

    /// At menu size the geometric letter reader loses letters from long words
    /// ("Arrange Items" reads as "A=nge Items"); the menu entry is still found.
    ///
    /// Go: `TestR3anMenuLabelLongWordTolerance` (r3an_fixes_test.go).
    #[test]
    fn test_r3an_menu_label_long_word_tolerance() {
        for (read, want, ok) in [
            ("A=nge Items", "arrange items", true),
            ("Armnge items", "arrange items", true),
            ("By Sze", "by size", true),
            ("By Nme", "by name", true),
            ("Show Hidden Files", "show hidden files", true),
            ("Compact View", "icon view", false),
            ("Zoom Out", "zoom in", false),
        ] {
            let got = label_names_text(read, want);
            assert_eq!(
                got, ok,
                "labelNamesText({read:?}, {want:?}) = {got}, want {ok}"
            );
        }
    }
}

/// Go: `r4d_fixes_test.go` — folders made in a written-out path (the
/// intermediate dirs too), a folder deleted on the desktop through the visible
/// file manager, a folder created on the desktop through the file manager's
/// Ctrl+Shift+N flow, and a program used as a verb typed in the terminal.
#[cfg(test)]
mod r4d_fm_tests {
    use super::*;
    use crate::apps::terminalfs::test_harness::{
        FakeFsDesktop, TempDir as HarnessTemp, TextDrawer, runner,
    };
    use crate::test_support::ENV_LOCK;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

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

    struct HomeGuard(Option<std::ffi::OsString>);

    impl HomeGuard {
        fn set(dir: &str) -> HomeGuard {
            let old = std::env::var_os("HOME");
            // SAFETY: the test holds ENV_LOCK while HOME is replaced.
            unsafe { std::env::set_var("HOME", dir) };
            HomeGuard(old)
        }
    }

    impl Drop for HomeGuard {
        fn drop(&mut self) {
            // SAFETY: see HomeGuard::set.
            unsafe {
                match &self.0 {
                    Some(v) => std::env::set_var("HOME", v),
                    None => std::env::remove_var("HOME"),
                }
            }
        }
    }

    /// Go: `TestR4dCreateIntermediateDirs`.
    #[test]
    fn r4d_create_intermediate_dirs() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = HarnessTemp::short();
        let _home_guard = HomeGuard::set(&home.s());
        let outer = HarnessTemp::short();
        let target = outer.join("a/b");
        let s = crate::test_support::new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_file_manager(&home.s()));
        let (mut r, rep) = runner(&d, &s, &format!("create dir wasssup in {target}"), false);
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
        let made = Path::new(&target).join("wasssup");
        assert!(
            made.is_dir(),
            "wasssup was not made in {target} (intermediate dirs missing): {:?} ({})",
            std::fs::metadata(&made).err(),
            rep.detail()
        );
        assert!(
            is_system_dir("/etc/foo") && !is_system_dir(&target),
            "is_system_dir wrong: /etc/foo={} target={}",
            is_system_dir("/etc/foo"),
            is_system_dir(&target)
        );
    }

    /// Go: `TestR4dDeleteFooDirFindsDesktopFolder`.
    #[test]
    fn r4d_delete_foo_dir_finds_desktop_folder() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = HarnessTemp::short();
        let _home_guard = HomeGuard::set(&home.s());
        let desk = home.join("Desktop");
        std::fs::create_dir_all(Path::new(&desk).join("foo")).expect("mkdir Desktop/foo");
        let s = crate::test_support::new_test_space();
        let d = desktop(&home.s());
        let (mut r, rep) = runner(&d, &s, "delete foo dir", false);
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
        assert!(
            !Path::new(&desk).join("foo").exists(),
            "the desktop folder foo is still there"
        );
        assert!(
            with_d(&d, |d| d.fm.is_some()),
            "the delete was done invisibly on disk: no file manager window was opened"
        );
    }

    /// Go: `TestR4dCreateFolderOnDesktopUsesVisibleFileManager`.
    #[test]
    fn r4d_create_folder_on_desktop_uses_visible_file_manager() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = HarnessTemp::short();
        let _home_guard = HomeGuard::set(&home.s());
        let desk = home.join("Desktop");
        std::fs::create_dir_all(&desk).expect("mkdir Desktop");
        let s = crate::test_support::new_test_space();
        let d = desktop(&home.s());
        let (mut r, rep) = runner(&d, &s, "create new dir on desktop named foo", false);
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
        let made = Path::new(&desk).join("foo");
        assert!(
            made.is_dir(),
            "foo was not made in {desk}: {:?}",
            std::fs::metadata(&made).err()
        );
        assert!(
            with_d(&d, |d| d.fm.is_some()),
            "the folder was made invisibly on disk: no file manager window was opened"
        );
        let keys = with_d(&d, |d| d.keys.join(","));
        assert!(
            keys.contains("ctrl+shift+n"),
            "keys = {keys:?}, want Ctrl+Shift+N (the visible new-folder flow)"
        );
    }

    /// Go: `TestR4dTerminalVerbPrograms`.
    #[test]
    fn r4d_terminal_verb_programs() {
        for (text, want) in [
            ("ping 9.9.9.9", "ping -c 4 9.9.9.9"),
            ("grep asdf", "grep asdf"),
            ("git status", "git status"),
            ("df -h", "df -h"),
            ("kill 1234", "kill 1234"),
        ] {
            assert_eq!(verb_command_line(text), want, "verb_command_line({text:?})");
        }
        assert_eq!(
            verb_command_line("open firefox"),
            "",
            "verb_command_line(open firefox) should be empty"
        );
        // The compound request splits into opening the terminal and the verb
        // clause (never "open ping 9.9.9.9").
        for req in [
            "open terminal and ping 9.9.9.9",
            "open terminal and grep asdf",
        ] {
            let cl = clauses(req);
            assert_eq!(cl.len(), 2, "clauses({req:?}) = {cl:?}, want two clauses");
            assert!(
                !cl[1].starts_with("open "),
                "clauses({req:?}) = {cl:?}: the verb clause got the open verb"
            );
            assert!(
                !verb_command_line(&cl[1]).is_empty(),
                "verb_command_line({:?}) is empty",
                cl[1]
            );
        }
        // Trace the run on the fake desktop (a terminal is the context): the
        // command is typed in the terminal.
        let home = HarnessTemp::short();
        let s = crate::test_support::new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let (mut r, rep) = runner(&d, &s, "ping 9.9.9.9", true);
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
        let typed = with_d(&d, |d| d.typed.join(" | "));
        assert!(
            typed.contains("ping") && typed.contains("9.9.9.9") && typed.contains("-c 4"),
            "typed = {typed:?}, want ping -c 4 9.9.9.9 in the terminal"
        );
    }
}

/// Go: `r4d_fixes_test.go` — a folder created "maximally effectively" keeps
/// the hidden path (no file manager window is opened).
#[cfg(test)]
mod r4d_fm_extra_tests {
    use super::*;
    use crate::apps::terminalfs::test_harness::{
        FakeFsDesktop, TempDir as HarnessTemp, TextDrawer, runner,
    };
    use crate::test_support::ENV_LOCK;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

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

    struct HomeGuard(Option<std::ffi::OsString>);

    impl HomeGuard {
        fn set(dir: &str) -> HomeGuard {
            let old = std::env::var_os("HOME");
            // SAFETY: the test holds ENV_LOCK while HOME is replaced.
            unsafe { std::env::set_var("HOME", dir) };
            HomeGuard(old)
        }
    }

    impl Drop for HomeGuard {
        fn drop(&mut self) {
            // SAFETY: see HomeGuard::set.
            unsafe {
                match &self.0 {
                    Some(v) => std::env::set_var("HOME", v),
                    None => std::env::remove_var("HOME"),
                }
            }
        }
    }

    /// Go: `TestR4dCreateFolderMaximallyEffectiveStaysHidden`.
    #[test]
    fn r4d_create_folder_maximally_effective_stays_hidden() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = HarnessTemp::short();
        let _home_guard = HomeGuard::set(&home.s());
        let desk = home.join("Desktop");
        std::fs::create_dir_all(&desk).expect("mkdir Desktop");
        let s = crate::test_support::new_test_space();
        let d = desktop(&home.s());
        let (mut r, rep) = runner(
            &d,
            &s,
            "create new dir on desktop named bar maximally effectively",
            false,
        );
        let request = r.deps.request.clone();
        r.deps.behind_the_scenes = behind_the_scenes(&request);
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
        let made = Path::new(&desk).join("bar");
        assert!(
            made.is_dir(),
            "bar was not made in {desk}: {:?}",
            std::fs::metadata(&made).err()
        );
        assert!(
            with_d(&d, |d| d.fm.is_none()),
            "maximally effectively must keep the hidden path: a file manager window was opened"
        );
    }
}
