//! Port of `backend/internal/execution-engine/concept-space/v1/artifacts.go`.
//!
//! ---- What a task made: the file downloaded, the folder unpacked ---------------
//!
//! A task that downloads a file and works with it ("download latest stable
//! kernel, unpack the downloaded archive, go to the unpacked folder and list
//! files there") names what the earlier steps made by its state: "the
//! downloaded archive", "the unpacked folder", "there". Those are bound to the
//! file and folder working memory holds, so the steps that follow know what
//! they work on. Unpacking is done in the visible terminal (the command typed
//! at its prompt, its output on the screen); the folder is shown in the file
//! manager, and the files there are read off the screen.

use crate::*;

use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

impl Runner {
    /// Connects what a request names by state ("the downloaded archive", "the
    /// unpacked folder", "there") to the file or folder an earlier step made.
    pub(crate) fn bind_artifact_context(&mut self, res: &mut Resolution) {
        let low = self.deps.request.to_lowercase();
        if low.contains("unpacked") || low.contains("extracted") {
            let p = self.artifact_path("last.extracted");
            if !p.is_empty() {
                res.params
                    .entry("path".to_string())
                    .or_insert(Value::String(p));
            }
        } else if low.contains("downloaded") {
            let p = self.artifact_path("last.downloaded");
            if !p.is_empty() {
                res.params
                    .entry("file".to_string())
                    .or_insert(Value::String(p));
            }
        } else if low.contains("there") || low.contains(" in it") || low.contains(" inside it") {
            let p = self.artifact_path("last.extracted");
            if !p.is_empty() {
                res.params
                    .entry("path".to_string())
                    .or_insert(Value::String(p));
            }
        }
    }

    /// The path of the file or folder a working-memory fact names, "" when
    /// there is none.
    pub(crate) fn artifact_path(&self, fact: &str) -> String {
        let Some(f) = self.s.memory().get_fact(fact) else {
            return String::new();
        };
        f.value.as_str().unwrap_or("").to_string()
    }

    /// Does the steps of working with a downloaded file the way a person
    /// does: unpacking the archive in a visible terminal, opening the folder
    /// it unpacked to in the file manager and reading the files shown there.
    /// It reports whether the request was such a step (false: the usual ways).
    pub(crate) fn artifact_step(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
    ) -> (bool, anyhow::Result<()>) {
        if self.deps.actuator.is_none() {
            return (false, Ok(()));
        }
        // A command line the user named ("run the command echo hi > /root/x",
        // "run /root/hello.sh") or a file-system job done at a shell prompt
        // (count the .txt files in … — a folder with "files" in its words used
        // to be opened in the file manager instead of counted; find, read a
        // file, rename/move/copy/delete): done in the visible terminal.
        let (did, err) = self.terminal_command_step(ctx, Some(res));
        if did {
            return (true, err);
        }
        let low = self.deps.request.to_lowercase();
        let file = res
            .params
            .get("file")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let mut path = res
            .params
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if !path.is_empty() {
            // The path a request names may be written from home
            // ("~/Downloads"): it is expanded here, before anything stats or
            // opens it.
            path = clean_go_path(&expand_path(&path));
        }
        // Unpack the downloaded archive: the verb is unpacking ("unpack",
        // "extract", "untar"), not the adjective of the folder unpacked before
        // it ("go to the unpacked folder").
        let mut unpack_verb = false;
        for w in tokenize(&low) {
            match w.as_str() {
                "unpack" | "extract" | "untar" | "unzip" | "decompress" | "unarchive" => {
                    unpack_verb = true
                }
                _ => {}
            }
        }
        if res.action_id == "act.extract" || unpack_verb {
            let mut file = file;
            let mut note = String::new();
            if file.is_empty() {
                let r = self.archive_for_unpack_request(&path);
                file = r.0;
                note = r.1;
            }
            if !file.is_empty() {
                // A folder the request names as the place to unpack into
                // ("extract the downloaded zip to /root/out").
                let mut dest = String::new();
                if !path.is_empty() && (low.contains(" into ") || low.contains(" to ")) {
                    if std::fs::metadata(&path)
                        .map(|m| m.is_dir())
                        .unwrap_or(false)
                    {
                        dest = path.clone();
                    }
                }
                if !note.is_empty() {
                    self.event(
                        "plan",
                        "file.archive",
                        "",
                        &format!("the request does not name the archive: {note}"),
                    );
                }
                return (true, self.extract_archive(ctx, &file, &dest, &note));
            }
            // Still an unpacking request with no archive to unpack: say what
            // is missing instead of falling through to a way that cannot work
            // ("no way to extract file"). A request that only borrows the word
            // ("extract the text from the image") is left to its own way.
            if res.action_id == "act.extract"
                || low.contains("archive")
                || low.contains("downloaded")
                || low.contains("zip")
                || low.contains("tar")
                || low.contains("compress")
            {
                return (
                    true,
                    Err(self.fail(ctx, "no archive file was found to unpack: there is no archive in the Downloads folder")),
                );
            }
        }
        // Go to the (unpacked) folder and list what is there: opening a folder
        // (the file manager shows it), not a file search that happens to name
        // a directory ("find notes.txt in /tmp").
        if path.is_empty() || res.action_id != "act.open" {
            return (false, Ok(()));
        }
        // Only a folder an earlier step made ("the unpacked folder", "there")
        // is an artifact: opening a folder the request names ("open the
        // Downloads folder in the file manager") is the file manager's own
        // step, which expands the path and verifies the window.
        if !self.is_artifact_folder(&path) {
            return (false, Ok(()));
        }
        if low.contains("folder")
            || low.contains("directory")
            || low.contains("files")
            || low.contains("there")
        {
            return (true, self.show_folder(ctx, &path));
        }
        (false, Ok(()))
    }

