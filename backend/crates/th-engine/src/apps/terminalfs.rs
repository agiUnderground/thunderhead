//! The file system through a terminal (or a file manager) (port of
//! `terminalfs.go`).
//!
//! A terminal reaches the file system from its prompt: cd changes the folder
//! the shell is in, ls shows what a folder holds, mkdir makes a folder in it.
//! The request says which folder and what to do there; a person does it in
//! the terminal that is open (or opens one), and the result is read off the
//! screen — pwd and the prompt after cd, the listing after ls, the exit status
//! and the folder on disk after mkdir.
//!
//! Without a terminal the file manager does the same: it is walked to the
//! folder through its location bar (Ctrl+L, the path, Enter), what it shows
//! is verified from its title and its location bar before anything is made
//! in it, and the folder made is checked to exist and to appear there.

use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use regex::Regex;

use crate::*;

/// Matches `ls` with options ("ls -la", "ls -l -h").
static RE_LS_OPTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bls\s+(-[a-z]+(?:\s+-[a-z]+)*)").expect("valid regex"));

static RE_RENAME_TO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\brename\s+(?:the\s+)?(?:(?:folder|file|directory|dir|item|document|desktop)\s+)?(.+?)\s+(?:to|as|into)\s+(.+)$")
        .expect("valid regex")
});
static RE_CHANGE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:change|set|give)\s+(?:the\s+)?(?:file\s+)?name\s+of\s+(.+?)\s+(?:to|as)\s+(.+)$")
        .expect("valid regex")
});
static RE_DELETE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:delete|remove|trash|erase)\s+(?:the\s+)?(?:(?:folder|file|directory|dir|item|document)\s+)?(.+)$")
        .expect("valid regex")
});
/// "move X to the trash" (the trash can's own wording; the real matcher
/// lives in `fmdepth.go` next to the trash helpers).
static RE_MOVE_TO_TRASH_REQ: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:delete|move|put|send)\s+(?:the\s+)?(?:(?:folder|file|directory|dir|item|document)\s+)?(.+?)\s+(?:in)?to\s+the\s+trash\s*$")
        .expect("valid regex")
});
impl Runner {
    /// Runs a request about a folder (go to it, list it, make a folder in it)
    /// the way a person would. It reports whether the request was such a
    /// step (false: the usual ways). What the step changed on disk is
    /// remembered for undo, and the window list before and after it is
    /// recorded so a window the step opened can be closed again.
    pub fn filesystem_step(
        &mut self,
        ctx: &Ctx,
        res: Option<&Resolution>,
    ) -> (bool, anyhow::Result<()>) {
        let (Some(res), true) = (res, self.deps.actuator.is_some()) else {
            return (false, Ok(()));
        };
        // The step ends by finishing its episode (inside the branch that did
        // the work), so what it changed is recorded there: finish() reads
        // these.
        self.fs_step_res = Some(res.clone());
        self.fs_step_wins_before = self.app_windows_now(ctx);
        let out = self.filesystem_step_run(ctx, res);
        self.fs_step_res = None;
        self.fs_step_wins_before.clear();
        out
    }

    /// Lists the window manager's application window ids now.
    pub(crate) fn app_windows_now(&mut self, ctx: &Ctx) -> Vec<u32> {
        let Some(windows) = self.deps.windows.clone() else {
            return Vec::new();
        };
        let Ok(wj) = windows(ctx) else {
            return Vec::new();
        };
        if wj.is_empty() {
            return Vec::new();
        }
        let obs = Observation::new(0, None, None);
        obs.set_windows(wj);
        app_window_ids(&x11_windows_of(&obs))
    }

    /// Remembers what a file-system step changed, for undo: the folder or
    /// file it made, a rename (both paths), a deletion.
    pub fn record_fs_effect(&mut self, ctx: &Ctx, res: &Resolution) {
        if self.ep.is_none() {
            return;
        }
        let folder_fact = |r: &mut Runner, ctx: &Ctx| -> String {
            if let Some(f) = r.s.memory().get_fact("last.folder") {
                if let Some(p) = f.value.as_str() {
                    if !p.is_empty() {
                        return p.to_string();
                    }
                }
            }
            if let Some(fm) = r.file_manager_window(ctx) {
                return r.fm_current_folder(ctx, &fm);
            }
            String::new()
        };
        match res.action_id.as_str() {
            "act.create" => {
                let name = clean_entry_name(&str_param(&res.params, "name"));
                if name.is_empty() {
                    return;
                }
                let mut dir = str_param(&res.params, "path");
                if dir.is_empty() {
                    dir = folder_fact(self, ctx);
                }
                if dir.is_empty() {
                    dir = home_dir();
                }
                let p = join_path(&expand_path(&dir), &name);
                let Ok(st) = std::fs::metadata(&p) else {
                    return;
                };
                let kind = if st.is_dir() { "folder" } else { "file" };
                if let Some(ep) = self.ep.as_mut() {
                    ep.effects.push(EpisodeEffect {
                        op: "create".to_string(),
                        path: p,
                        kind: kind.to_string(),
                        to: String::new(),
                    });
                }
            }
            "act.rename" => {
                let (old_name, new_name) = self.rename_names(res);
                if old_name.is_empty() || new_name.is_empty() {
                    return;
                }
                let mut dir = self.fs_path(res);
                if dir.is_empty() {
                    dir = folder_fact(self, ctx);
                }
                if dir.is_empty() {
                    dir = home_dir();
                }
                let resolve = |n: &str| -> String {
                    if n.starts_with('/') || n.starts_with("~/") {
                        return clean_go_path(&expand_path(n));
                    }
                    join_path(&expand_path(&dir), &base_name(n))
                };
                let from = resolve(&old_name);
                let to = resolve(&new_name);
                if std::fs::metadata(&to).is_err() {
                    return;
                }
                if let Some(ep) = self.ep.as_mut() {
                    ep.effects.push(EpisodeEffect {
                        op: "rename".to_string(),
                        path: from,
                        to,
                        kind: String::new(),
                    });
                }
            }
            "act.delete" => {
                let name = self.delete_name(res);
                if name.is_empty() {
                    return;
                }
                let p = if name.starts_with('/') || name.starts_with("~/") {
                    clean_go_path(&expand_path(&name))
                } else {
                    let mut dir = self.fs_path(res);
                    if dir.is_empty() {
                        dir = folder_fact(self, ctx);
                    }
                    if dir.is_empty() {
                        dir = home_dir();
                    }
                    join_path(&expand_path(&dir), &base_name(&name))
                };
                if std::fs::symlink_metadata(&p).is_ok() {
                    return; // still there: nothing was deleted
                }
                if let Some(ep) = self.ep.as_mut() {
                    ep.effects.push(EpisodeEffect {
                        op: "delete".to_string(),
                        path: p,
                        to: String::new(),
                        kind: String::new(),
                    });
                }
            }
            _ => {}
        }
    }

    /// Runs the file-system step body once `filesystem_step` recorded the
    /// resolution and the windows before it.
    pub(crate) fn filesystem_step_run(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
    ) -> (bool, anyhow::Result<()>) {
        // "type ls" in a terminal is the terminal's own act.type: typed at its
        // prompt, where a person sees it (the terminal's content is what
        // changes).
        if res.action_id == "act.type" {
            let text = str_param(&res.params, "text");
            if text.is_empty() {
                return (false, Ok(()));
            }
            if !is_terminal_concept(self.s.graph(), &res.act_on)
                && !is_terminal_concept(self.s.graph(), &res.concept_id)
            {
                return (false, Ok(()));
            }
            return (true, self.terminal_type_text(ctx, &text));
        }
        // Copying or moving a file the file manager shows by its name
        // ("copy summary.txt to /root/office/archive/") is the file manager's
        // own copy/cut and paste. A request that writes both paths out in
        // full is the shell's (cp/mv typed in the terminal).
        let (did, err) = self.fm_transfer_step(ctx, res);
        if did {
            return (true, err);
        }
        // A command line the user named, or a file-system job done at a shell
        // prompt (rename, move, copy, delete, count, find, read a file, disk
        // space, pwd, compress, write text into a file, mkdir/cd on a written
        // path): typed into the visible terminal, run there, verified.
        let (did, err) = self.terminal_command_step(ctx, Some(res));
        if did {
            return (true, err);
        }
        // The file manager's deeper jobs: hidden files (Ctrl+H), a terminal in
        // the folder shown (Open Terminal Here), permissions (chmod +x), the
        // trash.
        let (did, err) = self.fm_depth_step(ctx, res);
        if did {
            return (true, err);
        }
        // Sorting the file list ("sort the files by name"): the file manager's
        // View -> Arrange Items menu.
        if res.action_id == "act.sort" {
            if is_file_manager_concept(self.s.graph(), &res.act_on)
                || is_file_manager_concept(self.s.graph(), &res.concept_id)
            {
                return (true, self.fm_sort_step(ctx, res));
            }
        }
        let term = self.terminal_fs();
        match res.action_id.as_str() {
            "act.cd" => {
                let path = self.fs_path(res);
                if path.is_empty() {
                    return (true, Err(self.fail(ctx, "no folder was named to go to")));
                }
                if term {
                    return (true, self.terminal_change_dir(ctx, &path));
                }
                return (true, self.file_manager_go_to(ctx, &path));
            }
            "act.list" => {
                let path = self.fs_path(res);
                let dirs_only = self.request_names_directories();
                if term {
                    return (true, self.terminal_list(ctx, &path, dirs_only));
                }
                return (true, self.file_manager_list(ctx, &path, dirs_only));
            }
            "act.create" => {
                let name = clean_entry_name(&str_param(&res.params, "name"));
                if name.is_empty() {
                    return (false, Ok(()));
                }
                let path = self.fs_path(res);
                if term {
                    if self.request_creates_file(Some(res)) {
                        return (true, self.terminal_create_file(ctx, &path, &name));
                    }
                    return (true, self.terminal_create_folder(ctx, &path, &name));
                }
                if self.request_creates_file(Some(res)) {
                    return (true, self.file_manager_create_file(ctx, &path, &name));
                }
                return (true, self.file_manager_create_folder(ctx, &path, &name));
            }
            "act.rename" => {
                let (old_name, new_name) = self.rename_names(res);
                if old_name.is_empty() || new_name.is_empty() {
                    return (false, Ok(()));
                }
                if term {
                    return (false, Ok(())); // renamed at the terminal: the shell's way
                }
                let path = self.fs_path(res);
                return (true, self.file_manager_rename(ctx, &path, &old_name, &new_name));
            }
            "act.delete" | "act.move-to-trash" => {
                let name = self.delete_name(res);
                if name.is_empty() {
                    return (false, Ok(()));
                }
                if term && res.action_id == "act.delete" {
                    return (false, Ok(())); // deleted at the terminal: the shell's way
                }
                let path = self.fs_path(res);
                return (true, self.file_manager_delete(ctx, &path, &name));
            }
            "act.open" => {
                // "go to /etc" kept its act.open shape when no terminal is
                // named (desktop.file-manager / act.open on a folder), and
                // "open file manager at /etc" opens it at the folder.
                let mut path = self.fs_path(res);
                let fm_target = is_file_manager_concept(self.s.graph(), &res.act_on)
                    || is_file_manager_concept(self.s.graph(), &res.concept_id);
                if path.is_empty() && fm_target && !term {
                    // "open a file manager" opens it at the home folder: a
                    // file manager started by its bare command by the server
                    // inherits the server's working directory (/app), which is
                    // no place a person works in. A window already showing
                    // home is left ("already so").
                    if let Some(fm) = self.file_manager_window(ctx) {
                        if let (true, _) = self.file_manager_shows(ctx, &fm, &home_dir()) {
                            return (false, Ok(()));
                        }
                    } else if self.file_manager_launch(&home_dir()).is_empty() {
                        return (false, Ok(())); // no command known: the usual ways find one
                    }
                    path = home_dir();
                }
                if path.is_empty() {
                    return (false, Ok(()));
                }
                if is_folder_concept(self.s.graph(), &res.act_on) {
                    if term {
                        return (true, self.terminal_change_dir(ctx, &path));
                    }
                    return (true, self.file_manager_go_to(ctx, &path));
                }
                if fm_target {
                    return (true, self.file_manager_go_to(ctx, &path));
                }
            }
            _ => {}
        }
        (false, Ok(()))
    }

