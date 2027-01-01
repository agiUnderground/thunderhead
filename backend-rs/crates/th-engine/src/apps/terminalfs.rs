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
use std::time::{Duration, Instant};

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
/// "to trash" / "into the trash" at the end of a delete request: the trash is
/// where the entry goes, not part of its name.
static RE_TRASH_TAIL_REQ: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s*(?:in)?to\s+the\s+trash\s*$").expect("valid regex")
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
        let folder_fact = |r: &Runner, ctx: &Ctx| -> String {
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
                self.ep.effects.push(EpisodeEffect {
                    op: "create".to_string(),
                    path: p,
                    kind: kind.to_string(),
                    to: String::new(),
                });
            }
            "act.rename" => {
                let (old_name, new_name) = self.rename_names(Some(res));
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
                self.ep.effects.push(EpisodeEffect {
                    op: "rename".to_string(),
                    path: from,
                    to,
                    kind: String::new(),
                });
            }
            "act.delete" => {
                let name = self.delete_name(Some(res));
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
                self.ep.effects.push(EpisodeEffect {
                    op: "delete".to_string(),
                    path: p,
                    to: String::new(),
                    kind: String::new(),
                });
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
                let (old_name, new_name) = self.rename_names(Some(res));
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
                let name = self.delete_name(Some(res));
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
    pub fn rename_names(&self, res: Option<&Resolution>) -> (String, String) {
        if let Some(res) = res {
            let get = |k: &str| clean_entry_name(&str_param(&res.params, k));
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
    pub fn delete_name(&self, res: Option<&Resolution>) -> String {
        let mut name = String::new();
        if let Some(res) = res {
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
        name = RE_TRASH_TAIL_REQ.replace_all(&name, "").trim().to_string();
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
pub fn clean_entry_name(s: &str) -> String {
    let mut s = s.trim().to_string();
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
pub fn terminal_last_lines(obs: &Observation, term: &X11Window, n: i32) -> Vec<String> {
    let r = term.rect().clamp(obs.w, obs.h);
    if r.w() < 40 || r.h() < 20 {
        return Vec::new();
    }
    let mut px = Pixels::new(Arc::new(obs.clone()), "desktop.output");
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
pub(crate) fn repl_prompt_line(obs: &Observation, term: &X11Window) -> String {
    let r = term.rect().clamp(obs.w, obs.h);
    if r.w() < 60 || r.h() < 40 {
        return String::new();
    }
    let px = Pixels::new(Arc::new(obs.clone()), "desktop.output");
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
pub(crate) fn repl_error_above(obs: &Observation, term: &X11Window) -> String {
    let r = term.rect().clamp(obs.w, obs.h);
    if r.w() < 60 || r.h() < 60 {
        return String::new();
    }
    let px = Pixels::new(Arc::new(obs.clone()), "desktop.output");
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
pub fn terminal_readable_lines(obs: &Observation, term: &X11Window, n: i32) -> Vec<String> {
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
pub fn terminal_at_shell_prompt(obs: &Observation, term: &X11Window) -> (bool, bool) {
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