    /// Finds the archive an unpacking request means when the request does not
    /// name the file directly ("unpack downloaded archive", "extract the
    /// archive", "unzip it"): the path the request wrote out, the file a
    /// download left (last.downloaded), else an archive in the Downloads
    /// folder. "" when there is no archive to unpack.
    ///
    /// When the request names no archive and the Downloads folder holds more
    /// than one, the newest is taken — a person who says "unpack the
    /// downloaded archive" after downloading one means that one — but the
    /// choice is never silent: `note` says which archive was taken and which
    /// others were there ("the newest of 2 archives in Downloads: a.tar.gz
    /// (newest), b.zip"), and the reply repeats it. One archive, or a named
    /// one: `note` is "".
    pub(crate) fn archive_for_unpack_request(&mut self, path_param: &str) -> (String, String) {
        let mut candidates: Vec<String> = Vec::new();
        if !path_param.is_empty() {
            candidates.push(path_param.to_string());
        }
        let named = paths_in(&self.deps.request);
        candidates.extend(named);
        let p = self.artifact_path("last.downloaded");
        if !p.is_empty() {
            candidates.push(p);
        }
        for c in &candidates {
            let p = clean_go_path(&expand_path(c));
            let Ok(md) = std::fs::metadata(&p) else {
                continue;
            };
            if md.is_dir() {
                continue;
            }
            if is_archive_file(&p) || c == path_param {
                return (p, String::new());
            }
        }
        // A file name written without a folder ("unpack test.tar.gz"): look
        // for it in the working folder and the Downloads folders before
        // taking whatever archive is newest.
        for f in self.deps.request.to_lowercase().split_whitespace() {
            let name = f.trim_matches(|c| "\"'`.,;:!?()[]{}".contains(c));
            if name.is_empty() || !is_archive_file(name) {
                continue;
            }
            if std::fs::metadata(name)
                .map(|m| !m.is_dir())
                .unwrap_or(false)
            {
                return (go_abs(name), String::new());
            }
            for d in downloads_folders() {
                let p = join_path(&d, &go_base_name(name));
                if std::fs::metadata(&p).map(|m| !m.is_dir()).unwrap_or(false) {
                    return (p, String::new());
                }
            }
        }
        let archs = downloads_archives();
        if archs.is_empty() {
            return (String::new(), String::new());
        }
        if archs.len() == 1 {
            return (archs[0].path.clone(), String::new());
        }
        let names: Vec<String> = archs
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let n = go_base_name(&a.path);
                if i == 0 { format!("{n} (newest)") } else { n }
            })
            .collect();
        (
            archs[0].path.clone(),
            format!(
                "the newest of {} archives in Downloads was taken: {}",
                archs.len(),
                names.join(", ")
            ),
        )
    }

    /// Unpacks an archive the way a person does: in the visible terminal, the
    /// unpack command typed at its prompt and watched on the screen. A
    /// tarball that already carries one top-level folder unpacks next to the
    /// archive into that folder; anything else (loose files, a zip, a .deb)
    /// into a folder named after the archive. The files on disk are the proof
    /// it unpacked, and what is there is reported.
    pub(crate) fn extract_archive(
        &mut self,
        ctx: &Ctx,
        file: &str,
        dest_dir: &str,
        note: &str,
    ) -> anyhow::Result<()> {
        let file = clean_go_path(&expand_path(file));
        let md = match std::fs::metadata(&file) {
            Ok(m) => m,
            Err(err) => {
                return Err(self.fail(ctx, &format!("the archive {file} is not there: {err}")));
            }
        };
        if md.is_dir() {
            return Err(self.fail(
                ctx,
                &format!("{file} is a folder, not an archive: nothing to extract"),
            ));
        }
        // An important file is unpacked only once its checksum and signature
        // have been checked: a tampered kernel source is worse than none.
        if self.needs_verification(&file) && !self.was_verified(&file) {
            return Err(self.fail(
                ctx,
                &format!(
                    "{} is an important file and has not been verified (checksum and signature): it is not unpacked",
                    go_base_name(&file)
                ),
            ));
        }
        let base = go_base_name(&file);
        let mut dir = parent_dir(&file);
        if dir.is_empty() {
            dir = ".".to_string();
        }
        // Where it unpacks: the folder the request named ("… to /root/out");
        // else the folder its own top-level directory names when the archive
        // carries exactly one (a source tarball unpacks next to the archive);
        // else a folder named after the archive next to it (a zip of loose
        // files, a .deb).
        let top = archive_top_dir(&file);
        let mut dest = join_path(&dir, &archive_stem(&base));
        if !top.is_empty() {
            dest = dir.clone();
        }
        if !dest_dir.trim().is_empty() {
            dest = clean_go_path(&expand_path(dest_dir));
        }
        let mut folder = dest.clone();
        if !top.is_empty() {
            folder = join_path(&dest, &top);
        }
        let (line, why) = archive_unpack_line(&file, &dest);
        if line.is_empty() {
            if why.is_empty() {
                return Err(self.fail(
                    ctx,
                    &format!("no way to unpack {base} is known: it is not an archive format this computer can unpack"),
                ));
            }
            return Err(self.fail(ctx, &format!("{base} cannot be unpacked: {why}")));
        }
        self.event(
            "act",
            "file.archive",
            "",
            &format!("unpack the downloaded archive in the terminal: {line}"),
        );
        let folder_done = folder.clone();
        let done = move || count_files_in(&folder_done, 1) > 0;
        let (ran, err) = self.run_visible(ctx, &line, &format!("unpacking {base}"), Some(&done));
        if !ran {
            // No terminal to be had: the command runs on the host.
            let Some(act) = self.deps.actuator.clone() else {
                return Err(self.fail(ctx, &format!("unpacking {base} failed: no actuator")));
            };
            if let Err(err2) = act.run_sync(ctx, &line) {
                return Err(self.fail(ctx, &format!("unpacking {base} failed: {err2}")));
            }
        } else if let Err(err) = err {
            return Err(self.fail(ctx, &err.to_string()));
        }
        let n = count_files_in(&folder, 0);
        if n == 0 {
            return Err(self.fail(
                ctx,
                &format!("{base} was unpacked into {folder} but no files are there"),
            ));
        }
        self.close_visible_terminal(ctx); // a person closes the terminal when the job is done
        self.s.memory().set_fact(
            "last.extracted",
            "folder",
            Value::String(folder.clone()),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        let names = dir_names(&folder);
        let mut shown = names.clone();
        if shown.len() > 8 {
            shown.truncate(8);
        }
        let mut listing = shown.join(", ");
        if names.is_empty() {
            listing = format!("{n} file(s)");
        } else if names.len() > 8 {
            listing = format!("{listing}, … ({} entries in all)", names.len());
        } else {
            listing = format!("{listing} ({n} file(s) in all)");
        }
        let mut detail = format!("unpacked {base} into {folder}: {listing}");
        if !note.is_empty() {
            // The request named no archive and several were in Downloads: say
            // which one was unpacked and which others were there, so the
            // choice is never silent.
            detail.push_str(" — ");
            detail.push_str(note);
        }
        self.finish(STATUS_COMPLETED, &detail)
    }

    /// Reports whether a folder path is one an earlier step made ("the
    /// unpacked folder"): only that is shown as an artifact, never a folder
    /// the request names itself ("open the Downloads folder in the file
    /// manager").
    pub(crate) fn is_artifact_folder(&self, path: &str) -> bool {
        let artifact = self.artifact_path("last.extracted");
        !artifact.is_empty()
            && clean_go_path(&expand_path(path)) == clean_go_path(&expand_path(&artifact))
    }

    /// Shows a folder in the file manager (opened at it, or the path typed
    /// into its location bar), the way a person opens a folder, verifies
    /// from its title and location bar that it really shows it, and reports
    /// the files it shows.
    pub(crate) fn show_folder(&mut self, ctx: &Ctx, path: &str) -> anyhow::Result<()> {
        let path = expand_path(path);
        let (fm, _ev) = match self.ensure_file_manager_at(ctx, &path) {
            Ok(v) => v,
            Err(err) => return Err(self.fail(ctx, &err.to_string())),
        };
        self.remember_folder(&path);
        let mut names = self.shown_file_names(ctx, &path);
        if names.is_empty() {
            names = dir_names(&path);
        }
        self.finish(
            STATUS_COMPLETED,
            &format!(
                "{} is open in the file manager ({}); files there: {}",
                path,
                fm.title,
                names.join(", ")
            ),
        )
    }

    /// The file manager's main window on screen now (None when none). A
    /// dialog of the file manager (the rename dialog, a delete confirmation,
    /// the new-folder name field) is a window of its own and is never taken
    /// for the main window: its title is not a folder and its pixels are not
    /// the folder's file list.
    pub(crate) fn file_manager_window(&mut self, ctx: &Ctx) -> Option<X11Window> {
        let obs = self.observe(ctx, false)?;
        let mut best: Option<X11Window> = None;
        for w in self.x11_program_windows(&obs, "desktop.file-manager") {
            if w.minimized || w.width <= 100 || w.height <= 80 {
                continue;
            }
            if fm_is_dialog(&w) {
                continue;
            }
            let better = match &best {
                None => true,
                Some(b) => better_fm_window(&w, b),
            };
            if better {
                best = Some(w);
            }
        }
        best
    }

    /// Brings a window forward by clicking its header away from the buttons.
    /// A window that is behind another one cannot be reached by clicking
    /// where its header is (the click lands on the window in front): the
    /// window manager raises it by its id first (wmctrl -a / xdotool
    /// windowactivate).
    pub(crate) fn focus_window(&mut self, ctx: &Ctx, w: &X11Window) {
        let Some(act) = self.deps.actuator.clone() else {
            return;
        };
        if w.width <= 0 {
            return;
        }
        if w.id != 0 {
            let _ = act.run_sync(
                ctx,
                &format!(
                    "wmctrl -i -a 0x{:x} 2>/dev/null || xdotool windowactivate {} 2>/dev/null",
                    w.id, w.id
                ),
            );
            sleep_ctx(ctx, Duration::from_millis(250));
        }
        let x = w.x + 30.max(w.width / 3);
        let y = w.y + 10;
        let _ = act.click(ctx, x, y);
        sleep_ctx(ctx, Duration::from_millis(150));
    }

    /// The file manager's own command with the folder to open.
    pub(crate) fn file_manager_launch(&mut self, path: &str) -> String {
        let res = Resolution {
            concept_id: "desktop.file-manager".to_string(),
            act_on: "desktop.file-manager".to_string(),
            action_id: "act.open".to_string(),
            concept_name: "file manager".to_string(),
            ..Default::default()
        };
        let plan = Plan {
            command: true,
            ..Default::default()
        };
        for c in self.commands_for(&res, &plan) {
            if c.contains('{') {
                continue;
            }
            if command_works_cached(&command_binary(&c)) {
                return format!("{} {}", c, shell_quote(path));
            }
        }
        String::new()
    }

    /// Reads the file names the file manager shows in a folder: the labels
    /// inside its window, read as text, kept when they name an entry of the
    /// folder on disk.
    pub(crate) fn shown_file_names(&mut self, ctx: &Ctx, path: &str) -> Vec<String> {
        let entries = match std::fs::read_dir(path) {
            Ok(e) => e,
            Err(_) => return Vec::new(),
        };
        let mut want: HashMap<String, String> = HashMap::new();
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            want.insert(name.to_lowercase(), name);
        }
        if want.is_empty() {
            return Vec::new();
        }
        let Some(fm) = self.file_manager_window(ctx) else {
            return Vec::new();
        };
        let Some(obs) = self.observe(ctx, true) else {
            return Vec::new();
        };
        let _ = self.s.ensure_evidence(ctx, &obs, "desktop.label", 0);
        let px = Pixels::new(Arc::clone(&obs), "pixel.letters");
        let vocab = self.s.words();
        let mut out: Vec<String> = Vec::new();
        let mut seen: HashMap<String, bool> = HashMap::new();
        let wr = fm.rect();
        for l in obs.evidence("desktop.label") {
            let (cx, cy) = l.rect.center();
            if !wr.contains_point(cx, cy) {
                continue;
            }
            let rd = read_line(&px, l.rect, Some(vocab.as_ref()));
            let text = rd.text.trim().to_lowercase();
            if text.is_empty() {
                continue;
            }
            for (low, name) in &want {
                if seen.contains_key(name) {
                    continue;
                }
                let hit = text == *low
                    || (low.chars().count() >= 4
                        && (text.contains(low.as_str()) || low.contains(text.as_str())));
                if hit {
                    seen.insert(name.clone(), true);
                    out.push(name.clone());
                    break;
                }
            }
        }
        out.sort();
        out
    }

    /// Reports whether a downloaded file is important enough to be checked
    /// before it is used: the concepts the graph marks "verify" (the operating
    /// system's core — the kernel — decides the security of the whole machine)
    /// are what a request about them, the site it came from or the file itself
    /// names.
    pub(crate) fn needs_verification(&self, path: &str) -> bool {
        let base = go_base_name(path).to_lowercase();
        // A signature or checksum file is the verification material itself: it
        // is what the other file is checked against, not a file that is
        // checked.
        if base.ends_with(".sign")
            || base.ends_with(".asc")
            || base.ends_with(".sig")
            || base.ends_with(".sha256")
            || base.contains("sha256sum")
            || base.contains("checksum")
        {
            return false;
        }
        let hay = format!("{} {} {}", self.deps.context, self.deps.request, base).to_lowercase();
        for c in self.s.graph().concepts() {
            let Some(v) = c.attributes.get("verify").and_then(|v| v.as_str()) else {
                continue;
            };
            if v.is_empty() {
                continue;
            }
            for n in std::iter::once(c.name.as_str()).chain(c.aliases.iter().map(|s| s.as_str())) {
                let n = n.trim().to_lowercase();
                if n.chars().count() >= 4 && hay.contains(&n) {
                    return true;
                }
            }
        }
        false
    }

    /// Reports whether a file passed its checksum and signature check.
    pub(crate) fn was_verified(&self, path: &str) -> bool {
        let Some(f) = self.s.memory().get_fact(&format!("verified:{path}")) else {
            return false;
        };
        f.value.as_bool().unwrap_or(false)
    }

    /// Checks an important downloaded file the way a person does before
    /// trusting it: the file's checksum (sha256sum) and the publisher's
    /// signature (gpg) — typed in the visible terminal. The signature is
    /// looked for next to the file; when it is not there it is fetched from
    /// the page the file came from (the "pgp" link on the same row); the
    /// signer's public key is brought in from a key server by the key id the
    /// signature carries. A failed check stops the task: the file is not used
    /// unverified.
    pub(crate) fn verify_downloaded_file(&mut self, ctx: &Ctx, path: &str) -> anyhow::Result<()> {
        let outcome = self.verify_downloaded_file_inner(ctx, path);
        // a person closes the terminal when the check is done
        self.close_visible_terminal(ctx);
        outcome
    }

    fn verify_downloaded_file_inner(&mut self, ctx: &Ctx, path: &str) -> anyhow::Result<()> {
        let dir = parent_dir(path);
        let base = go_base_name(path);
        self.event(
            "judge",
            "file",
            "",
            &format!("{base} is an important file: its checksum and signature are checked before it is used"),
        );
        self.subtask(
            3,
            &format!("Checking the checksum and signature of {base}"),
            true,
            None,
        );
        // The browser shows its downloads panel after a download: a click on
        // the page would only close it first, and the panel's pixels hide the
        // page's text lines. It is closed as a person closes it (Escape).
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "esc", None);
        }
        sleep_ctx(ctx, Duration::from_millis(300));
        let mut sig = find_signature_for(path);
        if sig.is_empty() {
            self.event(
                "act",
                "signature-file",
                "",
                "no signature next to the file: the page's signature link on its row is clicked",
            );
            match self.click_sibling_signature_link(ctx, path) {
                Ok(()) => {
                    let deadline = scaled_deadline(Duration::from_secs(25));
                    while Utc::now() < deadline && sig.is_empty() && !ctx.is_done() {
                        sleep_ctx(ctx, Duration::from_millis(400));
                        sig = find_signature_for(path);
                    }
                    if sig.is_empty() {
                        self.event(
                            "explore",
                            "signature-file",
                            "",
                            "the signature link was clicked but no signature file appeared next to the archive",
                        );
                    }
                }
                Err(err) => {
                    self.event(
                        "explore",
                        "signature-file",
                        "",
                        &format!("the signature link could not be clicked: {err}"),
                    );
                }
            }
        }
        if sig.is_empty() {
            // No signature file is next to the archive and the row's
            // signature link gave none either (kernel.org rows sign the
            // tarball with a separate [pgp] link): the download itself is what
            // the request asked for and it landed — say honestly that it was
            // not verified instead of failing the whole task over a check the
            // page did not offer.
            let note = format!(
                "downloaded {base}; no signature file next to the link — checksum/sig not verified"
            );
            self.s.memory().set_fact(
                &format!("verified:{path}"),
                "file",
                Value::Bool(false),
                0.95,
                "action",
                Duration::from_secs(30 * 60),
            );
            self.verify_note = note.clone();
            self.event("met", "file", "", &note);
            self.s
                .memory()
                .record_event("goal-met", "file", "file", &note, 0);
            self.subtask(3, &note, false, None);
            return Ok(());
        }
        let tmp = std::env::temp_dir().join(format!(".thunderhead-verify-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let sha_file = tmp.join("sha256.txt").to_string_lossy().to_string();
        let key_file = tmp.join("keyid.txt").to_string_lossy().to_string();
        let gpg_log = tmp.join("gpg.log").to_string_lossy().to_string();
        for p in [&sha_file, &key_file, &gpg_log] {
            let _ = std::fs::remove_file(p);
        }
        let sig_base = go_base_name(&sig);
        // The signature is checked with GnuPG: where the computer has no gpg
        // yet, it is installed first (as the concept space installs what a
        // task needs: with the package manager, in the visible terminal).
        if !self.ensure_gpg(ctx) {
            // GnuPG is not installed and could not be installed: the signature
            // cannot be checked, and the file that did download is still the
            // answer to the request — reported honestly, not a failed task.
            let note = format!(
                "downloaded {base}; GnuPG is not installed so the signature ({sig_base}) was not verified"
            );
            self.s.memory().set_fact(
                &format!("verified:{path}"),
                "file",
                Value::Bool(false),
                0.95,
                "action",
                Duration::from_secs(30 * 60),
            );
            self.verify_note = note.clone();
            self.event("met", "file", "", &note);
            self.s
                .memory()
                .record_event("goal-met", "file", "file", &note, 0);
            self.subtask(3, &note, false, None);
            return Ok(());
        }
        // 1. The file's digest and the signature's key id, in the visible
        //    terminal.
        let step1 = format!(
            "cd {} && sha256sum {} > {} && gpg --list-packets {} 2>/dev/null | sed -n 's/.*keyid \\([0-9A-Fa-f]\\{{16\\}}\\).*/\\1/p' | head -1 > {}",
            shell_quote(&dir),
            shell_quote(&base),
            shell_quote(&sha_file),
            shell_quote(&sig_base),
            shell_quote(&key_file)
        );
        {
            let (ran, res) = self.run_visible(
                ctx,
                &step1,
                &format!("computing the checksum of {base}"),
                None,
            );
            if ran {
                if let Err(err) = res {
                    return Err(self.fail(ctx, &format!("checking {base} failed: {err}")));
                }
            }
        }
        let digest = std::fs::read_to_string(&sha_file)
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let keyid = std::fs::read_to_string(&key_file)
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        if !digest.is_empty() {
            self.event(
                "act",
                "checksum",
                "",
                &format!("sha256 of {base}: {digest}"),
            );
        }
        // 2. The signer's public key from a key server, by the id the
        //    signature names.
        if !keyid.is_empty() {
            let step2 = format!("gpg --keyserver hkps://keyserver.ubuntu.com --recv-keys {keyid}");
            let (ran, res) = self.run_visible(
                ctx,
                &step2,
                &format!("fetching the signing key {keyid}"),
                None,
            );
            if !ran {
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.run_sync(ctx, &step2);
                }
            } else if let Err(err) = res {
                self.event(
                    "explore",
                    "signing-key",
                    "",
                    &format!("the key server did not give the key {keyid}: {err}"),
                );
            }
        }
        // 3. The signature check over the file (a .tar.sign signs the
        //    uncompressed tar, so the archive is decompressed into gpg).
        let mut verify = format!(
            "cd {} && ({} | gpg --verify {} -) > {} 2>&1",
            shell_quote(&dir),
            decompress_cmd(&base),
            shell_quote(&sig_base),
            shell_quote(&gpg_log)
        );
        if !is_tar_archive(&base) {
            verify = format!(
                "cd {} && gpg --verify {} {} > {} 2>&1",
                shell_quote(&dir),
                shell_quote(&sig_base),
                shell_quote(&base),
                shell_quote(&gpg_log)
            );
        }
        let verr: Option<anyhow::Error> = {
            let (ran, res) = self.run_visible(
                ctx,
                &verify,
                &format!("verifying the signature of {base}"),
                None,
            );
            if ran {
                res.err()
            } else {
                match self.deps.actuator.clone() {
                    Some(act) => act.run_sync(ctx, &verify).err(),
                    None => Some(anyhow::anyhow!("no actuator")),
                }
            }
        };
        let log_text = std::fs::read_to_string(&gpg_log)
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        if verr.is_some() || !log_text.contains("Good signature") {
            self.s.memory().set_fact(
                &format!("verified:{path}"),
                "file",
                Value::Bool(false),
                0.95,
                "action",
                Duration::from_secs(30 * 60),
            );
            let mut why = log_text.replace('\n', " ");
            if why.is_empty() {
                if let Some(err) = &verr {
                    why = err.to_string();
                }
            }
            return Err(self.fail(
                ctx,
                &format!("{base} did not pass the signature check — it is not what its publisher signed: {why}"),
            ));
        }
        // 4. The checksum against a published list, when one is next to the
        //    file (sha256sums.asc and friends): the digest must be in it.
        let mut checked = String::new();
        let list = find_checksum_list(&dir);
        if !list.is_empty() {
            let first_digest = digest.split_whitespace().next().unwrap_or("").to_string();
            let list_base = go_base_name(&list);
            let step = format!(
                "cd {} && grep -F {} {}",
                shell_quote(&dir),
                shell_quote(&first_digest),
                shell_quote(&list_base)
            );
            let done = || true;
            let (ran, res) = self.run_visible(
                ctx,
                &step,
                &format!("checking the checksum against {list_base}"),
                Some(&done),
            );
            if ran {
                if let Err(_err) = res {
                    self.s.memory().set_fact(
                        &format!("verified:{path}"),
                        "file",
                        Value::Bool(false),
                        0.95,
                        "action",
                        Duration::from_secs(30 * 60),
                    );
                    return Err(self.fail(
                        ctx,
                        &format!("{base} does not match the published checksum list {list_base}"),
                    ));
                }
            }
            checked = format!(" and matches {list_base}");
        }
        self.s.memory().set_fact(
            &format!("verified:{path}"),
            "file",
            Value::Bool(true),
            0.95,
            "action",
            Duration::from_secs(60 * 60),
        );
        let first_digest = digest.split_whitespace().next().unwrap_or("").to_string();
        self.s.memory().record_event(
            "goal-met",
            "file",
            "file",
            &format!(
                "{base} verified: signature good (key {keyid}), checksum {first_digest}{checked}"
            ),
            0,
        );
        self.event(
            "met",
            "state.verified",
            "",
            &format!("{base} verified: the signature is good (key {keyid}) and its sha256 is {first_digest}{checked}"),
        );
        self.subtask(
            3,
            &format!("{base} verified: signature good, checksum {first_digest}"),
            false,
            None,
        );
        Ok(())
    }

    /// Clicks the signature link ("pgp") on the page row the downloaded
    /// file's link was on — the row that carries its version.
    fn click_sibling_signature_link(&mut self, ctx: &Ctx, path: &str) -> anyhow::Result<()> {
        let Some(obs) = self.observe(ctx, true) else {
            return Err(anyhow::anyhow!("no screen to look at"));
        };
        if let Err(err) = self.s.ensure_evidence(ctx, &obs, "web.page.link", 0) {
            if ctx.is_done() {
                return Err(err);
            }
        }
        let ver = version_in(&go_base_name(path));
        let mut cands: Vec<Arc<Evidence>> = Vec::new();
        for e in obs.evidence("web.page.link") {
            let w = e.detail_string("word").to_lowercase();
            if !w.contains("pgp") && !w.contains("sign") {
                continue;
            }
            if !ver.is_empty() && !version_in_line(&e.detail_string("line"), &ver) {
                continue;
            }
            cands.push(e);
        }
        if cands.is_empty() {
            return Err(anyhow::anyhow!(
                "no signature link on the page for {}",
                go_base_name(path)
            ));
        }
        let (cx, cy) = cands[0].rect.center();
        self.event(
            "act",
            "web.page.link",
            "",
            &format!(
                "click the signature link {:?} at ({cx},{cy})",
                cands[0].detail_string("word")
            ),
        );
        match self.deps.actuator.clone() {
            Some(act) => act.click(ctx, cx, cy),
            None => Err(anyhow::anyhow!("no actuator")),
        }
    }

    /// Installs GnuPG when the computer has no gpg: the signature check needs
    /// it. It reports whether gpg is there afterwards.
    pub(crate) fn ensure_gpg(&mut self, ctx: &Ctx) -> bool {
        if tool_available("gpg") {
            return true;
        }
        let res = Resolution {
            concept_id: "gnupg".to_string(),
            act_on: "gnupg".to_string(),
            action_id: "act.install".to_string(),
            concept_name: "GnuPG".to_string(),
            params: [("name".to_string(), Value::String("gnupg".to_string()))]
                .into_iter()
                .collect(),
            ..Default::default()
        };
        let Ok(cmd) = self.fill_command(&res, "{installer} install -y {name}") else {
            return false;
        };
        self.event(
            "act",
            "act.install",
            "",
            &format!("the signature check needs GnuPG: installing it — {cmd}"),
        );
        self.subtask(
            3,
            &format!("Installing GnuPG (for the signature check): {cmd}"),
            true,
            None,
        );
        let done = || tool_available("gpg");
        if self
            .run_install(
                ctx,
                &format!("DEBIAN_FRONTEND=noninteractive {cmd}"),
                "installing GnuPG",
                Some(&done),
            )
            .is_some()
        {
            return false;
        }
        forget_command_works();
        tool_available("gpg")
    }
}