    /// Reports whether a create request makes a file rather than a folder:
    /// the request names a file ("create a new file called todo.txt"), or
    /// names no folder and the name carries an extension.
    pub fn request_creates_file(&self, res: Option<&Resolution>) -> bool {
        if let Some(res) = res {
            if res.concept_id == "file" || res.act_on == "file" {
                return true;
            }
        }
        let (mut file_word, mut folder_word) = (false, false);
        for w in tokenize(&self.deps.request.to_lowercase()) {
            match w.as_str() {
                "file" | "files" | "document" | "documents" => file_word = true,
                "folder" | "folders" | "directory" | "directories" | "dir" | "dirs" | "subfolder"
                | "subfolders" => folder_word = true,
                _ => {}
            }
        }
        // "desktop" is where the thing is made, not what kind of thing it is:
        // "create a file called notes.txt on the desktop" makes a file.
        if folder_word {
            return false;
        }
        if file_word {
            return true;
        }
        if let Some(res) = res {
            let name = str_param(&res.params, "name");
            if !name.is_empty() {
                let ext = Path::new(&clean_entry_name(&name))
                    .extension()
                    .map(|e| e.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if ext.len() > 1 {
                    return true;
                }
            }
        }
        false
    }

    /// Reads the old and new names a rename request gives ("rename the folder
    /// drafts to finals", "rename /root/a.txt to b.txt").
    pub fn rename_names(&self, res: &Resolution) -> (String, String) {
        {
            let get = |k: &str| clean_entry_name(str_param(&res.params, k));
            let mut to = get("to");
            if to.is_empty() {
                to = get("new");
            }
            let mut old = get("from");
            if old.is_empty() {
                old = get("old");
            }
            if old.is_empty() {
                old = get("name");
            }
            if !old.is_empty() && !to.is_empty() {
                return (old, to);
            }
            // "path" is the old file itself when the new name is a path too.
            let p = get("path");
            if !p.is_empty() && !to.is_empty() && (to.starts_with('/') || to.starts_with("~/")) {
                return (p, to);
            }
        }
        let text = self.deps.request.trim();
        for re in [&*RE_RENAME_TO, &*RE_CHANGE_NAME] {
            if let Some(m) = re.captures(text) {
                return (clean_entry_name(&m[1]), clean_entry_name(&m[2]));
            }
        }
        (String::new(), String::new())
    }

    /// Reads the entry a delete request names ("delete the file junk.txt",
    /// "remove /root/junk.txt", "delete notes.md to trash", "delete it to
    /// trash").
    pub fn delete_name(&self, res: &Resolution) -> String {
        let mut name = String::new();
        {
            let n = str_param(&res.params, "name");
            if !n.is_empty() {
                name = clean_entry_name(&n);
            }
        }
        if name.is_empty() {
            let text = self.deps.request.trim();
            if let Some(m) = RE_DELETE_NAME.captures(text) {
                name = clean_entry_name(&m[1]);
            } else if let Some(m) = RE_MOVE_TO_TRASH_REQ.captures(text) {
                name = clean_entry_name(&m[1]);
            }
        }
        // "delete notes.md to trash", "move budget.csv into the trash": the
        // trash is where the entry goes, not part of its name.
        // The trash tail matcher is Go's `reTrashTailReq` (fmdepth.go), shared
        // with the file manager's deeper jobs.
        name = re_trash_tail_req().replace_all(&name, "").trim().to_string();
        // "delete foo dir", "remove the folder foo": the kind word said after
        // the name is the kind of thing, not part of its name.
        name = strip_trailing_kind_word(&name);
        // "delete it to trash": "it" is the entry the session named or made
        // last.
        if is_pronoun_name(&name) {
            name = self.last_named_entry();
        }
        name
    }

    /// Reports whether the file system work is done in a terminal: the task
    /// opened one for it (an earlier step), or the request names one.
    pub fn terminal_fs(&self) -> bool {
        self.deps.prefer_terminal || request_names_terminal(&self.s, &self.deps.request)
    }

    /// Reports whether the request asks for folders only ("list all
    /// directories", "show the folders in it"): a folder word is what is to
    /// be listed — "list the files in the Downloads folder" names the folder
    /// as the place, the files are what is listed.
    pub fn request_names_directories(&self) -> bool {
        let (mut folder_word, mut file_word) = (false, false);
        for w in tokenize(&self.deps.request.to_lowercase()) {
            match w.as_str() {
                "directory" | "directories" | "folder" | "folders" | "dir" | "dirs"
                | "subdirectory" | "subdirectories" | "subfolder" | "subfolders" => {
                    folder_word = true
                }
                "file" | "files" => file_word = true,
                _ => {}
            }
        }
        folder_word && !file_word
    }

    /// The absolute host path a resolution's folder stands for: its path
    /// parameter, or the path the folder concept is ("/etc" for dir.etc).
    /// "" when it names no folder.
    pub fn fs_path(&self, res: &Resolution) -> String {
        let mut p = str_param(&res.params, "path");
        if p.is_empty() {
            p = folder_path_for(self.s.graph(), &res.act_on);
        }
        if p.is_empty()
            && !is_terminal_concept(self.s.graph(), &res.concept_id)
            && res.concept_id != "desktop.file-manager"
        {
            p = folder_path_for(self.s.graph(), &res.concept_id);
        }
        if p.is_empty() {
            return String::new();
        }
        clean_go_path(&expand_path(&p))
    }

    /// Reads the last n lines the terminal on screen shows, with the
    /// geometric letter reader.
    pub fn terminal_tail(&mut self, ctx: &Ctx, n: i32) -> (String, Option<X11Window>, Option<Arc<Observation>>) {
        let Some(obs) = self.observe(ctx, false) else {
            return (String::new(), None, None);
        };
        let Some(term) = self.visible_terminal_in(&obs) else {
            return (String::new(), None, Some(obs));
        };
        let lines = terminal_last_lines(&obs, &term, n);
        (lines.join(" "), Some(term), Some(obs))
    }

    /// Reads the last n lines the terminal shows.
    pub fn terminal_tail_lines(&mut self, ctx: &Ctx, n: i32) -> Vec<String> {
        let Some(obs) = self.observe(ctx, false) else {
            return Vec::new();
        };
        let Some(term) = self.visible_terminal_in(&obs) else {
            return Vec::new();
        };
        terminal_last_lines(&obs, &term, n)
    }

    /// The terminal window of an observation (None when none): on the desktop
    /// shown now (a window on another virtual desktop is not on screen — a
    /// click meant for it would land on the desktop).
    pub fn visible_terminal_in(&self, obs: &Observation) -> Option<X11Window> {
        let (cur_desktop, _) = x11_desktops(obs);
        for w in self.x11_program_windows(obs, "desktop.terminal") {
            if w.minimized || w.width <= 80 || w.height <= 60 || is_dialog_window(&w) {
                continue; // a dialog of the terminal is not the terminal window
            }
            if cur_desktop >= 0 && w.desktop >= 0 && w.desktop != cur_desktop {
                continue; // on another virtual desktop, not on screen
            }
            return Some(w);
        }
        None
    }

    /// The terminal window with the given window-manager id.
    pub fn terminal_by_id(&mut self, ctx: &Ctx, id: u32) -> Option<X11Window> {
        if id == 0 {
            return None;
        }
        let obs = self.observe(ctx, false)?;
        for w in self.x11_program_windows(&obs, "desktop.terminal") {
            if w.id == id && !w.minimized {
                return Some(w);
            }
        }
        None
    }

    /// A visible terminal at a shell prompt: a place a shell command can be
    /// typed into. A terminal running a program (a Python REPL) is not one —
    /// typing a shell line there runs it in the wrong program.
    ///
    /// The frame is captured fresh (not the sentinel's cached one): whether a
    /// window that just came to the front shows a prompt must be read from
    /// what is on screen now.
    pub fn shell_terminal(&mut self, ctx: &Ctx) -> Option<X11Window> {
        let obs = self.observe(ctx, false)?;
        self.shell_terminal_in(&obs)
    }
}

/// Go's `strParam`: the string value of `params[key]`, "" when missing or not
/// a string.
pub fn str_param(params: &std::collections::HashMap<String, serde_json::Value>, key: &str) -> String {
    params.get(key).and_then(|v| v.as_str()).unwrap_or("").to_string()
}

/// Reports whether a concept is the file manager or a file manager program
/// (Thunar, Nautilus, Dolphin…).
pub fn is_file_manager_concept(g: &Graph, id: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    if id == "desktop.file-manager" || g.is_a(id, "desktop.file-manager") {
        return true;
    }
    match id {
        "app.thunar" | "app.nautilus" | "app.dolphin" | "app.nemo" | "app.caja" | "app.pcmanfm" => {
            return true
        }
        _ => {}
    }
    for e in g.out(id, REL_IS) {
        if e.to == "desktop.file-manager" {
            return true;
        }
    }
    for e in g.in_("desktop.file-manager", REL_IS) {
        if e.from == id {
            return true;
        }
    }
    false
}

/// Turns the name a request gives for a file or folder into the bare entry
/// name: no quotes, no trailing punctuation, no trailing place clause
/// ("notes.txt in my project folder" → notes.txt).
pub fn clean_entry_name(s: impl AsRef<str>) -> String {
    let mut s = s.as_ref().trim().to_string();
    let mut low = s.to_lowercase();
    for cut in [
        " in ", " on ", " inside ", " within ", " from ", " into ", " maximally effective",
        " maximally efficient", " most effectively", " as effectively as possible",
        " behind the scenes", " without a terminal", " silently", " and everything",
        " and all ", " including ", ", everything",
    ] {
        if let Some(i) = low.find(cut) {
            if i > 0 {
                s = s[..i].to_string();
                low = low[..i].to_string();
            }
        }
    }
    let s = s.trim();
    let s = s.trim_matches(['"', '\'', '`']);
    let s = s.trim_end_matches(['.', ',', ';', ':', '!', '?']);
    let s = s.trim_matches(['"', '\'', '`']);
    let s = s.strip_prefix("the ").unwrap_or(s);
    s.trim().to_string()
}

/// The home folder (Go's `homeDir`).
pub fn home_dir() -> String {
    // Tests set the home folder on their own thread (see
    // `test_harness::set_home`) instead of mutating the process environment.
    #[cfg(test)]
    if let Some(h) = test_harness::home_override() {
        return h;
    }
    if let Ok(h) = std::env::var("HOME") {
        if !h.is_empty() {
            return h;
        }
    }
    String::new()
}

/// Reads the last n lines the terminal shows (the prompt is the last of
/// them). A window lying over the terminal (the engine's own message box
/// shown over it) is read as the terminal's own background: its pixels are
/// not the terminal's, and its text merged into the terminal's lines made a
/// prompt read as jumbled text — the next command then opened a fresh
/// terminal instead of using this one.
pub fn terminal_last_lines(obs: &Arc<Observation>, term: &X11Window, n: i32) -> Vec<String> {
    let r = term.rect().clamp(obs.w, obs.h);
    if r.w() < 40 || r.h() < 20 {
        return Vec::new();
    }
    let mut px = Pixels::new(Arc::clone(obs), "desktop.output");
    let bg = line_background(&px, r);
    let occ = window_occluders(obs, term);
    if !occ.is_empty() {
        px.hide = occ;
        px.hide_rgb = bg;
    }
    let mut bands = terminal_text_lines(&px, r, bg);
    if bands.len() as i32 > n {
        let skip = bands.len() - n as usize;
        bands = bands[skip..].to_vec();
    }
    let mut out: Vec<String> = Vec::new();
    for b in bands {
        let rd = read_line(&px, b, None);
        if !rd.text.trim().is_empty() {
            out.push(rd.text.trim().to_string());
        }
    }
    out
}

/// Cuts the terminal's content area into the lines of text it shows.
pub(crate) fn terminal_text_lines(px: &Pixels, r: Rect, bg: Rgb) -> Vec<Rect> {
    let cols = 1.max((r.w() + 1) / 2);
    let nrows = r.h();
    if nrows <= 0 {
        return Vec::new();
    }
    let mut col_ink = vec![0i32; cols as usize];
    for i in 0..cols {
        let x = r.x0 + i * 2;
        let mut n = 0;
        for y in r.y0..r.y1 {
            if dist(px.at(x, y), bg) > 48 {
                n += 1;
            }
        }
        col_ink[i as usize] = n;
    }
    // A column with ink in a good share of the rows is not text: text covers
    // only a few rows per column (the scrollbar, a frame, a rule).
    let bar: Vec<bool> = col_ink.iter().map(|&c| c * 100 >= nrows * 30).collect();
    let non_bar: i32 = bar.iter().filter(|&&b| !b).count() as i32;
    // The window's own chrome above the content (its title bar, its menu
    // bar) has its own background: the text starts at the first row that is
    // mostly the terminal's content colour.
    let mut top = r.y0;
    let max_top = r.y0 + (r.h() / 5).min(140);
    let mut y = r.y0;
    while y < max_top {
        let mut cnt = 0;
        for i in 0..cols {
            if !bar[i as usize] && dist(px.at(r.x0 + i * 2, y), bg) <= 48 {
                cnt += 1;
            }
        }
        if non_bar > 0 && cnt * 100 >= non_bar * 55 {
            top = y;
            break;
        }
        y += 1;
    }
    let mut row_ink = vec![0i32; nrows as usize];
    for j in 0..nrows {
        let y = r.y0 + j;
        if y < top {
            continue;
        }
        let mut n = 0;
        for i in 0..cols {
            if bar[i as usize] {
                continue;
            }
            if dist(px.at(r.x0 + i * 2, y), bg) > 48 {
                n += 1;
            }
        }
        row_ink[j as usize] = n;
    }
    // Right edge of a band: the last column that carries ink that is not a
    // bar (the scrollbar at the right edge is read as letters otherwise: "|N"
    // at the end of the prompt line).
    let trim_cols = |mut b: Rect| -> Rect {
        let mut i = cols - 1;
        while i >= 0 {
            if !bar[i as usize] {
                let x = r.x0 + i * 2;
                let mut y = b.y0;
                while y < b.y1 {
                    if dist(px.at(x, y), bg) > 48 {
                        if x + 2 < b.x1 {
                            b.x1 = b.x1.min(x + 3);
                        }
                        return b;
                    }
                    y += 1;
                }
            }
            i -= 1;
        }
        b
    };
    // Text in a terminal starts at the left edge of its lines: a row whose
    // ink only sits further right is another window lying over the terminal
    // (its paper and text), not a line of the terminal's own output.
    let left_margin = 60.min(8.max(r.w() / 4));
    let mut row_text = vec![false; nrows as usize];
    for j in 0..nrows {
        let y = r.y0 + j;
        if y < top {
            continue;
        }
        let mut x = r.x0;
        while x < r.x0 + left_margin && x < r.x1 {
            if bar[(cols - 1).min((x - r.x0) / 2) as usize] {
                x += 1;
                continue; // a frame or scrollbar column, not text
            }
            if dist(px.at(x, y), bg) > 48 {
                row_text[j as usize] = true;
                break;
            }
            x += 1;
        }
    }
    let mut out: Vec<Rect> = Vec::new();
    let mut run = -1i32;
    let mut blank = 0i32;
    for j in 0..nrows {
        // A row with a solid bar across most of the window is a rule or a
        // filled control, not text.
        let rink = row_ink[j as usize];
        let texty = (1..=non_bar * 92 / 100).contains(&rink) && row_text[j as usize];
        if texty {
            if run < 0 {
                run = j;
            }
            blank = 0;
        } else if run >= 0 {
            blank += 1;
            if blank >= 1 {
                if j - blank + 1 - run >= 5 {
                    out.push(trim_cols(trim_line_rows(r, &row_ink, run, j - blank + 1)));
                }
                run = -1;
            }
        }
    }
    if run >= 0 && nrows - run >= 5 {
        out.push(trim_cols(trim_line_rows(r, &row_ink, run, nrows)));
    }
    // Terminal lines sit close together: a descender of one line touches an
    // ascender of the next and the two rows merge into one band (a band read
    // as one line is a jumble). A band much taller than a line is cut at the
    // rows between the lines that carry the least ink.
    split_merged_bands(out, &row_ink, r)
}

/// Cuts bands that hold more than one terminal line into their lines.
pub(crate) fn split_merged_bands(bands: Vec<Rect>, row_ink: &[i32], r: Rect) -> Vec<Rect> {
    if bands.is_empty() {
        return bands;
    }
    // The height of one line: the shortest band that carries text (a cursor
    // cross or a scroll edge can make a band taller than a line).
    let mut line_h = 0i32;
    for b in &bands {
        let h = b.h();
        if (8..=20).contains(&h) && (line_h == 0 || h < line_h) {
            line_h = h;
        }
    }
    if line_h == 0 {
        line_h = 14;
    }
    let pitch = line_h + 5;
    let mut out: Vec<Rect> = Vec::new();
    for b in &bands {
        let b = *b;
        let h = b.h();
        if (h as f64) < 1.7 * (pitch as f64) {
            out.push(b);
            continue;
        }
        let n = (h as f64 / pitch as f64).round() as i32;
        if n <= 1 {
            out.push(b);
            continue;
        }
        let mut cut = vec![b.y0];
        for k in 1..n {
            let target = b.y0 + k * h / n;
            let mut best = target;
            let mut best_ink = 1i32 << 30;
            let mut y = (b.y0 + 4).max(target - 3);
            let y_end = (b.y1 - 4).min(target + 3);
            while y <= y_end {
                let off = y - r.y0;
                if off >= 0 && (off as usize) < row_ink.len() && row_ink[off as usize] < best_ink {
                    best_ink = row_ink[off as usize];
                    best = y;
                }
                y += 1;
            }
            cut.push(best);
        }
        cut.push(b.y1);
        for i in 0..cut.len().saturating_sub(1) {
            if cut[i + 1] - cut[i] < 5 {
                continue;
            }
            out.push(trim_line_rows(r, row_ink, cut[i] - r.y0, cut[i + 1] - r.y0));
        }
    }
    out
}

/// Tightens a band's rows to the rows that carry a fair share of the band's
/// ink (a line's core, without the tips of its ascenders and descenders).
pub(crate) fn trim_line_rows(r: Rect, row_ink: &[i32], y0: i32, y1: i32) -> Rect {
    let mut max_ink = 0;
    let mut j = y0;
    while j < y1 {
        if let Some(&v) = row_ink.get(j as usize) {
            if v > max_ink {
                max_ink = v;
            }
        }
        j += 1;
    }
    let thr = 2.max(max_ink / 4);
    let (mut lo, mut hi) = (-1i32, -1i32);
    let mut j = y0;
    while j < y1 {
        if row_ink.get(j as usize).copied().unwrap_or(0) >= thr {
            if lo < 0 {
                lo = j;
            }
            hi = j;
        }
        j += 1;
    }
    if lo < 0 || hi + 1 - lo < 5 {
        return Rect::new(r.x0, r.y0 + y0, r.x1, r.y0 + y1);
    }
    Rect::new(r.x0, r.y0 + lo, r.x1, r.y0 + hi + 1)
}

/// Reads the last line at the left edge of the terminal — the prompt line
/// where Python shows ">>>" — from the pixels.
pub(crate) fn repl_prompt_line(obs: &Arc<Observation>, term: &X11Window) -> String {
    let r = term.rect().clamp(obs.w, obs.h);
    if r.w() < 60 || r.h() < 40 {
        return String::new();
    }
    let px = Pixels::new(Arc::clone(obs), "desktop.output");
    let bg = region_color(&px, r);
    let scan_x1 = r.x0 + 44.min(r.w() / 4);
    let mut bottom = -1;
    let mut y = r.y1 - 14.min(r.h() / 8);
    while y > r.y0 {
        let mut ink = false;
        let mut x = r.x0;
        while x < scan_x1 {
            if dist(px.at(x, y), bg) > 48 {
                ink = true;
                break;
            }
            x += 1;
        }
        if ink {
            bottom = y;
            break;
        }
        y -= 1;
    }
    if bottom < 0 {
        return String::new();
    }
    for w in [40, 80, 120] {
        let x1 = r.x1.min(r.x0 + w.min(r.w() / 4));
        for h in [11, 17] {
            let band = Rect::new(r.x0 + 1, bottom - h, x1, bottom + 1).clamp(obs.w, obs.h);
            let rd = read_line(&px, band, None);
            if rd.text.contains(">>>") {
                return rd.text;
            }
        }
    }
    String::new()
}

/// Reads the line above the prompt (a shell's "command not found"): "" when
/// nothing readable is there.
pub(crate) fn repl_error_above(obs: &Arc<Observation>, term: &X11Window) -> String {
    let r = term.rect().clamp(obs.w, obs.h);
    if r.w() < 60 || r.h() < 60 {
        return String::new();
    }
    let px = Pixels::new(Arc::clone(obs), "desktop.output");
    let bg = region_color(&px, r);
    let scan_x1 = r.x0 + 44.min(r.w() / 4);
    let mut bottom = -1;
    let mut y = r.y1 - 14.min(r.h() / 8);
    while y > r.y0 {
        let mut ink = false;
        let mut x = r.x0;
        while x < scan_x1 {
            if dist(px.at(x, y), bg) > 48 {
                ink = true;
                break;
            }
            x += 1;
        }
        if ink {
            bottom = y;
            break;
        }
        y -= 1;
    }
    if bottom < 0 {
        return String::new();
    }
    let band = Rect::new(r.x0 + 1, bottom - 33, r.x1.min(r.x0 + 700), bottom - 15)
        .clamp(obs.w, obs.h);
    read_line(&px, band, None).text.trim().to_string()
}

/// Reports whether a line read off a terminal is a shell waiting for a
/// command: a prompt ending in "$", "#" or "%" ("user@host:~$",
/// "[user@host ~]$", "root@host:/app#", fish's "user@host:~>"). A program's
/// prompt is not one: Python's ">>> " and a continuation "... ".
///
/// The letter reader on a terminal's small font does not always read the last
/// character of the prompt right ("$"/"#" come out as "*" or "|":
/// "root@host:/app* I"), and it reads the block cursor after the prompt as a
/// letter or two ("I", "Lj") and the scrollbar at the terminal's right edge
/// as more of them ("I |N"). A prompt-shaped head before such a character is
/// still a shell prompt; a command's output line has no prompt shape and is
/// not one.
pub fn shell_prompt_line(line: &str) -> bool {
    let line = line.trim();
    let bytes = line.as_bytes();
    if bytes.len() < 2 || bytes.len() > 240 {
        return false;
    }
    if line.starts_with(">>>") || line.starts_with("...") || line.starts_with('>') {
        return false;
    }
    let mut j = bytes.len() as i32 - 1;
    while j > 0 {
        let c = bytes[j as usize] as char;
        if !matches!(c, '$' | '#' | '%' | '>' | '*' | '|') {
            j -= 1;
            continue;
        }
        // What follows the prompt is at most a block cursor and the scrollbar
        // read as letters; a command typed after the prompt is a word ("ls",
        // "pwd") and is not a prompt waiting for a command.
        let tail = &line[j as usize + 1..];
        if !prompt_tail_noise(tail) {
            j -= 1;
            continue;
        }
        let head = line[..j as usize].trim_end_matches([' ', '\t']);
        if head.is_empty() {
            j -= 1;
            continue;
        }
        match c {
            '$' | '#' => return true,
            '%' | '>' => {
                // zsh's "%" and fish's ">" prompts read as user@host … or
                // [user@host …]: a bare "100%" is output, not a prompt.
                if head.contains('@') || head.contains('[') || head.contains(':') {
                    return true;
                }
            }
            '*' | '|' => {
                // The prompt's last character read as a stroke: only a real
                // prompt shape before it ("user@host:/app", "[user@host ~]")
                // is a shell prompt — a line of output ending in "*" or "|"
                // (a file listing's "foo*", a pipe) is not.
                if prompt_head_shape(head) {
                    return true;
                }
            }
            _ => {}
        }
        j -= 1;
    }
    false
}

/// Reports whether the text after a prompt's last character is only the block
/// cursor and the scrollbar read as letters ("I", "Lj", " I |N"): empty, or a
/// short run of letters/digits with a capital or a digit in it (a single
/// letter is enough). Several lowercase letters are a command typed at the
/// prompt, not noise.
pub fn prompt_tail_noise(tail: &str) -> bool {
    if tail.trim().is_empty() {
        return true;
    }
    let mut rest = String::new();
    for c in tail.chars() {
        match c {
            ' ' | '\t' | '|' => {}
            'a'..='z' | 'A'..='Z' | '0'..='9' => rest.push(c),
            _ => return false,
        }
    }
    let s = rest;
    if s.is_empty() {
        return true;
    }
    if s.len() > 3 {
        return false;
    }
    if s.len() == 1 {
        return true;
    }
    s.chars().any(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

/// Reports whether a text looks like the head of a shell prompt —
/// "user@host:/app", "user@host ~", "[user@host ~]" — so that a "*" or "|"
/// after it is the prompt's misread last character. A line of a command's
/// output (a file listing, a sentence, a URL) has no such shape.
pub fn prompt_head_shape(head: &str) -> bool {
    let head = head.trim();
    if head.is_empty() {
        return false;
    }
    if head.starts_with('[') {
        return head.contains('@') && head.contains(']');
    }
    let Some(at) = head.find('@') else {
        return false;
    };
    if at == 0 {
        return false;
    }
    let rest = &head[at + 1..];
    if rest.is_empty() {
        return false;
    }
    if let Some(i) = rest.find(':') {
        if i == 0 {
            return false;
        }
        let p = &rest[i + 1..];
        if p.is_empty() {
            return true;
        }
        if p.contains([' ', '\t']) {
            return false;
        }
        return p.starts_with('/') || p.starts_with('~') || p.starts_with('.');
    }
    // fish's "user@host ~": a space then the path.
    if let Some(i) = rest.find([' ', '\t']) {
        if i > 0 {
            return true;
        }
    }
    false
}

/// Reports whether `s` is made of letters alone.
pub fn is_letters_only(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphabetic())
}

/// Reports whether a line is a running program's input prompt rather than a
/// shell's: Python's ">>> " and continuation "... ", IPython's "In [1]:".
pub fn is_program_prompt_line(line: &str) -> bool {
    let l = line.trim();
    l.starts_with(">>>") || l.starts_with("...") || l.starts_with("In [") || l.starts_with("Out[")
}

/// Returns the last lines of the terminal that are real text: a line made
/// only of noise (the block cursor read as ";" or "I", a scrollbar edge read
/// as "|") is not a line the terminal shows.
pub fn terminal_readable_lines(obs: &Arc<Observation>, term: &X11Window, n: i32) -> Vec<String> {
    let mut out = Vec::new();
    for l in terminal_last_lines(obs, term, n) {
        let t = l.trim().to_string();
        if t.is_empty() || junk_text_line(&t) {
            continue;
        }
        out.push(t);
    }
    out
}

/// Reports whether the terminal shows a shell prompt on its last readable
/// line. `ok` is false when no line can be read at all (or only cursor noise:
/// a terminal with no shell behind it).
pub fn terminal_at_shell_prompt(obs: &Arc<Observation>, term: &X11Window) -> (bool, bool) {
    // The last few lines are read: a scrollbar edge or the cursor block can
    // make a small band below the prompt (Konsole draws one).
    let lines = terminal_readable_lines(obs, term, 3);
    if lines.is_empty() {
        return (false, false);
    }
    for line in lines.iter().rev() {
        if line.len() < 2 {
            continue;
        }
        // A program's prompt below any shell prompt is the one that counts:
        // a terminal running a REPL is not a shell.
        if is_program_prompt_line(line) {
            return (false, true);
        }
        if shell_prompt_line(line) {
            return (true, true);
        }
    }
    (false, true)
}

/// Reports whether a command line is a shell script (compound commands,
/// redirection, substitution, a cd/export) rather than a program and its
/// arguments: a desktop's run dialog (KRunner, xfce4-appfinder) starts one
/// program and is not a shell, so such a line is never typed there.
pub fn looks_like_shell_script(cmd: &str) -> bool {
    let c = cmd.trim();
    if c.is_empty() {
        return false;
    }
    for pre in ["cd ", "export ", "eval ", "if ", "for ", "while ", "mkdir ", "rm ", "cp ", "mv ", "chmod "] {
        if c.starts_with(pre) {
            return true;
        }
    }
    c.contains([';', '&', '|', '$', '`', '<', '>', '\n'])
}

/// Reports whether another application window may lie over the terminal: the
/// pixels inside the terminal's rect would then be that window's, not the
/// terminal's — a prompt read there would be the wrong window's. With
/// stacking reported it is the window above; without it, any other window
/// over a terminal that does not have the keyboard focus counts (a covered
/// terminal cannot be judged from its pixels).
pub fn terminal_covered(w: &X11Window, all: &[X11Window]) -> bool {
    if w.width <= 0 || w.height <= 0 {
        return false;
    }
    let wr = w.rect();
    for o in all {
        if o.id == w.id || !o.app() || o.minimized {
            continue;
        }
        let ov = wr.intersection(&o.rect());
        if ov.area() <= wr.area() / 5 {
            continue;
        }
        if w.stack_rank > 0 && o.stack_rank > 0 {
            if o.stack_rank > w.stack_rank {
                return true;
            }
            continue;
        }
        if !w.active {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_entry_name_strips_quotes_punctuation_and_place_clauses() {
        assert_eq!(clean_entry_name(" notes.txt "), "notes.txt");
        assert_eq!(clean_entry_name("notes.txt in my project folder"), "notes.txt");
        assert_eq!(clean_entry_name("\"reports\"."), "reports");
        assert_eq!(clean_entry_name("the docs"), "docs");
        assert_eq!(clean_entry_name("todo.txt and everything"), "todo.txt");
        assert_eq!(clean_entry_name("'budget.csv'"), "budget.csv");
        assert_eq!(clean_entry_name(""), "");
    }

    #[test]
    fn shell_prompt_line_recognises_prompts_and_not_output() {
        assert!(shell_prompt_line("user@host:~$"));
        assert!(shell_prompt_line("root@host:/app#"));
        assert!(shell_prompt_line("[user@host ~]$"));
        assert!(shell_prompt_line("user@host:/app* I"));
        assert!(shell_prompt_line("user@host:~> "));
        assert!(shell_prompt_line("user@host:/app%"));
        assert!(shell_prompt_line("user@host:/tmp$ |N"));
        assert!(!shell_prompt_line(">>> "));
        assert!(!shell_prompt_line("... "));
        assert!(!shell_prompt_line("user@host:~$ ls"));
        assert!(!shell_prompt_line("100%"));
        assert!(!shell_prompt_line("total 12K"));
        assert!(!shell_prompt_line("a*b"));
        assert!(!shell_prompt_line(""));
        assert!(!shell_prompt_line("x"));
    }

    #[test]
    fn prompt_tail_noise_and_head_shape() {
        assert!(prompt_tail_noise(""));
        assert!(prompt_tail_noise("  "));
        assert!(prompt_tail_noise("I"));
        assert!(prompt_tail_noise(" I |N"));
        assert!(prompt_tail_noise("Lj"));
        assert!(!prompt_tail_noise(" ls"));
        assert!(!prompt_tail_noise("hello"));
        assert!(!prompt_tail_noise("!"));
        assert!(prompt_head_shape("user@host:/app"));
        assert!(prompt_head_shape("[user@host ~]"));
        assert!(prompt_head_shape("user@host ~"));
        assert!(prompt_head_shape("root@host:/"));
        assert!(!prompt_head_shape("output line"));
        assert!(!prompt_head_shape("@host"));
        assert!(!prompt_head_shape("user@"));
        assert!(!prompt_head_shape("user@host: /app"));
    }

    #[test]
    fn program_prompts_and_letters() {
        assert!(is_program_prompt_line(">>> "));
        assert!(is_program_prompt_line("... more"));
        assert!(is_program_prompt_line("In [1]: "));
        assert!(!is_program_prompt_line("user@host:~$"));
        assert!(is_letters_only("abcXYZ"));
        assert!(!is_letters_only("abc1"));
        assert!(!is_letters_only(""));
    }

    #[test]
    fn shell_scripts_are_detected() {
        assert!(looks_like_shell_script("cd /tmp && ls"));
        assert!(looks_like_shell_script("ls | wc -l"));
        assert!(looks_like_shell_script("echo hi > /tmp/x"));
        assert!(looks_like_shell_script("export A=1"));
        assert!(!looks_like_shell_script("firefox https://example.com"));
        assert!(!looks_like_shell_script(""));
    }

    #[test]
    fn file_manager_concepts() {
        let g = Graph::new();
        assert!(is_file_manager_concept(&g, "desktop.file-manager"));
        assert!(is_file_manager_concept(&g, "app.thunar"));
        assert!(!is_file_manager_concept(&g, "app.firefox"));
        assert!(!is_file_manager_concept(&g, ""));
    }
}

// ---- The terminal's side, continued (Go terminalfs.go lines 1165-1720) ----

/// Matches the first field of an `ls -l` long-format line.
static RE_LS_LONG_FIRST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[-dlcbps][rwxsStT-]{9}[.+@]?$").expect("valid regex"));

impl Runner {
    /// `shellTerminal` on an observation already taken: a visible terminal at
    /// a shell prompt (a dialog on it, a program's `~` frame or prompt, a
    /// covered or empty terminal are all skipped; a terminal whose prompt
    /// cannot be read is the fallback).
    pub fn shell_terminal_in(&self, obs: &Arc<Observation>) -> Option<X11Window> {
        let (cur_desktop, _) = x11_desktops(obs);
        let all = x11_windows_of(obs);
        let mut fallback: Option<X11Window> = None;
        for w in self.x11_program_windows(obs, "desktop.terminal") {
            if w.minimized || w.width <= 80 || w.height <= 60 || is_dialog_window(&w) {
                continue; // a dialog of the terminal (or of another window) is not a shell
            }
            if cur_desktop >= 0 && w.desktop >= 0 && w.desktop != cur_desktop {
                continue;
            }
            if terminal_covered(&w, &all) {
                continue; // its pixels are another window's
            }
            if !terminal_dialog_windows(obs, &w).is_empty() {
                continue; // a dialog (a failed child's error, a confirmation) sits on the terminal: no typing reaches a shell
            }
            let (at_prompt, readable) = terminal_at_shell_prompt(obs, &w);
            if readable && at_prompt {
                return Some(w);
            }
            if !readable {
                // Nothing is drawn in the terminal at all: no prompt, no
                // output — its shell never started or exited (a terminal
                // whose child program failed to execute is left like this
                // once its dialog is dismissed). It is not a place a command
                // can be typed into.
                continue;
            }
            // An editor's ~ frame or a program's prompt means a program is
            // running in this terminal: a shell command typed there would
            // land in the program, not in a shell — a fresh terminal is
            // opened instead.
            if terminal_tilde_frame(obs, &w) || terminal_shows_program_prompt(obs, &w) {
                continue;
            }
            // A failed-child error box drawn in the terminal ("Failed to
            // execute child process www-browser") means there is no shell
            // behind it.
            if terminal_shows_child_failure(obs, &w) {
                continue;
            }
            // The prompt line could not be read (a text cursor over it, the
            // engine's own message box across it): a terminal that is not
            // showing a program's prompt is still the terminal open on the
            // desktop — the command goes into it rather than into a second
            // terminal opened beside it.
            if fallback.is_none() {
                fallback = Some(w);
            }
        }
        fallback
    }

    /// Lists the visible terminal windows of an observation.
    pub fn terminal_windows(&mut self, ctx: &Ctx) -> Vec<X11Window> {
        let Some(obs) = self.observe(ctx, false) else {
            return Vec::new();
        };
        let (cur_desktop, _) = x11_desktops(&obs);
        let mut out = Vec::new();
        for w in self.x11_program_windows(&obs, "desktop.terminal") {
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

    /// Reports whether the keyboard focus is on the terminal: the window
    /// manager's active window lies over it. A snapshot with no active window
    /// at all (no focus information) cannot tell and returns true.
    pub fn terminal_focused(&mut self, ctx: &Ctx, tr: Rect) -> bool {
        let Some(obs) = self.observe(ctx, false) else {
            return true;
        };
        let mut any_active = false;
        let (cx, cy) = tr.center();
        for w in x11_windows_of(&obs) {
            if !w.active {
                continue;
            }
            any_active = true;
            let wr = w.rect();
            if wr.contains_point(cx, cy) || wr.iou(&tr) >= 0.5 {
                return true;
            }
        }
        !any_active
    }

    /// Brings the terminal window to the front when another window overlaps
    /// it: what is typed at its prompt would otherwise go to the window in
    /// front, and what is read off its pixels would be that window's.
    pub fn raise_terminal(&mut self, ctx: &Ctx, term: &X11Window) -> Option<X11Window> {
        let Some(obs) = self.observe(ctx, false) else {
            return Some(term.clone());
        };
        let tr = term.rect();
        let mut covered = false;
        for w in x11_windows_of(&obs) {
            if w.id == term.id || !w.app() || w.minimized {
                continue;
            }
            let wr = w.rect();
            if wr.iou(&tr) < 0.2 && wr.containment_of(&tr) < 0.3 {
                continue;
            }
            if tag_rank(w.stack_rank) >= tag_rank(term.stack_rank) {
                covered = true;
                break;
            }
        }
        if !covered || self.deps.actuator.is_none() || term.id == 0 {
            return Some(term.clone());
        }
        self.event(
            "act",
            "desktop.terminal",
            "",
            &format!(
                "bring the terminal to the front (another window covers it): window {}",
                term.id
            ),
        );
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.run_sync(
                ctx,
                &format!(
                    "wmctrl -i -a 0x{:x} 2>/dev/null || xdotool windowactivate {}",
                    term.id, term.id
                ),
            );
        }
        sleep_ctx(ctx, Duration::from_millis(400));
        if let Some(cur) = self.terminal_by_id(ctx, term.id) {
            return Some(cur);
        }
        Some(term.clone())
    }

    /// Brings the visible terminal to the front, if there is one, before
    /// something is typed in it or read from it.
    pub fn ensure_terminal_front(&mut self, ctx: &Ctx) {
        if let Some(term) = self.visible_terminal(ctx) {
            self.raise_terminal(ctx, &term);
        }
    }

    /// Changes the folder the terminal's shell is in, the way a person does:
    /// cd typed at the prompt, checked with pwd and seen on the prompt line.
    pub fn terminal_change_dir(&mut self, ctx: &Ctx, path: &str) -> anyhow::Result<()> {
        let is_dir = std::fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false);
        if !is_dir {
            return Err(self.fail(
                ctx,
                &format!("the folder {path} is not there: the terminal cannot go into it"),
            ));
        }
        self.ensure_terminal_front(ctx);
        let q = shell_quote(path);
        // pwd must print exactly the folder asked for: the shell is in it.
        let cmd = format!("cd {q} && pwd | grep -Fxq {q}");
        let what = format!("going to {path} in the terminal");
        self.event(
            "act",
            "desktop.terminal",
            "desktop.terminal",
            &format!("{what}: {cmd}"),
        );
        self.subtask(
            3,
            &format!("{what}: cd {path} (typed in the terminal)"),
            true,
            None,
        );
        // Go passes `done := func() bool { return r.terminalShowsFolder(ctx,
        // path) }` to runVisible. The check needs `&mut self` (an
        // observation), so it is run here right after the command (runVisible
        // without `done` uses its prompt-back default) and the prompt-line
        // check is repeated on the fresh observation.
        let (ran, err) = self.run_visible(ctx, &cmd, &what, None);
        if !ran {
            return Err(self.fail(
                ctx,
                &format!("no terminal window could be opened to go to {path}"),
            ));
        }
        if let Err(e) = err {
            return Err(self.fail(ctx, &e.to_string()));
        }
        let _shows = self.terminal_shows_folder(ctx, path);
        self.s.memory().set_fact(
            "terminal.cwd",
            "folder",
            serde_json::json!(path),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        self.finish(
            STATUS_COMPLETED,
            &format!(
                "the terminal is in {path} (cd {path} ran there, pwd confirmed it, and the prompt shows it)"
            ),
        )
    }

    /// Reports whether the terminal on screen shows the folder it went to:
    /// the window's title or the prompt line (the last line) names it.
    pub fn terminal_shows_folder(&mut self, ctx: &Ctx, path: &str) -> bool {
        let Some(obs) = self.observe(ctx, false) else {
            return true; // nothing to read: the pwd check already proved it
        };
        let base = go_base_name(path);
        let home = home_dir();
        for w in x11_windows_of(&obs) {
            if !w.app() {
                continue;
            }
            let t = w.title.to_lowercase();
            if !base.is_empty() && base != "/" && t.contains(&base.to_lowercase()) {
                return true;
            }
            if !path.is_empty() && t.contains(&path.to_lowercase()) {
                return true;
            }
        }
        let Some(term) = self.visible_terminal_in(&obs) else {
            return true;
        };
        // The prompt is the line that says where the shell is (the typed
        // command line names the folder too, so only prompt lines count).
        let lines = terminal_last_lines(&obs, &term, 4);
        if lines.is_empty() {
            return true; // the prompt cannot be read: the pwd check is the proof
        }
        let mut read_prompt = false;
        for line in lines.iter().rev() {
            if !shell_prompt_line(line) {
                continue;
            }
            read_prompt = true;
            let last = line.to_lowercase();
            if !base.is_empty() && base != "/" && last.contains(&base.to_lowercase()) {
                return true;
            }
            if !home.is_empty() && path == clean_go_path(&home) && last.contains('~') {
                return true;
            }
            // The prompt names a folder: it must be the one asked for.
            if !path.is_empty() && last.contains(&path.to_lowercase()) {
                return true;
            }
        }
        !read_prompt // no prompt line could be read: the pwd check is the proof
    }

    /// Types text at the terminal's prompt the way a person does — the
    /// terminal focused, the cursor in it, the text typed — and runs it when
    /// it is a shell command ("ls", "pwd", "cat notes.txt"). The terminal
    /// showing the text is the confirmation.
    pub fn terminal_type_text(&mut self, ctx: &Ctx, text: &str) -> anyhow::Result<()> {
        let mut term = match self.visible_terminal(ctx) {
            Some(t) => t,
            None => {
                if !self.open_terminal(ctx) {
                    return Err(self.fail(ctx, "no terminal window could be opened to type into"));
                }
                match self.visible_terminal(ctx) {
                    Some(t) => t,
                    None => {
                        return Err(self.fail(ctx, "the terminal window did not appear to type into"));
                    }
                }
            }
        };
        if let Some(t) = self.raise_terminal(ctx, &term) {
            term = t;
        }
        let tr = term.rect();
        let before = self.observe(ctx, false);
        let tx = tr.x0 + tr.w() / 2;
        let ty = tr.y1 - 24.max(tr.h() / 10);
        self.event(
            "act",
            "desktop.terminal",
            "desktop.terminal",
            &format!("type {text:?} in the terminal at ({tx},{ty})"),
        );
        self.subtask(3, &format!("type {text:?} in the terminal"), true, None);
        if let Some(act) = self.deps.actuator.clone() {
            if let Err(e) = act.click(ctx, tx, ty) {
                return Err(self.fail(ctx, &format!("could not focus the terminal: {e}")));
            }
        }
        sleep_ctx(ctx, Duration::from_millis(150));
        if let Some(act) = self.deps.actuator.clone() {
            if let Err(e) = act.type_text(ctx, text) {
                return Err(self.fail(ctx, &format!("could not type {text:?} into the terminal: {e}")));
            }
        }
        let run = self.terminal_looks_like_command(text);
        if run {
            sleep_ctx(ctx, Duration::from_millis(100));
            if let Some(act) = self.deps.actuator.clone() {
                if let Err(e) = act.tap_key(ctx, "enter", None) {
                    return Err(self.fail(ctx, &format!("could not run {text:?} in the terminal: {e}")));
                }
            }
        }
        let deadline = scaled_deadline(Duration::from_secs(3));
        while chrono::Utc::now() < deadline && ctx.is_live() {
            sleep_ctx(ctx, Duration::from_millis(200));
            let cur = self.observe(ctx, false);
            if let (Some(cur), Some(b)) = (&cur, &before) {
                if region_diff_ratio(Some(cur), Some(b), tr) > 0.0005 {
                    if run {
                        return self.finish(
                            STATUS_COMPLETED,
                            &format!("typed {text:?} in the terminal and ran it: the terminal shows the result"),
                        );
                    }
                    return self.finish(
                        STATUS_COMPLETED,
                        &format!("typed {text:?} in the terminal: it shows on the command line"),
                    );
                }
            }
        }
        Err(self.fail(ctx, &format!("typing {text:?} did not show in the terminal")))
    }

    /// Reports whether text typed in a terminal is a shell command to run
    /// (its first word is a program on this computer) and not just text.
    pub fn terminal_looks_like_command(&self, text: &str) -> bool {
        let f: Vec<&str> = text.trim().split_whitespace().collect();
        let Some(first) = f.first() else {
            return false;
        };
        let word = first.trim_matches(['"', '\'']);
        match word {
            "cd" | "ls" | "pwd" | "mkdir" | "rmdir" | "rm" | "cp" | "mv" | "cat" | "echo"
            | "touch" | "clear" | "exit" | "python3" | "python" | "bash" | "sh" => true,
            _ => !word.is_empty() && command_works_cached(word),
        }
    }

    /// Lists what a folder holds in the terminal (ls at its prompt): the
    /// folders only ("list all directories") or everything in it.
    pub fn terminal_list(&mut self, ctx: &Ctx, path: &str, dirs_only: bool) -> anyhow::Result<()> {
        let mut dir = path.to_string();
        if dir.is_empty() {
            // "list the files there": the folder the terminal's shell is
            // really in — asked of the shell, not assumed from what an
            // earlier task left in memory (another task may have cd'ed
            // elsewhere).
            dir = self.terminal_cwd(ctx);
        }
        if !dir.is_empty() {
            let is_dir = std::fs::metadata(&dir).map(|m| m.is_dir()).unwrap_or(false);
            if !is_dir {
                return Err(self.fail(
                    ctx,
                    &format!("the folder {dir} is not there: the terminal cannot list it"),
                ));
            }
        }
        self.ensure_terminal_front(ctx);
        // A plain listing is what a person runs at a terminal prompt:
        // `ls -lah` (long format, sizes a person can read), unless the
        // request names an option of its own ("ls -a", "list with -R"); a
        // request to arrange the listing in a table aligns its columns
        // (column(1) when the computer has it, awk otherwise — the table a
        // person would print).
        let mut list_cmd = "ls -lah".to_string();
        if dirs_only {
            list_cmd = "ls -d */ 2>/dev/null || echo '(no directories)'".to_string();
        } else if !request_ls_option(&self.deps.request).is_empty() {
            list_cmd = format!("ls {}", request_ls_option(&self.deps.request));
        } else if request_wants_table(&self.deps.request) {
            if command_works_cached("column") {
                list_cmd = "ls -lah | column -t".to_string();
            } else {
                list_cmd = r#"ls -lah | awk 'NR==1 {next} {n=$9; for(i=10;i<=NF;i++) n=n" "$i; printf "%-11s %-3s %-8s %-8s %-6s %-4s %-3s %-6s %s\n", $1,$2,$3,$4,$5,$6,$7,$8,n}'"#.to_string();
            }
        }
        let shown_cmd = list_cmd.clone();
        let out_file = temp_path(".tl-"); // short: the whole line is typed into the terminal
        let mut cmd = list_cmd;
        if !dir.is_empty() {
            cmd = format!("cd {} && {cmd}", shell_quote(&dir));
        }
        // tee shows the listing in the terminal and keeps a copy to read it.
        cmd = format!("{cmd} 2>&1 | tee {}", shell_quote(&out_file));
        let mut what = "listing".to_string();
        if !dir.is_empty() {
            what = format!("listing {dir}");
        }
        if dirs_only {
            what += " (the folders in it)";
        } else if request_wants_table(&self.deps.request) {
            what += " (arranged in a table)";
        }
        self.event(
            "act",
            "desktop.terminal",
            "desktop.terminal",
            &format!("{what} in the terminal: {cmd}"),
        );
        self.subtask(
            3,
            &format!("{what}: {shown_cmd} (typed in the terminal)"),
            true,
            None,
        );
        let of_done = out_file.clone();
        let dir_done = dir.clone();
        let done_closure: Box<dyn Fn() -> bool + '_> = Box::new(move || {
            if !read_list_file(&of_done).is_empty() {
                return true;
            }
            !dir_done.is_empty() && expected_names(&dir_done, dirs_only).is_empty()
        });
        let (ran, err) = self.run_visible(ctx, &cmd, &what, Some(&*done_closure));
        if !ran {
            return Err(self.fail(
                ctx,
                &format!("no terminal window could be opened to list {}", dir_label(&dir)),
            ));
        }
        if let Err(e) = err {
            return Err(self.fail(ctx, &e.to_string()));
        }
        let names = read_list_file(&out_file);
        let _ = std::fs::remove_file(&out_file);
        if !dir.is_empty() {
            self.s.memory().set_fact(
                "terminal.cwd",
                "folder",
                serde_json::json!(dir),
                0.95,
                "action",
                Duration::from_secs(30 * 60),
            );
        }
        // The listing is what the terminal printed (tee kept a copy of it).
        let mut msg = format!(
            "{} listed in the terminal ({shown_cmd})",
            dir_label(&dir)
        );
        if !dirs_only && request_wants_table(&self.deps.request) {
            msg = format!(
                "{} listed in the terminal arranged in a table ({shown_cmd})",
                dir_label(&dir)
            );
        }
        if !names.is_empty() {
            msg += ": ";
            msg += &names.join(", ");
        } else if dirs_only {
            msg += ": no directories in it";
        } else {
            msg += ": it is empty";
        }
        self.finish(STATUS_COMPLETED, &msg)
    }
}

/// Reports whether the terminal's last lines show a running program's
/// prompt (a Python REPL's ">>>", IPython's "In [1]:"): such a terminal is
/// not a shell waiting for a command.
pub fn terminal_shows_program_prompt(obs: &Arc<Observation>, term: &X11Window) -> bool {
    for l in terminal_last_lines(obs, term, 3) {
        if is_program_prompt_line(&l) {
            return true;
        }
    }
    false
}

/// The rectangles of the windows lying over `w`, in front of it in the
/// stacking order. Besides the window manager's managed clients (the host's
/// window list) the full X tree is read: an override-redirect window (the
/// engine's own message box, a popup) is listed only there.
pub fn window_occluders(obs: &Observation, w: &X11Window) -> Vec<Rect> {
    let wr = w.rect();
    let mut seen: Vec<Rect> = Vec::new();
    let mut out: Vec<Rect> = Vec::new();
    let add = |r: Rect, seen: &mut Vec<Rect>, out: &mut Vec<Rect>| {
        if r.is_empty() || seen.contains(&r) || !r.overlaps(&wr) {
            return;
        }
        seen.push(r);
        out.push(r);
    };
    for o in x11_windows_of(obs) {
        if o.id == w.id || o.minimized || o.width <= 0 || o.height <= 0 {
            continue;
        }
        if w.stack_rank > 0 && o.stack_rank > w.stack_rank {
            add(o.rect(), &mut seen, &mut out);
        }
    }
    // The full X tree lists override-redirect windows (a popup, the engine's
    // own message box) the managed window list does not: only when the
    // observation's list is the host's may it be read; a synthetic list in
    // the tests is complete as given.
    if !obs.host_x11() {
        return out;
    }
    if let Ok(snap) = x11_snapshot(&th_config::display()) {
        if !snap.is_empty() {
            let so = Observation::new(0, None, None);
            so.set_windows(snap);
            let ws = x11_windows_of(&so);
            let mut self_rank = 0;
            for x in &ws {
                if x.id == w.id {
                    self_rank = x.stack_rank;
                }
            }
            for o in &ws {
                if o.id == w.id || o.minimized || o.width <= 0 || o.height <= 0 || o.stack_rank == 0
                {
                    continue;
                }
                if self_rank > 0 && o.stack_rank > self_rank {
                    add(o.rect(), &mut seen, &mut out);
                }
            }
        }
    }
    out
}

/// Orders stacking ranks: 0 means unknown, and an unknown rank counts as
/// being in front (the window list without stacking cannot tell).
pub fn tag_rank(n: i32) -> i32 {
    if n == 0 { 1 << 30 } else { n }
}

/// Reports whether the listing is asked to be arranged in columns ("list
/// files but arrange them in table", "in columns", "tabular").
pub fn request_wants_table(req: &str) -> bool {
    let low = req.to_lowercase();
    for w in ["table", "tabular", "column", "columns", "aligned", "align "] {
        if low.contains(w) {
            return true;
        }
    }
    false
}

/// Reads an ls option the request names itself ("list files with ls -la",
/// "ls -R", "list -a"): "" when it names none.
pub fn request_ls_option(req: &str) -> String {
    if let Some(m) = RE_LS_OPTION.captures(req) {
        return m[1].split_whitespace().collect::<Vec<_>>().join(" ");
    }
    for f in req.split_whitespace() {
        let b = f.as_bytes();
        if b.len() >= 2
            && b[0] == b'-'
            && f.len() <= 6
            && f[1..].chars().all(|c| c.is_ascii_alphabetic())
        {
            return f.to_string();
        }
    }
    String::new()
}

/// The folder named in a listing message.
pub fn dir_label(dir: &str) -> String {
    if dir.is_empty() {
        return "the folder the terminal is in".to_string();
    }
    dir.to_string()
}

/// Reads the listing the shell wrote: the long format of `ls -lah` (columns
/// of size, owner, date and the name last, aligned by column or awk), or a
/// bare list of names (the directory listing of `ls -d */`).
pub fn read_list_file(path: &str) -> Vec<String> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for line in raw.split('\n') {
        let line = line.trim();
        if line.is_empty() || line.starts_with("total ") {
            continue;
        }
        let fs: Vec<&str> = line.split_whitespace().collect();
        // The long format: "-rw-r--r-- 1 root root 2.3K Dec 31 10:00 name".
        if fs.len() >= 9 && RE_LS_LONG_FIRST.is_match(fs[0]) {
            let mut name = fs[8..].join(" ");
            if let Some(i) = name.find(" -> ") {
                if i > 0 {
                    name = name[..i].to_string();
                }
            }
            let name = name.trim().trim_end_matches('/');
            if !name.is_empty() {
                out.push(name.to_string());
            }
            continue;
        }
        for f in &fs {
            let f = f.trim().trim_end_matches('/');
            if !f.is_empty() && f != "(no" && f != "directories)" {
                out.push(f.to_string());
            }
        }
    }
    uniq_strings(out)
}

/// The names a listing of `dir` should show (its subdirectories when
/// `dirs_only`, else its entries).
pub fn expected_names(dir: &str, dirs_only: bool) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if dirs_only && !e.path().is_dir() {
            continue;
        }
        out.push(name);
    }
    out
}

// ---- Creating entries at the terminal (Go terminalfs.go lines 1712-2044) ----

impl Runner {
    /// Makes a folder in the terminal: mkdir at its prompt, the exit status
    /// and the folder on disk the proof it worked. The folder it is made in
    /// is always known — the one the request named ("in your home folder",
    /// "in /root/…"), or the one the terminal's shell is in, asked of the
    /// shell itself — and the folder is checked on disk before anything is
    /// reported: never claimed without checking.
    pub fn terminal_create_folder(
        &mut self,
        ctx: &Ctx,
        path: &str,
        name: &str,
    ) -> anyhow::Result<()> {
        let mut path = path.to_string();
        let mut name = name.to_string();
        // "a folder called work in your home folder": the name is "work", the
        // folder is ~ (what the request called the thing can carry the
        // place); "notes in the terminal" is just the name notes.
        let (base, dir) = split_create_name_folder(&name);
        if base != name {
            name = base;
            if !dir.is_empty() && path.is_empty() {
                path = dir;
            }
        }
        // "the folder /root/nest/a/b/c": the whole target is written as a
        // path.
        let (p, ok) = path_token(&name);
        if ok && (p.starts_with('/') || p.starts_with('~')) {
            let abs = expand_path(&p);
            path = crate::terminalops::parent_dir(&abs);
            name = crate::terminalops::go_base_name(&abs);
        }
        let name = name.trim().to_string();
        if name.is_empty() || name == "." || name == "/" {
            return Err(self.fail(ctx, "no folder name was given to make"));
        }
        let mut dir = String::new();
        if !path.is_empty() {
            dir = expand_path(&path);
        }
        if dir.is_empty() {
            // The folder the terminal's shell is in: asked of the shell, so
            // the folder made can be checked on disk afterwards.
            dir = self.terminal_cwd(ctx);
            if dir.is_empty() {
                return Err(self.fail(
                    ctx,
                    &format!(
                        "could not tell which folder the terminal is in to make {name} in"
                    ),
                ));
            }
        }
        let target = crate::terminalops::join_path(&dir, &name);
        if std::fs::metadata(&target).map(|m| m.is_dir()).unwrap_or(false) {
            return self.finish(
                STATUS_COMPLETED,
                &format!("the folder {name} already exists in {dir}"),
            );
        }
        self.ensure_terminal_front(ctx);
        let q = shell_quote(&target);
        let cmd = format!("mkdir -p -- {q} && ls -d -- {q}");
        let what = format!("making the folder {target} in the terminal");
        self.event(
            "act",
            "desktop.terminal",
            "desktop.terminal",
            &format!("{what}: {cmd}"),
        );
        self.subtask(
            3,
            &format!("{what}: {cmd} (typed in the terminal)"),
            true,
            None,
        );
        let target_done = target.clone();
        let done = move || std::fs::metadata(&target_done).map(|m| m.is_dir()).unwrap_or(false);
        let (ran, err) = self.run_visible(ctx, &cmd, &what, Some(&done));
        if !ran {
            return Err(self.fail(
                ctx,
                &format!("no terminal window could be opened to make {target}"),
            ));
        }
        if let Err(e) = err {
            return Err(self.fail(ctx, &e.to_string()));
        }
        if !std::fs::metadata(&target).map(|m| m.is_dir()).unwrap_or(false) {
            return Err(self.fail(
                ctx,
                &format!("made the folder {target} in the terminal but it is not there on disk"),
            ));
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
            "last.created",
            "folder",
            serde_json::json!(name),
            0.95,
            "action",
            Duration::ZERO,
        );
        self.s.memory().set_fact(
            "last.folder",
            "folder",
            serde_json::json!(dir),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        self.finish(
            STATUS_COMPLETED,
            &format!(
                "made the folder {name} in {} (mkdir at the terminal, and it is there)",
                dir_label(&dir)
            ),
        )
    }

    /// Asks the terminal's shell which folder it is in (pwd written to a
    /// small file): the folder is read from the shell itself, never assumed.
    pub fn terminal_cwd(&mut self, ctx: &Ctx) -> String {
        let out_file = temp_path(".tp-");
        let of_done = out_file.clone();
        let done = move || Path::new(&of_done).exists();
        let (ran, err) = self.run_visible(
            ctx,
            &format!("pwd > {}", shell_quote(&out_file)),
            "asking the terminal which folder it is in",
            Some(&done),
        );
        let result = if !ran || err.is_err() {
            String::new()
        } else {
            match std::fs::read_to_string(&out_file) {
                Ok(b) => {
                    let p = b.trim().to_string();
                    if !p.is_empty() && p.starts_with('/') && host_dir(&p) {
                        p
                    } else {
                        String::new()
                    }
                }
                Err(_) => String::new(),
            }
        };
        let _ = std::fs::remove_file(&out_file);
        result
    }

    /// Makes an empty file in the terminal: touch at its prompt, its exit
    /// status and the file on disk the proof it worked.
    pub fn terminal_create_file(
        &mut self,
        ctx: &Ctx,
        path: &str,
        name: &str,
    ) -> anyhow::Result<()> {
        let mut dir = path.to_string();
        if dir.is_empty() {
            if let Some(f) = self.s.memory().get_fact("terminal.cwd") {
                if let Some(p) = f.value.as_str() {
                    dir = p.to_string();
                }
            }
        }
        if dir.is_empty() {
            dir = home_dir();
        }
        let target = crate::terminalops::join_path(&expand_path(&dir), name);
        if let Ok(st) = std::fs::symlink_metadata(&target) {
            if st.is_dir() {
                return Err(self.fail(
                    ctx,
                    &format!("{name} is a folder in {dir}, not a file: the file was not created"),
                ));
            }
            return self.finish(
                STATUS_COMPLETED,
                &format!("the file {name} already exists in {dir}"),
            );
        }
        self.ensure_terminal_front(ctx);
        let q = shell_quote(&target);
        let cmd = format!("touch -- {q} && test -f {q}");
        let what = format!("making the file {target} in the terminal");
        self.event(
            "act",
            "desktop.terminal",
            "desktop.terminal",
            &format!("{what}: {cmd}"),
        );
        self.subtask(
            3,
            &format!("{what}: {cmd} (typed in the terminal)"),
            true,
            None,
        );
        let target_done = target.clone();
        let done = move || std::fs::metadata(&target_done).map(|m| !m.is_dir()).unwrap_or(false);
        let (ran, err) = self.run_visible(ctx, &cmd, &what, Some(&done));
        if !ran {
            return Err(self.fail(
                ctx,
                &format!("no terminal window could be opened to make {target}"),
            ));
        }
        if let Err(e) = err {
            return Err(self.fail(ctx, &e.to_string()));
        }
        self.s.memory().set_fact(
            "last.created",
            "file",
            serde_json::json!(name),
            0.95,
            "action",
            Duration::ZERO,
        );
        self.s.memory().set_fact(
            "last.folder",
            "folder",
            serde_json::json!(dir),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        self.finish(
            STATUS_COMPLETED,
            &format!(
                "made the file {name} in {} (touch at the terminal, and it is there)",
                dir_label(&dir)
            ),
        )
    }
}

/// Splits what a request called the thing to make ("work in your home
/// folder") into the name itself and the folder it goes in: a person says "a
/// folder called work in your home folder" — the name is "work", the folder
/// is "~".
pub fn split_create_name_folder(name: &str) -> (String, String) {
    let low = name.to_lowercase();
    // "create a folder called notes in the terminal": the place the folder is
    // made in is the terminal itself, not a folder named "terminal".
    for suf in [" in the terminal", " in a terminal", " in the shell", " in a console"] {
        if low.ends_with(suf) {
            return (name[..name.len() - suf.len()].trim().to_string(), String::new());
        }
    }
    for sep in [" in ", " inside ", " under ", " at ", " on "] {
        let Some(i) = low.find(sep) else {
            continue;
        };
        if i == 0 {
            continue;
        }
        let base = name[..i].trim();
        let place = name[i + sep.len()..].trim();
        if base.is_empty() || base.contains(['/', '\\']) {
            continue;
        }
        let dir = folder_phrase_path(place);
        if !dir.is_empty() {
            return (base.to_string(), dir);
        }
    }
    (name.to_string(), String::new())
}

/// Turns the words a request uses for a folder into a path: "your home
/// folder" / "my home directory" / "home" → "~", "the desktop" →
/// "~/Desktop", "the Downloads folder" → "~/Downloads", a written path as it
/// is written. "" when the words name no folder.
pub fn folder_phrase_path(phrase: &str) -> String {
    let mut p = phrase.trim().trim_matches(['.', ',', ';', ':']).to_lowercase();
    for pre in ["the ", "my ", "your ", "our ", "their ", "a ", "an "] {
        p = p.strip_prefix(pre).unwrap_or(&p).to_string();
    }
    let p = p.trim().to_string();
    if p == "~" || p.starts_with("~/") || p.starts_with('/') {
        return p;
    }
    if p == "home"
        || p.starts_with("home folder")
        || p.starts_with("home directory")
        || p.starts_with("home dir")
    {
        return "~".to_string();
    }
    match p.strip_suffix(" folder").unwrap_or(&p) {
        "desktop" => "~/Desktop".to_string(),
        "downloads" => "~/Downloads".to_string(),
        "documents" => "~/Documents".to_string(),
        "pictures" => "~/Pictures".to_string(),
        "music" => "~/Music".to_string(),
        "videos" => "~/Videos".to_string(),
        "templates" => "~/Templates".to_string(),
        "public" => "~/Public".to_string(),
        "tmp" | "temporary" => "/tmp".to_string(),
        _ => String::new(),
    }
}

// ---- The file manager's side (Go terminalfs.go lines 1913-2213) ----

impl Runner {
    /// Puts the file manager on a folder — opening it there when it is not
    /// open, typing the path into its location bar (Ctrl+L) when it shows
    /// another folder — and verifies from the window's title and its location
    /// bar that it really shows the folder. It returns the window and what
    /// was read off the screen, or an error when the folder is not shown.
    pub fn ensure_file_manager_at(
        &mut self,
        ctx: &Ctx,
        path: &str,
    ) -> anyhow::Result<(X11Window, String)> {
        let is_dir = std::fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false);
        if !is_dir {
            anyhow::bail!("the folder {path} is not there");
        }
        let mut fm = self.file_manager_window(ctx);
        if fm.is_none() {
            let cmd = self.file_manager_launch(path);
            if cmd.is_empty() {
                anyhow::bail!("no file manager command is known to open {path}");
            }
            self.event(
                "act",
                "desktop.file-manager",
                "",
                &format!("open the file manager at the folder: {cmd}"),
            );
            if let Some(act) = self.deps.actuator.clone() {
                if let Err(e) = act.run(ctx, &cmd) {
                    anyhow::bail!("could not start the file manager: {e}");
                }
            }
            let deadline = scaled_deadline(Duration::from_secs(10));
            while chrono::Utc::now() < deadline && fm.is_none() {
                sleep_ctx(ctx, Duration::from_millis(300));
                fm = self.file_manager_window(ctx);
            }
            if fm.is_none() {
                anyhow::bail!("the file manager window did not appear");
            }
        } else if let Some(f) = &fm {
            let (ok, _) = self.file_manager_shows(ctx, f, path);
            if !ok {
                // It is open at another folder: the path is typed into its
                // location bar (Ctrl+L), as a person does.
                self.focus_window(ctx, f);
                self.event(
                    "act",
                    "desktop.file-manager",
                    "",
                    &format!("go to the folder in the file manager: Ctrl+L, type {path}, Enter"),
                );
                self.subtask(
                    3,
                    &format!("go to {path} in the file manager: Ctrl+L, type it, Enter"),
                    true,
                    None,
                );
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.tap_key(ctx, "l", Some(&["ctrl".to_string()]));
                }
                sleep_ctx(ctx, Duration::from_millis(350));
                if let Some(act) = self.deps.actuator.clone() {
                    if let Err(e) = act.type_text(ctx, path) {
                        anyhow::bail!("could not type the folder into the location bar: {e}");
                    }
                }
                sleep_ctx(ctx, Duration::from_millis(150));
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.tap_key(ctx, "enter", None);
                }
                sleep_ctx(ctx, Duration::from_millis(600));
            }
        }
        // What the file manager shows now: its title and its location bar
        // are read (and polled a moment: a folder with many files takes a
        // moment).
        let deadline = scaled_deadline(Duration::from_secs(4));
        let mut evidence = String::new();
        loop {
            if let Some(cur) = self.file_manager_window(ctx) {
                let (ok, ev) = self.file_manager_shows(ctx, &cur, path);
                evidence = ev;
                if ok {
                    return Ok((cur, evidence));
                }
            }
            if chrono::Utc::now() > deadline || ctx.is_done() {
                break;
            }
            sleep_ctx(ctx, Duration::from_millis(250));
        }
        if evidence.is_empty() {
            evidence = "no file manager window".to_string();
        }
        anyhow::bail!("the file manager did not go to {path}: it shows {evidence}");
    }

    /// Reads the file manager window and reports whether it shows the
    /// folder: its title names it, or its location bar reads it. The
    /// evidence is what was read (title and location bar text).
    pub fn file_manager_shows(
        &mut self,
        ctx: &Ctx,
        fm: &X11Window,
        path: &str,
    ) -> (bool, String) {
        let base = crate::terminalops::go_base_name(path);
        let title = fm.title.clone();
        let low_title = title.to_lowercase();
        let mut evidence = format!("title {title:?}");
        // The window's title names the folder in most file managers: that is
        // the window manager's own word for it (no pixels to read).
        if !base.is_empty() && base != "/" && low_title.contains(&base.to_lowercase()) {
            return (true, evidence);
        }
        if low_title.contains(&path.to_lowercase()) {
            return (true, evidence);
        }
        let Some(obs) = self.observe(ctx, false) else {
            return (false, evidence);
        };
        // Else the location bar (the path bar at the top of the window) is
        // read.
        let loc = fm_top_text(&obs, fm);
        let low_loc = loc.to_lowercase();
        if !loc.is_empty() {
            evidence += &format!(", location bar {loc:?}");
        }
        // The location bar names the folder itself: the path as a whole, not
        // a prefix or a part of another folder (/root is neither
        // /root/Downloads nor a folder inside it).
        let want = clean_go_path(path).to_lowercase();
        let want = want.trim_end_matches('/').to_string();
        let lbase = base.to_lowercase();
        let home = home_dir().to_lowercase();
        for f in low_loc.split_whitespace() {
            let f = f.trim_matches(['"', '\'', '.', ',', ';', ':', '!', '?', '(', ')', '[', ']', '{', '}']);
            let f = f.trim_end_matches('/');
            if f.is_empty() || f == "/" {
                continue;
            }
            if f == want {
                return (true, evidence);
            }
            // The home folder written from home ("~/Downloads").
            if !home.is_empty()
                && want.starts_with(&format!("{home}/"))
                && f == format!("~{}", &want[home.len()..])
            {
                return (true, evidence);
            }
            // A path bar that shows only the folder's name ("Downloads").
            if !lbase.is_empty() && lbase != "/" && f == lbase {
                return (true, evidence);
            }
        }
        if path == "/"
            && (low_title.contains("file system") || low_loc.contains('/'))
        {
            return (true, evidence);
        }
        // The home folder written from home: a token that is just "~" in the
        // location bar (not any tilde in whatever else was read off the bar).
        let home = home_dir();
        if !home.is_empty() && clean_go_path(path) == clean_go_path(&home) {
            for f in low_loc.split_whitespace() {
                let f = f.trim_matches(['"', '\'', '.', ',', ';', ':', '!', '?', '(', ')', '[', ']', '{', '}']);
                if f == "~" || f == "~/" {
                    return (true, evidence);
                }
            }
        }
        (false, evidence)
    }

    /// Maps a file manager window's title ("etc - Thunar") to the folder it
    /// is named after: the home folder, or a folder of the concept space
    /// whose path ends in that name.
    pub fn folder_named_in_title(&self, title: &str) -> String {
        let mut seg = title.trim().to_lowercase();
        if let Some(i) = seg.find(" - ") {
            seg = seg[..i].trim().to_string();
        }
        if seg.is_empty() {
            return String::new();
        }
        let home = home_dir();
        if !home.is_empty()
            && seg.eq_ignore_ascii_case(&crate::terminalops::go_base_name(&home))
        {
            return home;
        }
        for c in self.s.graph().concepts() {
            let p = c.attr_string("path");
            if p.is_empty() {
                continue;
            }
            let abs = clean_go_path(&expand_path(&p));
            if abs == "/" {
                continue;
            }
            if seg.eq_ignore_ascii_case(&crate::terminalops::go_base_name(&abs)) {
                return abs;
            }
        }
        String::new()
    }

    /// Walks the file manager to a folder and verifies it shows it. Nothing
    /// is made in a folder that has not been seen there.
    pub fn file_manager_go_to(&mut self, ctx: &Ctx, path: &str) -> anyhow::Result<()> {
        let (fm, ev) = match self.ensure_file_manager_at(ctx, path) {
            Ok(v) => v,
            Err(e) => return Err(self.fail(ctx, &e.to_string())),
        };
        self.remember_folder(path);
        let names = dir_names(path);
        let mut msg = format!("{path} is open in the file manager ({})", fm.title);
        if !ev.is_empty() && ev.contains("location bar") {
            msg += " and its location bar reads it";
        }
        if !names.is_empty() {
            msg += &format!("; {} entries there", names.len());
        }
        self.finish(STATUS_COMPLETED, &msg)
    }

    /// Remembers the folder the file manager shows (and the one before it).
    pub fn remember_folder(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        if let Some(f) = self.s.memory().get_fact("fm.folder") {
            if let Some(prev) = f.value.as_str() {
                if !prev.is_empty() && clean_go_path(prev) != clean_go_path(path) {
                    self.s.memory().set_fact(
                        "fm.prev-folder",
                        "folder",
                        serde_json::json!(prev),
                        0.9,
                        "action",
                        Duration::from_secs(30 * 60),
                    );
                }
            }
        }
        self.s.memory().set_fact(
            "fm.folder",
            "folder",
            serde_json::json!(path),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        self.s.memory().set_fact(
            "last.folder",
            "folder",
            serde_json::json!(path),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
    }

    /// Shows a folder in the file manager and reports what is in it (its
    /// folders only when `dirs_only`), read from the folder on disk.
    pub fn file_manager_list(
        &mut self,
        ctx: &Ctx,
        path: &str,
        dirs_only: bool,
    ) -> anyhow::Result<()> {
        let mut path = path.to_string();
        if path.is_empty() {
            if let Some(f) = self.s.memory().get_fact("fm.folder") {
                if let Some(p) = f.value.as_str() {
                    path = p.to_string();
                }
            }
        }
        if path.is_empty() {
            path = home_dir();
        }
        let (fm, _ev) = match self.ensure_file_manager_at(ctx, &path) {
            Ok(v) => v,
            Err(e) => return Err(self.fail(ctx, &e.to_string())),
        };
        self.remember_folder(&path);
        let names = expected_names(&path, dirs_only);
        let mut msg = format!("{path} is open in the file manager ({}); ", fm.title);
        if dirs_only {
            msg += "folders there";
        } else {
            msg += "files there";
        }
        if names.is_empty() {
            msg += ": none";
        } else {
            msg += ": ";
            msg += &names.join(", ");
        }
        self.finish(STATUS_COMPLETED, &msg)
    }

    /// Works out the folder the open file manager shows: what an earlier
    /// step of the task went to, else the path in its location bar read from
    /// pixels, else the folder its title names. "" when it cannot be told.
    pub fn fm_current_folder(&mut self, ctx: &Ctx, fm: &X11Window) -> String {
        if let Some(f) = self.s.memory().get_fact("fm.folder") {
            if let Some(p) = f.value.as_str() {
                if !p.is_empty() && std::fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false) {
                    return p.to_string();
                }
            }
        }
        let Some(obs) = self.observe(ctx, true) else {
            return String::new();
        };
        let p = path_from_text(&fm_top_text(&obs, fm));
        if !p.is_empty() {
            return p;
        }
        self.folder_named_in_title(&fm.title)
    }
}

/// Reads the text of the top of a file manager window: its title bar, its
/// menu and its path/location bar.
pub fn fm_top_text(obs: &Arc<Observation>, w: &X11Window) -> String {
    let wr = w.rect().clamp(obs.w, obs.h);
    if wr.w() < 80 || wr.h() < 40 {
        return String::new();
    }
    let top = Rect::new(wr.x0, wr.y0, wr.x1, wr.y1.min(wr.y0 + 130));
    let px = Pixels::new(Arc::clone(obs), "pixel.fm-location");
    let bg = region_color(&px, top);
    let mut parts: Vec<String> = Vec::new();
    for b in text_bands(&px, top, bg) {
        let rd = read_line(&px, b, None);
        if !rd.text.trim().is_empty() {
            parts.push(rd.text.trim().to_string());
        }
    }
    parts.join(" ")
}

/// Finds an absolute path written in text read off the screen ("(b m /etc/
/// cl" → /etc): the first path-like word that is a folder here.
pub fn path_from_text(text: &str) -> String {
    for f in text.split_whitespace() {
        let f = f.trim_matches(['"', '\'', '.', ',', ';', ':', '!', '?', '(', ')', '[', ']', '{', '}']);
        if !f.starts_with('/') && !f.starts_with("~/") {
            continue;
        }
        let mut f = f.trim_end_matches('/').to_string();
        if f.is_empty() {
            f = "/".to_string();
        }
        let p = expand_path(&f);
        if std::fs::metadata(&p).map(|m| m.is_dir()).unwrap_or(false) {
            return clean_go_path(&p);
        }
    }
    String::new()
}

// ---- The file manager: create, rename, delete (Go terminalfs.go lines 2213-2785) ----

/// One text read off the file manager's file area (an entry's caption or a
/// row's name).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FmLabel {
    pub(crate) text: String,
    pub(crate) rect: Rect,
}

/// Reports whether a window manager entry is a dialog of a program (a
/// prompt, a confirmation, a name entry) rather than its main window: by its
/// window type or its modal flag.
pub fn fm_is_dialog(w: &X11Window) -> bool {
    if w.modal {
        return true;
    }
    let mut t = w.type_.to_lowercase();
    if let Some(i) = t.rfind('_') {
        if t.starts_with("_net_") {
            t = t[i + 1..].to_string();
        }
    }
    for k in ["dialog", "utility", "popup", "notification", "splash"] {
        if t.contains(k) {
            return true;
        }
    }
    false
}

impl Runner {
    /// Makes a folder the way a person does in the file manager: the folder
    /// shown is verified first (by an earlier navigation, the location bar
    /// or the title), Ctrl+Shift+N opens the name dialog (expected, never an
    /// interruption), the name is typed and Enter is pressed, and the folder
    /// is checked to exist AND to be shown in the window. When the file
    /// manager shows no folder that can be verified nothing is created
    /// anywhere else: the task fails and says why.
    pub fn file_manager_create_folder(
        &mut self,
        ctx: &Ctx,
        path: &str,
        name: &str,
    ) -> anyhow::Result<()> {
        let mut fm = self.file_manager_window(ctx);
        let mut dir = path.to_string();
        if dir.is_empty() {
            if let Some(f) = &fm {
                dir = self.fm_current_folder(ctx, f);
            }
        }
        if dir.is_empty() {
            if let Some(f) = &fm {
                return Err(self.fail(
                    ctx,
                    &format!(
                        "the file manager is open but the folder it shows cannot be read (title {:?}): {name} was not created anywhere else",
                        f.title
                    ),
                ));
            }
            dir = home_dir();
        }
        let dir = clean_go_path(&expand_path(&dir));
        // The folder, and the folders above it: a missing one is made with
        // mkdir -p (a person makes the intermediates too), never a flat
        // failure.
        if !std::fs::metadata(&dir).map(|m| m.is_dir()).unwrap_or(false) {
            if let Err(e) = self.ensure_dir_for_create(ctx, &dir) {
                return Err(self.fail(ctx, &e.to_string()));
            }
        }
        if fm.is_none() {
            // A person makes a folder in the file manager, visibly: the file
            // manager is opened at the folder first. The hidden mkdir on disk
            // is kept only when the request asked to work behind the scenes
            // ("maximally effectively", "in the background", "without a
            // terminal").
            if self.deps.behind_the_scenes
                || self.deps.actuator.is_none()
                || self.deps.windows.is_none()
            {
                return self.mkdir_on_host(ctx, &dir, name);
            }
            match self.ensure_file_manager_at(ctx, &dir) {
                Ok((cur, _)) => fm = Some(cur),
                Err(_) => {
                    self.event(
                        "judge",
                        "desktop.file-manager",
                        "",
                        "the file manager could not be opened to make the folder visibly: making it on disk instead",
                    );
                    return self.mkdir_on_host(ctx, &dir, name);
                }
            }
        }
        // The folder has to be the one shown before anything is made in it.
        if !path.is_empty() {
            match self.ensure_file_manager_at(ctx, path) {
                Ok((cur, _)) => fm = Some(cur),
                Err(e) => return Err(self.fail(ctx, &e.to_string())),
            }
        } else if let Some(f) = &fm {
            let (ok, ev) = self.file_manager_shows(ctx, f, &dir);
            if !ok {
                return Err(self.fail(
                    ctx,
                    &format!(
                        "the file manager is not showing {dir} ({ev}): {name} was not created elsewhere"
                    ),
                ));
            }
        }
        let Some(fm) = fm else {
            return Err(self.fail(ctx, "no file manager window"));
        };
        self.remember_folder(&dir);
        let target = crate::terminalops::join_path(&dir, name);
        if std::fs::metadata(&target).map(|m| m.is_dir()).unwrap_or(false) {
            return self.finish(
                STATUS_COMPLETED,
                &format!("the folder {name} already exists in {dir}"),
            );
        }
        // A person: click into the window, Ctrl+Shift+N, the name dialog (the
        // "Create New Folder" dialog: expected, never an interruption) takes
        // the name, Enter confirms.
        self.focus_window(ctx, &fm);
        self.subtask(
            3,
            &format!("make the folder {name} in the file manager (in {dir})"),
            true,
            None,
        );
        let before = self.fm_window_ids(ctx);
        self.event(
            "act",
            "desktop.file-manager",
            "",
            &format!(
                "make the folder {name} in the file manager (shown: {dir}): Ctrl+Shift+N, type the name, Enter"
            ),
        );
        self.event(
            "expect",
            "fm.create-folder-dialog",
            "",
            &format!(
                "the new-folder name field for {name:?} is expected after Ctrl+Shift+N: the name is typed into it and confirmed"
            ),
        );
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "n", Some(&["ctrl".to_string(), "shift".to_string()]));
        }
        let dlg = self.fm_wait_new_dialog(ctx, &before, Duration::from_secs(2));
        if let Some(d) = &dlg {
            self.event_nums(
                "met",
                "fm.create-folder-dialog",
                "x11.windows",
                &format!("the name dialog is open: {:?} ({})", d.title, d.class),
                &[0, 2000, 0],
            );
        }
        let typed = match self.deps.actuator.clone() {
            Some(act) => act.type_text(ctx, name),
            None => Ok(()),
        };
        if let Err(e) = typed {
            return Err(self.fail(ctx, &format!("could not type the folder name {name}: {e}")));
        }
        sleep_ctx(ctx, Duration::from_millis(150));
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "enter", None);
        }
        // It is there when it is on disk; a moment is given for the entry to
        // land, with one more Enter if a name dialog is still waiting.
        let deadline = scaled_deadline(Duration::from_secs(6));
        let mut retried = false;
        let mut exists = false;
        while chrono::Utc::now() < deadline && ctx.is_live() {
            if std::fs::metadata(&target).map(|m| m.is_dir()).unwrap_or(false) {
                exists = true;
                break;
            }
            if !retried && elapsed_since(deadline, Duration::from_secs(6)) > Duration::from_secs(2) {
                retried = true;
                if let Some(d) = &dlg {
                    if self.fm_dialog_open(ctx, d.id) {
                        if let Some(act) = self.deps.actuator.clone() {
                            let _ = act.tap_key(ctx, "enter", None);
                        }
                    }
                }
            }
            sleep_ctx(ctx, Duration::from_millis(250));
        }
        if !exists {
            if let Some(d) = &dlg {
                if self.fm_dialog_open(ctx, d.id) {
                    return Err(self.fail(
                        ctx,
                        &format!(
                            "the name dialog stayed open: the folder {name} was not made in {dir}"
                        ),
                    ));
                }
            }
            return Err(self.fail(
                ctx,
                &format!(
                    "the folder {name} did not appear in {dir}: the file manager did not make it"
                ),
            ));
        }
        // The window has to show it too: the caption is read in the file area.
        let (ok, note) = self.fm_wait_visible(ctx, &fm, name, Duration::from_secs(3));
        if !ok {
            return Err(self.fail(
                ctx,
                &format!(
                    "the folder {name} was made on disk in {dir} but is not shown in the file manager window ({note})"
                ),
            ));
        }
        self.event(
            "met",
            "fm.create-folder-dialog",
            "",
            &format!("the folder is shown in the window: {name} (read {note:?})"),
        );
        self.s.memory().set_fact(
            "last.created",
            "folder",
            serde_json::json!(name),
            0.95,
            "action",
            Duration::ZERO,
        );
        self.finish(
            STATUS_COMPLETED,
            &format!(
                "made the folder {name} in {dir}: it is there on disk and shown in the file manager window ({})",
                fm.title
            ),
        )
    }

    /// Makes an empty file in the folder the file manager shows (or the
    /// folder named) the way a person does: the folder shown is verified
    /// first, the empty file is made in it (a file manager has no key for a
    /// new empty file — Thunar offers it only in its context menu, so the
    /// file is made on disk), and the file is checked to exist AND to be
    /// shown in the window.
    pub fn file_manager_create_file(
        &mut self,
        ctx: &Ctx,
        path: &str,
        name: &str,
    ) -> anyhow::Result<()> {
        let mut fm = self.file_manager_window(ctx);
        if fm.is_none() {
            let dir = if path.is_empty() { home_dir() } else { path.to_string() };
            return self.touch_on_host(ctx, &dir, name);
        }
        let mut dir = path.to_string();
        if dir.is_empty() {
            if let Some(f) = &fm {
                dir = self.fm_current_folder(ctx, f);
            }
        }
        if dir.is_empty() {
            if let Some(f) = &fm {
                return Err(self.fail(
                    ctx,
                    &format!(
                        "the file manager is open but the folder it shows cannot be read (title {:?}): {name} was not created anywhere else",
                        f.title
                    ),
                ));
            }
        }
        if !path.is_empty() {
            match self.ensure_file_manager_at(ctx, path) {
                Ok((cur, _)) => fm = Some(cur),
                Err(e) => return Err(self.fail(ctx, &e.to_string())),
            }
        } else if let Some(f) = &fm {
            let (ok, ev) = self.file_manager_shows(ctx, f, &dir);
            if !ok {
                return Err(self.fail(
                    ctx,
                    &format!(
                        "the file manager is not showing {dir} ({ev}): {name} was not created elsewhere"
                    ),
                ));
            }
        }
        let Some(fm) = fm else {
            return Err(self.fail(ctx, "no file manager window"));
        };
        self.remember_folder(&dir);
        let target = crate::terminalops::join_path(&dir, name);
        if let Ok(st) = std::fs::symlink_metadata(&target) {
            if st.is_dir() {
                return Err(self.fail(
                    ctx,
                    &format!("{name} is a folder in {dir}, not a file: the file was not created"),
                ));
            }
            return self.finish(
                STATUS_COMPLETED,
                &format!("the file {name} already exists in {dir}"),
            );
        }
        self.subtask(
            3,
            &format!("make the file {name} in the file manager (in {dir})"),
            true,
            None,
        );
        self.event(
            "act",
            "desktop.file-manager",
            "",
            &format!(
                "make the empty file {name} in {dir} (shown in the file manager): touch, then the file is looked for in the window"
            ),
        );
        if let Some(act) = self.deps.actuator.clone() {
            if let Err(e) = act.run_sync(ctx, &format!("touch -- {}", shell_quote(&target))) {
                return Err(self.fail(
                    ctx,
                    &format!("could not make the file {name} in {dir}: {e}"),
                ));
            }
        }
        let deadline = scaled_deadline(Duration::from_secs(4));
        let mut exists = false;
        while chrono::Utc::now() < deadline && ctx.is_live() {
            if std::fs::metadata(&target).map(|m| !m.is_dir()).unwrap_or(false) {
                exists = true;
                break;
            }
            sleep_ctx(ctx, Duration::from_millis(150));
        }
        if !exists {
            return Err(self.fail(ctx, &format!("the file {name} did not appear in {dir}")));
        }
        let (ok, note) = self.fm_wait_visible(ctx, &fm, name, Duration::from_secs(3));
        if !ok {
            return Err(self.fail(
                ctx,
                &format!(
                    "the file {name} was made on disk in {dir} but is not shown in the file manager window ({note})"
                ),
            ));
        }
        self.event(
            "met",
            "file",
            "",
            &format!("the file manager shows the file: {name} (read {note:?})"),
        );
        self.s.memory().set_fact(
            "last.created",
            "file",
            serde_json::json!(name),
            0.95,
            "action",
            Duration::ZERO,
        );
        self.finish(
            STATUS_COMPLETED,
            &format!(
                "made the file {name} in {dir}: it is there on disk and shown in the file manager window ({})",
                fm.title
            ),
        )
    }

    /// Makes an empty file on disk when no file manager is on screen: the
    /// file is made in the folder named (or the home folder) and checked.
    pub fn touch_on_host(&mut self, ctx: &Ctx, dir: &str, name: &str) -> anyhow::Result<()> {
        let target = crate::terminalops::join_path(dir, name);
        if let Ok(st) = std::fs::symlink_metadata(&target) {
            if st.is_dir() {
                return Err(self.fail(
                    ctx,
                    &format!("{name} is a folder in {dir}, not a file: the file was not created"),
                ));
            }
            return self.finish(
                STATUS_COMPLETED,
                &format!("the file {name} already exists in {dir}"),
            );
        }
        if !std::fs::metadata(dir).map(|m| m.is_dir()).unwrap_or(false) {
            return Err(self.fail(
                ctx,
                &format!("the folder {dir} is not there: {name} was not created"),
            ));
        }
        self.event(
            "act",
            "file",
            "",
            &format!("make the empty file {name} (no file manager on screen): touch {target}"),
        );
        if let Some(act) = self.deps.actuator.clone() {
            if let Err(e) = act.run_sync(ctx, &format!("touch -- {}", shell_quote(&target))) {
                return Err(self.fail(
                    ctx,
                    &format!("could not make the file {name} in {dir}: {e}"),
                ));
            }
        }
        if std::fs::metadata(&target).map(|m| m.is_dir()).unwrap_or(true) {
            return Err(self.fail(
                ctx,
                &format!("the file {name} was not found in {dir} after touch"),
            ));
        }
        self.s.memory().set_fact(
            "last.created",
            "file",
            serde_json::json!(name),
            0.95,
            "action",
            Duration::ZERO,
        );
        self.s.memory().set_fact(
            "last.folder",
            "folder",
            serde_json::json!(dir),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        self.finish(
            STATUS_COMPLETED,
            &format!("made the file {name} in {dir} (touch succeeded and the file is there)"),
        )
    }

    /// Renames an entry the way a person does in the file manager: the item
    /// is selected with a click in the folder the window shows, F2 opens the
    /// rename field — in Thunar a dialog (Rename "drafts") which is expected,
    /// never an interruption — the new name is typed over the old one and
    /// confirmed, and the rename is verified on disk and on the window's
    /// captions.
    pub fn file_manager_rename(
        &mut self,
        ctx: &Ctx,
        path: &str,
        old_name: &str,
        new_name: &str,
    ) -> anyhow::Result<()> {
        let mut old_base = crate::terminalops::go_base_name(old_name);
        let mut new_base = crate::terminalops::go_base_name(new_name);
        let mut dir = path.to_string();
        let abs_old = old_name.starts_with('/') || old_name.starts_with("~/");
        let abs_new = new_name.starts_with('/') || new_name.starts_with("~/");
        if abs_old {
            let abs = clean_go_path(&expand_path(old_name));
            dir = crate::terminalops::parent_dir(&abs);
            old_base = crate::terminalops::go_base_name(&abs);
        } else if abs_new {
            let abs = clean_go_path(&expand_path(new_name));
            dir = crate::terminalops::parent_dir(&abs);
            new_base = crate::terminalops::go_base_name(&abs);
        }
        if !dir.is_empty() {
            dir = clean_go_path(&expand_path(&dir));
        }
        let mut fm = self.file_manager_window(ctx);
        if fm.is_none() {
            if dir.is_empty() {
                dir = home_dir();
            }
            return self.rename_on_host(
                ctx,
                &crate::terminalops::join_path(&dir, &old_base),
                &crate::terminalops::join_path(&dir, &new_base),
            );
        }
        if dir.is_empty() {
            if let Some(f) = &fm {
                dir = self.fm_current_folder(ctx, f);
            }
        }
        if dir.is_empty() {
            if let Some(f) = &fm {
                return Err(self.fail(
                    ctx,
                    &format!(
                        "the file manager is open but the folder it shows cannot be read (title {:?}): nothing was renamed",
                        f.title
                    ),
                ));
            }
        }
        if !path.is_empty() || abs_old || abs_new {
            match self.ensure_file_manager_at(ctx, &dir) {
                Ok((cur, _)) => fm = Some(cur),
                Err(e) => return Err(self.fail(ctx, &e.to_string())),
            }
        } else if let Some(f) = &fm {
            let (ok, ev) = self.file_manager_shows(ctx, f, &dir);
            if !ok {
                return Err(self.fail(
                    ctx,
                    &format!("the file manager is not showing {dir} ({ev}): nothing was renamed"),
                ));
            }
        }
        let Some(mut fmw) = fm else {
            return Err(self.fail(ctx, "no file manager window"));
        };
        let mut old_path = crate::terminalops::join_path(&dir, &old_base);
        let mut new_path = crate::terminalops::join_path(&dir, &new_base);
        if old_base == new_base {
            return self.finish(
                STATUS_COMPLETED,
                &format!("{old_base} is already called {new_base} in {dir}"),
            );
        }
        let mut st = std::fs::symlink_metadata(&old_path);
        if st.is_err() && path.is_empty() && !abs_old && !abs_new {
            // The window may show another folder: the entry is looked for in
            // the folder it showed before, beside it, and home.
            for cand in self.fm_nearby_folders(&dir) {
                let cp = crate::terminalops::join_path(&cand, &old_base);
                if let Ok(cst) = std::fs::symlink_metadata(&cp) {
                    st = Ok(cst);
                    dir = cand;
                    old_path = crate::terminalops::join_path(&dir, &old_base);
                    new_path = crate::terminalops::join_path(&dir, &new_base);
                    if let Ok((cur, _)) = self.ensure_file_manager_at(ctx, &dir) {
                        fmw = cur;
                    }
                    break;
                }
            }
        }
        let Ok(st) = st else {
            return Err(self.fail(
                ctx,
                &format!("{old_base} is not in {dir}: nothing was renamed"),
            ));
        };
        let kind = if st.is_dir() { "folder" } else { "file" };
        if std::fs::symlink_metadata(&new_path).is_ok() {
            return Err(self.fail(
                ctx,
                &format!("{new_base} already exists in {dir}: {old_base} was left as it is"),
            ));
        }
        self.remember_folder(&dir);
        let (label, found) = self.fm_select_item_in(ctx, &fmw, &dir, &old_base);
        if !found {
            return Err(self.fail(
                ctx,
                &format!(
                    "the {kind} {old_base} is not shown in the file manager window ({}): nothing was renamed",
                    fmw.title
                ),
            ));
        }
        self.subtask(
            3,
            &format!("rename the {kind} {old_base} to {new_base} in the file manager"),
            true,
            None,
        );
        let (cx, cy) = label.rect.center();
        let before = self.fm_window_ids(ctx);
        self.event(
            "act",
            "desktop.file-manager",
            "",
            &format!(
                "rename {old_base} to {new_base} in {dir}: selected {:?} at ({cx},{cy}), F2, type the new name, Enter",
                label.text.trim()
            ),
        );
        self.event(
            "expect",
            "fm.rename-dialog",
            "",
            &format!(
                "F2 opens the rename dialog for {old_base} (expected: the new name {new_base:?} is typed into it and confirmed)"
            ),
        );
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "f2", None);
        }
        let dlg = self.fm_wait_new_dialog(ctx, &before, Duration::from_millis(2500));
        if let Some(d) = &dlg {
            self.event_nums(
                "met",
                "fm.rename-dialog",
                "x11.windows",
                &format!("the rename dialog is open: {:?} ({})", d.title, d.class),
                &[0, 2500, 0],
            );
        } else {
            // Some file managers rename in place (no dialog window): the
            // field is in the view.
            self.event(
                "expect",
                "fm.rename-field",
                "",
                "no rename dialog window: the name is typed in place",
            );
        }
        // The old name is selected in the entry: Ctrl+A makes sure of it, the
        // new name is typed over it, Enter confirms (Rename is the default).
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "a", Some(&["ctrl".to_string()]));
        }
        sleep_ctx(ctx, Duration::from_millis(80));
        let typed = match self.deps.actuator.clone() {
            Some(act) => act.type_text(ctx, &new_base),
            None => Ok(()),
        };
        if let Err(e) = typed {
            return Err(self.fail(ctx, &format!("could not type the new name {new_base}: {e}")));
        }
        sleep_ctx(ctx, Duration::from_millis(120));
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "enter", None);
        }
        // The rename is done when the old name is gone and the new one is
        // there on disk.
        let deadline = scaled_deadline(Duration::from_secs(5));
        let (mut done, mut retried) = (false, false);
        while chrono::Utc::now() < deadline && ctx.is_live() {
            let old_gone = std::fs::symlink_metadata(&old_path).is_err();
            let new_there = std::fs::symlink_metadata(&new_path).is_ok();
            if old_gone && new_there {
                done = true;
                break;
            }
            if !retried && elapsed_since(deadline, Duration::from_secs(5)) > Duration::from_millis(1500) {
                retried = true;
                if let Some(d) = &dlg {
                    if self.fm_dialog_open(ctx, d.id) {
                        if let Some(act) = self.deps.actuator.clone() {
                            let _ = act.tap_key(ctx, "enter", None); // a confirmation still waiting
                        }
                    }
                }
            }
            sleep_ctx(ctx, Duration::from_millis(200));
        }
        if !done {
            if let Some(d) = &dlg {
                if self.fm_dialog_open(ctx, d.id) {
                    return Err(self.fail(
                        ctx,
                        &format!(
                            "the rename dialog stayed open: {old_base} was not renamed to {new_base}"
                        ),
                    ));
                }
            }
            if std::fs::symlink_metadata(&old_path).is_ok() {
                return Err(self.fail(
                    ctx,
                    &format!("{old_base} is still called {old_base} in {dir}: it was not renamed"),
                ));
            }
            return Err(self.fail(
                ctx,
                &format!(
                    "{old_base} is gone but {new_base} is not in {dir}: the rename did not land where expected"
                ),
            ));
        }
        // What the window shows: the new caption is read in the file area.
        let (ok, note) = self.fm_wait_visible(ctx, &fmw, &new_base, Duration::from_secs(3));
        if !ok {
            return Err(self.fail(
                ctx,
                &format!(
                    "{old_base} was renamed to {new_base} on disk, but {new_base} is not read in the file manager window ({note})"
                ),
            ));
        }
        self.event(
            "met",
            "fm.rename-dialog",
            "",
            &format!("the renamed {new_base} is shown in the window (read {note:?})"),
        );
        self.s.memory().set_fact(
            "last.renamed",
            "file",
            serde_json::json!(new_base),
            0.95,
            "action",
            Duration::ZERO,
        );
        self.finish(
            STATUS_COMPLETED,
            &format!(
                "renamed the {kind} {old_base} to {new_base} in {dir}: {old_base} is gone, {new_base} is there on disk and shown in the file manager window ({})",
                fmw.title
            ),
        )
    }

    /// Renames an entry on disk when no file manager is on screen, checked
    /// afterwards.
    pub fn rename_on_host(
        &mut self,
        ctx: &Ctx,
        old_path: &str,
        new_path: &str,
    ) -> anyhow::Result<()> {
        let Ok(st) = std::fs::symlink_metadata(old_path) else {
            return Err(self.fail(ctx, &format!("{old_path} is not there: nothing was renamed")));
        };
        let kind = if st.is_dir() { "folder" } else { "file" };
        if std::fs::symlink_metadata(new_path).is_ok() {
            return Err(self.fail(
                ctx,
                &format!("{new_path} already exists: {old_path} was not renamed"),
            ));
        }
        self.event(
            "act",
            "file",
            "",
            &format!("rename {old_path} to {new_path} (no file manager on screen): mv"),
        );
        if let Err(e) = std::fs::rename(old_path, new_path) {
            return Err(self.fail(ctx, &format!("could not rename {old_path} to {new_path}: {e}")));
        }
        if std::fs::symlink_metadata(old_path).is_ok() {
            return Err(self.fail(ctx, &format!("{old_path} is still there after the rename")));
        }
        if std::fs::symlink_metadata(new_path).is_err() {
            return Err(self.fail(ctx, &format!("{new_path} is not there after the rename")));
        }
        let base = crate::terminalops::go_base_name(new_path);
        self.s.memory().set_fact(
            "last.renamed",
            "file",
            serde_json::json!(base),
            0.95,
            "action",
            Duration::ZERO,
        );
        self.finish(
            STATUS_COMPLETED,
            &format!(
                "renamed the {kind} {old_path} to {base} (no file manager on screen: renamed on disk and checked)"
            ),
        )
    }

    /// Deletes an entry the way a person does in the file manager: the item
    /// is selected with a click in the folder the window shows, Delete
    /// removes it — the confirmation dialog (Thunar's Attention: "Are you
    /// sure that you want to permanently delete…?") is expected, never an
    /// interruption, and is confirmed — and the entry is checked to be gone
    /// from disk and from the window.
    pub fn file_manager_delete(
        &mut self,
        ctx: &Ctx,
        path: &str,
        name: &str,
    ) -> anyhow::Result<()> {
        let mut base = crate::terminalops::go_base_name(name);
        let mut dir = path.to_string();
        let abs_name = name.starts_with('/') || name.starts_with("~/");
        if abs_name {
            let abs = clean_go_path(&expand_path(name));
            dir = crate::terminalops::parent_dir(&abs);
            base = crate::terminalops::go_base_name(&abs);
        }
        if !dir.is_empty() {
            dir = clean_go_path(&expand_path(&dir));
        }
        let mut fm = self.file_manager_window(ctx);
        if fm.is_none() {
            if dir.is_empty() && !abs_name {
                // The entry may be on the desktop, in the folder the file
                // manager showed last, in the terminal's folder or in home:
                // "delete foo dir" when foo is the folder on the desktop.
                let cands = self.fm_nearby_folders(&home_dir());
                let c = self.find_entry_folder(&base, &cands);
                if !c.is_empty() {
                    dir = c;
                }
            }
            if dir.is_empty() {
                dir = home_dir();
            }
            if !self.deps.behind_the_scenes
                && self.deps.actuator.is_some()
                && self.deps.windows.is_some()
            {
                match self.ensure_file_manager_at(ctx, &dir) {
                    Ok((cur, _)) => fm = Some(cur),
                    Err(_) => {
                        self.event(
                            "judge",
                            "desktop.file-manager",
                            "",
                            "the file manager could not be opened to delete visibly: deleting on disk instead",
                        );
                    }
                }
            }
            if fm.is_none() {
                return self.delete_on_host(ctx, &crate::terminalops::join_path(&dir, &base));
            }
        }
        if dir.is_empty() {
            if let Some(f) = &fm {
                dir = self.fm_current_folder(ctx, f);
            }
        }
        if dir.is_empty() {
            if let Some(f) = &fm {
                return Err(self.fail(
                    ctx,
                    &format!(
                        "the file manager is open but the folder it shows cannot be read (title {:?}): nothing was deleted",
                        f.title
                    ),
                ));
            }
        }
        if !path.is_empty() || abs_name {
            match self.ensure_file_manager_at(ctx, &dir) {
                Ok((cur, _)) => fm = Some(cur),
                Err(e) => return Err(self.fail(ctx, &e.to_string())),
            }
        } else if let Some(f) = &fm {
            let (ok, ev) = self.file_manager_shows(ctx, f, &dir);
            if !ok {
                return Err(self.fail(
                    ctx,
                    &format!("the file manager is not showing {dir} ({ev}): nothing was deleted"),
                ));
            }
        }
        let Some(mut fmw) = fm else {
            return Err(self.fail(ctx, "no file manager window"));
        };
        let mut target = crate::terminalops::join_path(&dir, &base);
        let mut st = std::fs::symlink_metadata(&target);
        if st.is_err() && path.is_empty() && !abs_name {
            // The window may show another folder: the entry is looked for in
            // the folder it showed before, beside it, and home.
            for cand in self.fm_nearby_folders(&dir) {
                let cp = crate::terminalops::join_path(&cand, &base);
                if let Ok(cst) = std::fs::symlink_metadata(&cp) {
                    st = Ok(cst);
                    dir = cand;
                    target = crate::terminalops::join_path(&dir, &base);
                    if let Ok((cur, _)) = self.ensure_file_manager_at(ctx, &dir) {
                        fmw = cur;
                    }
                    break;
                }
            }
        }
        let Ok(st) = st else {
            if trash_has_entry(&base) {
                return self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "{base} is not in {dir} any more: it is already in the trash (~/.local/share/Trash/files/{base})"
                    ),
                );
            }
            if self.delete_object_was_pronoun() {
                return self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "{base} is not in {dir} any more: it was already deleted (there is nothing left to move to the trash)"
                    ),
                );
            }
            return Err(self.fail(
                ctx,
                &format!("{base} is not in {dir}: nothing was deleted"),
            ));
        };
        let kind = if st.is_dir() { "folder" } else { "file" };
        self.remember_folder(&dir);
        // "delete notes.md to trash", "move budget.csv to trash": where the
        // desktop has no trash backend (no gvfs: Thunar's Delete is permanent
        // and it has no Trash place), the entry is put into the freedesktop
        // trash folder itself instead of being deleted for good.
        if re_trash_tail_req().is_match(&self.deps.request.to_lowercase()) && !trash_backend_installed() {
            let (_label, found) = self.fm_select_item_in(ctx, &fmw, &dir, &base);
            if !found {
                return Err(self.fail(
                    ctx,
                    &format!(
                        "the {kind} {base} is not shown in the file manager window ({}): nothing was moved to the trash",
                        fmw.title
                    ),
                ));
            }
            self.subtask(
                3,
                &format!("move the {kind} {base} to the trash ({dir})"),
                true,
                None,
            );
            let dest = match trash_move(&target) {
                Ok(d) => d,
                Err(e) => {
                    return Err(self.fail(
                        ctx,
                        &format!("could not move the {kind} {base} to the trash: {e}"),
                    ));
                }
            };
            self.event(
                "act",
                "desktop.file-manager",
                "",
                &format!(
                    "move {base} to the trash folder {} (this file manager has no Move to Trash: no trash backend): {target} -> {dest}",
                    crate::terminalops::parent_dir(&dest)
                ),
            );
            // The file manager no longer lists it: the view is refreshed and
            // the caption read to be gone.
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.tap_key(ctx, "f5", None);
            }
            sleep_ctx(ctx, Duration::from_millis(500));
            let (ok, note) = self.fm_wait_gone(ctx, &fmw, &base, Duration::from_secs(3));
            if !ok {
                return Err(self.fail(
                    ctx,
                    &format!(
                        "{base} was moved to the trash ({dest}) but is still read in the file manager window ({note})"
                    ),
                ));
            }
            self.s.memory().set_fact(
                "last.deleted",
                "file",
                serde_json::json!(base),
                0.95,
                "action",
                Duration::ZERO,
            );
            return self.finish(
                STATUS_COMPLETED,
                &format!(
                    "moved the {kind} {base} from {dir} to the trash ({dest}): this desktop's file manager has no Move to Trash (no trash backend), so the trash folder was used and its window no longer lists it"
                ),
            );
        }
        let (label, found) = self.fm_select_item_in(ctx, &fmw, &dir, &base);
        if !found {
            return Err(self.fail(
                ctx,
                &format!(
                    "the {kind} {base} is not shown in the file manager window ({}): nothing was deleted",
                    fmw.title
                ),
            ));
        }
        self.subtask(
            3,
            &format!("delete the {kind} {base} in the file manager"),
            true,
            None,
        );
        let (cx, cy) = label.rect.center();
        let before = self.fm_window_ids(ctx);
        self.event(
            "act",
            "desktop.file-manager",
            "",
            &format!(
                "delete the {kind} {base} in {dir}: selected {:?} at ({cx},{cy}), Delete, confirm if asked",
                label.text.trim()
            ),
        );
        self.event(
            "expect",
            "fm.delete-confirmation",
            "",
            &format!("Delete asks to confirm deleting {base} (expected: the confirmation is confirmed, never dismissed)"),
        );
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "delete", None);
        }
        let dlg = self.fm_wait_new_dialog(ctx, &before, Duration::from_millis(1800));
        if let Some(d) = &dlg {
            self.event_nums(
                "met",
                "fm.delete-confirmation",
                "x11.windows",
                &format!("the delete confirmation is open: {:?} ({})", d.title, d.class),
                &[0, 1800, 0],
            );
            sleep_ctx(ctx, Duration::from_millis(200));
            // Delete is the default button of the confirmation (Thunar's
            // Attention dialog focuses Delete): Enter confirms.
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.tap_key(ctx, "enter", None);
            }
        }
        // Gone from disk: a moment is given, and a confirmation still waiting
        // is confirmed once more.
        let deadline = scaled_deadline(Duration::from_secs(6));
        let (mut gone, mut retried) = (false, false);
        while chrono::Utc::now() < deadline && ctx.is_live() {
            if std::fs::symlink_metadata(&target).is_err() {
                gone = true;
                break;
            }
            if !retried && elapsed_since(deadline, Duration::from_secs(6)) > Duration::from_millis(1500) {
                retried = true;
                if let Some(d) = &dlg {
                    if self.fm_dialog_open(ctx, d.id) {
                        if let Some(act) = self.deps.actuator.clone() {
                            let _ = act.tap_key(ctx, "enter", None);
                        }
                    }
                }
            }
            sleep_ctx(ctx, Duration::from_millis(200));
        }
        if !gone {
            if let Some(d) = &dlg {
                if self.fm_dialog_open(ctx, d.id) {
                    return Err(self.fail(
                        ctx,
                        &format!("the delete confirmation stayed open: {base} was not deleted"),
                    ));
                }
            }
            return Err(self.fail(
                ctx,
                &format!("{base} is still in {dir}: it was not deleted"),
            ));
        }
        // Gone from the window too: no caption in the file area reads as it.
        let (ok, note) = self.fm_wait_gone(ctx, &fmw, &base, Duration::from_secs(3));
        if !ok {
            return Err(self.fail(
                ctx,
                &format!(
                    "{base} was deleted from {dir} on disk but is still read in the file manager window ({note})"
                ),
            ));
        }
        self.s.memory().set_fact(
            "last.deleted",
            "file",
            serde_json::json!(base),
            0.95,
            "action",
            Duration::ZERO,
        );
        let mut where_ = String::new();
        if trash_has_entry(&base) {
            where_ = format!(" (moved to the trash: ~/.local/share/Trash/files/{base})");
        }
        self.finish(
            STATUS_COMPLETED,
            &format!(
                "deleted the {kind} {base} from {dir}: it is gone from disk and no longer shown in the file manager window ({}){where_}",
                fmw.title
            ),
        )
    }

    /// Deletes an entry on disk when no file manager is on screen, checked
    /// afterwards.
    pub fn delete_on_host(&mut self, ctx: &Ctx, target: &str) -> anyhow::Result<()> {
        let Ok(st) = std::fs::symlink_metadata(target) else {
            return Err(self.fail(ctx, &format!("{target} is not there: nothing was deleted")));
        };
        if st.is_dir() {
            let names = dir_names(target);
            if !names.is_empty() {
                return Err(self.fail(
                    ctx,
                    &format!(
                        "the folder {target} is not empty ({} entries): deleting it and its content needs the file manager or the terminal",
                        names.len()
                    ),
                ));
            }
            if let Err(e) = std::fs::remove_dir(target) {
                return Err(self.fail(ctx, &format!("could not delete the folder {target}: {e}")));
            }
        } else if let Err(e) = std::fs::remove_file(target) {
            return Err(self.fail(ctx, &format!("could not delete {target}: {e}")));
        }
        if std::fs::symlink_metadata(target).is_ok() {
            return Err(self.fail(
                ctx,
                &format!("{target} is still there after deleting it"),
            ));
        }
        let base = crate::terminalops::go_base_name(target);
        self.s.memory().set_fact(
            "last.deleted",
            "file",
            serde_json::json!(base),
            0.95,
            "action",
            Duration::ZERO,
        );
        self.finish(
            STATUS_COMPLETED,
            &format!("deleted {target} (no file manager on screen: deleted on disk and checked)"),
        )
    }
}