/// Ranks two file manager windows: the active one first (the window just
/// opened or clicked), then the one on top of the stack, then the larger one.
/// A second Thunar window left open by an earlier task must not hide the one
/// being worked in.
pub fn better_fm_window(a: &X11Window, b: &X11Window) -> bool {
    if a.active != b.active {
        return a.active;
    }
    if a.stack_rank != b.stack_rank {
        return tag_rank(a.stack_rank) > tag_rank(b.stack_rank);
    }
    a.width * a.height > b.width * b.height
}

/// Lists the folders a download lands in on this computer (the XDG download
/// folder, ~/Downloads).
pub fn downloads_folders() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let add = |out: &mut Vec<String>, d: String| {
        if !d.is_empty()
            && !contains_string(out, &d)
            && std::fs::metadata(&d).map(|m| m.is_dir()).unwrap_or(false)
        {
            out.push(d);
        }
    };
    let d = downloads_dir();
    if !d.is_empty() {
        add(&mut out, d);
    }
    if let Ok(h) = std::env::var("HOME") {
        if !h.is_empty() {
            add(&mut out, join_path(&h, "Downloads"));
        }
    }
    out
}

/// One archive file in a Downloads folder.
#[derive(Clone, Debug)]
pub struct ArchiveCandidate {
    pub path: String,
    pub mod_time: DateTime<Utc>,
}