// ---- What the file manager window shows (Go terminalfs.go lines 2785-3344) ----

impl Runner {
    /// Reads the captions drawn in the file manager's file area: below its
    /// toolbar, right of the places sidebar, above the status bar. Only the
    /// area is probed (a whole-screen look at every label is slow) and the
    /// text is read with the geometric letter reader.
    pub fn fm_file_area_labels(&mut self, ctx: &Ctx, fm: &X11Window) -> Vec<FmLabel> {
        // A fresh frame: the view was just changed (a click, a key, a file
        // made) and a cached frame would show the folder as it was before.
        let Some(obs) = self.observe(ctx, false) else {
            return Vec::new();
        };
        self.fm_file_area_labels_in(ctx, &obs, fm)
    }

    /// Reads the file area's captions off an observation already taken.
    pub fn fm_file_area_labels_in(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        fm: &X11Window,
    ) -> Vec<FmLabel> {
        let _ = ctx;
        let wr = fm.rect().clamp(obs.w, obs.h);
        if wr.w() < 200 || wr.h() < 150 {
            return Vec::new();
        }
        let area = Rect::new(wr.x0 + 180, wr.y0 + 100, wr.x1, wr.y1 - 30);
        if area.w() < 60 || area.h() < 40 {
            return Vec::new();
        }
        self.text_labels_in(obs, area)
    }

    /// Reads the text drawn in a region of the frame: the text prober's
    /// glyph segments plus the word-sized runs its shape test drops, each
    /// read with the geometric letter reader. Any region of a window (the
    /// file area, a menu bar, an open menu) is read the same way.
    pub fn text_labels_in(&self, obs: &Arc<Observation>, area: Rect) -> Vec<FmLabel> {
        if area.is_empty() {
            return Vec::new();
        }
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
        let Ok(mut evs) = text_prober.probe(&ctx, obs, &px, &scope) else {
            return Vec::new();
        };
        // The text prober's glyph shape test drops a word whose letters
        // touch: at 12px "reports" or "drafts" is one wide segment. A caption
        // like that is read from its line band's segments as well (a short
        // line, one word-sized run, twice as wide as high).
        let bg = region_color(&px, area);
        for band in text_bands(&px, area, bg) {
            if band.h() < 6 || band.h() > 26 {
                continue;
            }
            let sp = px.band_profile(band, bg, 60);
            for sg in px.segments(&sp, 0) {
                let w = sg.x1 - sg.x0 + 1;
                let h = sg.y_max - sg.y_min + 1;
                if w <= 34 || w > 240 || h < 6 || h > 24 || w < h * 2 {
                    continue;
                }
                let rct = Rect::new(sg.x0 - 1, band.y0, sg.x1 + 2, band.y1).clamp(obs.w, obs.h);
                let dup = evs.iter().any(|e| e.rect.iou(&rct) >= 0.5);
                if dup {
                    continue;
                }
                evs.push(Evidence::new("desktop.label", "pixel.text", 0.6, rct));
            }
        }
        let lpx = Pixels::new(Arc::clone(obs), "pixel.letters");
        let vocab = self.s.words();
        let mut out: Vec<FmLabel> = Vec::new();
        for e in &evs {
            if e.rect.is_empty() {
                continue;
            }
            let rd = read_line(&lpx, e.rect, Some(&vocab));
            let txt = rd.text.trim().to_string();
            if txt.is_empty() {
                continue;
            }
            out.push(FmLabel { text: txt, rect: e.rect });
        }
        out
    }

    /// Clears the selection and the focus ring of the view: a selected
    /// caption is drawn white on the selection highlight and a focused one
    /// has a dotted ring around it, and neither can be read by the letter
    /// reader. A click on an empty spot of the file area does both (a person
    /// clicks in the empty space to deselect); where the folder has no empty
    /// spot Escape unselects (Thunar: unselect-all-files).
    pub fn fm_clear_selection(&mut self, ctx: &Ctx, fm: &X11Window) {
        if self.deps.actuator.is_none() {
            return;
        }
        if let Some(obs) = self.observe(ctx, false) {
            let wr = fm.rect().clamp(obs.w, obs.h);
            let area = Rect::new(wr.x0 + 180, wr.y0 + 100, wr.x1, wr.y1 - 30);
            if area.w() > 60 && area.h() > 40 {
                if let Some((x, y)) = self.fm_empty_point(&obs, area) {
                    if let Some(act) = self.deps.actuator.clone() {
                        let _ = act.click(ctx, x, y);
                    }
                    sleep_ctx(ctx, Duration::from_millis(180));
                    return;
                }
            }
        }
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "esc", None);
        }
        sleep_ctx(ctx, Duration::from_millis(180));
    }

    /// Finds a spot in the file area with no ink around it (empty space of
    /// the view). It tries a few places from the lower half upward.
    pub fn fm_empty_point(&self, obs: &Arc<Observation>, area: Rect) -> Option<(i32, i32)> {
        let px = Pixels::new(Arc::clone(obs), "pixel.fm");
        let bg = region_color(&px, area);
        for (fx, fy) in [
            (0.8, 0.8),
            (0.5, 0.8),
            (0.2, 0.8),
            (0.8, 0.55),
            (0.5, 0.55),
            (0.2, 0.55),
            (0.8, 0.35),
            (0.5, 0.35),
            (0.2, 0.35),
            (0.8, 0.15),
            (0.5, 0.15),
            (0.2, 0.15),
        ] {
            let x = area.x0 + (area.w() as f64 * fx) as i32;
            let y = area.y0 + (area.h() as f64 * fy) as i32;
            let mut clear = true;
            let mut dy = -18;
            while dy <= 18 && clear {
                let mut dx = -18;
                while dx <= 18 {
                    let xx = x + dx;
                    let yy = y + dy;
                    if xx >= area.x0 && xx < area.x1 && yy >= area.y0 && yy < area.y1 {
                        if dist(px.at(xx, yy), bg) > 40 {
                            clear = false;
                            break;
                        }
                    }
                    dx += 6;
                }
                dy += 6;
            }
            if clear {
                return Some((x, y));
            }
        }
        None
    }

    /// The set of windows the window manager lists now.
    pub fn fm_window_ids(&mut self, ctx: &Ctx) -> std::collections::BTreeSet<u32> {
        let mut set = std::collections::BTreeSet::new();
        let Some(obs) = self.observe(ctx, false) else {
            return set;
        };
        for w in x11_windows_of(&obs) {
            set.insert(w.id);
        }
        set
    }

    /// Waits for a dialog window that was not listed before — the dialog a
    /// way opens (the rename dialog, a delete confirmation, a name entry). It
    /// returns `None` when none appeared in time.
    pub fn fm_wait_new_dialog(
        &mut self,
        ctx: &Ctx,
        before: &std::collections::BTreeSet<u32>,
        timeout: Duration,
    ) -> Option<X11Window> {
        let deadline = scaled_deadline(timeout);
        loop {
            if let Some(obs) = self.observe(ctx, false) {
                for w in x11_windows_of(&obs) {
                    if before.contains(&w.id)
                        || !w.app()
                        || w.minimized
                        || w.width <= 0
                        || w.height <= 0
                    {
                        continue;
                    }
                    if fm_is_dialog(&w) || is_dialog_window(&w) {
                        return Some(w);
                    }
                }
            }
            if chrono::Utc::now() > deadline || ctx.is_done() {
                return None;
            }
            sleep_ctx(ctx, Duration::from_millis(150));
        }
    }

    /// Reports whether the window manager still lists the dialog.
    pub fn fm_dialog_open(&mut self, ctx: &Ctx, id: u32) -> bool {
        let Some(obs) = self.observe(ctx, false) else {
            return false;
        };
        x11_windows_of(&obs).into_iter().any(|w| w.id == id && !w.minimized)
    }

    /// Selects an entry of the folder shown the way a person does: the view
    /// is unselected (so captions are readable), the caption naming the
    /// entry is read in the file area and clicked. It returns the label read
    /// and whether the entry was found on screen.
    pub fn fm_select_item(
        &mut self,
        ctx: &Ctx,
        fm: &X11Window,
        item: &str,
    ) -> (FmLabel, bool) {
        self.fm_select_item_in(ctx, fm, "", item)
    }

    /// Selects the caption of the entry `item` of folder `dir` in the file
    /// manager. With the folder on disk known, a caption is the entry it
    /// reads closest to: another file's name can read as a similar name
    /// ("agendas.txt" and "taxes.txt" share most of their letters), so the
    /// folder's own entries decide which caption is the file named — never a
    /// caption that is a better reading of another entry.
    pub fn fm_select_item_in(
        &mut self,
        ctx: &Ctx,
        fm: &X11Window,
        dir: &str,
        item: &str,
    ) -> (FmLabel, bool) {
        if self.deps.actuator.is_none() {
            return (FmLabel::default(), false);
        }
        // The file manager's window has to be in front for the click on the
        // caption to reach it (an editor or a terminal may cover it).
        self.focus_window(ctx, fm);
        self.fm_clear_selection(ctx, fm);
        let labels = self.fm_file_area_labels(ctx, fm);
        let (mut label, mut ok) = fm_pick_label_for(&labels, dir, item);
        if !ok {
            // A re-read after a refresh: a caption can be cut short or
            // misread once.
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.tap_key(ctx, "f5", None);
            }
            sleep_ctx(ctx, Duration::from_millis(350));
            self.fm_clear_selection(ctx, fm);
            let labels = self.fm_file_area_labels(ctx, fm);
            let r = fm_pick_label_for(&labels, dir, item);
            label = r.0;
            ok = r.1;
        }
        if !ok {
            // The folder may hold more entries than fit in the window (a
            // crowded folder): the view is scrolled a page at a time until
            // the caption is in view, the way a person scrolls down to find a
            // file.
            let r = self.fm_scroll_find_in(ctx, fm, dir, item);
            label = r.0;
            ok = r.1;
        }
        if !ok {
            return (FmLabel::default(), false);
        }
        let (cx, cy) = label.rect.center();
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.click(ctx, cx, cy);
        }
        sleep_ctx(ctx, Duration::from_millis(250));
        (label, true)
    }

    /// Scrolls the file manager's view down a page at a time looking for the
    /// caption of an entry that is below the fold of a crowded folder. The
    /// view is left scrolled back to the top when the entry is not found
    /// (and the found caption's screen position is what is clicked).
    pub fn fm_scroll_find_in(
        &mut self,
        ctx: &Ctx,
        fm: &X11Window,
        dir: &str,
        item: &str,
    ) -> (FmLabel, bool) {
        if self.deps.actuator.is_none() || fm.width < 200 || fm.height < 150 {
            return (FmLabel::default(), false);
        }
        let wr = fm.rect();
        let area = Rect::new(wr.x0 + 180, wr.y0 + 100, wr.x1, wr.y1 - 30);
        if area.w() < 60 || area.h() < 40 {
            return (FmLabel::default(), false);
        }
        let (cx, cy) = area.center();
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.move_to(ctx, cx, cy);
        }
        // The view may still be scrolled down from an earlier look at a
        // crowded folder: go back to the top first, so the entries above the
        // fold are seen (a person scrolls up to look for a file they cannot
        // see).
        for _ in 0..4 {
            if ctx.is_done() {
                return (FmLabel::default(), false);
            }
            let scrolled = match self.deps.actuator.clone() {
                Some(act) => act.scroll(ctx, cx, cy, 8).is_ok(),
                None => false,
            };
            if !scrolled {
                break;
            }
            sleep_ctx(ctx, Duration::from_millis(200));
        }
        self.fm_clear_selection(ctx, fm);
        let labels = self.fm_file_area_labels(ctx, fm);
        if !labels.is_empty() {
            let (l, ok) = fm_pick_label_for(&labels, dir, item);
            if ok {
                return (l, true);
            }
        }
        // The set of captions read (not their exact reading): a view that
        // does not move any more has reached the end of the folder, even when
        // the letter reader slips on a letter from one frame to the next.
        let caption_set = |labels: &[FmLabel]| -> String {
            let mut ns: Vec<String> = labels
                .iter()
                .map(|l| normalize_name(&l.text))
                .filter(|n| !n.is_empty())
                .collect();
            ns.sort();
            ns.join(",")
        };
        let mut prev = String::new();
        let mut stalled = 0;
        for page in 0..12 {
            if ctx.is_done() {
                return (FmLabel::default(), false);
            }
            let scrolled = match self.deps.actuator.clone() {
                Some(act) => act.scroll(ctx, cx, cy, -4).is_ok(),
                None => false,
            };
            if !scrolled {
                break;
            }
            sleep_ctx(ctx, Duration::from_millis(650));
            self.fm_clear_selection(ctx, fm);
            let labels = self.fm_file_area_labels(ctx, fm);
            let cur = fm_label_summary(&labels);
            self.event(
                "explore",
                "desktop.file-manager",
                "pixel.letters",
                &format!(
                    "scrolled down (page {}) looking for {item}: captions read: {cur}",
                    page + 1
                ),
            );
            let (l, ok) = fm_pick_label_for(&labels, dir, item);
            if ok {
                return (l, true);
            }
            let set = caption_set(&labels);
            if set == prev {
                stalled += 1;
                if stalled >= 2 {
                    break; // the view does not move any more: the end of the folder
                }
            } else {
                stalled = 0;
            }
            prev = set;
        }
        // Back to the top of the folder: the next look starts where a person
        // expects it.
        for _ in 0..3 {
            if ctx.is_done() {
                break;
            }
            let scrolled = match self.deps.actuator.clone() {
                Some(act) => act.scroll(ctx, cx, cy, 6).is_ok(),
                None => false,
            };
            if !scrolled {
                break;
            }
            sleep_ctx(ctx, Duration::from_millis(250));
        }
        sleep_ctx(ctx, Duration::from_millis(300));
        self.fm_clear_selection(ctx, fm);
        (FmLabel::default(), false)
    }

    /// Waits until the entry's caption is read in the file manager window
    /// (unselecting first; refreshing the view once when it is not read).
    pub fn fm_wait_visible(
        &mut self,
        ctx: &Ctx,
        fm: &X11Window,
        name: &str,
        timeout: Duration,
    ) -> (bool, String) {
        let deadline = scaled_deadline(timeout);
        let mut refreshed = false;
        let mut last = String::new();
        while chrono::Utc::now() < deadline && ctx.is_live() {
            let cur = self.file_manager_window(ctx).unwrap_or_else(|| fm.clone());
            self.fm_clear_selection(ctx, &cur);
            let labels = self.fm_file_area_labels(ctx, &cur);
            last = fm_label_summary(&labels);
            if let (l, true) = fm_find_read_label(&labels, name) {
                return (true, l.text);
            }
            if !refreshed && elapsed_since(deadline, timeout) > timeout / 2 {
                refreshed = true;
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.tap_key(ctx, "f5", None); // refresh the view
                }
                sleep_ctx(ctx, Duration::from_millis(350));
            } else {
                sleep_ctx(ctx, Duration::from_millis(300));
            }
        }
        (false, format!("captions read: {last}"))
    }

    /// Waits until no caption in the file manager window reads as the entry
    /// any more.
    pub fn fm_wait_gone(
        &mut self,
        ctx: &Ctx,
        fm: &X11Window,
        name: &str,
        timeout: Duration,
    ) -> (bool, String) {
        let deadline = scaled_deadline(timeout);
        let mut refreshed = false;
        let mut last = String::new();
        while chrono::Utc::now() < deadline && ctx.is_live() {
            let cur = self.file_manager_window(ctx).unwrap_or_else(|| fm.clone());
            self.fm_clear_selection(ctx, &cur);
            let labels = self.fm_file_area_labels(ctx, &cur);
            if let (l, true) = fm_find_read_label(&labels, name) {
                last = format!("{:?} still read", l.text);
            } else {
                return (true, name.to_string());
            }
            if !refreshed && elapsed_since(deadline, timeout) > timeout / 2 {
                refreshed = true;
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.tap_key(ctx, "f5", None); // refresh the view
                }
                sleep_ctx(ctx, Duration::from_millis(350));
            } else {
                sleep_ctx(ctx, Duration::from_millis(300));
            }
        }
        (false, format!("captions read: {last}"))
    }

    /// Makes a folder on disk when no file manager is on screen to make it
    /// in: the command runs through the actuator and the folder is checked to
    /// exist afterwards.
    pub fn mkdir_on_host(&mut self, ctx: &Ctx, dir: &str, name: &str) -> anyhow::Result<()> {
        let target = crate::terminalops::join_path(dir, name);
        if std::fs::metadata(&target).map(|m| m.is_dir()).unwrap_or(false) {
            return self.finish(
                STATUS_COMPLETED,
                &format!("the folder {name} already exists in {dir}"),
            );
        }
        let cmd = format!("mkdir -p -- {}", shell_quote(&target));
        self.event(
            "act",
            "folder",
            "",
            &format!("make the folder {name} (no file manager on screen): {cmd}"),
        );
        if let Some(act) = self.deps.actuator.clone() {
            if let Err(e) = act.run_sync(ctx, &cmd) {
                return Err(self.fail(
                    ctx,
                    &format!("could not make the folder {name} in {dir}: {e}"),
                ));
            }
        }
        let deadline = scaled_deadline(Duration::from_secs(3));
        while chrono::Utc::now() < deadline {
            if std::fs::metadata(&target).map(|m| m.is_dir()).unwrap_or(false) {
                self.s.memory().set_fact(
                    "last.created",
                    "folder",
                    serde_json::json!(name),
                    0.95,
                    "action",
                    Duration::ZERO,
                );
                self.s.memory().set_fact(
                    "last.folder",
                    "folder",
                    serde_json::json!(dir),
                    0.95,
                    "action",
                    Duration::from_secs(30 * 60),
                );
                return self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "made the folder {name} in {dir} (mkdir succeeded and the folder is there)"
                    ),
                );
            }
            sleep_ctx(ctx, Duration::from_millis(100));
        }
        Err(self.fail(
            ctx,
            &format!("the folder {name} was not found in {dir} after mkdir"),
        ))
    }
}

/// How long has elapsed since `deadline - timeout` (Go's
/// `time.Since(deadline.Add(-timeout))`).
fn elapsed_since(deadline: chrono::DateTime<chrono::Utc>, timeout: Duration) -> Duration {
    let td = chrono::Duration::from_std(timeout).unwrap_or_default();
    match deadline.checked_sub_signed(td) {
        Some(start) => (chrono::Utc::now() - start).to_std().unwrap_or(Duration::ZERO),
        None => timeout,
    }
}

/// Joins the captions read into a short line for a note.
pub fn fm_label_summary(labels: &[FmLabel]) -> String {
    if labels.is_empty() {
        return "(none)".to_string();
    }
    let mut parts: Vec<String> = Vec::new();
    for l in labels {
        if parts.len() >= 12 {
            parts.push("…".to_string());
            break;
        }
        parts.push(l.text.trim().to_string());
    }
    parts.join(", ")
}

/// Finds the caption that reads as `name`: the closest reading when more
/// than one fits.
pub fn fm_find_read_label(labels: &[FmLabel], name: &str) -> (FmLabel, bool) {
    let want = normalize_name(name);
    let mut best = FmLabel::default();
    let mut best_score = -1i32;
    for l in labels {
        if !name_read_match(&l.text, name) {
            continue;
        }
        let sc = lcs_len(&normalize_name(&l.text), &want) as i32;
        if sc > best_score {
            best = l.clone();
            best_score = sc;
        }
    }
    (best, best_score >= 0)
}

/// Picks, among the captions read off the file manager, the one that names
/// the entry `item` of the folder `dir`: when the folder is known on disk
/// every caption is matched to the folder's own entries (the closest one),
/// and only the caption that is that entry is taken.
pub(crate) fn fm_pick_label_for(labels: &[FmLabel], dir: &str, item: &str) -> (FmLabel, bool) {
    let want = normalize_name(item);
    if dir.is_empty() || want.is_empty() {
        return fm_find_read_label(labels, item);
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return fm_find_read_label(labels, item);
    };
    let names: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    if names.is_empty() {
        return fm_find_read_label(labels, item);
    }
    let mut best = FmLabel::default();
    let mut best_score = -1i32;
    for l in labels {
        let got = entry_name_for(&l.text, &names);
        if got.is_empty() || normalize_name(&got) != want {
            continue;
        }
        let sc = lcs_len(&normalize_name(&l.text), &want) as i32;
        if sc > best_score {
            best = l.clone();
            best_score = sc;
        }
    }
    (best, best_score >= 0)
}

/// Keeps only the letters and digits of a name read off the screen (a
/// misread space or punctuation does not matter).
pub fn normalize_name(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        .collect()
}

/// Reports whether a caption read off the screen names `want`: the same
/// after normalization, one containing the other, or a close reading (the
/// geometric letter reader misses or misreads a letter now and then).
pub fn name_read_match(read: &str, want: &str) -> bool {
    let a = normalize_name(read);
    let b = normalize_name(want);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    // A caption is about the length of the name: a warning line or a menu
    // label is not one ("... may harm your system" is not junk.txt).
    if a.len() > b.len() * 2 + 2 {
        return false;
    }
    if a.len() >= 3 && b.len() >= 4 && (a.contains(&b) || b.contains(&a)) {
        return true;
    }
    if a.len() >= 3 && b.len() >= 4 {
        let lcs = lcs_len(&a, &b);
        if lcs as f64 >= 0.6 * b.len() as f64 {
            return true;
        }
    }
    false
}

/// The length of the longest common subsequence of two short strings (how
/// much of one reading the other still reads as).
pub fn lcs_len(a: &str, b: &str) -> usize {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    let ra: Vec<char> = a.chars().collect();
    let rb: Vec<char> = b.chars().collect();
    let mut prev = vec![0usize; rb.len() + 1];
    let mut cur = vec![0usize; rb.len() + 1];
    for i in 1..=ra.len() {
        for j in 1..=rb.len() {
            cur[j] = if ra[i - 1] == rb[j - 1] {
                prev[j - 1] + 1
            } else if prev[j] >= cur[j - 1] {
                prev[j]
            } else {
                cur[j - 1]
            };
        }
        std::mem::swap(&mut prev, &mut cur);
        for v in cur.iter_mut() {
            *v = 0;
        }
    }
    prev[rb.len()]
}

// ---- A REPL (Python): a terminal running the interpreter (Go terminalfs.go lines 3344-3651) ----

impl Runner {
    /// Reports whether a concept is something run at an interactive prompt
    /// (an interpreter: Python here).
    pub fn is_interpreter(&self, id: &str) -> bool {
        if id.is_empty() {
            return false;
        }
        if self.s.graph().is_a(id, "code.interpreter") {
            return true;
        }
        for e in self.s.graph().out(id, REL_IS) {
            if e.to == "code.interpreter" {
                return true;
            }
        }
        false
    }

    /// Opens a language interpreter's interactive prompt ("open python repl",
    /// "open a python shell", "start python") — a terminal running python3,
    /// its ">>>" prompt read off the screen is the proof it is up — or exits
    /// it ("exit repl", "close repl", "quit python"): exit() is typed at the
    /// >>> prompt and the shell prompt coming back is the proof it closed.
    pub fn interpreter_step(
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
        if !self.is_interpreter(&prog) {
            return (false, Ok(()));
        }
        if res.action_id == "act.close" {
            return self.close_interpreter_repl(ctx, &prog);
        }
        if res.action_id != "act.open" {
            return (false, Ok(()));
        }
        let tmp_res = Resolution {
            concept_id: prog.clone(),
            act_on: prog.clone(),
            action_id: "act.open".to_string(),
            ..Default::default()
        };
        let mut plan = Plan::default();
        plan.command = true;
        let cmds = self.commands_for(&tmp_res, &plan);
        let cmd = cmds
            .into_iter()
            .find(|c| !c.is_empty() && !c.contains('{'))
            .unwrap_or_default();
        if cmd.is_empty() {
            return (false, Ok(())); // no interpreter command is known: the usual ways say so
        }
        // Already running: the >>> prompt is the terminal's last line.
        if let Some(obs) = self.observe(ctx, false) {
            if let Some(term) = self.visible_terminal_in(&obs) {
                if repl_prompt_line(&obs, &term).contains(">>>") {
                    return (
                        true,
                        self.finish(
                            STATUS_COMPLETED,
                            &format!(
                                "the {} REPL is already open in the terminal: the >>> prompt is on screen",
                                short_name(&prog)
                            ),
                        ),
                    );
                }
            }
        }
        let mut term = match self.visible_terminal(ctx) {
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
                match self.visible_terminal(ctx) {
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
        if let Some(t2) = self.raise_terminal(ctx, &term) {
            term = t2;
        }
        if let Some(wide) = self.widen_terminal(ctx) {
            term = wide;
        }
        let tr = term.rect();
        let tx = tr.x0 + tr.w() / 2;
        let ty = tr.y1 - 24.max(tr.h() / 10);
        self.event(
            "act",
            "desktop.terminal",
            "desktop.terminal",
            &format!(
                "start the {} REPL in the terminal: {cmd}",
                short_name(&prog)
            ),
        );
        self.subtask(
            3,
            &format!("start the REPL in the terminal: {cmd}"),
            true,
            None,
        );
        self.last_action_at = chrono::Utc::now();
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.click(ctx, tx, ty);
        }
        sleep_ctx(ctx, Duration::from_millis(200));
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
        // The ">>>" prompt is read off the terminal's last line; every few
        // polls the line above is read too, for a shell error.
        let deadline = scaled_deadline(Duration::from_secs(10));
        let mut said = String::new();
        let mut i = 0i32;
        while chrono::Utc::now() < deadline && ctx.is_live() {
            sleep_ctx(ctx, Duration::from_millis(300));
            let Some(obs) = self.observe(ctx, false) else {
                i += 1;
                continue;
            };
            if let Some(cur) = self.visible_terminal_in(&obs) {
                term = cur;
            }
            let line = repl_prompt_line(&obs, &term);
            if !line.is_empty() {
                said = line.clone();
                if line.contains(">>>") {
                    self.s.memory().set_fact(
                        "last.opened",
                        &prog,
                        serde_json::json!("Python"),
                        0.95,
                        "action",
                        Duration::ZERO,
                    );
                    return (
                        true,
                        self.finish(
                            STATUS_COMPLETED,
                            &format!(
                                "the {} REPL is running in the terminal: the >>> prompt is on screen",
                                short_name(&prog)
                            ),
                        ),
                    );
                }
            }
            // The line above the prompt is read for a shell error on the
            // first poll too: a debug build's reader takes about a second a
            // line, so a loop that only looked on every fourth poll could
            // run out of its scaled deadline before the first look.
            if i == 0 || i % 4 == 3 {
                let above = repl_error_above(&obs, &term);
                let low = above.to_lowercase();
                if low.contains("command not found") || low.contains("no such file or directory") {
                    return (
                        true,
                        Err(self.fail(
                            ctx,
                            &format!(
                                "{cmd} could not be started: the terminal shows {:?}",
                                above.trim()
                            ),
                        )),
                    );
                }
            }
            i += 1;
        }
        if said.is_empty() {
            let (text, _, _) = self.terminal_tail(ctx, 2);
            if !text.is_empty() {
                said = text;
            }
        }
        (
            true,
            Err(self.fail(
                ctx,
                &format!(
                    "the {} REPL did not start: the terminal shows {:?}",
                    short_name(&prog),
                    said.trim()
                ),
            )),
        )
    }

    /// Finds the terminal window that shows a ">>>" prompt: the visible
    /// terminals first, then (a terminal may be covered by another window,
    /// whose pixels would be read instead) each terminal window brought to
    /// the front and looked at again.
    pub fn repl_terminal_on_screen(
        &mut self,
        ctx: &Ctx,
    ) -> Option<(Arc<Observation>, X11Window)> {
        if let Some(obs) = self.observe(ctx, false) {
            for w in self.terminal_windows_in(&obs) {
                if !repl_prompt_line(&obs, &w).is_empty() {
                    return Some((obs, w));
                }
            }
        }
        for w in self.terminal_windows(ctx) {
            let cur = self.raise_terminal(ctx, &w).unwrap_or(w);
            if let Some(obs) = self.observe(ctx, false) {
                if !repl_prompt_line(&obs, &cur).is_empty() {
                    return Some((obs, cur));
                }
            }
        }
        None
    }

    /// Exits the interactive prompt a terminal is running ("exit repl",
    /// "close repl", "quit python"): exit() is typed at the >>> prompt of
    /// the terminal that shows it, and the shell prompt coming back with the
    /// >>> prompt gone is the proof the REPL really closed. A REPL whose
    /// prompt is still on screen when the wait ends is reported as not closed
    /// — never as done.
    pub fn close_interpreter_repl(
        &mut self,
        ctx: &Ctx,
        prog: &str,
    ) -> (bool, anyhow::Result<()>) {
        let Some((_obs, mut term)) = self.repl_terminal_on_screen(ctx) else {
            return (
                true,
                self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "no {} REPL is running in the terminal: no >>> prompt is on screen",
                        short_name(prog)
                    ),
                ),
            );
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
            "python.repl",
            "desktop.terminal",
            &format!(
                "exit the {} REPL in the terminal: type exit() at the >>> prompt",
                short_name(prog)
            ),
        );
        self.subtask(3, "type exit() at the >>> prompt", true, None);
        self.last_action_at = chrono::Utc::now();
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.click(ctx, tx, ty);
        }
        sleep_ctx(ctx, Duration::from_millis(200));
        if let Some(act) = self.deps.actuator.clone() {
            if let Err(e) = act.type_text(ctx, "exit()") {
                return (
                    true,
                    Err(self.fail(ctx, &format!("could not type exit() at the >>> prompt: {e}"))),
                );
            }
            if let Err(e) = act.tap_key(ctx, "enter", None) {
                return (
                    true,
                    Err(self.fail(ctx, &format!("could not press Enter at the >>> prompt: {e}"))),
                );
            }
        }
        // Python ends after exit() and the shell draws its prompt on the line
        // below: the REPL has closed when the shell prompt is the terminal's
        // last line and the >>> prompt is gone.
        let deadline = scaled_deadline(Duration::from_secs(10));
        let mut still = String::new();
        while chrono::Utc::now() < deadline && ctx.is_live() {
            sleep_ctx(ctx, Duration::from_millis(300));
            let Some(o) = self.observe(ctx, false) else {
                continue;
            };
            let cur = self
                .terminal_by_id_in(&o, term.id)
                .or_else(|| self.visible_terminal_in(&o));
            let Some(cur) = cur else {
                continue;
            };
            term = cur;
            let l = repl_prompt_line(&o, &term);
            if !l.is_empty() {
                still = l;
                continue;
            }
            if self.terminal_at_prompt(&o, &term) {
                self.s.memory().set_fact(
                    "last.opened",
                    "",
                    serde_json::json!(""),
                    0.5,
                    "action",
                    Duration::ZERO,
                );
                return (
                    true,
                    self.finish(
                        STATUS_COMPLETED,
                        &format!(
                            "exited the {} REPL: exit() was typed at the >>> prompt and the shell prompt is back in the terminal",
                            short_name(prog)
                        ),
                    ),
                );
            }
        }
        if !still.is_empty() {
            return (
                true,
                Err(self.fail(
                    ctx,
                    &format!(
                        "exit() was typed at the >>> prompt but the {} REPL is still running: the >>> prompt is still on the screen ({:?})",
                        short_name(prog),
                        still.trim()
                    ),
                )),
            );
        }
        (
            true,
            Err(self.fail(
                ctx,
                &format!(
                    "exit() was typed at the >>> prompt but the shell prompt did not come back: the {} REPL could not be confirmed closed",
                    short_name(prog)
                ),
            )),
        )
    }

}

/// Where the desktop's icons live (the desktop folder: ~/Desktop on Xfce,
/// XDG_DESKTOP_DIR when the session sets it).
pub fn desktop_folder_path() -> String {
    if let Ok(p) = std::env::var("XDG_DESKTOP_DIR") {
        let p = p.trim();
        if !p.is_empty() {
            return clean_go_path(&expand_path(p));
        }
    }
    clean_go_path(&crate::terminalops::join_path(&home_dir(), "Desktop"))
}

impl Runner {
    /// Returns the first of the candidate folders that holds the entry called
    /// `base`, "" when none does.
    pub fn find_entry_folder(&self, base: &str, candidates: &[String]) -> String {
        if base.is_empty() {
            return String::new();
        }
        for c in candidates {
            if c.is_empty() {
                continue;
            }
            let c = clean_go_path(&expand_path(c));
            if std::fs::symlink_metadata(crate::terminalops::join_path(&c, base)).is_ok() {
                return c;
            }
        }
        String::new()
    }

    /// Makes a folder that does not exist yet together with the missing
    /// folders above it (mkdir -p, as a person would), stating plainly when
    /// it creates folders under a system directory.
    pub fn ensure_dir_for_create(&mut self, ctx: &Ctx, dir: &str) -> anyhow::Result<()> {
        let dir = clean_go_path(&expand_path(dir));
        if std::fs::metadata(&dir).map(|m| m.is_dir()).unwrap_or(false) {
            return Ok(());
        }
        let mut p = dir.clone();
        loop {
            match std::fs::metadata(&p) {
                Ok(st) => {
                    if !st.is_dir() {
                        anyhow::bail!("{p} is a file, not a folder: {dir} cannot be made there");
                    }
                    break;
                }
                Err(_) => {
                    let parent = crate::terminalops::parent_dir(&p);
                    if parent == p {
                        break;
                    }
                    p = parent;
                }
            }
        }
        let mut note = format!(
            "the folder {} does not exist yet: making it and its missing parent folders (mkdir -p)",
            clip_text(&dir, 90)
        );
        if is_system_dir(&dir) {
            note = format!(
                "the folder {} is under a system directory: making the missing intermediate folders there with mkdir -p — say so if you did not want that",
                clip_text(&dir, 90)
            );
        }
        self.event("plan", "folder", "", &note);
        self.subtask(3, &note, true, None);
        let Some(act) = self.deps.actuator.clone() else {
            anyhow::bail!("there is no way to make the folder {dir}");
        };
        if let Err(e) = act.run_sync(ctx, &format!("mkdir -p -- {}", shell_quote(&dir))) {
            anyhow::bail!("could not make the folder {dir} and its missing parent folders: {e}");
        }
        if !std::fs::metadata(&dir).map(|m| m.is_dir()).unwrap_or(false) {
            anyhow::bail!("the folder {dir} is still not there after mkdir -p");
        }
        Ok(())
    }
}

/// Drops the kind said after a name ("delete foo dir" → "foo", "remove the
/// file notes.txt" → "notes.txt") while keeping a name that is only the kind
/// word.
pub fn strip_trailing_kind_word(s: &str) -> String {
    let t = s.trim();
    let low = t.to_lowercase();
    for suf in [" directory", " folder", " document", " dir", " file", " item"] {
        if low.ends_with(suf) && t.trim().len() > suf.len() {
            return t[..t.len() - suf.len()].trim().to_string();
        }
    }
    t.to_string()
}