/// Lists the archive files in the Downloads folders, the most recently
/// written first (equal times in name order). An archive being downloaded
/// (.part, .crdownload, .tmp) is not one yet.
pub fn downloads_archives() -> Vec<ArchiveCandidate> {
    let mut out: Vec<ArchiveCandidate> = Vec::new();
    for dir in downloads_folders() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir || name.starts_with('.') || !is_archive_file(&name) {
                continue;
            }
            if name.ends_with(".part") || name.ends_with(".crdownload") || name.ends_with(".tmp") {
                continue;
            }
            let p = join_path(&dir, &name);
            let Ok(md) = std::fs::metadata(&p) else {
                continue;
            };
            if md.len() == 0 {
                continue;
            }
            let mod_time = md
                .modified()
                .map(DateTime::<Utc>::from)
                .unwrap_or_else(|_| {
                    DateTime::<Utc>::from_timestamp(0, 0).unwrap_or(DateTime::<Utc>::UNIX_EPOCH)
                });
            out.push(ArchiveCandidate { path: p, mod_time });
        }
    }
    out.sort_by(|a, b| {
        if a.mod_time != b.mod_time {
            b.mod_time.cmp(&a.mod_time)
        } else {
            a.path.cmp(&b.path)
        }
    });
    out
}

/// The most recently written archive file in the Downloads folders: what "the
/// downloaded archive" is when no download was recorded in this session. ""
/// when there is none.
pub fn newest_archive_in_downloads() -> String {
    match downloads_archives().first() {
        Some(a) => a.path.clone(),
        None => String::new(),
    }
}

/// The archive file suffixes, longest first so that ".tar.gz" is stripped
/// before ".gz".
pub const ARCHIVE_SUFFIXES: &[&str] = &[
    ".tar.gz",
    ".tar.xz",
    ".tar.bz2",
    ".tar.zst",
    ".tar.lz",
    ".tar.lzma",
    ".tgz",
    ".txz",
    ".tbz2",
    ".tbz",
    ".tar",
    ".zip",
    ".jar",
    ".7z",
    ".rar",
    ".deb",
    ".rpm",
    ".gz",
    ".xz",
    ".bz2",
    ".zst",
];

/// The name an archive unpacks to: its file name without the archive suffix
/// ("test.tar.gz" → "test", "pkg.deb" → "pkg").
pub fn archive_stem(base: &str) -> String {
    let low = base.to_lowercase();
    for suf in ARCHIVE_SUFFIXES {
        if low.ends_with(suf) && base.len() > suf.len() {
            return base[..base.len() - suf.len()].to_string();
        }
    }
    if let Some(i) = base.rfind('.') {
        if i > 0 {
            return base[..i].to_string();
        }
    }
    base.to_string()
}

/// Lists the entries an archive holds: a zip is read with the zip reader (its
/// central directory), a tarball with tar's own listing (`tar -tf`). Empty
/// when the archive cannot be listed (not an archive, a format with no reader
/// here).
pub fn archive_entries(path: &str) -> Vec<String> {
    let low = path.to_lowercase();
    if low.ends_with(".zip") || low.ends_with(".jar") {
        return zip_entry_names(path).unwrap_or_default();
    }
    if is_tar_archive(&low) && command_works_cached("tar") {
        if let Some(out) = run_with_timeout("tar", &["-tf", path], Duration::from_secs(10)) {
            return out
                .lines()
                .map(|ln| ln.trim().to_string())
                .filter(|ln| !ln.is_empty())
                .collect();
        }
        return Vec::new();
    }
    Vec::new()
}