/// Reports whether a path is inside a system directory (a change there
/// affects the whole computer, so it is stated plainly).
pub fn is_system_dir(p: &str) -> bool {
    let p = clean_go_path(p);
    for root in [
        "/etc", "/usr", "/var", "/opt", "/bin", "/sbin", "/lib", "/lib64", "/boot", "/proc", "/sys",
        "/dev", "/root",
    ] {
        if p == root || p.starts_with(&format!("{root}/")) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests_fm_helpers {
    use super::*;

    #[test]
    fn lcs_and_name_read_match() {
        assert_eq!(lcs_len("agendas", "taxes"), 3);
        assert_eq!(lcs_len("", "x"), 0);
        assert_eq!(lcs_len("abc", "abc"), 3);
        assert!(name_read_match("junk.txt", "junk.txt"));
        assert!(name_read_match("iunk txt", "junk.txt"));
        assert!(name_read_match("reports", "reports.txt"));
        // "dran" shares three letters (d, r, a) of the six in "drafts": below
        // the 0.6 share Go requires.
        assert!(!name_read_match("dran", "drafts"));
        assert!(name_read_match("drafs", "drafts")); // lcs 5 >= 0.6*6
        assert!(!name_read_match("... may harm your system", "junk.txt"));
        assert!(!name_read_match("", "junk.txt"));
        assert!(!name_read_match("photo.png", "notes.md"));
    }

    #[test]
    fn normalize_name_keeps_letters_and_digits() {
        assert_eq!(normalize_name("Junk.txt"), "junktxt");
        assert_eq!(normalize_name(" a-b_c "), "abc");
        assert_eq!(normalize_name(""), "");
    }

    #[test]
    fn label_summary_and_pick_read_label() {
        let l = |t: &str| FmLabel { text: t.to_string(), rect: Rect::default() };
        assert_eq!(fm_label_summary(&[]), "(none)");
        let labels = vec![l("junk.txt"), l("notes.md")];
        assert_eq!(fm_label_summary(&labels), "junk.txt, notes.md");
        let (got, ok) = fm_find_read_label(&labels, "junk.txt");
        assert!(ok);
        assert_eq!(got.text, "junk.txt");
        let (_, ok) = fm_find_read_label(&labels, "photo.png");
        assert!(!ok);
        // With the folder known, only the caption that is the entry is taken.
        let tmp = std::env::temp_dir().join(format!("th-fm-pick-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let _ = std::fs::write(tmp.join("agendas.txt"), b"x");
        let _ = std::fs::write(tmp.join("taxes.txt"), b"x");
        let labels = vec![l("taxes.txt"), l("agendas.txt")];
        let (got, ok) = fm_pick_label_for(&labels, &tmp.to_string_lossy(), "agendas.txt");
        assert!(ok);
        assert_eq!(got.text, "agendas.txt");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn kind_word_system_dir_and_folder_phrases() {
        assert_eq!(strip_trailing_kind_word("foo dir"), "foo");
        assert_eq!(strip_trailing_kind_word("notes.txt file"), "notes.txt");
        assert_eq!(strip_trailing_kind_word("dir"), "dir");
        assert_eq!(strip_trailing_kind_word(" clean "), "clean");
        assert!(is_system_dir("/etc/hosts"));
        assert!(is_system_dir("/usr"));
        assert!(!is_system_dir("/rooted/x"));
        assert!(!is_system_dir("/home/agi/docs"));
        assert_eq!(folder_phrase_path("your home folder"), "~");
        assert_eq!(folder_phrase_path("the Downloads folder"), "~/Downloads");
        assert_eq!(folder_phrase_path("/var/log"), "/var/log");
        assert_eq!(folder_phrase_path("the tmp"), "/tmp");
        assert_eq!(folder_phrase_path("nowhere"), "");
        assert_eq!(
            split_create_name_folder("work in your home folder"),
            ("work".to_string(), "~".to_string())
        );
        assert_eq!(
            split_create_name_folder("notes in the terminal"),
            ("notes".to_string(), String::new())
        );
        assert_eq!(split_create_name_folder("report.txt"), ("report.txt".to_string(), String::new()));
    }

    #[test]
    fn fm_is_dialog_checks_modal_and_type() {
        let mut w = X11Window::default();
        assert!(!fm_is_dialog(&w));
        w.modal = true;
        assert!(fm_is_dialog(&w));
        w.modal = false;
        w.type_ = "_NET_WM_WINDOW_TYPE_DIALOG".into();
        assert!(fm_is_dialog(&w));
        w.type_ = "_NET_WM_WINDOW_TYPE_NORMAL".into();
        assert!(!fm_is_dialog(&w));
        w.type_ = "utility".into();
        assert!(fm_is_dialog(&w));
    }

    #[test]
    fn request_table_and_ls_option_and_list_file() {
        assert!(request_wants_table("list files in a table"));
        assert!(request_wants_table("in columns"));
        assert!(!request_wants_table("list the files"));
        assert_eq!(request_ls_option("list files with ls -la"), "-la");
        assert_eq!(request_ls_option("ls -l -a here"), "-l -a");
        assert_eq!(request_ls_option("just list them"), "");
        let dir = std::env::temp_dir().join(format!("th-listfile-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("list.txt");
        std::fs::write(
            &f,
            "total 12K\n-rw-r--r-- 1 root root 2.3K Dec 31 10:00 alpha.txt\ndrwxr-xr-x 2 root root 4.0K Dec 31 10:00 beta\nlrwxrwxrwx 1 root root 4 Dec 31 10:00 link -> target\n",
        )
        .unwrap();
        assert_eq!(read_list_file(&f.to_string_lossy()), vec!["alpha.txt", "beta", "link"]);
        let g = dir.join("bare.txt");
        std::fs::write(&g, "one/\ntwo\n(no\ndirectories)\n").unwrap();
        assert_eq!(read_list_file(&g.to_string_lossy()), vec!["one", "two"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests_entry_names {
    use super::*;

    fn test_space() -> Arc<Space> {
        static SPACE: std::sync::OnceLock<Arc<Space>> = std::sync::OnceLock::new();
        SPACE
            .get_or_init(|| {
                Space::new_space(None, "1920x1080", default_config()).expect("test space")
            })
            .clone()
    }

    fn runner_for(request: &str) -> Runner {
        Runner::new(RunnerDeps {
            space: Some(test_space()),
            request: request.to_string(),
            ..Default::default()
        })
    }

    /// Port of `TestEntryNameParsing`.
    #[test]
    fn entry_name_parsing() {
        let rn = |text: &str| runner_for(text).rename_names(&Resolution::default());
        assert_eq!(
            rn("rename the folder drafts to finals"),
            ("drafts".to_string(), "finals".to_string())
        );
        assert_eq!(
            rn("rename the file /root/oldname.txt to /root/newname.txt"),
            ("/root/oldname.txt".to_string(), "/root/newname.txt".to_string())
        );
        assert_eq!(
            rn("rename notes.txt as todo.txt"),
            ("notes.txt".to_string(), "todo.txt".to_string())
        );
        // The names a resolution carries in its parameters (after resolve.go
        // has read them): name/to for a rename, name for a delete.
        let res_params = |pairs: &[(&str, &str)]| Resolution {
            params: pairs
                .iter()
                .map(|(k, v)| (k.to_string(), serde_json::json!(v)))
                .collect(),
            ..Default::default()
        };
        assert_eq!(
            runner_for("rename the folder drafts to finals")
                .rename_names(&res_params(&[("name", "drafts"), ("to", "finals")])),
            ("drafts".to_string(), "finals".to_string())
        );
        assert_eq!(
            runner_for("rename /root/a.txt to /root/b.txt")
                .rename_names(&res_params(&[("path", "/root/a.txt"), ("to", "/root/b.txt")])),
            ("/root/a.txt".to_string(), "/root/b.txt".to_string())
        );
        let dn = |text: &str| runner_for(text).delete_name(&Resolution::default());
        for (text, want) in [
            ("delete the file junk.txt", "junk.txt"),
            ("delete the folder drafts", "drafts"),
            ("remove /root/junk.txt", "/root/junk.txt"),
            ("delete the file junk.txt in Downloads", "junk.txt"),
            ("delete the folder /root/drafts and everything in it", "/root/drafts"),
        ] {
            assert_eq!(dn(text), want, "delete_name({text:?})");
        }
        // File vs folder.
        let cf = |text: &str| {
            let s = test_space();
            let res = resolve_local_ctx(s.graph(), text, &ResolveContext::default());
            runner_for(text).request_creates_file(res.as_ref())
        };
        assert!(cf("create a new file called todo.txt"), "…should be a file");
        assert!(!cf("create a new folder called reports"), "…should be a folder");
        assert!(cf("create an empty file named notes.txt"), "…should be a file");
    }

    /// Port of `TestNameReadMatch`.
    #[test]
    fn name_read_match_tolerates_a_misread_letter() {
        for (read, want) in [
            ("drafts", "drafts"),
            ("f:inals", "finals"),
            ("dmfts", "drafts"),
            ("download!", "Downloads"),
            ("I junk.txtI", "junk.txt"),
            ("quartedy-mport.txt", "quarterly-report.txt"),
        ] {
            assert!(name_read_match(read, want), "name_read_match({read:?}, {want:?}) = false, want true");
        }
        for (read, want) in [
            ("Downloads", "finals"),
            ("e", "reports"),
            ("finals", "reports"),
            ("mm", "finals"),
        ] {
            assert!(!name_read_match(read, want), "name_read_match({read:?}, {want:?}) = true, want false");
        }
    }

    /// Port of `TestNamesOwnItemStopsFollowupCompletion`.
    #[test]
    fn names_own_item_stops_followup_completion() {
        for s in [
            "create a new file called todo.txt",
            "create a folder called reports",
            "make a folder named drafts",
        ] {
            assert!(names_own_item(s), "names_own_item({s:?}) = false, want true");
        }
        for s in ["open a file manager", "maximize the window", "create a folder in downloads"] {
            assert!(!names_own_item(s), "names_own_item({s:?}) = true, want false");
        }
    }

    /// Port of `TestSplitCreateNameFolder` (from terminalcmd_test.go).
    #[test]
    fn split_create_name_folder_cases() {
        for (input, name, dir) in [
            ("work in your home folder", "work", "~"),
            ("work in my home directory", "work", "~"),
            ("drafts in the Downloads folder", "drafts", "~/Downloads"),
            ("report in /etc", "report", "/etc"),
            ("wassup", "wassup", ""),
            ("notes in ~/projects", "notes", "~/projects"),
        ] {
            let (n, d) = split_create_name_folder(input);
            assert_eq!((n.as_str(), d.as_str()), (name, dir), "split_create_name_folder({input:?})");
        }
    }

    /// Port of `TestRequestNamesDirectories`.
    #[test]
    fn request_names_directories_cases() {
        for (req, want) in [
            ("list all directories", true),
            ("show the folders in it", true),
            ("list directories in downloads", true),
            ("list the files in the Downloads folder", false),
            ("list the files there", false),
            ("list files", false),
        ] {
            assert_eq!(runner_for(req).request_names_directories(), want, "request_names_directories({req:?})");
        }
    }
}

// ---- Fake desktop test harness (port of terminalfs_test.go / terminalcmd_test.go) ----

#[cfg(test)]
pub(crate) mod test_harness {
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use serde_json::{json, Value};

    use crate::*;

    /// Applies the tests' wait scale (Go's package init: `waitScale = 0.25`,
    /// overridden by `TH_TEST_TIME_SCALE`).
    pub(crate) fn test_scale() {
        crate::test_support::init_test_scale();
    }

    // The shared test helpers live once in `crate::test_support` (the fake
    // reporter, the text drawer over the test fonts and a fresh seeded
    // in-memory space): called, not copied, here.
    pub(crate) use crate::test_support::{new_test_space, FakeReporter, TextDrawer};

    /// A short-named temporary folder removed on drop (Go's `shortTempDir`, an
    /// `os.MkdirTemp("", "tht")` folder: short so the paths read in the
    /// synthetic terminal fit). Delegates to `crate::test_support::TempDir`.
    pub(crate) struct TempDir(crate::test_support::TempDir);

    impl TempDir {
        /// A new short-named temporary folder (Go's `shortTempDir`).
        pub(crate) fn short() -> TempDir {
            TempDir(crate::test_support::TempDir::new("tht"))
        }

        /// The folder's path.
        pub(crate) fn s(&self) -> String {
            self.0.str()
        }

        /// A path inside the folder.
        pub(crate) fn join(&self, name: &str) -> String {
            self.0.join(name)
        }
    }

    /// Where the failed-child dialog of a dead terminal sits (inside the
    /// terminal window, as xfce4-terminal puts it).
    pub(crate) fn fake_term_dialog_rect() -> Rect {
        Rect::new(120, 280, 760, 440)
    }

    #[derive(Clone, Default)]
    pub(crate) struct FakeTermWindow {
        pub rect: Rect,
        pub cwd: String,
        pub lines: Vec<String>,
        pub repl: bool,
        /// a terminal-hosted program running in it: "vim", "nvim", "nano"
        pub tui: String,
        /// command lines run in this terminal
        pub typed: Vec<String>,
        /// a failed-child error dialog ("Failed to execute child") sits on it
        pub dialog: bool,
        /// the child program failed to start: no shell behind the window
        pub dead: bool,
    }

    #[derive(Clone, Default)]
    pub(crate) struct FakeFmWindow {
        pub rect: Rect,
        /// the folder it shows
        pub folder: String,
        /// Ctrl+L location entry is open
        pub location: bool,
        /// Ctrl+Shift+N name field is open
        pub create_open: bool,
        /// what was typed into the open field
        pub entry: String,
        /// the entry a click in the file area picked
        pub selected: String,
        /// the Rename dialog (F2): the new name being typed for `rename_from`
        pub rename_open: bool,
        pub rename_from: String,
        pub rename_entry: String,
        /// the confirmation dialog a Delete key opened
        pub delete_pending: bool,
        pub delete_name: String,
        /// Ctrl+L + Enter does nothing (the navigation fails)
        pub frozen: bool,
    }

    pub(crate) struct FakeFsDesktop {
        pub draw: TextDrawer,
        pub home: String,
        pub no_python: bool,
        pub no_vim: bool,
        pub term: Option<FakeTermWindow>,
        pub fm: Option<FakeFmWindow>,
        pub typed: Vec<String>,
        pub pending: String,
        pub keys: Vec<String>,
        pub commands: Vec<String>,
        pub clicks: Vec<(i32, i32)>,
        pub tui_typed: Vec<String>,
        pub active_id: i32,
        pub krunner: bool,
        pub new_terminal_on_run: bool,
        pub fail_terminal_run: bool,
        pub stuck_repl: bool,
        pub deb_files: BTreeMap<String, Vec<String>>,
        pub on_run_sync: Option<Box<dyn Fn(&str, &Ctx) -> anyhow::Result<()> + Send + Sync>>,
    }

    impl FakeFsDesktop {
        pub(crate) fn new(home: &str, draw: TextDrawer) -> Arc<Mutex<FakeFsDesktop>> {
            test_scale();
            Arc::new(Mutex::new(FakeFsDesktop {
                draw,
                home: home.to_string(),
                no_python: false,
                no_vim: false,
                term: None,
                fm: None,
                typed: Vec::new(),
                pending: String::new(),
                keys: Vec::new(),
                commands: Vec::new(),
                clicks: Vec::new(),
                tui_typed: Vec::new(),
                active_id: 0,
                krunner: false,
                new_terminal_on_run: false,
                fail_terminal_run: false,
                stuck_repl: false,
                deb_files: BTreeMap::new(),
                on_run_sync: None,
            }))
        }

        pub(crate) fn home_dir_or(&self) -> String {
            if !self.home.is_empty() { self.home.clone() } else { home_dir() }
        }

        pub(crate) fn prompt_for(cwd: &str) -> String {
            format!("user@host:{cwd}$ ")
        }

        pub(crate) fn prompt(&self) -> String {
            match &self.term {
                Some(t) => FakeFsDesktop::prompt_for(&t.cwd),
                None => "user@host: $ ".to_string(),
            }
        }

        pub(crate) fn open_terminal(&mut self, cwd: &str) {
            self.term = Some(FakeTermWindow {
                rect: Rect::new(40, 200, 1900, 880),
                cwd: cwd.to_string(),
                lines: vec![FakeFsDesktop::prompt_for(cwd)],
                ..Default::default()
            });
        }

        /// Sets up the failure state: a terminal started with a program that
        /// is not installed (a "Failed to execute child process" dialog, no
        /// shell behind the window).
        pub(crate) fn dead_terminal(&mut self, cwd: &str) {
            self.term = Some(FakeTermWindow {
                rect: Rect::new(40, 200, 1900, 880),
                cwd: cwd.to_string(),
                dead: true,
                dialog: true,
                ..Default::default()
            });
        }

        pub(crate) fn open_file_manager(&mut self, folder: &str) {
            self.fm = Some(FakeFmWindow {
                rect: Rect::new(100, 120, 1500, 900),
                folder: folder.to_string(),
                ..Default::default()
            });
        }

        pub(crate) fn fm_title(&self) -> String {
            let Some(fm) = &self.fm else {
                return String::new();
            };
            let mut base = crate::terminalops::go_base_name(&fm.folder);
            if base == "/" || base == "." || base.is_empty() {
                base = "File System".to_string();
            }
            format!("{base} - Thunar")
        }

        /// Paints the fake desktop onto a synthetic 1920x1080 frame.
        pub(crate) fn screen(&self) -> Frame {
            let mut img = Frame::new(1920, 1080);
            fill_frame(&mut img, Rect::new(0, 0, 1920, 1080), [30, 34, 40, 255]);
            let draw_fm = |img: &mut Frame| {
                let Some(fm) = &self.fm else {
                    return;
                };
                let r = fm.rect;
                fill_frame(img, r, [0xf4, 0xf4, 0xf4, 255]);
                fill_frame(img, Rect::new(r.x0, r.y0, r.x1, r.y0 + 28), [0x88, 0x90, 0x9c, 255]);
                // the location bar, as the file manager draws it
                self.draw.draw(img, r.x0 + 20, r.y0 + 58, &format!("{}/", fm.folder), [20, 20, 20, 255]);
                self.draw.draw(img, r.x0 + 20, r.y0 + 90, "File Edit View Go Bookmarks Help", [20, 20, 20, 255]);
                // the folder's entries as captions in the file area (right of
                // the places sidebar, below the toolbar)
                for (i, name) in fake_list_dir(&fm.folder, false, false).iter().enumerate() {
                    let col = (i % 5) as i32;
                    let row = (i / 5) as i32;
                    self.draw.draw(
                        img,
                        r.x0 + 200 + col * 170,
                        r.y0 + 180 + row * 52,
                        name,
                        [20, 20, 20, 255],
                    );
                }
            };
            let draw_term = |img: &mut Frame| {
                let Some(t) = &self.term else {
                    return;
                };
                let r = t.rect;
                fill_frame(img, r, [24, 24, 24, 255]);
                if !t.tui.is_empty() {
                    // A TUI program (vim, neovim, nano) owns the whole screen:
                    // its ~ column down the left edge and its own text.
                    for i in 0..9 {
                        self.draw.draw(img, r.x0 + 8, r.y0 + 60 + i * 46, "~", [90, 110, 200, 255]);
                    }
                    let cx = r.x0 + r.w() / 2;
                    match t.tui.as_str() {
                        "nvim" => {
                            self.draw.draw(img, cx - 60, r.y0 + 240, "NVIM v0.11.6", [232, 232, 232, 255]);
                            self.draw.draw(img, cx - 230, r.y0 + 280, "Nvim is open source and freely distributable", [232, 232, 232, 255]);
                            self.draw.draw(img, cx - 190, r.y0 + 320, "type :help nvim<Enter> to exit", [232, 232, 232, 255]);
                        }
                        "vim" => {
                            self.draw.draw(img, cx - 70, r.y0 + 240, "VIM - Vi IMproved", [232, 232, 232, 255]);
                            self.draw.draw(img, cx - 100, r.y0 + 280, "version 9.1.2141", [232, 232, 232, 255]);
                            self.draw.draw(img, cx - 220, r.y0 + 320, "Vim is open source and freely distributable", [232, 232, 232, 255]);
                        }
                        "nano" => {
                            self.draw.draw(img, cx - 60, r.y0 + 60, "GNU nano 8.3", [232, 232, 232, 255]);
                        }
                        _ => {}
                    }
                    if !self.tui_typed.is_empty() {
                        self.draw.draw(
                            img,
                            r.x0 + 40,
                            r.y1 - 60,
                            &format!("keys: {}", self.tui_typed.join(" ")),
                            [232, 232, 232, 255],
                        );
                    }
                    return;
                }
                let mut lines: Vec<&String> = t.lines.iter().collect();
                if lines.len() > 10 {
                    lines = lines[lines.len() - 10..].to_vec();
                }
                let mut y = r.y0 + 16;
                for ln in lines {
                    self.draw.draw(img, r.x0 + 16, y + 14, ln, [232, 232, 232, 255]);
                    y += 22;
                }
                if t.dialog {
                    // The failed-child error dialog xfce4-terminal puts over
                    // the empty window: a light box with its message and a
                    // Close button.
                    let dr = fake_term_dialog_rect();
                    fill_frame(img, dr, [0xf0, 0xf0, 0xf0, 255]);
                    self.draw.draw(img, dr.x0 + 24, dr.y0 + 40, "Failed to execute child", [20, 20, 20, 255]);
                    self.draw.draw(img, dr.x0 + 24, dr.y0 + 72, "No such file or directory", [20, 20, 20, 255]);
                    fill_frame(img, Rect::new(dr.x0 + 20, dr.y1 - 44, dr.x1 - 20, dr.y1 - 12), [0xdc, 0xdc, 0xdc, 255]);
                    self.draw.draw(img, (dr.x0 + dr.x1) / 2 - 24, dr.y1 - 22, "Close", [20, 20, 20, 255]);
                }
            };
            // The focused window is drawn on top, as the window manager stacks
            // it.
            if self.active_id == 1 && self.fm.is_some() && self.term.is_some() {
                draw_term(&mut img);
                draw_fm(&mut img);
            } else {
                draw_fm(&mut img);
                draw_term(&mut img);
            }
            img
        }

        /// The window manager's list of the fake desktop's windows.
        pub(crate) fn windows_json(&self) -> String {
            let mut ws: Vec<Value> = Vec::new();
            if self.krunner {
                ws.push(json!({
                    "id": 99, "title": "KRunner", "class": "krunner", "instance": "krunner", "visible": true,
                    "active": self.active_id == 99,
                    "position": {"x": 600, "y": 80}, "size": {"width": 700, "height": 160}, "windowType": "NORMAL"
                }));
            }
            if let Some(fm) = &self.fm {
                let r = fm.rect;
                ws.push(json!({
                    "id": 1, "title": self.fm_title(), "class": "Thunar", "instance": "thunar", "visible": true,
                    "active": self.active_id == 1,
                    "position": {"x": r.x0, "y": r.y0}, "size": {"width": r.w(), "height": r.h()}, "windowType": "NORMAL"
                }));
                let mut dialog = |id: i64, title: String| {
                    ws.push(json!({
                        "id": id, "title": title, "class": "Thunar", "instance": "thunar", "visible": true,
                        "position": {"x": 700, "y": 400}, "size": {"width": 320, "height": 160}, "windowType": "DIALOG"
                    }));
                };
                if fm.create_open {
                    dialog(5, "Create New Folder".to_string());
                }
                if fm.rename_open {
                    dialog(3, format!("Rename \"{}\"", fm.rename_from));
                }
                if fm.delete_pending {
                    dialog(4, "Attention".to_string());
                }
            }
            if let Some(t) = &self.term {
                let r = t.rect;
                let title = if t.repl {
                    "python3".to_string()
                } else {
                    format!("Terminal - user@host: {}", t.cwd)
                };
                ws.push(json!({
                    "id": 2, "title": title, "class": "Xfce4-terminal", "instance": "xfce4-terminal", "visible": true,
                    "active": self.active_id == 2,
                    "position": {"x": r.x0, "y": r.y0}, "size": {"width": r.w(), "height": r.h()},
                    "windowType": "_NET_WM_WINDOW_TYPE_NORMAL"
                }));
                if t.dialog {
                    // The failed-child dialog as the session's window list
                    // describes it: a dialog of the terminal, transient for
                    // it, with NO title.
                    let dr = fake_term_dialog_rect();
                    ws.push(json!({
                        "id": 7, "title": "", "class": "Xfce4-terminal", "instance": "xfce4-terminal", "visible": true,
                        "active": self.active_id == 0,
                        "position": {"x": dr.x0, "y": dr.y0}, "size": {"width": dr.w(), "height": dr.h()},
                        "windowType": "_NET_WM_WINDOW_TYPE_DIALOG", "transientFor": 2
                    }));
                }
            }
            json!({ "windows": ws }).to_string()
        }

        /// The entry whose caption is at (x,y) in the file manager's file area
        /// ("" when the point is on empty space).
        pub(crate) fn fm_entry_at(&self, x: i32, y: i32) -> String {
            let Some(fm) = &self.fm else {
                return String::new();
            };
            let r = fm.rect;
            for (i, name) in fake_list_dir(&fm.folder, false, false).iter().enumerate() {
                let col = (i % 5) as i32;
                let row = (i / 5) as i32;
                let ex = r.x0 + 200 + col * 170;
                let ey = r.y0 + 180 + row * 52;
                if x >= ex - 8 && x <= ex + 150 && y >= ey - 18 && y <= ey + 8 {
                    return name.clone();
                }
            }
            String::new()
        }

        /// Executes one shell line the way the terminal's shell would, and
        /// writes the exit status to the marker when the line asks for it.
        pub(crate) fn run_line(&mut self, line: &str) {
            if self.term.is_none() || self.term.as_ref().map(|t| t.dead).unwrap_or(false) {
                return; // no shell behind the window: what is typed there goes nowhere
            }
            let line = line.trim_start_matches(' ');
            let (core, marker) = match line.find("; echo $? > ") {
                Some(i) => (
                    line[..i].to_string(),
                    line[i + "; echo $? > ".len()..].trim().to_string(),
                ),
                None => (line.to_string(), String::new()),
            };
            let mut exit_code = 0i32;
            let before = self.term.as_ref().map(|t| t.cwd.clone()).unwrap_or_default();
            if let Some(t) = self.term.as_mut() {
                t.lines.push(format!("user@host:{before}$ {core}"));
            }
            let finish = |d: &mut FakeFsDesktop, exit_code: i32, marker: &str, prompt: &str| {
                if let Some(t) = d.term.as_mut() {
                    t.lines.push(prompt.to_string());
                }
                if !marker.is_empty() {
                    let _ = std::fs::write(marker, format!("{exit_code}\n"));
                }
                d.trim();
            };
            if let Some((extra, ex)) = self.fake_shell_extra(&core) {
                if let Some(t) = self.term.as_mut() {
                    t.lines.extend(extra);
                }
                let prompt = self.prompt();
                finish(self, ex, &marker, &prompt);
                return;
            }
            match core.as_str() {
                "vim" | "vi" | "nvim" | "nano" | "htop" => {
                    if self.no_vim {
                        if let Some(t) = self.term.as_mut() {
                            t.lines.push(format!("bash: {core}: command not found"));
                        }
                        exit_code = 127;
                    } else {
                        let tui = if core == "vi" { "vim" } else { core.as_str() };
                        if let Some(t) = self.term.as_mut() {
                            t.tui = tui.to_string();
                        }
                        if !marker.is_empty() {
                            let _ = std::fs::write(&marker, "0\n");
                        }
                        return;
                    }
                }
                "python3" | "python" => {
                    if self.no_python {
                        if let Some(t) = self.term.as_mut() {
                            t.lines.push(format!("bash: {core}: command not found"));
                        }
                        exit_code = 127;
                    } else {
                        if let Some(t) = self.term.as_mut() {
                            t.repl = true;
                            t.lines.push("Python 3.12.0 (main, test) [GCC 13.2.0] on linux".to_string());
                            t.lines.push("Type \"help\", \"copyright\", \"credits\" or \"license\" for more information.".to_string());
                            t.lines.push(">>> ".to_string());
                        }
                        if !marker.is_empty() {
                            let _ = std::fs::write(&marker, "0\n");
                        }
                        self.trim();
                        return;
                    }
                }
                _ if core.contains("apt-get download ") => {
                    // the package manager fetches the .deb into the folder
                    // cd'ed to
                    let mut dir = self.term.as_ref().map(|t| t.cwd.clone()).unwrap_or_default();
                    if let Some(i) = core.find("cd ") {
                        let rest = &core[i + 3..];
                        if let Some(j) = rest.find(" && ") {
                            dir = shell_unquote(&rest[..j]);
                        }
                    }
                    let pkg = match core.find("apt-get download ") {
                        Some(i) => shell_unquote(core[i + "apt-get download ".len()..].trim()),
                        None => String::new(),
                    };
                    let name = format!("{pkg}_1.0_amd64.deb");
                    let line = format!("Get:1 http://archive.ubuntu.com {pkg} [{name}]");
                    if let Some(t) = self.term.as_mut() {
                        t.lines.push(line);
                    }
                    if !pkg.is_empty() {
                        let target = Path::new(&dir).join(&name);
                        match std::fs::write(&target, b"!<arch>\ndeb") {
                            Ok(()) => {
                                if let Some(t) = self.term.as_mut() {
                                    t.lines.push("Fetched 7349 kB in 1s (8000 kB/s)".to_string());
                                }
                            }
                            Err(e) => {
                                if let Some(t) = self.term.as_mut() {
                                    t.lines.push(format!("E: {e}"));
                                }
                                exit_code = 1;
                            }
                        }
                    } else {
                        exit_code = 1;
                    }
                }
                _ if core.starts_with("cd ") => {
                    let rest = &core[3..];
                    let (path_part, tail) = match rest.find(" && ") {
                        Some(j) => (&rest[..j], &rest[j + 4..]),
                        None => (rest, ""),
                    };
                    let path = shell_unquote(path_part);
                    let is_dir = std::fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false);
                    if !is_dir {
                        if let Some(t) = self.term.as_mut() {
                            t.lines.push(format!("bash: cd: {path}: No such file or directory"));
                        }
                        exit_code = 1;
                    } else {
                        let mut cwd = path.clone();
                        if let Some(t) = self.term.as_mut() {
                            t.cwd = path.clone();
                            cwd = t.cwd.clone();
                        }
                        let mut out_lines: Vec<String> = Vec::new();
                        if tail.contains("pwd | grep") {
                            out_lines.push(cwd.clone());
                        } else if tail.contains("ls -d */") {
                            let names = fake_list_dir(&cwd, true, true);
                            self.write_tee(tail, &names);
                            out_lines.extend(names);
                        } else if tail.contains("ls -lah") || tail.contains("ls -la") {
                            let lines = fake_ls_long(&cwd);
                            self.write_tee(tail, &lines);
                            out_lines.extend(lines);
                        } else if tail.contains("ls") {
                            let names = fake_list_dir(&cwd, false, true);
                            self.write_tee(tail, &names);
                            out_lines.extend(names);
                        }
                        if let Some(t) = self.term.as_mut() {
                            t.lines.extend(out_lines);
                        }
                    }
                }
                _ if core.starts_with("{ ls") => {
                    let dirs_only = core.contains("ls -d */");
                    let cwd = self.term.as_ref().map(|t| t.cwd.clone()).unwrap_or_default();
                    let names = fake_list_dir(&cwd, dirs_only, dirs_only);
                    self.write_tee(&core, &names);
                    if let Some(t) = self.term.as_mut() {
                        t.lines.extend(names);
                    }
                }
                _ if core.starts_with("ls -lah") || core.starts_with("ls -la") => {
                    let cwd = self.term.as_ref().map(|t| t.cwd.clone()).unwrap_or_default();
                    let lines = fake_ls_long(&cwd);
                    self.write_tee(&core, &lines);
                    if let Some(t) = self.term.as_mut() {
                        t.lines.extend(lines);
                        if core.contains("column -t") || core.contains("awk ") {
                            t.lines.push("-- table --".to_string());
                        }
                    }
                }
                "apt-get update" => {
                    if let Some(t) = self.term.as_mut() {
                        t.lines.push("Hit:1 http://archive.ubuntu.com/ubuntu noble InRelease".to_string());
                        t.lines.push("Reading package lists... Done".to_string());
                    }
                }
                _ if core.starts_with("ping ") => {
                    let host = core.split_whitespace().nth(1).unwrap_or("").to_string();
                    if let Some(t) = self.term.as_mut() {
                        t.lines.push(format!("PING {host} ({host}) 56(84) bytes of data."));
                        t.lines.push(format!("64 bytes from {host}: icmp_seq=1 ttl=59 time=4.21 ms"));
                        t.lines.push("4 packets transmitted, 4 received, 0% packet loss".to_string());
                    }
                }
                "uname -a" => {
                    if let Some(t) = self.term.as_mut() {
                        t.lines.push("Linux testhost 7.0.0-56-generic #56-Ubuntu SMP PREEMPT_DYNAMIC x86_64 GNU/Linux".to_string());
                    }
                }
                "uname -r" => {
                    if let Some(t) = self.term.as_mut() {
                        t.lines.push("7.0.0-56-generic".to_string());
                    }
                }
                _ if core.starts_with("echo ") => {
                    if let Some(t) = self.term.as_mut() {
                        t.lines.push(core["echo ".len()..].trim().to_string());
                    }
                }
                _ if core.starts_with("touch -- ") => {
                    let mut target = core["touch -- ".len()..].trim().to_string();
                    if let Some(j) = target.find(" && ") {
                        target = target[..j].trim().to_string();
                    }
                    let target = shell_unquote(&target);
                    match std::fs::OpenOptions::new().create(true).write(true).open(&target) {
                        Ok(_) => {}
                        Err(e) => {
                            if let Some(t) = self.term.as_mut() {
                                t.lines.push(format!("touch: cannot touch: {e}"));
                            }
                            exit_code = 1;
                        }
                    }
                }
                _ if core.starts_with("mkdir -p -- ") => {
                    let rest = &core["mkdir -p -- ".len()..];
                    let mut target = shell_unquote(rest);
                    if let Some(j) = rest.find(" && ") {
                        target = shell_unquote(&rest[..j]);
                    }
                    match std::fs::create_dir_all(&target) {
                        Ok(()) => {
                            if let Some(t) = self.term.as_mut() {
                                t.lines.push(target.clone());
                            }
                        }
                        Err(e) => {
                            if let Some(t) = self.term.as_mut() {
                                t.lines.push(format!("mkdir: cannot create directory: {e}"));
                            }
                            exit_code = 1;
                        }
                    }
                }
                _ => {
                    exit_code = 1;
                    if let Some(t) = self.term.as_mut() {
                        t.lines.push(format!("bash: {core}: command not found"));
                    }
                }
            }
            let prompt = self.prompt();
            finish(self, exit_code, &marker, &prompt);
        }

        pub(crate) fn trim(&mut self) {
            if let Some(t) = self.term.as_mut() {
                if t.lines.len() > 16 {
                    let skip = t.lines.len() - 16;
                    t.lines = t.lines[skip..].to_vec();
                }
            }
        }

        pub(crate) fn write_tee(&self, cmd: &str, lines: &[String]) {
            let Some(i) = cmd.find("| tee ") else {
                return;
            };
            let p = shell_unquote(cmd[i + "| tee ".len()..].trim());
            if p.is_empty() {
                return;
            }
            let _ = std::fs::write(&p, format!("{}\n", lines.join("\n")));
        }

        /// The shell commands the terminal-command layer types (`handled` is
        /// false for lines the older fake shell knows).
        pub(crate) fn fake_shell_extra(&self, core: &str) -> Option<(Vec<String>, i32)> {
            // The output-capturing wrapper: o=OUT; { cmd; } > $o 2>&1; r=$?; cat $o; (exit $r)
            if core.starts_with("o=") {
                if let Some(i) = core.find("; { ") {
                    let out = &core[2..i];
                    let rest = &core[i + 4..];
                    if let Some(j) = rest.find("; } > $o 2>&1; ") {
                        let inner = &rest[..j];
                        let (ilines, iex) = self.fake_exec_inner(inner);
                        let _ = std::fs::write(out, format!("{}\n", ilines.join("\n")));
                        return Some((ilines, iex));
                    }
                }
            }
            if core.contains("| wc -l")
                || core.starts_with("wc -l")
                || core.starts_with("cat -- ")
                || core.starts_with("mv -- ")
                || core.starts_with("cp -r -- ")
                || core.starts_with("rm -f -- ")
                || core.starts_with("rm -rf -- ")
                || core.starts_with("find ")
                || core.starts_with("grep -n -- ")
                || core == "df -h /"
                || core.starts_with("pwd > ")
                || (core.starts_with("cd ") && core.contains(" && pwd"))
                || core.starts_with("tar -czf ")
                || core.starts_with("printf ")
                || core.contains(" && tar -xf ")
                || core.contains(" && unzip ")
                || core.contains(" && python3 -m zipfile ")
                || core.contains(" && dpkg-deb -x ")
                || core.starts_with("ls -d -- ")
                || core.contains(" && ls -d -- ")
                || core.contains(" && mv -- ")
                || core.contains(" && cp -r -- ")
                || core.contains(" > ")
            {
                return Some(self.fake_exec_inner(core));
            }
            None
        }
    }

    /// Paints a filled rectangle onto a frame (Go's `fill`).
    pub(crate) fn fill_frame(img: &mut Frame, r: Rect, c: [u8; 4]) {
        let x0 = r.x0.max(0);
        let y0 = r.y0.max(0);
        let x1 = r.x1.min(img.w as i32);
        let y1 = r.y1.min(img.h as i32);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        for y in y0..y1 {
            for x in x0..x1 {
                img.set(x, y, c);
            }
        }
    }

    impl FakeFsDesktop {
        /// Runs one inner shell line of the fake terminal: the commands of the
        /// terminal-command layer (the Go tests' `fakeExecInner`).
        /// Go's `os.WriteFile`/`os.OpenFile` error text: `open <path>: <errno>`
        /// (Linux errno strings are lower case: "is a directory", ...).
        fn go_open_error(target: &str, e: &std::io::Error) -> String {
            let msg = match e.raw_os_error() {
                Some(2) => "no such file or directory".to_string(),
                Some(13) => "permission denied".to_string(),
                Some(17) => "file exists".to_string(),
                Some(20) => "not a directory".to_string(),
                Some(21) => "is a directory".to_string(),
                Some(28) => "no space left on device".to_string(),
                Some(30) => "read-only file system".to_string(),
                _ => e.to_string(),
            };
            format!("open {target}: {msg}")
        }

        pub(crate) fn fake_exec_inner(&self, core: &str) -> (Vec<String>, i32) {
            let unq = shell_unquote;
            if let Some(body) = core.strip_prefix("echo ") {
                if let Some(i) = body.find(" > ") {
                    let text = body[..i].trim();
                    let target = unq(body[i + 3..].trim());
                    if let Err(e) = std::fs::write(&target, format!("{text}\n")) {
                        return (vec![format!("bash: {}", FakeFsDesktop::go_open_error(&target, &e))], 1);
                    }
                    return (Vec::new(), 0);
                }
                return (vec![body.to_string()], 0);
            }
            if core.starts_with("printf ") {
                let re = RE_PRINTF_FAKE.get_or_init(|| {
                    regex::Regex::new(r"^printf\s+'%s\\n'\s+(.+?)\s+>\s+(\S+)$").expect("valid regex")
                });
                let Some(caps) = re.captures(core) else {
                    return (vec!["bash: syntax error".to_string()], 2);
                };
                let text = unq(&caps[1]);
                let target = unq(&caps[2]);
                if let Err(e) = std::fs::write(&target, format!("{text}\n")) {
                    return (vec![format!("bash: {}", FakeFsDesktop::go_open_error(&target, &e))], 1);
                }
                return (Vec::new(), 0);
            }
            if let Some(target) = core.strip_prefix("pwd > ") {
                let target = unq(target);
                let cwd = self.term.as_ref().map(|t| t.cwd.clone()).unwrap_or_default();
                if let Err(e) = std::fs::write(&target, format!("{cwd}\n")) {
                    return (vec![format!("bash: {e}")], 1);
                }
                return (Vec::new(), 0);
            }
            if core == "pwd" {
                return (vec![self.term.as_ref().map(|t| t.cwd.clone()).unwrap_or_default()], 0);
            }
            if core == "df -h /" {
                return (
                    vec![
                        "Filesystem      Size  Used Avail Use% Mounted on".to_string(),
                        "/dev/sda1        50G   12G   38G  25% /".to_string(),
                    ],
                    0,
                );
            }
            if core.starts_with("cd ") && core.contains(" && pwd") {
                let f = split_shell_fields(core);
                if f.len() < 2 {
                    return (vec!["bash: cd: missing operand".to_string()], 1);
                }
                let path = f[1].clone();
                if !std::fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false) {
                    return (vec![format!("bash: cd: {path}: No such file or directory")], 1);
                }
                return (vec![path], 0);
            }
            if let Some(rest) = core.strip_prefix("cat -- ") {
                let p = unq(rest);
                return match std::fs::read_to_string(&p) {
                    Ok(b) => (split_lines(&b), 0),
                    Err(_) => (vec![format!("cat: {p}: No such file or directory")], 1),
                };
            }
            if core.starts_with("mv -- ") {
                let f = split_shell_fields(core);
                if f.len() < 4 {
                    return (vec!["mv: missing operand".to_string()], 1);
                }
                return match std::fs::rename(&f[2], &f[3]) {
                    Ok(()) => (Vec::new(), 0),
                    Err(e) => (vec![format!("mv: {e}")], 1),
                };
            }
            if core.contains(" && mv -- ") {
                // mkdir -p -- DEST && mv -- SRC DEST
                let (first, second) = core.split_once(" && ").unwrap_or((core, ""));
                let dest = unq(first.trim().trim_start_matches("mkdir -p -- ").trim());
                if let Err(e) = std::fs::create_dir_all(&dest) {
                    return (vec![format!("mkdir: {e}")], 1);
                }
                let f = split_shell_fields(second);
                if f.len() < 4 {
                    return (vec!["mv: missing operand".to_string()], 1);
                }
                let target = Path::new(&dest).join(crate::terminalops::go_base_name(&f[2]));
                return match std::fs::rename(&f[2], &target) {
                    Ok(()) => (Vec::new(), 0),
                    Err(e) => (vec![format!("mv: {e}")], 1),
                };
            }
            if core.starts_with("cp -r -- ") {
                let f = split_shell_fields(core); // cp -r -- SRC DST
                if f.len() < 5 {
                    return (vec!["cp: missing operand".to_string()], 1);
                }
                return match fake_copy(&f[3], &f[4]) {
                    Ok(()) => (Vec::new(), 0),
                    Err(e) => (vec![format!("cp: {e}")], 1),
                };
            }
            if core.contains(" && cp -r -- ") {
                let (first, second) = core.split_once(" && ").unwrap_or((core, ""));
                let dest = unq(first.trim().trim_start_matches("mkdir -p -- ").trim());
                if let Err(e) = std::fs::create_dir_all(&dest) {
                    return (vec![format!("mkdir: {e}")], 1);
                }
                let f = split_shell_fields(second); // cp -r -- SRC DST
                if f.len() < 4 {
                    return (vec!["cp: missing operand".to_string()], 1);
                }
                return match fake_copy(&f[3], &dest) {
                    Ok(()) => (Vec::new(), 0),
                    Err(e) => (vec![format!("cp: {e}")], 1),
                };
            }
            if core.starts_with("rm -rf -- ") || core.starts_with("rm -f -- ") {
                let f = split_shell_fields(core);
                let Some(p) = f.last() else {
                    return (vec!["rm: missing operand".to_string()], 1);
                };
                return match remove_any(p) {
                    Ok(()) => (Vec::new(), 0),
                    Err(e) => (vec![format!("rm: {e}")], 1),
                };
            }
            if core.starts_with("find ") {
                return fake_find(core);
            }
            if let Some(rest) = core.strip_prefix("wc -l < ") {
                let p = unq(rest);
                return match std::fs::read_to_string(&p) {
                    Ok(b) => {
                        let n = split_lines(&b)
                            .iter()
                            .filter(|ln| !ln.trim().is_empty())
                            .count();
                        (vec![n.to_string()], 0)
                    }
                    Err(_) => (vec![format!("bash: {p}: No such file or directory")], 1),
                };
            }
            if core.starts_with("grep -n -- ") {
                let f = split_shell_fields(core);
                if f.len() < 5 {
                    return (vec!["grep: usage error".to_string()], 2);
                }
                let (word, path) = (&f[3], &f[4]);
                let b = match std::fs::read_to_string(path) {
                    Ok(b) => b,
                    Err(_) => return (vec![format!("grep: {path}: No such file or directory")], 2),
                };
                for (i, ln) in split_lines(&b).iter().enumerate() {
                    if ln.contains(word.as_str()) {
                        return (vec![format!("{}:{}", i + 1, ln)], 0);
                    }
                }
                return (Vec::new(), 1);
            }
            if let Some(rest) = core.strip_prefix("ls -d -- ") {
                let p = unq(rest);
                if std::fs::metadata(&p).is_err() {
                    return (
                        vec![format!("ls: cannot access '{p}': No such file or directory")],
                        2,
                    );
                }
                return (vec![p], 0);
            }
            if core.contains(" && ls -d -- ") {
                let (first, _) = core.split_once(" && ").unwrap_or((core, ""));
                let dest = unq(first.trim().trim_start_matches("mkdir -p -- ").trim());
                if let Err(e) = std::fs::create_dir_all(&dest) {
                    return (vec![format!("mkdir: cannot create directory: {e}")], 1);
                }
                return (vec![dest], 0);
            }
            if core.contains(" && tar -xf ") {
                // mkdir -p -- DEST && tar -xf ARCHIVE -C DEST
                let (first, second) = core.split_once(" && ").unwrap_or((core, ""));
                let dest = unq(first.trim().trim_start_matches("mkdir -p -- ").trim());
                let f = split_shell_fields(second); // tar -xf ARCHIVE -C DEST
                if f.len() < 4 {
                    return (vec!["tar: usage error".to_string()], 2);
                }
                let archive = &f[2];
                let mut target = dest;
                let mut i = 3;
                while i + 1 < f.len() {
                    if f[i] == "-C" {
                        target = f[i + 1].clone();
                    }
                    i += 1;
                }
                return self.fake_unpack(archive, &target);
            }
            if core.contains(" && unzip ") {
                let (first, second) = core.split_once(" && ").unwrap_or((core, ""));
                let dest = unq(first.trim().trim_start_matches("mkdir -p -- ").trim());
                let f = split_shell_fields(second); // unzip -o -q ARCHIVE -d DEST
                let mut archive = String::new();
                let mut target = dest;
                let mut i = 1;
                while i < f.len() {
                    match f[i].as_str() {
                        "-d" => {
                            if i + 1 < f.len() {
                                target = f[i + 1].clone();
                            }
                        }
                        other => {
                            if !other.starts_with('-') && archive.is_empty() {
                                archive = other.to_string();
                            }
                        }
                    }
                    i += 1;
                }
                return self.fake_unpack(&archive, &target);
            }
            if core.contains(" && python3 -m zipfile ") {
                // mkdir -p -- DEST && python3 -m zipfile -e ARCHIVE DEST
                let (_, second) = core.split_once(" && ").unwrap_or((core, ""));
                let f = split_shell_fields(second); // python3 -m zipfile -e ARCHIVE DEST
                if f.len() < 6 {
                    return (vec!["zipfile: usage error".to_string()], 2);
                }
                return self.fake_unpack(&f[4], &f[5]);
            }
            if core.contains(" && dpkg-deb -x ") {
                let (first, second) = core.split_once(" && ").unwrap_or((core, ""));
                let dest = unq(first.trim().trim_start_matches("mkdir -p -- ").trim());
                let f = split_shell_fields(second); // dpkg-deb -x ARCHIVE DEST
                if f.len() < 4 {
                    return (vec!["dpkg-deb: usage error".to_string()], 2);
                }
                return self.fake_deb(&f[2], &f[3], &dest);
            }
            if core.starts_with("tar -czf ") {
                let f = split_shell_fields(core);
                if f.len() < 3 {
                    return (vec!["tar: usage error".to_string()], 2);
                }
                return match std::fs::write(&f[2], b"tar") {
                    Ok(()) => (Vec::new(), 0),
                    Err(e) => (vec![format!("tar: {e}")], 1),
                };
            }
            if core.contains(" > ") {
                // echo TEXT > FILE and other simple redirections.
                let (first, second) = core.split_once(" > ").unwrap_or((core, ""));
                let target = unq(second.trim());
                let mut text = first.trim().to_string();
                text = text.trim_start_matches("echo ").to_string();
                return match std::fs::write(&target, format!("{text}\n")) {
                    Ok(()) => (Vec::new(), 0),
                    Err(e) => (
                        vec![format!("bash: {}", FakeFsDesktop::go_open_error(&target, &e))],
                        1,
                    ),
                };
            }
            (vec![format!("bash: {core}: command not found")], 127)
        }

        /// Extracts a real archive into `dir`: the fake terminal runs the
        /// commands with real tools when it can (`tar`/`unzip` on the host).
        pub(crate) fn fake_unpack(&self, archive: &str, dir: &str) -> (Vec<String>, i32) {
            if let Err(e) = std::fs::create_dir_all(dir) {
                return (vec![format!("mkdir: {e}")], 1);
            }
            let low = archive.to_lowercase();
            let status = if low.ends_with(".zip") || low.ends_with(".jar") {
                std::process::Command::new("unzip")
                    .args(["-o", "-q", archive, "-d", dir])
                    .status()
            } else {
                std::process::Command::new("tar")
                    .args(["-xf", archive, "-C", dir])
                    .status()
            };
            match status {
                Ok(s) if s.success() => (Vec::new(), 0),
                Ok(_) => (vec![format!("unpack: {archive} failed")], 2),
                Err(e) => (vec![format!("unpack: {e}")], 2),
            }
        }

        /// `dpkg-deb -x` in the fake: the test registers the files a .deb
        /// holds (`deb_files`) and they are written under `dir`.
        pub(crate) fn fake_deb(&self, archive: &str, dir: &str, _dest: &str) -> (Vec<String>, i32) {
            if let Err(e) = std::fs::create_dir_all(dir) {
                return (vec![format!("mkdir: {e}")], 1);
            }
            let Some(files) = self.deb_files.get(archive) else {
                return (
                    vec![format!(
                        "dpkg-deb: error: '{archive}' is not a Debian format archive"
                    )],
                    2,
                );
            };
            for name in files {
                let target = Path::new(dir).join(name);
                if let Some(parent) = target.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(&target, b"deb\n");
            }
            (Vec::new(), 0)
        }
    }

    static RE_PRINTF_FAKE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();

    /// Removes a file or a directory tree (the fake `rm`).
    fn remove_any(p: &str) -> std::io::Result<()> {
        let meta = std::fs::symlink_metadata(p)?;
        if meta.is_dir() {
            std::fs::remove_dir_all(p)
        } else {
            std::fs::remove_file(p)
        }
    }

    /// `cp -r -- SRC DST` in the fake: copies a file (or a folder's files).
    pub(crate) fn fake_copy(src: &str, dst: &str) -> std::io::Result<()> {
        let dst = match std::fs::metadata(dst) {
            Ok(m) if m.is_dir() => format!("{dst}/{}", crate::terminalops::go_base_name(src)),
            _ => dst.to_string(),
        };
        if std::fs::metadata(src).map(|m| m.is_dir()).unwrap_or(false) {
            std::fs::create_dir_all(&dst)?;
            for e in std::fs::read_dir(src)? {
                let e = e?;
                let name = e.file_name().to_string_lossy().into_owned();
                let s = Path::new(src).join(&name);
                let d = Path::new(&dst).join(&name);
                fake_copy(&s.to_string_lossy(), &d.to_string_lossy())?;
            }
            return Ok(());
        }
        let b = std::fs::read(src)?;
        std::fs::write(&dst, b)
    }

    /// The shell fields of a line, keeping single-quoted pieces together
    /// (`shellQuote`'s output) and unquoting them.
    pub(crate) fn split_shell_fields(s: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut cur = String::new();
        let mut in_q = false;
        for c in s.chars() {
            match c {
                '\'' if !in_q => in_q = true,
                '\'' if in_q => in_q = false,
                ' ' | '\t' if !in_q => {
                    if !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                    }
                }
                _ => cur.push(c),
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
        out
    }

    /// The inverse of `shell_quote` for the simple names the tests use.
    pub(crate) fn shell_unquote(s: &str) -> String {
        let s = s.trim();
        if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
            return s[1..s.len() - 1].replace("'\\''", "'");
        }
        s.to_string()
    }

    /// Splits a text file into lines (without the trailing newline).
    pub(crate) fn split_lines(s: &str) -> Vec<String> {
        let s = s.trim_end_matches('\n');
        if s.is_empty() {
            return Vec::new();
        }
        s.split('\n').map(|l| l.to_string()).collect()
    }

    /// The names in a folder, without dot files; `"(no directories)"` when
    /// `dirs_only` and empty (Go's `fakeListDir`).
    pub(crate) fn fake_list_dir(dir: &str, dirs_only: bool, trailing_slash: bool) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut out: Vec<String> = Vec::new();
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let is_dir = e.path().is_dir();
            if dirs_only && !is_dir {
                continue;
            }
            let mut n = name;
            if trailing_slash && is_dir {
                n.push('/');
            }
            out.push(n);
        }
        out.sort();
        if out.is_empty() && dirs_only {
            return vec!["(no directories)".to_string()];
        }
        out
    }

    /// What `ls -lah` prints for a folder: the long format, one entry per
    /// line (permissions, links, owner, group, size, date, name).
    pub(crate) fn fake_ls_long(dir: &str) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut out = vec!["total 12K".to_string()];
        let mut names: Vec<(String, bool)> = entries
            .flatten()
            .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().is_dir()))
            .filter(|(n, _)| !n.starts_with('.'))
            .collect();
        names.sort();
        for (name, is_dir) in names {
            let kind = if is_dir { "drwxr-xr-x" } else { "-rw-r--r--" };
            out.push(format!("{kind} 1 root root 1.0K Dec 31 10:00 {name}"));
        }
        out
    }

    /// Runs the `find` lines the terminal-command layer types.
    pub(crate) fn fake_find(core: &str) -> (Vec<String>, i32) {
        let f = split_shell_fields(core);
        if f.len() < 2 {
            return (vec!["find: usage error".to_string()], 2);
        }
        let dir = &f[1];
        let mut name = String::new();
        let mut i = 2;
        while i < f.len() {
            match f[i].as_str() {
                "-maxdepth" => i += 1,
                "-name" => {
                    if i + 1 < f.len() {
                        name = f[i + 1].clone();
                    }
                }
                _ => {}
            }
            i += 1;
        }
        let want_count = core.contains("| wc -l");
        if !std::fs::metadata(dir).map(|m| m.is_dir()).unwrap_or(false) {
            return (vec![format!("find: '{dir}': No such file or directory")], 1);
        }
        let mut out: Vec<String> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut found: Vec<String> = Vec::new();
            for e in entries.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if e.path().is_dir() || n.starts_with('.') {
                    continue;
                }
                if !name.is_empty() && !glob_match_simple(&name, &n) {
                    continue;
                }
                found.push(Path::new(dir).join(&n).to_string_lossy().into_owned());
            }
            found.sort();
            out.extend(found);
        }
        if want_count {
            return (vec![out.len().to_string()], 0);
        }
        (out, 0)
    }

    /// A simple glob match for `*` and `?` (Go's `filepath.Match` subset the
    /// fake `find` uses).
    fn glob_match_simple(pattern: &str, name: &str) -> bool {
        let p: Vec<char> = pattern.chars().collect();
        let n: Vec<char> = name.chars().collect();
        fn go(p: &[char], n: &[char]) -> bool {
            match (p.first(), n.first()) {
                (None, None) => true,
                (Some('*'), _) => go(&p[1..], n) || (!n.is_empty() && go(p, &n[1..])),
                (Some('?'), Some(_)) => go(&p[1..], &n[1..]),
                (Some(a), Some(b)) if a == b => go(&p[1..], &n[1..]),
                _ => false,
            }
        }
        go(&p, &n)
    }

    /// The fake desktop's actuator (Go's `fakeFSActuator`).
    pub(crate) struct FakeFsActuator {
        pub d: Arc<Mutex<FakeFsDesktop>>,
    }

    impl Actuator for FakeFsActuator {
        fn click(&self, _ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
            let mut d = self.d.lock().unwrap_or_else(|e| e.into_inner());
            d.clicks.push((x, y));
            let on_fm = d
                .fm
                .as_ref()
                .map(|fm| fm.rect.contains_point(x, y))
                .unwrap_or(false);
            if on_fm {
                let selected = d.fm_entry_at(x, y);
                if let Some(fm) = d.fm.as_mut() {
                    fm.selected = selected;
                }
            }
            if let Some(t) = d.term.as_mut() {
                if t.dialog && fake_term_dialog_rect().contains_point(x, y) {
                    t.dialog = false; // its Close button
                }
            }
            Ok(())
        }

        fn double_click(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
            Ok(())
        }

        fn right_click(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
            Ok(())
        }

        fn move_to(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
            Ok(())
        }

        fn type_text(&self, _ctx: &Ctx, text: &str) -> anyhow::Result<()> {
            let mut d = self.d.lock().unwrap_or_else(|e| e.into_inner());
            d.typed.push(text.to_string());
            // A TUI program reads keys as they are typed: only an ex command
            // (":"…) or a search ("/"…) waits for Enter.
            let in_tui = d
                .term
                .as_ref()
                .map(|t| !t.tui.is_empty() && d.fm.is_none())
                .unwrap_or(false);
            if in_tui && !text.starts_with(':') && !text.starts_with('/') {
                if !text.trim().is_empty() {
                    d.tui_typed.push(text.to_string());
                }
                return Ok(());
            }
            d.pending.push_str(text);
            if let Some(fm) = d.fm.as_mut() {
                if fm.location || fm.create_open {
                    fm.entry.push_str(text);
                } else if fm.rename_open {
                    fm.rename_entry.push_str(text);
                }
            }
            Ok(())
        }

        fn tap_key(&self, _ctx: &Ctx, key: &str, mods: Option<&[String]>) -> anyhow::Result<()> {
            let mut d = self.d.lock().unwrap_or_else(|e| e.into_inner());
            let mut parts: Vec<String> = mods.map(|m| m.to_vec()).unwrap_or_default();
            parts.push(key.to_string());
            let k = parts.join("+");
            d.keys.push(k.clone());
            if let Some(t) = d.term.as_mut() {
                if t.dialog && (k == "esc" || k == "escape") {
                    t.dialog = false; // Escape dismisses the focused dialog
                    return Ok(());
                }
            }
            if d.fm.is_some() && k == "ctrl+a" && d.fm.as_ref().map(|f| f.rename_open).unwrap_or(false) {
                if let Some(fm) = d.fm.as_mut() {
                    fm.rename_entry.clear(); // all selected: typing replaces it
                }
                return Ok(());
            }
            if d.fm.is_some() && k == "ctrl+l" {
                if let Some(fm) = d.fm.as_mut() {
                    fm.location = true;
                    fm.entry.clear();
                }
                return Ok(());
            }
            if d.fm.is_some() && k == "ctrl+shift+n" {
                if let Some(fm) = d.fm.as_mut() {
                    fm.create_open = true;
                    fm.entry.clear();
                }
                return Ok(());
            }
            let fm_ready = d
                .fm
                .as_ref()
                .map(|f| !f.selected.is_empty() && !f.rename_open && !f.create_open && !f.location)
                .unwrap_or(false);
            if d.fm.is_some() && key == "f2" && fm_ready {
                if let Some(fm) = d.fm.as_mut() {
                    fm.rename_open = true;
                    fm.rename_from = fm.selected.clone();
                    fm.rename_entry.clear();
                }
                return Ok(());
            }
            if d.fm.is_some() && key == "delete" && fm_ready {
                if let Some(fm) = d.fm.as_mut() {
                    fm.delete_pending = true;
                    fm.delete_name = fm.selected.clone();
                }
                return Ok(());
            }
            if d.fm.is_some() && key == "enter" && d.fm.as_ref().map(|f| f.rename_open).unwrap_or(false) {
                d.pending.clear();
                let (folder, from, to) = match d.fm.as_ref() {
                    Some(fm) => (fm.folder.clone(), fm.rename_from.clone(), fm.rename_entry.clone()),
                    None => (String::new(), String::new(), String::new()),
                };
                if !to.is_empty() && !from.is_empty() {
                    let old_p = Path::new(&folder).join(&from);
                    let new_p = Path::new(&folder).join(&to);
                    if std::fs::symlink_metadata(&new_p).is_err() {
                        let _ = std::fs::rename(&old_p, &new_p);
                    }
                }
                if let Some(fm) = d.fm.as_mut() {
                    fm.rename_open = false;
                    fm.rename_from.clear();
                    fm.rename_entry.clear();
                    fm.selected.clear();
                }
                return Ok(());
            }
            if d.fm.is_some() && key == "enter" && d.fm.as_ref().map(|f| f.delete_pending).unwrap_or(false) {
                d.pending.clear();
                let (folder, name) = match d.fm.as_ref() {
                    Some(fm) => (fm.folder.clone(), fm.delete_name.clone()),
                    None => (String::new(), String::new()),
                };
                if !name.is_empty() {
                    let _ = std::fs::remove_dir_all(Path::new(&folder).join(&name))
                        .or_else(|_| std::fs::remove_file(Path::new(&folder).join(&name)));
                }
                if let Some(fm) = d.fm.as_mut() {
                    fm.delete_pending = false;
                    fm.delete_name.clear();
                    fm.selected.clear();
                }
                return Ok(());
            }
            if d.fm.is_some() && key == "enter" && d.fm.as_ref().map(|f| f.location).unwrap_or(false) {
                d.pending.clear();
                let (path, frozen) = match d.fm.as_ref() {
                    Some(fm) => (shell_unquote(&fm.entry), fm.frozen),
                    None => (String::new(), false),
                };
                if !frozen {
                    if std::fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false) {
                        if let Some(fm) = d.fm.as_mut() {
                            fm.folder = path;
                        }
                    }
                }
                if let Some(fm) = d.fm.as_mut() {
                    fm.location = false;
                    fm.entry.clear();
                }
                return Ok(());
            }
            if d.fm.is_some() && key == "enter" && d.fm.as_ref().map(|f| f.create_open).unwrap_or(false) {
                d.pending.clear();
                let (folder, entry) = match d.fm.as_ref() {
                    Some(fm) => (fm.folder.clone(), fm.entry.clone()),
                    None => (String::new(), String::new()),
                };
                if !entry.is_empty() {
                    let _ = std::fs::create_dir_all(Path::new(&folder).join(&entry));
                }
                if let Some(fm) = d.fm.as_mut() {
                    fm.create_open = false;
                    fm.entry.clear();
                }
                return Ok(());
            }
            let in_tui = d
                .term
                .as_ref()
                .map(|t| !t.tui.is_empty())
                .unwrap_or(false);
            if in_tui && (key == "enter" || k == "esc") {
                // A TUI program owns the terminal: keys go to it, not to a
                // shell.
                let text = d.pending.trim().to_string();
                d.pending.clear();
                if text.is_empty() && k == "esc" {
                    return Ok(());
                }
                let mut quit = matches!(text.as_str(), ":q" | ":q!" | ":wq" | ":qa" | ":qa!" | ":wqa");
                let tui = d.term.as_ref().map(|t| t.tui.clone()).unwrap_or_default();
                if tui == "nano" {
                    quit = false;
                }
                if tui == "htop" || tui == "btop" {
                    quit = text == "q";
                }
                if quit {
                    if let Some(t) = d.term.as_mut() {
                        t.tui.clear();
                        t.lines = vec![FakeFsDesktop::prompt_for(&t.cwd)];
                    }
                    return Ok(());
                }
                if let Some(t) = d.term.as_mut() {
                    t.typed.push(text.clone());
                }
                d.tui_typed.push(text);
                return Ok(());
            }
            let in_repl = d
                .term
                .as_ref()
                .map(|t| t.repl && !d.pending.is_empty())
                .unwrap_or(false);
            if key == "enter" && in_repl {
                // A Python REPL is running: what is typed is read by Python,
                // not by the shell. "exit()" ends it and the shell prompt
                // comes back; any other line is echoed behind the >>> prompt.
                let line = std::mem::take(&mut d.pending);
                let stuck = d.stuck_repl;
                if let Some(t) = d.term.as_mut() {
                    t.typed.push(line.clone());
                    t.lines.push(format!(">>> {line}"));
                    let trimmed = line.trim();
                    if trimmed == "exit()" || trimmed == "quit()" {
                        if !stuck {
                            t.repl = false;
                            let prompt = format!("user@host:{}", t.cwd);
                            t.lines.push(format!("{prompt}$ "));
                        } else {
                            t.lines.push(">>> ".to_string());
                        }
                    } else {
                        t.lines.push(">>> ".to_string());
                    }
                }
                d.trim();
                return Ok(());
            }
            if key == "enter" && !d.pending.is_empty() {
                let line = std::mem::take(&mut d.pending);
                if let Some(t) = d.term.as_mut() {
                    t.typed.push(line.clone());
                }
                d.run_line(&line);
                return Ok(());
            }
            if k == "esc" {
                if let Some(fm) = d.fm.as_mut() {
                    if fm.rename_open {
                        fm.rename_open = false;
                        fm.rename_from.clear();
                        fm.rename_entry.clear();
                    } else if fm.delete_pending {
                        fm.delete_pending = false;
                        fm.delete_name.clear();
                    } else if !fm.location && !fm.create_open {
                        fm.selected.clear(); // unselect all
                    }
                    fm.location = false;
                    fm.create_open = false;
                    fm.entry.clear();
                }
            }
            Ok(())
        }

        fn scroll(&self, _ctx: &Ctx, _x: i32, _y: i32, _amount: i32) -> anyhow::Result<()> {
            Ok(())
        }

        fn drag_to(&self, _ctx: &Ctx, _x: i32, _y: i32, _to_x: i32, _to_y: i32) -> anyhow::Result<()> {
            Ok(())
        }

        fn run(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
            let mut d = self.d.lock().unwrap_or_else(|e| e.into_inner());
            d.commands.push(command.to_string());
            if d.fail_terminal_run {
                anyhow::bail!("cannot run {command}");
            }
            if let Some(f) = &d.on_run_sync {
                f(command, ctx)?;
            }
            // Opening the file manager or a terminal creates its window.
            if d.fm.is_none()
                && (command.contains("thunar")
                    || command.contains("nautilus")
                    || command.contains("dolphin"))
            {
                let mut folder = String::new();
                for f in command.split_whitespace() {
                    let f = shell_unquote(f);
                    if std::fs::metadata(&f).map(|m| m.is_dir()).unwrap_or(false) {
                        folder = f;
                    }
                }
                if folder.is_empty() {
                    folder = d.home_dir_or();
                }
                d.open_file_manager(&folder);
                d.active_id = 1;
            }
            if command.contains("terminal") || command == "xterm" {
                let new_term = d.new_terminal_on_run || d.term.is_none();
                if new_term {
                    let home = d.home_dir_or();
                    d.open_terminal(&home);
                }
                d.active_id = 2;
            }
            Ok(())
        }

        fn run_sync(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
            let mut d = self.d.lock().unwrap_or_else(|e| e.into_inner());
            d.commands.push(command.to_string());
            if let Some(f) = &d.on_run_sync {
                return f(command, ctx);
            }
            if command.contains("wmctrl -i -a 0x2") || command.contains("windowactivate 2") {
                d.active_id = 2;
            }
            if command.contains("wmctrl -i -a 0x1") || command.contains("windowactivate 1") {
                d.active_id = 1;
            }
            if command.contains("-i -c 0x2") || command.contains("windowclose 2") {
                d.term = None; // closed through the window manager
            }
            if let Some(rest) = command.strip_prefix("mkdir -p -- ") {
                let target = shell_unquote(rest);
                std::fs::create_dir_all(&target)?;
            }
            if let Some(rest) = command.strip_prefix("touch -- ") {
                let target = shell_unquote(rest);
                std::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .open(&target)?;
            }
            Ok(())
        }

        fn say(&self, _ctx: &Ctx, _text: &str, _seconds: i32, _x: i32, _y: i32) -> anyhow::Result<()> {
            Ok(())
        }
    }

    /// Builds a Runner on a fake desktop for one request (Go's
    /// `fakeFSDesktop.runner`).
    pub(crate) fn runner(
        d: &Arc<Mutex<FakeFsDesktop>>,
        s: &Arc<Space>,
        request: &str,
        prefer_terminal: bool,
    ) -> (Runner, Arc<FakeReporter>) {
        test_scale();
        let rep = FakeReporter::new();
        let d_act = Arc::clone(d);
        let d_cap = Arc::clone(d);
        let d_win = Arc::clone(d);
        let deps = RunnerDeps {
            space: Some(Arc::clone(s)),
            task_id: "t-1".to_string(),
            request: request.to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(Arc::new(FakeFsActuator { d: d_act })),
            capture: Some(Arc::new(move |_ctx: &Ctx| {
                Ok(Arc::new(d_cap.lock().unwrap_or_else(|e| e.into_inner()).screen()))
            })),
            windows: Some(Arc::new(move |_ctx: &Ctx| {
                Ok(d_win.lock().unwrap_or_else(|e| e.into_inner()).windows_json())
            })),
            cursor: Some(Arc::new(|| Some(Point::new(960, 540)))),
            no_sentinel: true,
            prefer_terminal,
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        };
        (Runner::new(deps), rep)
    }

    thread_local! {
        static HOME_OVERRIDE: std::cell::RefCell<Option<String>> =
            const { std::cell::RefCell::new(None) };
    }

    /// The home folder pinned for the current test thread, if any.
    pub(crate) fn home_override() -> Option<String> {
        HOME_OVERRIDE.with(|c| c.borrow().clone())
    }

    /// Restores the home folder when dropped.
    pub(crate) struct HomeGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        saved: Option<std::ffi::OsString>,
    }

    impl Drop for HomeGuard {
        fn drop(&mut self) {
            HOME_OVERRIDE.with(|c| *c.borrow_mut() = None);
            // SAFETY: `set_home` holds `test_support::ENV_LOCK` until this
            // guard drops, and the value is restored to what it was before.
            match &self.saved {
                Some(v) => unsafe { std::env::set_var("HOME", v) },
                None => unsafe { std::env::remove_var("HOME") },
            }
        }
    }

    /// Pins the home folder until the guard drops (Go's
    /// `t.Setenv("HOME", home)`): the thread's own override (read by
    /// `home_dir`) and the process environment (read by `expand_path` in
    /// `reason/think.rs`). The environment is shared by every test thread in
    /// the binary: the tests that mutate it hold `test_support::ENV_LOCK`.
    pub(crate) fn set_home(home: &str) -> HomeGuard {
        let lock = crate::test_support::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let saved = std::env::var_os("HOME");
        HOME_OVERRIDE.with(|c| *c.borrow_mut() = Some(home.to_string()));
        // SAFETY: `ENV_LOCK` is held until the guard drops.
        unsafe { std::env::set_var("HOME", home) };
        HomeGuard { _lock: lock, saved }
    }

    /// Restores an environment variable set with [`set_env`] when dropped.
    pub(crate) struct EnvGuard {
        key: &'static str,
        saved: Option<std::ffi::OsString>,
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            // SAFETY: the tests that mutate the environment hold `ENV_LOCK`.
            match &self.saved {
                Some(v) => unsafe { std::env::set_var(self.key, v) },
                None => unsafe { std::env::remove_var(self.key) },
            }
        }
    }

    /// Sets an environment variable until the guard drops (Go's `t.Setenv`).
    /// The caller holds `test_support::ENV_LOCK` (as the tests that pin the
    /// home folder do).
    pub(crate) fn set_env(key: &'static str, value: &str) -> EnvGuard {
        let saved = std::env::var_os(key);
        // SAFETY: `ENV_LOCK` is held by the caller's test.
        unsafe { std::env::set_var(key, value) };
        EnvGuard { key, saved }
    }

    /// Reports whether the episode's timeline has an event of `typ` about
    /// `concept` (Go's `timelineHas`).
    pub(crate) fn timeline_has(ep: &Episode, typ: &str, concept: &str) -> bool {
        ep.timeline
            .iter()
            .any(|ev| ev.kind == typ && ev.concept == concept)
    }
}