/// Reads the entry names from a zip file's central directory (Go's
/// `archive/zip` `File.Name` list), `None` when the file is not a readable
/// zip archive.
fn zip_entry_names(path: &str) -> Option<Vec<String>> {
    let data = std::fs::read(path).ok()?;
    if data.len() < 22 {
        return None;
    }
    // The End Of Central Directory record: the last one in the file.
    let search_from = data.len().saturating_sub(22 + 0xffff);
    let mut eocd = None;
    let mut i = data.len() - 22;
    loop {
        if data[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            let comment_len = u16::from_le_bytes([data[i + 20], data[i + 21]]) as usize;
            if i + 22 + comment_len == data.len() {
                eocd = Some(i);
                break;
            }
        }
        if i == search_from {
            break;
        }
        i -= 1;
    }
    let eocd = eocd?;
    let total = u16::from_le_bytes([data[eocd + 10], data[eocd + 11]]) as usize;
    let cd_size = u32::from_le_bytes([
        data[eocd + 12],
        data[eocd + 13],
        data[eocd + 14],
        data[eocd + 15],
    ]) as usize;
    let cd_off = u32::from_le_bytes([
        data[eocd + 16],
        data[eocd + 17],
        data[eocd + 18],
        data[eocd + 19],
    ]) as usize;
    if total == 0xffff || cd_off == 0xffff_ffff || cd_off + cd_size > data.len() {
        return None; // zip64 or a truncated directory: not listed
    }
    let mut out: Vec<String> = Vec::with_capacity(total);
    let mut p = cd_off;
    for _ in 0..total {
        if p + 46 > data.len() || data[p..p + 4] != [0x50, 0x4b, 0x01, 0x02] {
            return None;
        }
        let name_len = u16::from_le_bytes([data[p + 28], data[p + 29]]) as usize;
        let extra_len = u16::from_le_bytes([data[p + 30], data[p + 31]]) as usize;
        let comment_len = u16::from_le_bytes([data[p + 32], data[p + 33]]) as usize;
        let name_end = p + 46 + name_len;
        if name_end > data.len() {
            return None;
        }
        out.push(String::from_utf8_lossy(&data[p + 46..name_end]).into_owned());
        p = name_end + extra_len + comment_len;
    }
    Some(out)
}

/// Runs a command and returns its standard output, killing it when it takes
/// longer than `timeout` (`None` on a non-zero exit or a timeout).
fn run_with_timeout(cmd: &str, args: &[&str], timeout: Duration) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if start.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => break None,
        }
    };
    let buf = reader.join().unwrap_or_default();
    let status = status?;
    if !status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Reads the entries of an archive and reports the one folder every entry is
/// inside (a tarball of a source tree: linux-6.1.197), "" when the entries
/// sit loose at the top level (or the archive cannot be listed).
pub fn archive_top_dir(path: &str) -> String {
    let names = archive_entries(path);
    let mut top = String::new();
    for n in &names {
        let mut n = n.as_str();
        if let Some(rest) = n.strip_prefix("./") {
            n = rest;
        }
        if let Some(rest) = n.strip_prefix('/') {
            n = rest;
        }
        if n.is_empty() || n == "." {
            continue;
        }
        if let Some(i) = n.find('/') {
            if i > 0 {
                let first = &n[..i];
                if top.is_empty() {
                    top = first.to_string();
                } else if top != first {
                    return String::new();
                }
                continue;
            }
        }
        // A loose file at the top level: the archive does not unpack into one
        // folder of its own.
        if !n.ends_with('/') {
            return String::new();
        }
    }
    top
}

/// Counts the regular files below `dir` (recursively), stopping once `limit`
/// is reached.
pub fn count_files_in(dir: &str, limit: i32) -> i32 {
    let mut n = 0i32;
    let mut stack = vec![std::path::PathBuf::from(dir)];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        let mut names: Vec<std::fs::DirEntry> = entries.flatten().collect();
        names.sort_by_key(|e| e.file_name());
        for e in names {
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir {
                stack.push(e.path());
                continue;
            }
            n += 1;
            if limit > 0 && n >= limit {
                return n;
            }
        }
    }
    n
}

/// Returns the shell line that unpacks the archive at `archive` into the
/// folder `dest` (made with mkdir -p when missing), using a tool that is
/// installed on this computer: tar for tarballs, unzip (or a 7-Zip, or
/// Python's zipfile) for a zip, dpkg-deb for a .deb, 7z for a 7z, unrar for a
/// rar, gzip/xz/bzip2 for a single compressed file. `why` says what tool is
/// missing when the format cannot be unpacked here.
pub fn archive_unpack_line(archive: &str, dest: &str) -> (String, String) {
    let low = archive.to_lowercase();
    let q = shell_quote(archive);
    let dq = shell_quote(dest);
    let mk = format!("mkdir -p -- {dq} && ");
    let seven = || pick_tool(&["7z".to_string(), "7za".to_string(), "7zr".to_string()]);
    if low.ends_with(".zip") || low.ends_with(".jar") {
        if command_works_cached("unzip") {
            return (format!("{mk}unzip -o -q {q} -d {dq}"), String::new());
        }
        let t = seven();
        if !t.is_empty() {
            return (format!("{mk}{t} x -y -o{dq} {q}"), String::new());
        }
        if command_works_cached("python3") {
            return (format!("{mk}python3 -m zipfile -e {q} {dq}"), String::new());
        }
        return (
            String::new(),
            "no unzip tool is installed (needs unzip, p7zip or python3)".to_string(),
        );
    }
    if low.ends_with(".deb") {
        if command_works_cached("dpkg-deb") {
            return (format!("{mk}dpkg-deb -x {q} {dq}"), String::new());
        }
        if command_works_cached("ar") && command_works_cached("tar") {
            return (
                format!(
                    "{mk} && cd {dq} && ar x {q} && tar -xf data.tar.* && rm -f data.tar.* control.tar.* debian-binary"
                ),
                String::new(),
            );
        }
        return (
            String::new(),
            "no dpkg-deb (or ar) is installed to unpack a .deb".to_string(),
        );
    }
    if low.ends_with(".7z") {
        let t = seven();
        if !t.is_empty() {
            return (format!("{mk}{t} x -y -o{dq} {q}"), String::new());
        }
        return (
            String::new(),
            "no 7-Zip is installed to unpack a .7z (needs p7zip-full)".to_string(),
        );
    }
    if low.ends_with(".rar") {
        if command_works_cached("unrar") {
            return (format!("{mk}unrar x -o+ {q} {dq}/"), String::new());
        }
        let t = seven();
        if !t.is_empty() {
            return (format!("{mk}{t} x -y -o{dq} {q}"), String::new());
        }
        return (
            String::new(),
            "no RAR tool is installed to unpack a .rar (needs unrar or p7zip-full)".to_string(),
        );
    }
    if is_tar_archive(&low) {
        if command_works_cached("tar") {
            return (
                format!("mkdir -p -- {dq} && tar -xf {q} -C {dq}"),
                String::new(),
            );
        }
        return (
            String::new(),
            "no tar is installed to unpack a tarball".to_string(),
        );
    }
    if low.ends_with(".gz") {
        if command_works_cached("gzip") {
            return (
                format!(
                    "{mk}gzip -dc {q} > {}",
                    shell_quote(&join_path(dest, &archive_stem(&go_base_name(archive))))
                ),
                String::new(),
            );
        }
        return (
            String::new(),
            "no gzip is installed to unpack a .gz".to_string(),
        );
    }
    if low.ends_with(".xz") {
        if command_works_cached("xz") {
            return (
                format!(
                    "{mk}xz -dc {q} > {}",
                    shell_quote(&join_path(dest, &archive_stem(&go_base_name(archive))))
                ),
                String::new(),
            );
        }
        return (
            String::new(),
            "no xz is installed to unpack a .xz".to_string(),
        );
    }
    if low.ends_with(".bz2") {
        if command_works_cached("bzip2") {
            return (
                format!(
                    "{mk}bzip2 -dc {q} > {}",
                    shell_quote(&join_path(dest, &archive_stem(&go_base_name(archive))))
                ),
                String::new(),
            );
        }
        return (
            String::new(),
            "no bzip2 is installed to unpack a .bz2".to_string(),
        );
    }
    (String::new(), String::new())
}

/// Lists a folder's entries (no hidden files), sorted.
pub fn dir_names(dir: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with('.') {
            out.push(name);
        }
    }
    out.sort();
    out
}

/// The set of a folder's entries by name.
pub fn dir_entries(dir: &str) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = BTreeSet::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in entries.flatten() {
        out.insert(e.file_name().to_string_lossy().to_string());
    }
    out
}

/// A folder entry that was not in `before`: the folder an archive unpacked
/// to (the newest such one).
pub fn new_entry(before: &BTreeSet<String>, dir: &str) -> String {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return String::new();
    };
    let mut fresh: Vec<String> = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !before.contains(&name) {
            fresh.push(name);
        }
    }
    if fresh.is_empty() {
        return String::new();
    }
    fresh.sort();
    for n in &fresh {
        let p = join_path(dir, n);
        if std::fs::metadata(&p).map(|m| m.is_dir()).unwrap_or(false) {
            return p;
        }
    }
    join_path(dir, &fresh[0])
}

/// The command that unpacks an archive, by its extension (the plain form: a
/// tool is picked for the format; the installed tools are checked by
/// [`archive_unpack_line`]).
pub fn unpack_command(base: &str) -> String {
    let low = base.to_lowercase();
    if low.ends_with(".zip") || low.ends_with(".jar") {
        return format!("unzip -o {}", shell_quote(base));
    }
    if is_tar_archive(&low) {
        return format!("tar -xf {}", shell_quote(base));
    }
    if low.ends_with(".deb") {
        return format!(
            "dpkg-deb -x {} {}",
            shell_quote(base),
            shell_quote(&archive_stem(base))
        );
    }
    if low.ends_with(".7z") {
        return format!("7z x -y {}", shell_quote(base));
    }
    if low.ends_with(".rar") {
        return format!("unrar x -o+ {}", shell_quote(base));
    }
    String::new()
}

/// Quotes a path for a shell command line.
pub fn shell_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Reports whether a file is a (possibly compressed) tar archive.
pub fn is_tar_archive(base: &str) -> bool {
    let low = base.to_lowercase();
    [
        ".tar", ".tar.xz", ".txz", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.zst",
    ]
    .iter()
    .any(|suf| low.ends_with(suf))
}

/// The command that writes an archive's uncompressed tar to stdout (a
/// .tar.sign signs the tar, not the compressed file).
pub fn decompress_cmd(base: &str) -> String {
    let low = base.to_lowercase();
    if low.ends_with(".tar.xz") || low.ends_with(".txz") {
        return format!("xz -dc {}", shell_quote(base));
    }
    if low.ends_with(".tar.gz") || low.ends_with(".tgz") {
        return format!("gzip -dc {}", shell_quote(base));
    }
    if low.ends_with(".tar.bz2") || low.ends_with(".tbz2") {
        return format!("bzip2 -dc {}", shell_quote(base));
    }
    if low.ends_with(".tar.zst") {
        return format!("zstd -dc {}", shell_quote(base));
    }
    format!("cat {}", shell_quote(base))
}

/// Finds a version number in a file name ("linux-7.3.11.tar.xz" → "7.3.11"),
/// "" when there is none.
pub fn version_in(base: &str) -> String {
    let b = base.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let mut j = i;
        let mut dots = 0;
        while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.') {
            if b[j] == b'.' {
                dots += 1;
            }
            j += 1;
        }
        if dots >= 1 {
            return base[i..j].trim_matches('.').to_string();
        }
        i = j;
    }
    String::new()
}

/// Reports whether a page line names a version: the version's digits are at
/// the start of the line's own digits (a misread digit is tolerated —
/// "7.3.11" read as "7.3.)1" still starts with 731).
pub fn version_in_line(line: &str, version: &str) -> bool {
    let vd = digits_of(version);
    if vd.is_empty() {
        return false;
    }
    let line = if line.len() > 80 {
        &line[..floor_char_boundary(line, 80)]
    } else {
        line
    };
    let ld = digits_of(line);
    let vb = vd.as_bytes();
    let lb = ld.as_bytes();
    let mut n = 0usize;
    while n < vb.len() && n < lb.len() && vb[n] == lb[n] {
        n += 1;
    }
    n * 10 >= vb.len() * 6
}