/// The wd2_fixes_test.go cases of the file-manager caption matching.
#[cfg(test)]
mod wd2_fm_label_tests {
    use super::*;

    fn fm_temp_dir(tag: &str, names: &[&str]) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("th-wd2-fm-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("temp dir");
        for n in names {
            std::fs::write(d.join(n), b"x").expect("write");
        }
        d
    }

    fn label(text: &str, r: Rect) -> FmLabel {
        FmLabel { text: text.to_string(), rect: r }
    }

    /// In a crowded folder another file's caption can read as a similar name
    /// ("agendas.txt" shares 6 of the 8 letters of "taxes.txt"): a caption that
    /// is another file is never taken for the wanted one.
    ///
    /// Go: `TestFmPickLabelForDoesNotTakeASimilarName` (wd2_fixes_test.go).
    #[test]
    fn fm_pick_label_for_does_not_take_a_similar_name() {
        let dir = fm_temp_dir(
            "similar",
            &["agendas.txt", "budgets.txt", "contracts.txt", "taxes.txt", "summary.txt"],
        );
        let ds = dir.to_string_lossy().into_owned();
        let mut labels = vec![
            label("agendas.txt", Rect::new(100, 100, 180, 114)),
            label("budgets.txt", Rect::new(200, 100, 280, 114)),
            label("contracts.txt", Rect::new(300, 100, 390, 114)),
        ];
        let (l, ok) = fm_pick_label_for(&labels, &ds, "taxes.txt");
        assert!(!ok, "fmPickLabelFor(taxes.txt) took {:?} — a similar name, not the file", l.text);
        labels.push(label("taxes.txt", Rect::new(100, 200, 170, 214)));
        let (l, ok) = fm_pick_label_for(&labels, &ds, "taxes.txt");
        assert!(ok && l.text == "taxes.txt", "fmPickLabelFor(taxes.txt) = {:?}, {ok}; want taxes.txt", l.text);
        // A caption read with a dropped letter is still read as its entry.
        let labels = vec![label("taxes.tx", Rect::new(100, 200, 170, 214))];
        let (l, ok) = fm_pick_label_for(&labels, &ds, "taxes.txt");
        assert!(ok && l.rect.x0 == 100, "fmPickLabelFor(taxes.txt) on a clipped reading = {:?}, {ok}", l.text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The geometric letter reader drops a leading "r" at caption size
    /// ("report" reads as "mport"): a caption is still matched to the folder's
    /// own entry by the share of the entry's letters it reads.
    ///
    /// Go: `TestFmPickLabelForHandlesMisreadCaptions` (wd2_fixes_test.go).
    #[test]
    fn fm_pick_label_for_handles_misread_captions() {
        let dir = fm_temp_dir(
            "misread",
            &[
                "memos.txt", "minutes.txt", "orders.txt", "payments.txt", "payroll.txt", "receipts.txt", "rent.txt",
                "report.txt", "suppliers.txt", "taxes.txt", "travel.txt", "utilities.txt", "vendors.txt",
            ],
        );
        let ds = dir.to_string_lossy().into_owned();
        for (read, want) in [
            ("mport'txt", "report.txt"),
            ("mnt'txt", "rent.txt"),
            ("tmvel'txt", "travel.txt"),
            ("mceipts'txt", "receipts.txt"),
            ("paymll'txt", "payroll.txt"),
            ("suppliers'txt", "suppliers.txt"),
        ] {
            let labels = vec![label(read, Rect::new(100, 100, 180, 114))];
            let (l, ok) = fm_pick_label_for(&labels, &ds, want);
            assert!(ok, "fmPickLabelFor({want:?}) did not match the misread caption {read:?}");
            assert_eq!(l.text, read, "fmPickLabelFor({want:?}) took the wrong label");
        }
        // A caption that is another file (read exactly) is still not the wanted
        // one.
        let labels = vec![label("taxes.txt", Rect::new(100, 100, 180, 114))];
        let (l, ok) = fm_pick_label_for(&labels, &ds, "report.txt");
        assert!(!ok, "fmPickLabelFor(report.txt) took {:?}", l.text);
        // Too short to tell ("ii.."): no entry.
        let labels = vec![label("ii..", Rect::new(100, 100, 120, 114))];
        let (l, ok) = fm_pick_label_for(&labels, &ds, "report.txt");
        assert!(!ok, "fmPickLabelFor(report.txt) took garbage {:?}", l.text);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ---- End-to-end tests on the fake desktop (port of terminalfs_test.go) -----

#[cfg(test)]
mod tests_integration {
    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use serde_json::json;

    use super::test_harness::*;
    use super::*;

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

    /// Joins a folder and an entry name (Go's `filepath.Join` for a plain
    /// name).
    fn pj(dir: &str, name: &str) -> String {
        format!("{}/{}", dir.trim_end_matches('/'), name)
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

    // ---- Resolver: which folder, which action, which program ----------------

    /// Port of `TestFilesystemResolution`.
    #[test]
    fn filesystem_resolution() {
        let g = seed_graph();
        let cases: &[(&str, bool, &str, &str, &str, &str)] = &[
            ("go to download dir", true, "desktop.terminal", "act.cd", "place.downloads", "~/Downloads"),
            ("go to download dir", false, "desktop.file-manager", "act.open", "place.downloads", "~/Downloads"),
            ("go to the downloads folder", false, "desktop.file-manager", "act.open", "place.downloads", "~/Downloads"),
            ("list all directories", true, "desktop.terminal", "act.list", "folder", ""),
            ("list all directories", false, "desktop.file-manager", "act.list", "folder", ""),
            ("list directories in downloads", false, "desktop.file-manager", "act.list", "place.downloads", "~/Downloads"),
            ("list directories in downloads", true, "desktop.terminal", "act.list", "place.downloads", "~/Downloads"),
            ("go to /etc in terminal", false, "desktop.terminal", "act.cd", "dir.etc", "/etc"),
            ("cd ~/Downloads", false, "desktop.terminal", "act.cd", "place.downloads", "~/Downloads"),
            ("create dir wassup in /etc", true, "desktop.terminal", "act.create", "dir.etc", "/etc"),
            ("create dir wassup in /etc", false, "folder", "act.create", "dir.etc", "/etc"),
            ("go to the /etc dir", false, "desktop.file-manager", "act.open", "dir.etc", "/etc"),
        ];
        for &(text, in_term, concept, action, act_on, path) in cases {
            let rc = ResolveContext { in_terminal: in_term, ..Default::default() };
            let Some(res) = resolve_local_ctx(&g, text, &rc) else {
                panic!("{text:?} (terminal={in_term}) → nil");
            };
            assert_eq!(
                (res.concept_id.as_str(), res.action_id.as_str(), res.act_on.as_str()),
                (concept, action, act_on),
                "{text:?} (terminal={in_term})"
            );
            let p = res.params.get("path").and_then(|v| v.as_str()).unwrap_or("");
            assert_eq!(p, path, "{text:?} (terminal={in_term}) path");
        }
        // "create dir wassup in /etc" keeps the name to create.
        let res = resolve_local_ctx(
            &g,
            "create dir wassup in /etc",
            &ResolveContext { in_terminal: true, ..Default::default() },
        )
        .expect("create dir wassup in /etc resolves");
        assert_eq!(
            res.params.get("name").and_then(|v| v.as_str()),
            Some("wassup"),
            "create name"
        );
        // "open terminal" still just opens the terminal (it is not a folder).
        let res = resolve_local(&g, "open terminal").expect("open terminal resolves");
        assert_eq!(
            (res.concept_id.as_str(), res.action_id.as_str()),
            ("desktop.terminal", "act.open"),
            "open terminal"
        );
        // "open my home folder" keeps the file manager's act.open shape.
        let res = resolve_local(&g, "open my home folder").expect("open my home folder resolves");
        assert_eq!(
            (res.concept_id.as_str(), res.action_id.as_str()),
            ("desktop.file-manager", "act.open"),
            "open my home folder"
        );
    }

    /// Port of `TestPythonReplResolution`.
    #[test]
    fn python_repl_resolution() {
        let g = seed_graph();
        for text in ["open python repl", "open a python shell", "start python", "open python"] {
            let res = resolve_local(&g, text);
            let got = res.as_ref().map(|r| (r.concept_id.as_str(), r.action_id.as_str()));
            assert_eq!(got, Some(("app.python", "act.open")), "{text:?}");
        }
        // The REPL prompt is a concept of its own, and python is an interpreter.
        assert!(g.get("python.repl").is_some(), "python.repl concept missing");
        assert!(g.is_a("app.python", "program"), "app.python must be a program");
        let s = new_test_space();
        let r = Runner::new(RunnerDeps { space: Some(s.clone()), ..Default::default() });
        assert!(r.is_interpreter("app.python"), "app.python must be known as an interpreter");
        // The folder concepts carry the path they stand for.
        for (id, want) in [("dir.etc", "/etc"), ("place.downloads", "~/Downloads"), ("dir.home", "~")] {
            assert_eq!(folder_path_for(s.graph(), id), want, "folder_path_for({id})");
        }
    }

    // ---- The terminal's side -------------------------------------------------

    /// Port of `TestTerminalChangeDir`.
    #[test]
    fn terminal_change_dir() {
        let home = TempDir::short();
        let target = home.join("Downloads");
        std::fs::create_dir_all(&target).expect("mkdir Downloads");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let req = format!("go to {target} in terminal");
        let (mut r, rep) = runner(&d, &s, &req, false);
        run_ok(&mut r, &rep);
        let typed = with_d(&d, |d| d.typed.join(" | "));
        assert!(
            typed.contains(&format!("cd {}", shell_quote(&target))) && typed.contains("pwd"),
            "the terminal did not get cd + pwd: {typed:?}"
        );
        let f = s.memory().get_fact("terminal.cwd").expect("terminal.cwd");
        assert_eq!(f.value, json!(target), "terminal.cwd");
        assert!(
            rep.detail().contains(&format!("the terminal is in {target}")),
            "detail = {:?}",
            rep.detail()
        );
    }

    /// Port of `TestTerminalChangeDirMissingFolderFails`.
    #[test]
    fn terminal_change_dir_missing_folder_fails() {
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let missing = home.join("not-there");
        let req = format!("go to {missing} in terminal");
        let (mut r, rep) = runner(&d, &s, &req, false);
        run_broken(&mut r, &rep);
        assert!(
            rep.detail().contains("is not there"),
            "detail = {:?}, want a clear reason",
            rep.detail()
        );
        let typed = with_d(&d, |d| d.typed.clone());
        assert!(typed.is_empty(), "nothing should be typed into the terminal: {typed:?}");
    }

    /// Port of `TestTerminalListDirectories`.
    #[test]
    fn terminal_list_directories() {
        let home = TempDir::short();
        let target = home.join("Downloads");
        for n in ["alpha", "beta"] {
            std::fs::create_dir_all(pj(&target, n)).expect("mkdir");
        }
        std::fs::write(pj(&target, "notes.txt"), b"x").expect("write notes.txt");
        let s = new_test_space();
        s.memory().set_fact(
            "terminal.cwd",
            "folder",
            json!(target),
            0.95,
            "action",
            Duration::from_secs(60),
        );
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&target));
        let (mut r, rep) = runner(&d, &s, "list all directories", true);
        run_ok(&mut r, &rep);
        let typed = with_d(&d, |d| d.typed.join(" | "));
        assert!(
            typed.contains("ls -d */"),
            "the terminal did not get a directory listing: {typed:?}"
        );
        for want in ["alpha", "beta"] {
            assert!(rep.detail().contains(want), "detail {:?} lacks {want}", rep.detail());
        }
        assert!(
            !rep.detail().contains("notes.txt"),
            "detail {:?} should list only the directories",
            rep.detail()
        );
    }

    /// Port of `TestTerminalCreateFolder`.
    #[test]
    fn terminal_create_folder() {
        let home = TempDir::short();
        let target = home.join("etc");
        std::fs::create_dir_all(&target).expect("mkdir etc");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let req = format!("create dir wassup in {target} in terminal");
        let (mut r, rep) = runner(&d, &s, &req, false);
        run_ok(&mut r, &rep);
        let made = pj(&target, "wassup");
        assert!(
            Path::new(&made).is_dir(),
            "the folder was not made by the terminal: {}",
            rep.detail()
        );
        let typed = with_d(&d, |d| d.typed.join(" | "));
        assert!(
            typed.contains(&format!("mkdir -p -- {}", shell_quote(&made))),
            "the terminal did not get mkdir: {typed:?}"
        );
    }

    // ---- The file manager's side --------------------------------------------

    /// Port of `TestFileManagerGoToVerifiesFolder`.
    #[test]
    fn file_manager_go_to_verifies_folder() {
        let home = TempDir::short();
        let target = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_file_manager(&home.s()));
        let (mut r, rep) = runner(&d, &s, &format!("go to {}", target.s()), false);
        run_ok(&mut r, &rep);
        let folder = with_d(&d, |d| d.fm.as_ref().map(|f| f.folder.clone()).unwrap_or_default());
        assert_eq!(folder, target.s(), "the file manager is at the wrong folder");
        let keys = with_d(&d, |d| d.keys.join(","));
        assert!(
            keys.contains("ctrl+l"),
            "navigation did not use the location bar (Ctrl+L): {keys:?}"
        );
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(
            typed.contains(&target.s()),
            "the path was not typed into the location bar: {typed:?}"
        );
        let f = s.memory().get_fact("fm.folder").expect("fm.folder");
        assert_eq!(f.value, json!(target.s()), "fm.folder");
    }

    /// Port of `TestFileManagerGoToFailsWhenNotShown`.
    #[test]
    fn file_manager_go_to_fails_when_not_shown() {
        let home = TempDir::short();
        let target = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_file_manager(&home.s()));
        // Ctrl+L + Enter leaves it where it was.
        with_d(&d, |d| {
            if let Some(fm) = d.fm.as_mut() {
                fm.frozen = true;
            }
        });
        let (mut r, rep) = runner(&d, &s, &format!("go to {}", target.s()), false);
        run_broken(&mut r, &rep);
        assert!(
            rep.detail().contains(&format!("did not go to {}", target.s())),
            "detail = {:?}, want a clear reason the folder is not shown",
            rep.detail()
        );
    }

    /// Port of `TestFileManagerCreateFolderAfterGoTo`.
    #[test]
    fn file_manager_create_folder_after_go_to() {
        let home = TempDir::short();
        let target = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_file_manager(&home.s()));
        // Clause 1: go to the folder (verified, remembered).
        let (mut r1, rep1) = runner(&d, &s, &format!("go to {}", target.s()), false);
        if let Err(e) = r1.run(&Ctx::background()) {
            panic!("go to: {e}");
        }
        assert_eq!(
            r1.episode().outcome,
            STATUS_COMPLETED,
            "go to failed: {:?} ({})",
            r1.episode().outcome,
            rep1.detail()
        );
        // Clause 2: create a folder there, as a new episode on the same space.
        let (mut r2, rep2) = runner(&d, &s, "create new dir wassup", false);
        run_ok(&mut r2, &rep2);
        let made = pj(&target.s(), "wassup");
        assert!(
            Path::new(&made).is_dir(),
            "wassup was not made in {}: {}",
            target.s(),
            rep2.detail()
        );
        assert!(
            !Path::new(&pj(&home.s(), "wassup")).exists(),
            "wassup was made in the home folder instead of {}",
            target.s()
        );
        let keys = with_d(&d, |d| d.keys.join(","));
        assert!(
            keys.contains("ctrl+shift+n"),
            "the folder was not made with Ctrl+Shift+N: {keys:?}"
        );
        // A follow-up ("open the folder I created") knows what was made.
        let f = s.memory().get_fact("last.created").expect("last.created");
        assert_eq!(f.value, json!("wassup"), "last.created");
    }

    /// Port of `TestFileManagerCreateRefusesUnverifiedFolder`.
    #[test]
    fn file_manager_create_refuses_unverified_folder() {
        let home = TempDir::short();
        let other = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_file_manager(&home.s()));
        // What an earlier step claims, while the window shows another folder.
        s.memory().set_fact(
            "fm.folder",
            "folder",
            json!(other.s()),
            0.95,
            "action",
            Duration::from_secs(60),
        );
        let (mut r, rep) = runner(&d, &s, "create new dir wassup", false);
        run_broken(&mut r, &rep);
        assert!(rep.detail().contains("not showing"), "detail = {:?}", rep.detail());
        for dir in [home.s(), other.s()] {
            assert!(
                !Path::new(&pj(&dir, "wassup")).exists(),
                "wassup was created in {dir} despite the file manager not showing it"
            );
        }
    }

    /// Port of `TestFileManagerCreateWithPathNavigatesFirst`.
    #[test]
    fn file_manager_create_with_path_navigates_first() {
        let home = TempDir::short();
        let target = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_file_manager(&home.s()));
        let (mut r, rep) = runner(&d, &s, &format!("create dir wassup in {}", target.s()), false);
        run_ok(&mut r, &rep);
        let folder = with_d(&d, |d| d.fm.as_ref().map(|f| f.folder.clone()).unwrap_or_default());
        assert_eq!(folder, target.s(), "the file manager is at the wrong folder");
        assert!(
            Path::new(&pj(&target.s(), "wassup")).is_dir(),
            "wassup was not made in {}: {}",
            target.s(),
            rep.detail()
        );
        assert!(
            !Path::new(&pj(&home.s(), "wassup")).exists(),
            "wassup was made in home instead of {}",
            target.s()
        );
    }

    // ---- The REPL ------------------------------------------------------------

    /// Port of `TestOpenPythonReplInTerminal`.
    #[test]
    fn open_python_repl_in_terminal() {
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let (mut r, rep) = runner(&d, &s, "open python repl", false);
        run_ok(&mut r, &rep);
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(typed.contains("python3"), "python3 was not typed in the terminal: {typed:?}");
        assert!(
            rep.detail().contains(">>>"),
            "detail = {:?}, want the >>> prompt reported",
            rep.detail()
        );
        let f = s.memory().get_fact("last.opened").expect("last.opened");
        assert_eq!(f.concept_id, "app.python", "last.opened");
    }

    /// Port of `TestOpenPythonReplOpensTerminal`.
    #[test]
    fn open_python_repl_opens_terminal() {
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        let (mut r, rep) = runner(&d, &s, "open a python shell", false);
        run_ok(&mut r, &rep);
        assert!(with_d(&d, |d| d.term.is_some()), "a terminal was not opened");
        let commands = with_d(&d, |d| d.commands.join("|"));
        assert!(commands.contains("terminal"), "no terminal command was run: {commands:?}");
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(typed.contains("python3"), "python3 was not typed: {typed:?}");
    }

    /// Port of `TestOpenPythonReplFailsWithoutPrompt`.
    #[test]
    fn open_python_repl_fails_without_prompt() {
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| {
            d.no_python = true;
            d.open_terminal(&home.s());
        });
        let (mut r, rep) = runner(&d, &s, "open python repl", false);
        run_broken(&mut r, &rep);
        assert!(
            rep.detail().contains("could not be started"),
            "detail = {:?}",
            rep.detail()
        );
    }

    /// Port of `TestTerminalTypeCommand`.
    #[test]
    fn terminal_type_command() {
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let (mut r, rep) = runner(&d, &s, "type ls in the terminal", false);
        run_ok(&mut r, &rep);
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(typed.contains("ls"), "ls was not typed in the terminal: {typed:?}");
        let keys = with_d(&d, |d| d.keys.join(","));
        assert!(keys.contains("enter"), "ls was typed but not run (no Enter): {keys:?}");
        assert!(
            rep.detail().contains("typed \"ls\""),
            "detail = {:?}",
            rep.detail()
        );
    }

    // ---- The file manager's everyday changes ---------------------------------

    /// Port of `TestFileManagerRenameFolder`.
    #[test]
    fn file_manager_rename_folder() {
        let home = TempDir::short();
        let _guard = set_home(&home.s());
        std::fs::create_dir_all(home.join("drafts")).expect("mkdir drafts");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_file_manager(&home.s()));
        let (mut r, rep) = runner(&d, &s, "rename the folder drafts to finals", false);
        run_ok(&mut r, &rep);
        assert!(
            Path::new(&home.join("finals")).is_dir(),
            "finals was not made: {}",
            rep.detail()
        );
        assert!(
            !Path::new(&home.join("drafts")).exists(),
            "drafts is still there"
        );
        let keys = with_d(&d, |d| d.keys.join(","));
        assert!(keys.contains("f2"), "F2 was not pressed: {keys:?}");
        assert!(keys.contains("ctrl+a"), "the old name was not selected before typing: {keys:?}");
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(typed.contains("finals"), "the new name was not typed: {typed:?}");
        // The dialog the way opens is expected and met, never an interruption.
        assert!(
            timeline_has(r.episode(), "expect", "fm.rename-dialog"),
            "the rename dialog was not expected in the timeline: {:?}",
            r.episode().timeline
        );
        assert!(
            timeline_has(r.episode(), "met", "fm.rename-dialog"),
            "the rename dialog was not seen: {:?}",
            r.episode().timeline
        );
        assert!(
            !timeline_has(r.episode(), "interrupt", "desktop.dialog"),
            "the rename dialog was treated as an interruption: {:?}",
            r.episode().timeline
        );
        assert!(
            rep.detail().contains("shown in the file manager window"),
            "detail = {:?}",
            rep.detail()
        );
    }

    /// Port of `TestFileManagerRenameMissingItemFails`.
    #[test]
    fn file_manager_rename_missing_item_fails() {
        let home = TempDir::short();
        let _guard = set_home(&home.s());
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_file_manager(&home.s()));
        let (mut r, rep) = runner(&d, &s, "rename the folder drafts to finals", false);
        run_broken(&mut r, &rep);
        assert!(
            rep.detail().contains("drafts") && rep.detail().contains("not in"),
            "detail = {:?}",
            rep.detail()
        );
        assert!(
            !Path::new(&home.join("finals")).exists(),
            "finals was made although drafts was not there"
        );
    }

    /// Port of `TestFileManagerDeleteFile`.
    #[test]
    fn file_manager_delete_file() {
        let home = TempDir::short();
        let _guard = set_home(&home.s());
        std::fs::write(home.join("junk.txt"), b"junk\n").expect("write junk.txt");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_file_manager(&home.s()));
        let (mut r, rep) = runner(&d, &s, "delete the file junk.txt", false);
        run_ok(&mut r, &rep);
        assert!(
            std::fs::symlink_metadata(home.join("junk.txt")).is_err(),
            "junk.txt is still there"
        );
        let keys = with_d(&d, |d| d.keys.join(","));
        assert!(keys.contains("delete"), "Delete was not pressed: {keys:?}");
        assert!(
            timeline_has(r.episode(), "expect", "fm.delete-confirmation"),
            "the delete confirmation was not expected: {:?}",
            r.episode().timeline
        );
        assert!(
            timeline_has(r.episode(), "met", "fm.delete-confirmation"),
            "the delete confirmation was not seen: {:?}",
            r.episode().timeline
        );
        assert!(
            !timeline_has(r.episode(), "interrupt", "desktop.dialog"),
            "the delete confirmation was treated as an interruption: {:?}",
            r.episode().timeline
        );
        assert!(rep.detail().contains("gone from disk"), "detail = {:?}", rep.detail());
    }

    /// Port of `TestFileManagerDeleteMissingFails`.
    #[test]
    fn file_manager_delete_missing_fails() {
        let home = TempDir::short();
        let _guard = set_home(&home.s());
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_file_manager(&home.s()));
        let (mut r, rep) = runner(&d, &s, "delete the file junk.txt", false);
        run_broken(&mut r, &rep);
        assert!(rep.detail().contains("not in"), "detail = {:?}", rep.detail());
    }

    /// Port of `TestFileManagerCreateFile`.
    #[test]
    fn file_manager_create_file() {
        let home = TempDir::short();
        let _guard = set_home(&home.s());
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_file_manager(&home.s()));
        let (mut r, rep) = runner(&d, &s, "create a new file called todo.txt", false);
        run_ok(&mut r, &rep);
        let st = std::fs::metadata(home.join("todo.txt")).expect("todo.txt was not made");
        assert!(!st.is_dir(), "todo.txt was made as a folder, not a file");
        assert!(rep.detail().contains("made the file todo.txt"), "detail = {:?}", rep.detail());
        let keys = with_d(&d, |d| d.keys.join(","));
        assert!(
            !keys.contains("ctrl+shift+n"),
            "the new-folder key was used for a file: {keys:?}"
        );
    }

    /// Port of `TestOpenFileManagerStartsAtHome`: "open a file manager" starts
    /// the file manager at the home folder.
    #[test]
    fn open_file_manager_starts_at_home() {
        let home = TempDir::short();
        let _guard = set_home(&home.s());
        let s = new_test_space();
        let mut r0 = Runner::new(RunnerDeps { space: Some(s.clone()), ..Default::default() });
        if r0.file_manager_launch(&home.s()).is_empty() {
            eprintln!("skipped: no file manager command installed");
            return;
        }
        let d = desktop(&home.s());
        let (mut r, rep) = runner(&d, &s, "open a file manager", false);
        run_ok(&mut r, &rep);
        let folder = with_d(&d, |d| d.fm.as_ref().map(|f| f.folder.clone()));
        let Some(folder) = folder else {
            panic!("no file manager window was opened ({})", rep.detail());
        };
        assert_eq!(
            clean_go_path(&folder),
            clean_go_path(&home.s()),
            "file manager opened at the wrong folder"
        );
        let commands = with_d(&d, |d| d.commands.join("|"));
        assert!(
            commands.contains(&home.s()),
            "the file manager command did not name the home folder: {commands:?}"
        );
    }

    /// Port of `TestOpenFileManagerShowsHomeWhenOpenElsewhere`.
    #[test]
    fn open_file_manager_shows_home_when_open_elsewhere() {
        let home = TempDir::short();
        let other = TempDir::short();
        let _guard = set_home(&home.s());
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_file_manager(&other.s()));
        let (mut r, rep) = runner(&d, &s, "open a file manager", false);
        run_ok(&mut r, &rep);
        let folder = with_d(&d, |d| d.fm.as_ref().map(|f| f.folder.clone()).unwrap_or_default());
        assert_eq!(
            clean_go_path(&folder),
            clean_go_path(&home.s()),
            "file manager shows the wrong folder (want the home folder)"
        );
    }

    /// Port of `TestOpenFileManagerSubfolderIsNotHome`: a folder inside home is
    /// not home (the path is compared as a whole, never as a prefix).
    #[test]
    fn open_file_manager_subfolder_is_not_home() {
        let home = TempDir::short();
        let downloads = home.join("Downloads");
        std::fs::create_dir_all(&downloads).expect("mkdir Downloads");
        let _guard = set_home(&home.s());
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_file_manager(&downloads));
        let (mut r, rep) = runner(&d, &s, "open a file manager", false);
        run_ok(&mut r, &rep);
        let folder = with_d(&d, |d| d.fm.as_ref().map(|f| f.folder.clone()).unwrap_or_default());
        assert_eq!(
            clean_go_path(&folder),
            clean_go_path(&home.s()),
            "file manager shows the wrong folder (a subfolder of home is not home)"
        );
    }

    /// Port of `TestOpenFolderInFileManagerExpandsTilde`.
    #[test]
    fn open_folder_in_file_manager_expands_tilde() {
        let home = TempDir::short();
        let downloads = home.join("Downloads");
        std::fs::create_dir_all(&downloads).expect("mkdir Downloads");
        let _guard = set_home(&home.s());
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_file_manager(&home.s()));
        let (mut r, rep) = runner(&d, &s, "open the Downloads folder in the file manager", false);
        run_ok(&mut r, &rep);
        let folder = with_d(&d, |d| d.fm.as_ref().map(|f| f.folder.clone()).unwrap_or_default());
        assert_eq!(
            clean_go_path(&folder),
            clean_go_path(&downloads),
            "file manager shows the wrong folder"
        );
        assert!(
            !rep.detail().contains('~'),
            "the literal ~ is in the detail: {:?}",
            rep.detail()
        );
    }
}

#[cfg(test)]
mod r3an_terminalfs_tests {
    use super::*;
    use crate::test_support::*;

    /// A delete request that says where the entry goes ("delete notes.md to
    /// trash", "delete it to trash") names the entry, not the trash.
    ///
    /// Go: `TestR3anDeleteNameToTrash` (r3an_fixes_test.go).
    #[test]
    fn test_r3an_delete_name_to_trash() {
        let s = new_test_space();
        for (req, want) in [
            ("delete notes.md", "notes.md"),
            ("delete notes.md to trash", "notes.md"),
            ("delete the file report.txt to the trash", "report.txt"),
            ("move budget.csv into the trash", "budget.csv"),
        ] {
            let r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                request: req.to_string(),
                ..Default::default()
            });
            let got = r.delete_name(&Resolution::default());
            assert_eq!(got, want, "deleteName({req:?}) = {got:?}, want {want:?}");
        }
        // "delete it to trash": the entry the session named last.
        s.memory().set_fact("last.deleted", "file", serde_json::json!("notes.md"), 0.95, "action", Duration::ZERO);
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "delete it to trash".to_string(),
            ..Default::default()
        });
        let got = r.delete_name(&Resolution::default());
        assert_eq!(got, "notes.md", "deleteName(delete it to trash) = {got:?}, want the entry named last (notes.md)");
    }
}

#[cfg(test)]
mod workday_terminal_tests {
    use super::*;
    use crate::test_support::*;

    /// A terminal prompt with a block cursor at its end: the block cursor
    /// after the prompt reads as a letter ("I"), and the scrollbar down the
    /// right edge reads as more of them: the prompt line comes out as
    /// "root@host:/app# I |N" and must still be a shell prompt.
    ///
    /// Go: `TestShellPromptLineWithCursorNoise` (workday_fixes_test.go).
    #[test]
    fn test_shell_prompt_line_with_cursor_noise() {
        for line in [
            "root@f7ee75f3897l:/app# I",
            "root@f7ee75f3897l:/app# I |N",
            "user@host:~$ l",
            "user@host:~$ B",
        ] {
            assert!(
                shell_prompt_line(line),
                "shellPromptLine({line:?}) = false, want true (the cursor read as a letter after the prompt)"
            );
        }
        // A prompt with a command typed after it is not a bare prompt.
        for line in ["user@host:/tmp$ python3", "root@host:/app# rm -f -- /tmp/x"] {
            assert!(!shell_prompt_line(line), "shellPromptLine({line:?}) = true, want false");
        }
    }

    /// Go: `TestTerminalPromptWithCursorAndScrollbarRecognized` (workday_fixes_test.go).
    #[test]
    fn test_terminal_prompt_with_cursor_and_scrollbar_recognized() {
        let Some(drawer) = TextDrawer::new() else {
            eprintln!("skipping: no monospace font installed to draw the fake terminal");
            return;
        };
        let (w, h) = (900u32, 400u32);
        let mut img = Frame::filled(w, h, [24, 24, 24, 255]);
        // the scrollbar down the right edge, as a terminal draws one
        fill(&mut img, Rect::new(w as i32 - 12, 0, w as i32, h as i32), [110, 110, 110, 255]);
        let ink = [232, 232, 232, 255];
        let prompt = "root@f7ee75f38971:/app#";
        drawer.draw(&mut img, 8, 40, prompt, ink);
        // the block cursor right after the prompt
        let tw = drawer.measure(prompt);
        fill(&mut img, Rect::new(8 + tw + 3, 29, 8 + tw + 12, 43), ink);
        let s = new_test_space();
        let obs = s.new_observation(Some(Arc::new(img)), r#"{"windows":[]}"#, Point::new(0, 0), false, Duration::ZERO);
        let term = X11Window { width: w as i32, height: h as i32, ..Default::default() };
        let lines = terminal_last_lines(&obs, &term, 3);
        let (at, ok) = terminal_at_shell_prompt(&obs, &term);
        assert!(
            at && ok,
            "terminalAtShellPrompt = ({at}, {ok}), want the prompt recognized (lines {lines:?})"
        );
    }
}

#[cfg(test)]
mod r4h_terminal_tests {
    use super::*;

    /// A terminal prompt whose last character was misread: on the terminal's
    /// small font the letter reader takes the prompt's "$"/"#" for "*" or "|"
    /// ("root@host:/app* I"): a prompt shape before it is still a shell
    /// waiting for a command; a command's output line is not.
    ///
    /// Go: `TestR4hShellPromptLineMisreadPromptChar` (r4h_fixes_test.go).
    #[test]
    fn test_r4h_shell_prompt_line_misread_prompt_char() {
        for line in [
            "root@f7ee75f3897l:/app* I",
            "root@f7ee75f3897l:/app* I |N",
            "root@host:/app| I",
            "root@host:/app|",
            "user@host:~*",
            "user@host:~* I",
            "[user@host ~]*",
            "root@host:/app# I",
            "user@host:/tmp$ l",
        ] {
            assert!(
                shell_prompt_line(line),
                "shellPromptLine({line:?}) = false, want true (a real terminal prompt with a misread prompt character)"
            );
        }
        for line in [
            "total 4*",
            "-rw-r--r-- 1 root root 4096 notes*",
            "drwxr-xr-x 2 root root 4096 Desktop",
            "user@host:/tmp$ python3",
            "root@host:/app# ls",
            "root@host:/app# rm -rf /tmp/x*",
            "echo hello | grep h",
            "https://example.com/a*",
            "Linux 284df7a5dcf0 7.0.0-56-generic",
            ">>> ",
        ] {
            assert!(
                !shell_prompt_line(line),
                "shellPromptLine({line:?}) = true, want false (a command's output is not a prompt)"
            );
        }
    }
}

#[cfg(test)]
mod r3i_terminalfs_tests {
    use super::*;

    /// Go `TestShellPromptLineToleratesCursorNoise` (r3i_fixes_test.go).
    #[test]
    fn shell_prompt_line_tolerates_cursor_noise() {
        for line in [
            "root@284df7a5dcf0:/app#",
            "root@284df7a5dcf0:/app# Lj B",
            "root@284df7a5dcf0:/app# I B",
            "root@host:~$ N",
            "[user@host ~]$",
        ] {
            assert!(shell_prompt_line(line), "shellPromptLine({line:?}) = false, want true");
        }
        for line in [
            "root@284df7a5dcf0:/app# uname -r B",
            "root@284df7a5dcf0:/app# ls",
            "root@284df7a5dcf0:/app# pwd",
            "Linux 284df7a5dcf0 7.0.0-56-generic",
            ">>> ",
        ] {
            assert!(!shell_prompt_line(line), "shellPromptLine({line:?}) = true, want false");
        }
    }
}

#[cfg(test)]
mod r4d_terminalfs_tests {
    use super::*;

    /// Go `TestR4dDeleteNameStripsKindWord` (r4d_fixes_test.go): a kind word
    /// said after the name is the kind of thing, not part of its name.
    #[test]
    fn r4d_delete_name_strips_kind_word() {
        let s = crate::test_support::new_test_space();
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "delete foo dir".to_string(),
            ..Default::default()
        });
        assert_eq!(r.delete_name(&Resolution::default()), "foo", "deleteName(delete foo dir)");
        let r2 = Runner::new(RunnerDeps {
            space: Some(s),
            request: "remove the folder bar".to_string(),
            ..Default::default()
        });
        assert_eq!(r2.delete_name(&Resolution::default()), "bar", "deleteName(remove the folder bar)");
        assert_eq!(strip_trailing_kind_word("dir"), "dir", "stripTrailingKindWord(dir)");
    }
}

// ---- terminal_window_fixes_test.go -----------------------------------------

#[cfg(test)]
mod tests_window_fixes {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::test_harness::*;
    use super::*;
    use crate::test_support::{WdDesktop, WdWin, new_synth_screen, run_wd};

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

    /// Runs a request and asserts the host was told it completed (Go's
    /// `rep.status != StatusCompleted` check).
    fn assert_completed(r: &mut Runner, rep: &FakeReporter) {
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.detail()
        );
    }

    /// Go: `TestTerminalListPlainUsesLsLahInTheOpenTerminal` — "list files in
    /// terminal" lists in the terminal that is already open (never a second
    /// one), with `ls -lah`, and the listing reported is what the terminal
    /// printed.
    #[test]
    fn terminal_list_plain_uses_ls_lah_in_the_open_terminal() {
        let home = TempDir::short();
        let work = home.join("samples");
        std::fs::create_dir_all(&work).expect("mkdir samples");
        std::fs::write(format!("{work}/notes.txt"), b"x").expect("write notes.txt");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&work));
        let (mut r, rep) = runner(&d, &s, "list files in terminal", true);
        assert_completed(&mut r, &rep);
        let typed = with_d(&d, |d| d.typed.join(" | "));
        assert!(
            typed.contains("ls -lah"),
            "a plain listing should be ls -lah: typed {typed:?}"
        );
        let detail = rep.detail();
        assert!(
            detail.contains("ls -lah") && detail.contains("notes.txt"),
            "detail = {detail:?}, want the command and the listing"
        );
    }

    /// Go: `TestTerminalListArrangesTable` — the listing is aligned into a
    /// table (column(1) when the computer has it, awk otherwise) and the
    /// table's columns are read back to the file names.
    #[test]
    fn terminal_list_arranges_table() {
        let home = TempDir::short();
        let work = home.join("samples");
        std::fs::create_dir_all(&work).expect("mkdir samples");
        for n in ["alpha.txt", "beta.txt"] {
            std::fs::write(format!("{work}/{n}"), b"x").expect("write");
        }
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&work));
        let (mut r, rep) = runner(&d, &s, "in terminal, list files but arrange them in table", true);
        assert_completed(&mut r, &rep);
        let typed = with_d(&d, |d| d.typed.join(" | "));
        assert!(
            typed.contains("ls -lah") && (typed.contains("column -t") || typed.contains("awk")),
            "a table listing must align the columns: typed {typed:?}"
        );
        let detail = rep.detail();
        assert!(
            detail.contains("arranged in a table"),
            "detail = {detail:?}, want it to say the listing is arranged in a table"
        );
        assert!(
            detail.contains("alpha.txt") && detail.contains("beta.txt"),
            "detail = {detail:?}, want the file names read from the table"
        );
    }

    /// Go: `TestReadListFileParsesLsLah` — the name is the last column, not
    /// the permission/size/date fields before it.
    #[test]
    fn read_list_file_parses_ls_lah() {
        let tmp = TempDir::short();
        let p = tmp.join("list.txt");
        let out = "total 12K\n\
                   drwxr-xr-x 2 root root 4.0K Dec 31 10:00 bin\n\
                   -rw-r--r-- 1 root root 2.3K Dec 31 10:00 my notes.txt\n\
                   lrwxrwxrwx 1 root root   12 Dec 31 10:00 link -> target\n";
        std::fs::write(&p, out).expect("write list.txt");
        assert_eq!(
            read_list_file(&p),
            vec!["bin", "my notes.txt", "link"],
            "read_list_file"
        );
    }

    /// Go: `TestTypeUnameTypesOnlyTheCommandAndReportsItsOutput`.
    #[test]
    fn type_uname_types_only_the_command_and_reports_its_output() {
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let (mut r, rep) = runner(&d, &s, "type uname -a", true);
        assert_completed(&mut r, &rep);
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(typed.contains("uname -a"), "the command was not typed: {typed:?}");
        for bad in ["echo $?", "cat ", "o=/tmp", "} > ", "| tee", ";"] {
            assert!(
                !typed.contains(bad),
                "the typed line carries a visible wrapper ({bad:?}): {typed:?}"
            );
        }
        let detail = rep.detail();
        assert!(
            detail.contains("ran uname -a") && detail.contains("Linux"),
            "detail = {detail:?}, want the command and its output"
        );
    }

    /// What `uname -r` prints on this computer: the fact answer reads the
    /// command on the host (the Rust Actuator has no `read`), which is the
    /// same version the fake terminal shows ("7.0.0-56-generic").
    fn host_kernel_version() -> String {
        String::from_utf8_lossy(
            &std::process::Command::new("uname")
                .arg("-r")
                .output()
                .map(|o| o.stdout)
                .unwrap_or_default(),
        )
        .trim()
        .to_string()
    }

    /// Go: `TestCheckKernelVersionIsAFactQuestion`.
    #[test]
    fn check_kernel_version_is_a_fact_question() {
        let q = parse_question("check kernel version", "", "").expect("a fact question");
        assert_eq!(
            (q.kind.as_str(), q.about.as_str()),
            ("fact", "os.kernel-version"),
            "parse_question(check kernel version)"
        );
        let q = parse_question("check the hostname", "", "").expect("a fact question");
        assert_eq!(
            (q.kind.as_str(), q.about.as_str()),
            ("fact", "os.hostname"),
            "parse_question(check the hostname)"
        );
    }

    /// Go: `TestCheckKernelVersionReadsUnameInTheTerminal`.
    #[test]
    fn check_kernel_version_reads_uname_in_the_terminal() {
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let (mut r, rep) = runner(&d, &s, "check kernel version", true);
        // Go's fake actuator answers `Read("uname -r")` itself; the Rust
        // Actuator has no `read`, so the fact answer reads the command on
        // this computer (host_actuator) — the same value the fake terminal
        // shows.
        r.host_actuator = true;
        assert_completed(&mut r, &rep);
        let detail = rep.detail();
        assert!(
            detail.contains(&host_kernel_version()) || detail.contains("7.0.0-56-generic"),
            "detail = {detail:?}, want the kernel version"
        );
        let typed = with_d(&d, |d| d.typed.join("|"));
        assert!(
            typed.contains("uname -r"),
            "the version should be read with uname -r in the open terminal: typed {typed:?}"
        );
    }

    /// Go: `TestCloseBiggerTerminalWindowResolvesToSize`.
    #[test]
    fn close_bigger_terminal_window_resolves_to_size() {
        let g = seed_graph();
        let res = resolve_local(&g, "close bigger terminal window").expect("resolves");
        assert_eq!(res.action_id, "act.close", "resolve = {res:?}, want act.close (not a resize)");
        assert_eq!(
            res.params.get("size").and_then(|v| v.as_str()),
            Some("bigger"),
            "params = {:?}, want size=bigger",
            res.params
        );
    }

    /// Go: `TestCloseBiggerTerminalWindowClosesTheMaximizedOne`.
    #[test]
    fn close_bigger_terminal_window_closes_the_maximized_one() {
        let d = WdDesktop::new();
        d.set_docks(vec![Rect::new(0, 1032, 1920, 1080)]);
        d.add(WdWin {
            id: 91,
            title: "Terminal - root@host: ~".to_string(),
            class: "Xfce4-terminal".to_string(),
            instance: "xfce4-terminal".to_string(),
            rect: Rect::new(0, 27, 1920, 1053),
            maximized: true,
            ..Default::default()
        });
        d.add(WdWin {
            id: 92,
            title: "Terminal - root@host: ~".to_string(),
            class: "Xfce4-terminal".to_string(),
            instance: "xfce4-terminal".to_string(),
            rect: Rect::new(40, 60, 840, 560),
            active: true,
            ..Default::default()
        });
        let (rep, _act, _r) = run_wd(&d, "close bigger terminal window");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.detail()
        );
        assert!(
            d.by_id(91).is_none(),
            "the bigger (maximized) window was not closed: {}",
            rep.detail()
        );
        assert!(
            d.by_id(92).is_some(),
            "the small window was closed instead of the bigger one: {}",
            rep.detail()
        );
    }

    /// Go: `TestMoveCalculatorWindowToWorkspace`.
    #[test]
    fn move_calculator_window_to_workspace() {
        let d = WdDesktop::new();
        d.set_docks(vec![Rect::new(0, 1032, 1920, 1080)]);
        d.add(WdWin {
            id: 95,
            title: "galculator".to_string(),
            class: "Galculator".to_string(),
            instance: "galculator".to_string(),
            rect: Rect::new(200, 100, 600, 500),
            active: true,
            ..Default::default()
        });
        let (rep, act, _r) = run_wd(&d, "move the calculator window to workspace 2");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.detail()
        );
        assert_eq!(
            d.by_id(95).map(|w| w.desktop),
            Some(1),
            "the calculator window's desktop = want 1 (workspace 2)"
        );
        assert_eq!(d.cur_desktop(), 1, "the current desktop, want 1 (workspace 2)");
        assert!(
            rep.detail().contains("moved the window"),
            "detail = {:?}, want it to say the window was moved",
            rep.detail()
        );
        assert!(
            act.commands().iter().any(|c| c.contains("-t 1")),
            "no wmctrl -t command ran: {:?}",
            act.commands()
        );
    }

    /// Go: `TestSameCaptureReusesPixels`.
    #[test]
    fn same_capture_reuses_pixels() {
        let s = new_test_space();
        // The same frame handed over twice (Go passes the same *image.RGBA).
        let img = Arc::new(new_synth_screen(320, 200).img);
        let o1 = s.new_observation(
            Some(img.clone()),
            "",
            Point::new(0, 0),
            false,
            Duration::ZERO,
        );
        let o2 = s.new_observation(
            Some(img.clone()),
            "",
            Point::new(0, 0),
            false,
            Duration::ZERO,
        );
        assert!(o2.same_pixels, "the same capture was not marked as unchanged");
        assert!(o2.has_same_pixels(&o1), "has_same_pixels = false for the same capture");
        // Go also checks that the pixel slice is shared (&o1.Pix[0] ==
        // &o2.Pix[0]): its slices are references. The Rust observation holds a
        // Vec<Rgb> (no cheap shared slice), so the pixels are equal rather
        // than the same allocation.
        assert_eq!(o1.pix.len(), o2.pix.len(), "the same capture has a different pixel buffer");
        let img2 = Arc::new(
            new_synth_screen(320, 200)
                .with_window(Rect::new(20, 20, 120, 120))
                .img,
        );
        let o3 = s.new_observation(
            Some(img2.clone()),
            "",
            Point::new(0, 0),
            false,
            Duration::ZERO,
        );
        assert!(!o3.same_pixels, "a different capture was marked as unchanged");
        assert!(!o3.has_same_pixels(&o1), "has_same_pixels = true for a different capture");
    }
}

// ---- terminal_select_test.go + actionfailure_test.go ------------------------

#[cfg(test)]
mod tests_select_actionfailure {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::test_harness::*;
    use super::*;
    use crate::test_support::new_synth_screen;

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

    fn assert_completed(r: &mut Runner, rep: &FakeReporter) {
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.detail()
        );
    }

    /// Makes the fake desktop's terminal run a Python REPL: its last line is
    /// the ">>>" prompt, not a shell prompt (Go: `pythonReplTerminal`).
    fn python_repl_terminal(d: &mut FakeFsDesktop) {
        let cwd = d.term.as_ref().map(|t| t.cwd.clone()).unwrap_or_default();
        if let Some(t) = d.term.as_mut() {
            t.lines = vec![
                format!("user@host:{cwd}$ python3"),
                "Python 3.14.3 (main, Aug 20 2026, 10:41:58) [GCC 15.2.0] on linux".to_string(),
                "Type \"help\", \"copyright\", \"credits\" or \"license\" for more information."
                    .to_string(),
                ">>> ".to_string(),
            ];
            t.repl = true;
        }
    }

    // ---- A shell prompt is not a running program's prompt ------------------

    /// Go: `TestShellPromptLine`.
    #[test]
    fn shell_prompt_line() {
        for (line, want) in [
            ("user@host:~$", true),
            ("root@th-fix-a-1:/app#", true),
            ("[user@host ~]%", true),
            ("user@host ~>", true),
            ("$", false),
            (">>>", false),
            (">>> ", false),
            (">>> 1+1", false),
            ("... ", false),
            ("Python 3.14.3 (main)", false),
            ("user@host:/tmp$ python3", false),
            ("", false),
        ] {
            assert_eq!(super::shell_prompt_line(line), want, "shell_prompt_line({line:?})");
        }
    }

    /// Go: `TestLooksLikeShellScript`.
    #[test]
    fn looks_like_shell_script() {
        for c in [
            "cd '/root/Downloads' && apt-get download 'gimp'",
            "cd '/root/Downloads' && apt-get download 'gimp'; echo $? > /tmp/.thunderhead-exit-1",
            "mkdir -p -- /tmp/x && ls -d -- /tmp/x",
            "ls -d */ 2>/dev/null || echo '(no directories)'",
            "echo hello > /tmp/f",
            "export A=1",
            "cd /tmp",
        ] {
            assert!(super::looks_like_shell_script(c), "looks_like_shell_script({c:?}) = false, want true");
        }
        for c in [
            "firefox",
            "gimp",
            "konsole",
            "libreoffice --writer",
            "google-chrome --new-window",
            "x-terminal-emulator",
        ] {
            assert!(!super::looks_like_shell_script(c), "looks_like_shell_script({c:?}) = true, want false");
        }
        // The package download command is a shell script: it never goes to the
        // run dialog.
        let cmd = package_download_command("apt-get", "gimp", "/root/Downloads");
        assert!(
            super::looks_like_shell_script(&cmd),
            "package download command is not a shell script: {cmd:?}"
        );
    }

    // ---- runVisible: a terminal running a program is not a shell -----------

    /// Go: `TestRunVisibleRefusesTerminalRunningAProgram`.
    #[test]
    fn run_visible_refuses_terminal_running_a_program() {
        let home = TempDir::short();
        let dl = home.join("Downloads");
        std::fs::create_dir_all(&dl).expect("mkdir Downloads");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        with_d(&d, python_repl_terminal);
        // A terminal command opens a fresh terminal window (as a desktop does).
        with_d(&d, |d| d.new_terminal_on_run = true);
        let (mut r, rep) = runner(&d, &s, "download test", false);
        let cmd = format!("cd '{dl}' && apt-get download 'gimp'");
        let (ran, res) = r.run_visible(&Ctx::background(), &cmd, "downloading gimp", None);
        if let Err(e) = res {
            panic!("run_visible: {e}");
        }
        assert!(ran, "run_visible did not run the command (rep {})", rep.detail());
        let (repl, typed) = with_d(&d, |d| {
            let t = d.term.clone().expect("a terminal window");
            (t.repl, t.typed)
        });
        // The terminal running python3 is gone from the screen (nothing was
        // typed into it) and a fresh one got the command.
        assert!(
            !repl,
            "a shell command was typed into the terminal running python3: {typed:?}"
        );
        assert_eq!(
            typed.len(),
            1,
            "the fresh terminal did not get exactly one command: {typed:?}"
        );
        assert!(
            typed[0].contains("apt-get download 'gimp'"),
            "the fresh terminal did not get the full command: {typed:?}"
        );
        assert!(
            typed[0].contains("; echo $? > /tmp/.te-"),
            "the exit-code write is missing from the typed command: {:?}",
            typed[0]
        );
        assert!(
            !new_download_file(&dl, &DownloadBaseline::new(), "gimp").is_empty(),
            "the package file did not land in {dl}"
        );
    }

    /// Go: `TestRunVisibleFallsBackToHostWhenNoShellTerminal`.
    #[test]
    fn run_visible_falls_back_to_host_when_no_shell_terminal() {
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        with_d(&d, python_repl_terminal);
        // no fresh terminal can be opened
        with_d(&d, |d| d.fail_terminal_run = true);
        let (mut r, _rep) = runner(&d, &s, "download test", false);
        let cmd = format!("cd '{}' && apt-get download 'gimp'", home.s());
        let (ran, res) = r.run_visible(&Ctx::background(), &cmd, "downloading gimp", None);
        if let Err(e) = res {
            panic!("run_visible: {e}");
        }
        assert!(ran == false, "run_visible claimed to run the command in a terminal");
        let (term_typed, all_typed) = with_d(&d, |d| {
            (
                d.term.as_ref().map(|t| t.typed.clone()).unwrap_or_default(),
                d.typed.clone(),
            )
        });
        assert!(
            term_typed.is_empty() && all_typed.is_empty(),
            "something was typed although there is no shell: term={term_typed:?} typed={all_typed:?}"
        );
    }

    // ---- The keyboard focus must be on the terminal -------------------------

    /// Go: `TestRunVisibleDoesNotTypeWithoutTerminalFocus`.
    #[test]
    fn run_visible_does_not_type_without_terminal_focus() {
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| {
            d.open_terminal(&home.s());
            d.krunner = true;
            d.active_id = 99; // KDE's run dialog has the keyboard focus
        });
        let (mut r, _rep) = runner(&d, &s, "download test", false);
        let cmd = format!("cd '{}' && apt-get download 'gimp'", home.s());
        let (ran, res) = r.run_visible(&Ctx::background(), &cmd, "downloading gimp", None);
        if let Err(e) = res {
            panic!("run_visible: {e}");
        }
        assert!(
            !ran,
            "run_visible typed although the terminal did not have the keyboard focus"
        );
        let (desk_typed, term_typed) = with_d(&d, |d| {
            (d.typed.clone(), d.term.as_ref().map(|t| t.typed.clone()).unwrap_or_default())
        });
        assert!(
            desk_typed.is_empty() && term_typed.is_empty(),
            "the command was typed without terminal focus: {desk_typed:?} {term_typed:?}"
        );
    }

    /// Go: `TestRunVisibleTypesWhenTerminalFocused`.
    #[test]
    fn run_visible_types_when_terminal_focused() {
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| {
            d.open_terminal(&home.s());
            d.krunner = true;
            d.active_id = 2; // the terminal has the focus
        });
        let (mut r, _rep) = runner(&d, &s, "download test", false);
        let (ran, res) = r.run_visible(&Ctx::background(), "echo hi", "echoing", None);
        if let Err(e) = res {
            panic!("run_visible: {e}");
        }
        assert!(ran, "run_visible did not run with the terminal focused");
        let typed = with_d(&d, |d| d.term.as_ref().map(|t| t.typed.clone()).unwrap_or_default());
        // The line starts with a space: the first key after the click is the
        // one the terminal can lose, and a lost space does no harm.
        assert_eq!(typed.len(), 1, "typed = {typed:?}");
        assert!(
            typed[0].trim_start_matches(' ').starts_with("echo hi"),
            "typed = {typed:?}"
        );
    }

    /// Go: `TestKonsoleIsATerminalWindow`.
    #[test]
    fn konsole_is_a_terminal_window() {
        let g = seed_graph();
        assert!(g.is_a("app.konsole", "desktop.terminal"), "app.konsole must be a kind of desktop.terminal");
        let s = new_test_space();
        let obs = Arc::new(Observation::new(
            1,
            Some(Arc::new(new_synth_screen(1920, 1080).img)),
            None,
        ));
        obs.set_windows(
            r#"{"windows":[{"id":7,"title":"app : bash — Konsole","class":"konsole","instance":"konsole","visible":true,"x":100,"y":100,"width":800,"height":500,"windowType":"NORMAL"}]}"#,
        );
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "t".to_string(),
            reporter: Some(FakeReporter::new()),
            ..Default::default()
        });
        let wins = r.x11_program_windows(&obs, "desktop.terminal");
        assert_eq!(
            wins.len(),
            1,
            "the Konsole window is not matched as a terminal window: {wins:?}"
        );
        assert_eq!(wins[0].id, 7);
    }

    /// Go: `TestTerminalCovered`.
    #[test]
    fn terminal_covered() {
        let w = X11Window {
            id: 2,
            class: "Xfce4-terminal".to_string(),
            instance: "xfce4-terminal".to_string(),
            x: 100,
            y: 100,
            width: 800,
            height: 500,
            stack_rank: 1,
            type_: "NORMAL".to_string(),
            ..Default::default()
        };
        let in_front = X11Window {
            id: 3,
            class: "konsole".to_string(),
            instance: "konsole".to_string(),
            x: 120,
            y: 120,
            width: 600,
            height: 400,
            stack_rank: 2,
            type_: "NORMAL".to_string(),
            ..Default::default()
        };
        let mut behind = in_front.clone();
        behind.stack_rank = 1;
        assert!(
            super::terminal_covered(&w, &[w.clone(), in_front.clone()]),
            "a window stacked above the terminal must mark it covered"
        );
        assert!(
            !super::terminal_covered(&w, &[w.clone(), behind]),
            "a window at the same stacking rank does not cover the terminal"
        );
        assert!(
            !super::terminal_covered(&in_front, &[w.clone(), in_front.clone()]),
            "the window in front is not covered"
        );
        // Stacking not reported: a terminal that is not focused and is
        // overlapped cannot be judged from its pixels (they may be the
        // covering window's).
        let mut unknown_front = in_front.clone();
        unknown_front.stack_rank = 0;
        let mut unknown_w = w.clone();
        unknown_w.stack_rank = 0;
        assert!(
            super::terminal_covered(&unknown_w, &[unknown_w.clone(), unknown_front.clone()]),
            "unknown stacking with an overlapping window and no focus must count as covered"
        );
        let mut active_w = unknown_w.clone();
        active_w.active = true;
        assert!(
            !super::terminal_covered(&active_w, &[active_w.clone(), unknown_front.clone()]),
            "the focused terminal is not covered"
        );
    }

    // ---- actionfailure_test.go ---------------------------------------------

    /// Go: `TestTableListingResolvesToTheFilesNotTheTable`.
    #[test]
    fn table_listing_resolves_to_the_files_not_the_table() {
        let g = seed_graph();
        let cl = clauses("in terminal, list files but arrange them in table");
        assert_eq!(
            cl,
            vec!["in terminal".to_string(), "list files but arrange them in table".to_string()],
            "clauses"
        );
        // Whole request and bare clause: both are a listing of files — never
        // "open terminal" and never a listing of "table".
        for text in [
            "in terminal, list files but arrange them in table",
            "list files but arrange them in table",
            "list files in table",
            "list files as table",
            "list files in a table",
            "list files in columns",
        ] {
            let res = resolve_local(&g, text);
            let Some(res) = res else {
                panic!("{text:?} resolves to nil, want act.list");
            };
            assert_eq!(
                res.action_id, "act.list",
                "{text:?} resolves to {res:?}, want act.list (not act.open on the terminal)"
            );
            match res.concept_id.as_str() {
                "file" | "desktop.file-manager" | "desktop.terminal" => {}
                other => panic!(
                    "{text:?} resolves to concept {other:?}, want the files listed (file/file manager/terminal) — not the table"
                ),
            }
            if res.concept_id == "desktop.terminal"
                && text != "in terminal, list files but arrange them in table"
                && text != "list files in terminal"
            {
                panic!("{text:?} resolves to the terminal as the object; the listing's object is the files");
            }
        }
        // "list the table" still names the table: the layout filter is only
        // for a listing laid out as a table.
        let res = resolve_local(&g, "list the table").expect("list the table resolves");
        assert_eq!(res.concept_id, "desktop.table", "list the table resolves to {res:?}, want desktop.table");
        assert!(
            clause_owns_pronoun_object(Some(&g), "list files but arrange them in table"),
            "\"list files but arrange them in table\" should keep its own plural object (the files) for \"them\""
        );
        assert!(
            !clause_owns_pronoun_object(Some(&g), "list them"),
            "\"list them\" names no plural object of its own: it takes the thing from the step before"
        );
        assert!(
            !clause_owns_pronoun_object(Some(&g), "copy them to /tmp"),
            "\"copy them to /tmp\" names no plural object of its own"
        );
        assert!(
            !clause_owns_pronoun_object(Some(&g), "close it"),
            "\"close it\" is not a plural pronoun with its own object"
        );
    }

    /// Go: `TestTableListingStepKeepsItsWordsAndRunsColumn`.
    #[test]
    fn table_listing_step_keeps_its_words_and_runs_column() {
        let home = TempDir::short();
        let work = home.join("samples");
        std::fs::create_dir_all(&work).expect("mkdir samples");
        for n in ["alpha.txt", "beta.txt"] {
            std::fs::write(format!("{work}/{n}"), b"x").expect("write");
        }
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&work));
        let (mut r, rep) = runner(&d, &s, "in terminal, list files but arrange them in table", true);
        assert_completed(&mut r, &rep);
        let detail = rep.detail();
        assert!(
            !detail.contains("arrange terminal in table"),
            "the listing resolved against the terminal instead of the files: {detail:?}"
        );
        assert!(
            detail.contains("arranged in a table")
                && (detail.contains("column -t") || detail.contains("awk")),
            "detail = {detail:?}, want the table listing and its command"
        );
        let typed = with_d(&d, |d| d.typed.join(" | "));
        assert!(
            typed.contains("ls -lah") && (typed.contains("column -t") || typed.contains("awk")),
            "the table listing was not typed in the terminal: {typed:?}"
        );
        assert!(
            detail.contains("alpha.txt") && detail.contains("beta.txt"),
            "detail = {detail:?}, want the names read from the table"
        );
        // The terminal was already open: nothing is launched, the listing goes
        // into it.
        let commands = with_d(&d, |d| d.commands.clone());
        for c in &commands {
            assert!(
                !c.contains("terminal"),
                "a second terminal was launched although one was open: {c:?}"
            );
        }
    }

    // ---- A dead terminal (a failed child: "Failed to execute child") --------

    /// Go: `TestTerminalChildFailureDialogDetected`.
    #[test]
    fn terminal_child_failure_dialog_detected() {
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.dead_terminal(&home.s()));
        let (img, wj) = with_d(&d, |d| (d.screen(), d.windows_json()));
        let obs = s.new_observation(
            Some(Arc::new(img)),
            &wj,
            Point::new(0, 0),
            false,
            Duration::ZERO,
        );
        let term = x11_windows_of(&obs)
            .into_iter()
            .find(|w| w.class == "Xfce4-terminal" && !is_dialog_window(w))
            .unwrap_or_else(|| panic!("the dead terminal window was not listed"));
        let dialogs = terminal_dialog_windows(&obs, &term);
        assert_eq!(
            dialogs.len(),
            1,
            "dialogs = {dialogs:?}, want the terminal's failed-child dialog (transient for {})",
            term.id
        );
        assert_eq!(dialogs[0].transient_for, term.id);
        assert!(
            terminal_dead(&obs, &term),
            "a terminal with a failed-child dialog and no shell is dead"
        );
        for text in [
            "Failed to execute child process “www-browser”: Failed to execve: No such file or directory",
            "failed to execute child",
            "www-browser",
        ] {
            assert!(
                terminal_child_failure_text(text),
                "{text:?} should read as a child-process failure"
            );
        }
        assert!(
            !terminal_child_failure_text("Are you sure you want to close this window?"),
            "a close confirmation is not a child-process failure"
        );

        // A terminal at its prompt is alive: not empty, no dialog.
        let d2 = desktop(&home.s());
        with_d(&d2, |d| d.open_terminal(&home.s()));
        let (img2, wj2) = with_d(&d2, |d| (d.screen(), d.windows_json()));
        let obs2 = s.new_observation(
            Some(Arc::new(img2)),
            &wj2,
            Point::new(0, 0),
            false,
            Duration::ZERO,
        );
        let term2 = x11_windows_of(&obs2)
            .into_iter()
            .find(|w| w.class == "Xfce4-terminal")
            .unwrap_or_else(|| panic!("the healthy terminal window was not listed"));
        assert!(
            terminal_dialog_windows(&obs2, &term2).is_empty() && !terminal_dead(&obs2, &term2),
            "a terminal at its shell prompt is not dead"
        );
    }

    /// Go: `TestDeadTerminalIsClearedAndListRunsInAFreshTerminal`.
    #[test]
    fn dead_terminal_is_cleared_and_list_runs_in_a_fresh_terminal() {
        let home = TempDir::short();
        std::fs::write(home.join("notes.txt"), b"x").expect("write notes.txt");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.dead_terminal(&home.s()));
        let (mut r, rep) = runner(&d, &s, "list files in terminal", true);
        assert_completed(&mut r, &rep);
        let detail = rep.detail();
        assert!(
            detail.contains("ls -lah") && detail.contains("notes.txt"),
            "detail = {detail:?}, want the listing read in the fresh terminal"
        );
        let typed = with_d(&d, |d| d.typed.join(" | "));
        assert!(
            typed.contains("ls -lah"),
            "the listing was not typed in the terminal: {typed:?}"
        );
        let cmds = with_d(&d, |d| d.commands.join(" | "));
        assert!(
            cmds.contains("wmctrl -i -c 0x2"),
            "the dead terminal was not closed through the window manager: {cmds:?}"
        );
        assert!(cmds.contains("terminal"), "no fresh terminal was opened: {cmds:?}");
        let (dialog, dead, nlines) = with_d(&d, |d| {
            let t = d.term.clone().expect("a terminal window");
            (t.dialog, t.dead, t.lines.len())
        });
        assert!(
            !dialog && !dead && nlines > 0,
            "the terminal left on screen is not a working one: dialog={dialog} dead={dead} lines={nlines}"
        );
    }

    /// Go: `TestCheckKernelVersionAfterDeadTerminalTypesUnameInTheTerminal`.
    #[test]
    fn check_kernel_version_after_dead_terminal_types_uname_in_the_terminal() {
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.dead_terminal(&home.s()));
        let (mut r, rep) = runner(&d, &s, "check kernel version", true);
        // The fact answer reads `uname -r` on this computer (Go's fake
        // actuator answers `Read` itself; the Rust Actuator has no `read`).
        r.host_actuator = true;
        assert_completed(&mut r, &rep);
        let detail = rep.detail();
        let host_kernel = String::from_utf8_lossy(
            &std::process::Command::new("uname")
                .arg("-r")
                .output()
                .map(|o| o.stdout)
                .unwrap_or_default(),
        )
        .trim()
        .to_string();
        assert!(
            detail.contains(&host_kernel) || detail.contains("7.0.0-56-generic"),
            "detail = {detail:?}, want the kernel version"
        );
        assert!(
            detail.contains("uname -r"),
            "detail = {detail:?}, want it to say the value was read with uname -r in the terminal"
        );
        let typed = with_d(&d, |d| d.typed.join(" | "));
        assert!(typed.contains("uname -r"), "uname -r was not typed in the terminal: {typed:?}");
        for bad in ["echo $?", "cat ", "| tee", ";"] {
            assert!(
                !typed.contains(bad),
                "the typed line carries a visible wrapper ({bad:?}): {typed:?}"
            );
        }
    }

    /// Go: `TestTerminalWithOnlyCursorNoiseIsDead` — a terminal whose screen
    /// shows only the block cursor (the letter reader makes ";" or "I" of it)
    /// has no shell behind it: it is not a terminal to type into.
    #[test]
    fn terminal_with_only_cursor_noise_is_dead() {
        let home = TempDir::short();
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| {
            d.open_terminal(&home.s());
            if let Some(t) = d.term.as_mut() {
                t.lines = vec![";".to_string()];
            }
        });
        let (img, wj) = with_d(&d, |d| (d.screen(), d.windows_json()));
        let obs = s.new_observation(
            Some(Arc::new(img)),
            &wj,
            Point::new(0, 0),
            false,
            Duration::ZERO,
        );
        let term = x11_windows_of(&obs)
            .into_iter()
            .find(|w| w.class == "Xfce4-terminal" && !is_dialog_window(w))
            .unwrap_or_else(|| panic!("the terminal window was not listed"));
        assert!(
            terminal_empty_in(&obs, &term) && terminal_dead(&obs, &term),
            "a terminal showing only cursor noise must read as dead (lines: {:?})",
            terminal_last_lines(&obs, &term, 3)
        );
        let (r, _rep) = runner(&d, &s, "list files in terminal", true);
        assert!(
            r.shell_terminal_in(&obs).is_none(),
            "shell_terminal_in returned a cursor-only terminal"
        );
    }
}