/// The largest byte index <= `i` that is a char boundary of `s`.
fn floor_char_boundary(s: &str, i: usize) -> usize {
    let mut i = i.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// The version number the selector names: its run of digit words ("version 6
/// 1 197" → "6.1.197"), "" when it names none.
pub fn requested_version(sel: &[String]) -> String {
    let mut groups: Vec<String> = Vec::new();
    for w in sel {
        if all_digits(w) {
            groups.push(w.clone());
            continue;
        }
        if !groups.is_empty() {
            break;
        }
    }
    if groups.len() < 2 {
        return String::new();
    }
    groups.join(".")
}

/// Splits a word into its digit runs ("6.1.197" → ["6","1","197"], "(k18.71"
/// → ["18","71"]).
pub fn version_groups(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for r in s.chars() {
        if r.is_ascii_digit() {
            cur.push(r);
            continue;
        }
        if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The word on a page row that reads as its version number: a token with a
/// dot and digits ("6.1.197", "5.15.227", "(k18.71"), never a file name
/// ("inc.patch") or a bare number.
pub fn row_version_token(line: &str) -> (String, Vec<String>) {
    for tok in line.split_whitespace() {
        if !tok.contains('.') {
            continue;
        }
        let g = version_groups(tok);
        if g.is_empty() {
            continue;
        }
        return (tok.to_string(), g);
    }
    (String::new(), Vec::new())
}

/// Rates how a row's version column reads against the asked version: the
/// whole version is compared group by group, never a fragment of it. The
/// exact reading scores highest; a reading whose leading group was garbled
/// while the rest of the version reads exactly ("(k18.71" for 6.18.71) still
/// scores; another version scores nothing.
pub fn row_version_score(line: &str, version: &str) -> i32 {
    let want = version_groups(version);
    if want.is_empty() {
        return 0;
    }
    let (tok, got) = row_version_token(line);
    if tok.is_empty() || got.is_empty() {
        return 0;
    }
    if got.len() == want.len() && got.iter().zip(want.iter()).all(|(a, b)| a == b) {
        return 300;
    }
    // The first group may be garbled into symbols ("6." read as "(k"): the
    // rest of the version must still read whole and in order.
    if got.len() >= 2 && got.len() < want.len() {
        let tail = &want[want.len() - got.len()..];
        if tail.iter().zip(got.iter()).all(|(a, b)| a == b) {
            return 200;
        }
    }
    0
}

/// Reports whether a row names a version number that is not the asked one
/// (the row belongs to another version).
pub fn row_has_other_version(line: &str, version: &str) -> bool {
    let (tok, _) = row_version_token(line);
    !tok.is_empty() && row_version_score(line, version) == 0
}

/// The digits of a string.
pub fn digits_of(s: &str) -> String {
    s.chars().filter(|r| r.is_ascii_digit()).collect()
}

/// The signature file next to a file: base+".sign", or the archive's
/// ".tar.sign" ("linux-7.3.11.tar.xz" → "linux-7.3.11.tar.sign").
pub fn find_signature_for(path: &str) -> String {
    let dir = parent_dir(path);
    let base = go_base_name(path);
    let mut cands: Vec<String> = Vec::new();
    let add = |cands: &mut Vec<String>, s: String| {
        if !s.is_empty() && !contains_string(cands, &s) {
            cands.push(s);
        }
    };
    add(&mut cands, format!("{base}.sign"));
    add(&mut cands, format!("{base}.asc"));
    add(&mut cands, format!("{base}.sig"));
    for suf in [".xz", ".gz", ".bz2", ".zst"] {
        if let Some(t) = base.strip_suffix(suf) {
            add(&mut cands, format!("{t}.sign"));
            add(&mut cands, format!("{t}.asc"));
            break;
        }
    }
    for c in &cands {
        let p = join_path(&dir, c);
        if std::fs::metadata(&p).map(|m| m.len() > 0).unwrap_or(false) {
            return p;
        }
    }
    String::new()
}

/// A published checksum list in a folder (sha256sums.asc, SHA256SUMS, a
/// .sha256 next to the file), "" when there is none.
pub fn find_checksum_list(dir: &str) -> String {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return String::new();
    };
    for e in entries.flatten() {
        if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        let low = name.to_lowercase();
        if low.contains("sha256sum")
            || low.contains("sha256sums")
            || low.ends_with(".sha256")
            || low.contains("checksums")
        {
            let p = join_path(dir, &name);
            if std::fs::metadata(&p).map(|m| m.len() > 0).unwrap_or(false) {
                return p;
            }
        }
    }
    String::new()
}

/// Go's `filepath.Abs` (no symlink resolution): the path made absolute
/// against the current directory, cleaned.
fn go_abs(p: &str) -> String {
    if p.starts_with('/') {
        return clean_go_path(p);
    }
    match std::env::current_dir() {
        Ok(cwd) => clean_go_path(&join_path(&cwd.to_string_lossy(), p)),
        Err(_) => clean_go_path(p),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder the request names is the file manager's own step, not an
    /// unpacked artifact; the folder remembered as the last extraction is
    /// (Go `TestArtifactStepDoesNotHijackNamedFolder`).
    #[test]
    fn artifact_step_does_not_hijack_named_folder() {
        let s = crate::test_support::new_test_space();
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "open the Downloads folder in the file manager".into(),
            ..Default::default()
        });
        assert!(
            !r.is_artifact_folder("~/Downloads"),
            "~/Downloads taken for an unpacked artifact: a named folder is the file manager's own step"
        );
        s.memory().set_fact(
            "last.extracted",
            "folder",
            serde_json::json!("/root/linux-7.3"),
            0.95,
            "action",
            Duration::from_secs(3600),
        );
        assert!(r.is_artifact_folder("/root/linux-7.3"), "the unpacked folder is an artifact");
        assert!(!r.is_artifact_folder("~/Downloads"), "a named folder is not the unpacked artifact");
    }

    #[test]
    fn shell_quote_wraps_in_single_quotes() {
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("/tmp/a b"), "'/tmp/a b'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn archive_stem_strips_the_archive_suffix() {
        assert_eq!(archive_stem("test.tar.gz"), "test");
        assert_eq!(archive_stem("pkg.deb"), "pkg");
        assert_eq!(archive_stem("linux-6.1.197.tar.xz"), "linux-6.1.197");
        assert_eq!(archive_stem("foo.zip"), "foo");
        assert_eq!(archive_stem("plain"), "plain");
        assert_eq!(archive_stem("a.b"), "a");
    }

    #[test]
    fn is_tar_archive_and_decompress_cmd() {
        for (name, want) in [
            ("a.tar", true),
            ("a.tar.xz", true),
            ("a.txz", true),
            ("a.tar.gz", true),
            ("a.tgz", true),
            ("a.tar.bz2", true),
            ("a.tbz2", true),
            ("a.tar.zst", true),
            ("a.zip", false),
        ] {
            assert_eq!(is_tar_archive(name), want, "is_tar_archive({name})");
        }
        assert_eq!(decompress_cmd("a.tar.xz"), "xz -dc 'a.tar.xz'");
        assert_eq!(decompress_cmd("a.tar.gz"), "gzip -dc 'a.tar.gz'");
        assert_eq!(decompress_cmd("a.tar.bz2"), "bzip2 -dc 'a.tar.bz2'");
        assert_eq!(decompress_cmd("a.tar.zst"), "zstd -dc 'a.tar.zst'");
        assert_eq!(decompress_cmd("a.tar"), "cat 'a.tar'");
    }

    #[test]
    fn version_in_finds_the_number_in_a_file_name() {
        assert_eq!(version_in("linux-7.3.11.tar.xz"), "7.3.11");
        assert_eq!(version_in("which-2.23.tar.gz"), "2.23");
        assert_eq!(version_in("python-3.15.3"), "3.15.3");
        assert_eq!(version_in("kernel"), "");
        // A single dotted group still trims down to its digits: Go's
        // versionIn scans the digit-and-dot run "7." and trims the dot.
        assert_eq!(version_in("linux-7.tar.xz"), "7");
    }

    #[test]
    fn version_in_line_tolerates_a_misread_digit() {
        assert!(version_in_line("linux-7.3.11.tar.xz", "7.3.11"));
        assert!(version_in_line("linux-7.3.)1.tar.xz", "7.3.11"));
        assert!(!version_in_line("linux-7.4.1.tar.xz", "7.3.11"));
        assert!(!version_in_line("linux-6.1.197.tar.xz", "7.3.11"));
    }

    #[test]
    fn requested_version_and_row_score() {
        let sel = |s: &str| {
            s.split_whitespace()
                .map(|w| w.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            requested_version(&sel("download version 6 1 197")),
            "6.1.197"
        );
        assert_eq!(requested_version(&sel("download version 6")), "");
        assert_eq!(requested_version(&sel("download")), "");

        assert_eq!(
            row_version_score("linux 6.1.197 tar xz 2023-01-01", "6.1.197"),
            300
        );
        assert_eq!(row_version_score("(k18.71 tar xz", "6.18.71"), 200);
        assert_eq!(row_version_score("linux 6.1.195 tar xz", "6.1.197"), 0);
        assert_eq!(row_version_score("no version here", "6.1.197"), 0);
        assert!(row_has_other_version("linux 6.1.195 tar xz", "6.1.197"));
        assert!(!row_has_other_version("linux 6.1.197 tar xz", "6.1.197"));
        assert!(!row_has_other_version("no version here", "6.1.197"));
    }

    #[test]
    fn version_groups_and_digits() {
        assert_eq!(version_groups("6.1.197"), vec!["6", "1", "197"]);
        assert_eq!(version_groups("(k18.71"), vec!["18", "71"]);
        assert!(version_groups("abc").is_empty());
        assert_eq!(digits_of("7.3.11"), "7311");
        assert_eq!(digits_of("abc"), "");
        let (tok, g) = row_version_token("linux 5.15.227 tar");
        assert_eq!(tok, "5.15.227");
        assert_eq!(g, vec!["5", "15", "227"]);
        let (tok, g) = row_version_token("inc.patch");
        assert_eq!(tok, "");
        assert!(g.is_empty());
        let (tok, _) = row_version_token("no token here");
        assert_eq!(tok, "");
    }

    #[test]
    fn unpack_command_by_extension() {
        assert_eq!(unpack_command("a.zip"), "unzip -o 'a.zip'");
        assert_eq!(unpack_command("a.tar.gz"), "tar -xf 'a.tar.gz'");
        assert_eq!(unpack_command("a.deb"), "dpkg-deb -x 'a.deb' 'a'");
        assert_eq!(unpack_command("a.7z"), "7z x -y 'a.7z'");
        assert_eq!(unpack_command("a.rar"), "unrar x -o+ 'a.rar'");
        assert_eq!(unpack_command("a.txt"), "");
    }

    #[test]
    fn archive_top_dir_of_a_tmp_zip() {
        // Build a minimal stored zip with two entries under one folder and a
        // loose file, in a temp dir, and check the top-level folder reading.
        let dir = std::env::temp_dir().join(format!("th-artifacts-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let one = dir.join("one.zip");
        let two = dir.join("two.zip");
        std::fs::write(
            &one,
            stored_zip(&["tree-1.0/", "tree-1.0/README", "tree-1.0/src/main.c"]),
        )
        .unwrap();
        std::fs::write(&two, stored_zip(&["README", "src/main.c"])).unwrap();
        assert_eq!(
            archive_entries(&one.to_string_lossy()),
            vec!["tree-1.0/", "tree-1.0/README", "tree-1.0/src/main.c"]
        );
        assert_eq!(archive_top_dir(&one.to_string_lossy()), "tree-1.0");
        assert_eq!(archive_top_dir(&two.to_string_lossy()), "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A zip with empty (stored) entries, central directory and end record,
    /// so the name reader can be checked without any compression.
    fn stored_zip(names: &[&str]) -> Vec<u8> {
        let mut data: Vec<u8> = Vec::new();
        let mut central: Vec<u8> = Vec::new();
        for n in names {
            let off = data.len() as u32;
            let nb = n.as_bytes();
            // local file header
            data.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
            data.extend_from_slice(&20u16.to_le_bytes()); // version
            data.extend_from_slice(&0u16.to_le_bytes()); // flags
            data.extend_from_slice(&0u16.to_le_bytes()); // method: stored
            data.extend_from_slice(&0u16.to_le_bytes()); // time
            data.extend_from_slice(&0u16.to_le_bytes()); // date
            data.extend_from_slice(&0u32.to_le_bytes()); // crc (unchecked by the name reader)
            data.extend_from_slice(&0u32.to_le_bytes()); // compressed size
            data.extend_from_slice(&0u32.to_le_bytes()); // uncompressed size
            data.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            data.extend_from_slice(&0u16.to_le_bytes()); // extra len
            data.extend_from_slice(nb);
            // central directory entry
            central.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes()); // extra
            central.extend_from_slice(&0u16.to_le_bytes()); // comment
            central.extend_from_slice(&0u16.to_le_bytes()); // disk
            central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            central.extend_from_slice(&off.to_le_bytes());
            central.extend_from_slice(nb);
        }
        let cd_off = data.len() as u32;
        let cd_size = central.len() as u32;
        data.extend_from_slice(&central);
        // EOCD
        data.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        data.extend_from_slice(&0u16.to_le_bytes());
        data.extend_from_slice(&0u16.to_le_bytes());
        data.extend_from_slice(&(names.len() as u16).to_le_bytes());
        data.extend_from_slice(&(names.len() as u16).to_le_bytes());
        data.extend_from_slice(&cd_size.to_le_bytes());
        data.extend_from_slice(&cd_off.to_le_bytes());
        data.extend_from_slice(&0u16.to_le_bytes());
        data
    }

    #[test]
    fn dir_names_and_entries_skip_hidden_files() {
        let dir = std::env::temp_dir().join(format!("th-artifacts-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("b.txt"), "b").unwrap();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        std::fs::write(dir.join(".hidden"), "h").unwrap();
        let ds = dir.to_string_lossy().to_string();
        assert_eq!(dir_names(&ds), vec!["a.txt", "b.txt"]);
        assert_eq!(dir_entries(&ds).len(), 3);
        // countFilesIn walks every non-directory entry, hidden files included.
        assert_eq!(count_files_in(&ds, 0), 3);
        assert_eq!(count_files_in(&ds, 1), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_signature_and_checksum_list_next_to_a_file() {
        let dir = std::env::temp_dir().join(format!("th-artifacts-sig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("linux-7.3.11.tar.xz");
        std::fs::write(&f, "x").unwrap();
        std::fs::write(dir.join("linux-7.3.11.tar.sign"), "sig").unwrap();
        assert_eq!(
            find_signature_for(&f.to_string_lossy()),
            dir.join("linux-7.3.11.tar.sign")
                .to_string_lossy()
                .to_string()
        );
        std::fs::write(dir.join("sha256sums.asc"), "digest").unwrap();
        assert_eq!(
            find_checksum_list(&dir.to_string_lossy()),
            dir.join("sha256sums.asc").to_string_lossy().to_string()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_entry_finds_the_fresh_folder() {
        let dir = std::env::temp_dir().join(format!("th-artifacts-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old.txt"), "o").unwrap();
        let before = dir_entries(&dir.to_string_lossy());
        std::fs::create_dir_all(dir.join("unpacked")).unwrap();
        let got = new_entry(&before, &dir.to_string_lossy());
        assert_eq!(got, dir.join("unpacked").to_string_lossy().to_string());
        std::fs::remove_dir_all(dir.join("unpacked")).unwrap();
        assert_eq!(new_entry(&before, &dir.to_string_lossy()), "");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod r5a_tests {
    use super::*;

    /// Go `TestR5aKernelVersionRowScores`: the readings of kernel.org's
    /// releases table as the page text prober read them off the live page
    /// (bold 13 px, subpixel antialiased): only some rows come back whole,
    /// the rest carry garbled digits — and none of them may stand for another
    /// version.
    #[test]
    fn r5a_kernel_version_row_scores() {
        let rows: &[(&str, i32)] = &[
            (
                "longterm 6.1.197 2026-12-30 tarball pgp patch browse changelog",
                300,
            ),
            ("longterm 6.18.71 2026-12-23 tarball pgp patch browse", 0),
            ("longterm 6.6.167 2026-12-30 tarball pgp patch browse", 0),
            ("longterm 6.12.124 2026-12-30 tarball pgp patch browse", 0),
            ("longterm 5.15.227 2026-12-01 tarball pgp patch browse", 0),
            // as read off the live page: the version column garbled
            ("[Cmgtemn-. (k18.71 2()2@]2-23 [tarba[t] [pgp] [patch]", 0),
            ("[Cmgtemn-. 6.(k167 2()2@]2-3() [tarba[t] [pgp] [patch]", 0),
            ("[Cmgtemn-. (k1;!.124 2()2@]2-3() [tarba[t] [pgp]", 0),
            ("[Cmgtemn-. (k1.m 2()2@]2-3() [tarba[t] [pgp] [patch]", 0),
            ("[Cmgtemn-. 5.15.227 [EC)L] 2()2@]2-m [tarba[t] [M]p]", 0),
            ("stabIe-. 7.%g 2()2@]2-23 [tarba[t] [pgp] [patch]", 0),
        ];
        for (line, score) in rows {
            assert_eq!(
                row_version_score(line, "6.1.197"),
                *score,
                "rowVersionScore({line:?}, 6.1.197)"
            );
        }
        // The leading group garbled while the rest of the version reads whole:
        // "(k18.71" is 6.18.71 (200), never 6.1.197.
        assert_eq!(
            row_version_score("[Cmgtemn-. (k18.71 2()2@]2-23 tarball", "6.18.71"),
            200
        );
        assert_eq!(
            row_version_score("[Cmgtemn-. (k18.71 2()2@]2-23 tarball", "6.1.197"),
            0
        );
        // A whole version read with one garbled group is not another version.
        assert_eq!(
            row_version_score("longterm 6.1.197 2026-12-30 tarball", "6.18.71"),
            0
        );
        assert!(
            row_has_other_version("[Cmgtemn-. 6.(k167 2()2@]2-3() [tarba[t]", "6.1.197"),
            "a row whose version reads (k167 is another version's row"
        );
        assert!(
            !row_has_other_version("longterm 6.1.197 2026-12-30 tarball", "6.1.197"),
            "the 6.1.197 row is not another version's row"
        );
    }

    /// Go `TestR5aRequestedVersion`: the request's version is its run of digit
    /// words: "download version 6.1.197" → "6.1.197"; a name without a dotted
    /// version ("download the link hello 2 12") still counts as a version for
    /// a file name.
    #[test]
    fn r5a_requested_version() {
        let cases: &[(&str, &str)] = &[
            ("version 6 1 197", "6.1.197"),
            ("download version 6 1 197", "6.1.197"),
            ("hello 2 12 tar gz", "2.12"),
            ("click downloads", ""),
            ("checksum sha512", ""),
        ];
        for (sel, want) in cases {
            let fields: Vec<String> = sel.split_whitespace().map(|s| s.to_string()).collect();
            assert_eq!(
                requested_version(&fields),
                *want,
                "requestedVersion({sel:?})"
            );
        }
    }
}

/// Go: `browserui_test.go` — `versionInLine`/`versionIn` on the page's rows
/// and the signature looked for next to an archive (`findSignatureFor`,
/// `unpackCommand`).
#[cfg(test)]
mod archive_signature_tests {
    use super::*;

    /// The version of a downloaded file picks its row on the page even when
    /// a digit is misread: "7.3.11" read as "7.3.)1" still starts with 731
    /// (Go: `TestVersionInLine`).
    #[test]
    fn version_in_line_matches_a_misread_digit() {
        let line = "stable 7.3.)1 2()26--12-23 [tarba[(l pgp patch [inc. patchl [vievV diff browse [changelog]";
        assert!(
            version_in_line(line, "7.3.11"),
            "the stable row must match 7.3.11"
        );
        assert!(
            !version_in_line(
                "rnainl.ine-. 7.4 2()2%12-2() [tarball] [pgp] patch",
                "7.3.11"
            ),
            "the mainline row must not match 7.3.11"
        );
        assert_eq!(version_in("linux-7.3.11.tar.xz"), "7.3.11");
    }

    /// The signature is looked for next to the archive: a ".tar.sign" signs
    /// the uncompressed tar of "linux-7.3.11.tar.xz"
    /// (Go: `TestFindSignatureFor`).
    #[test]
    fn find_signature_for_reads_the_neighbouring_signature() {
        let dir = crate::test_support::TempDir::new("sig");
        let archive = dir.join("linux-7.3.11.tar.xz");
        std::fs::write(&archive, b"x").expect("write");
        assert_eq!(
            find_signature_for(&archive),
            "",
            "no signature was written yet"
        );
        let sig_path = dir.join("linux-7.3.11.tar.sign");
        std::fs::write(&sig_path, b"sig").expect("write");
        assert_eq!(find_signature_for(&archive), sig_path);
        assert_eq!(
            unpack_command("linux-7.3.11.tar.xz"),
            "tar -xf 'linux-7.3.11.tar.xz'"
        );
        assert_eq!(
            unpack_command("notes.txt"),
            "",
            "a text file is not an archive"
        );
    }
}

/// Phase-A ports (g-rust-2 — CLAIM: r5a_fixes_test.go, r3i_fixes_test.go on space/artifacts.rs test block).
#[cfg(test)]
mod r5a_r3i_tests {
    use super::*;

    /// A downloaded kernel tarball with no signature next to the link is
    /// reported as downloaded-but-not-verified, not failed.
    ///
    /// Go: `TestR5aNoSignatureIsReportedNotFailed` (r5a_fixes_test.go).
    #[test]
    fn r5a_no_signature_is_reported_not_failed() {
        let s = Space::new_space_with(None, "", Config::default(), false).expect("seeded space");
        let mut r = Runner::new(RunnerDeps { space: Some(s), no_sentinel: true, ..Default::default() });
        let dir = std::env::temp_dir().join(format!("th-r5a-nosig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("linux-6.1.197.tar.xz");
        std::fs::write(&path, b"xz").expect("write");
        let ps = path.to_string_lossy().into_owned();
        assert!(r.needs_verification(&ps), "a kernel tarball is not judged important enough to be verified");
        r.deps.request = "download version 6.1.197".into();
        r.deps.context = "kernel.org".into();
        r.verify_downloaded_file(&Ctx::background(), &ps).expect("a tarball with no signature next to the link failed the task");
        assert!(
            !r.verify_note.is_empty() && r.verify_note.contains("linux-6.1.197.tar.xz") && r.verify_note.contains("not verified"),
            "verifyNote = {:?}, want an honest 'downloaded … not verified' note",
            r.verify_note
        );
        assert!(!r.was_verified(&ps), "the file was marked verified without a signature");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Xfce background command writes the flat colour image to every
    /// backdrop (so an image wallpaper is replaced) with image-style 5 and the
    /// colour as the fallback.
    ///
    /// Go: `TestBackgroundCommandReplacesImageOnEveryBackdrop` (r3i_fixes_test.go).
    #[test]
    fn test_background_command_replaces_image_on_every_backdrop() {
        let g = seed_graph();
        let mut found = false;
        for e in g.out("background", REL_DONE_BY) {
            let cmd = e.meta_string("cmd");
            let ok = ["xfce4-desktop", "last-image", "image-style -s 5", "color1", "workspace[0-9]"].iter().all(|s| cmd.contains(s));
            if ok {
                found = true;
            }
        }
        assert!(found, "no background way writes the colour image to every backdrop (image-style 5, color1 fallback)");
    }
}

/// Go: `r5a_fixes_test.go` (`TestR5aNoSignatureIsReportedNotFailed`).
#[cfg(test)]
mod r5a_signature_tests {
    use super::*;
    use crate::test_support::*;

    /// A downloaded kernel tarball whose row offers no signature file is
    /// reported honestly instead of failing the whole task with "no signature
    /// was found" (Go: `TestR5aNoSignatureIsReportedNotFailed`).
    #[test]
    fn r5a_no_signature_is_reported_not_failed() {
        let s = new_test_space();
        let dir = TempDir::new("r5a-nosig");
        let path = dir.path.join("linux-6.1.197.tar.xz");
        std::fs::write(&path, b"xz").expect("write the tarball");
        let path = path.to_string_lossy().to_string();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "download version 6.1.197".to_string(),
            context: "kernel.org".to_string(),
            ..Default::default()
        });
        assert!(
            r.needs_verification(&path),
            "a kernel tarball is not judged important enough to be verified"
        );
        r.verify_downloaded_file(&Ctx::background(), &path)
            .expect("a tarball with no signature next to the link failed the task");
        assert!(
            !r.verify_note.is_empty()
                && r.verify_note.contains("linux-6.1.197.tar.xz")
                && r.verify_note.contains("not verified"),
            "verifyNote = {:?}, want an honest 'downloaded … not verified' note",
            r.verify_note
        );
        assert!(
            !r.was_verified(&path),
            "the file was marked verified without a signature"
        );
    }
}
