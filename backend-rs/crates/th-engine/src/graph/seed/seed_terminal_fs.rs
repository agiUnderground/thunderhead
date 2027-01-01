//! Port of `backend/internal/execution-engine/concept-space/v1/seed_terminal_fs.go`.
//!
//! seedTerminalFilesystem adds what a terminal (and a file manager) can do
//! with the file system — going into another folder, listing what a folder
//! holds, making a folder in it — and Python's interactive prompt, the REPL:
//! a terminal running python3, whose ">>>" prompt is the proof it is up.
//!
//! The file system concepts already exist (dir.*, place.*, folder): this seed
//! gives each of them the path it stands for, connects the folder operations
//! to the terminal and the file manager alike, and adds Python as a program a
//! request can open by name.

use crate::*;
use serde_json::{Value, json};
use std::sync::Arc;

/// seedTerminalFilesystem adds the file-system operations and Python's REPL.
pub fn seed_terminal_filesystem(g: &Graph) {
    let addc = |id: &str, name: &str, desc: &str, kind: &str, alias: &[String]| -> Arc<Concept> {
        if let Some(c) = g.concept(id) {
            return c;
        }
        g.add_concept(&Concept {
            id: id.into(),
            name: name.into(),
            description: desc.into(),
            kind: kind.into(),
            aliases: alias.to_vec(),
            ..Default::default()
        })
    };
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(g, from, to, relation, p, meta);
    };
    let has = |id: &str| g.concept(id).is_some();

    // ---- What each folder concept stands for on disk ------------------------
    // The path is the concept's own property: "/etc" is not a string a
    // resolver happens to recognize, it is where the folder named /etc is.
    let paths = [
        ("dir.root", "/"),
        ("dir.home", "~"),
        ("dir.etc", "/etc"),
        ("dir.var", "/var"),
        ("dir.tmp", "/tmp"),
        ("dir.usr", "/usr"),
        ("dir.bin", "/bin"),
        ("dir.opt", "/opt"),
        ("dir.media", "/media"),
        ("dir.mnt", "/mnt"),
        ("dir.proc", "/proc"),
        ("dir.sys", "/sys"),
        ("dir.dev", "/dev"),
        ("place.desktop", "~/Desktop"),
        ("place.documents", "~/Documents"),
        ("place.downloads", "~/Downloads"),
        ("place.music", "~/Music"),
        ("place.pictures", "~/Pictures"),
        ("place.videos", "~/Videos"),
        ("place.templates", "~/Templates"),
        ("place.public", "~/Public"),
        ("place.file-system", "/"),
    ];
    // A folder is said in the singular or the plural ("list the directories").
    with_concept(g, "folder", |c| {
        for al in ["directories", "folders", "dirs"] {
            if !list_contains(&c.aliases, al) {
                c.aliases.push(al.to_string());
            }
        }
    });
    for (id, p) in paths {
        if !has(id) {
            continue;
        }
        with_concept(g, id, |c| {
            c.attributes.insert("path".into(), json!(p));
        });
    }

    // ---- The actions a folder affords ---------------------------------------
    // Changing the folder one is in: the shell's working directory in a
    // terminal, the folder shown in the file manager.
    addc(
        "act.cd",
        "go to directory",
        "change the current folder: the shell's working directory in a terminal, the folder shown in the file manager",
        KIND_ACTION,
        &split_aliases("change directory,change dir,change folder,cd to,cd,go into,go into folder,go into directory,enter folder,enter directory,navigate to,navigate,switch to folder,move into,move to folder,go to folder,go to directory,go to dir"),
    );
    // Listing what a folder holds: its files and its folders.
    addc(
        "act.list",
        "list",
        "show what a folder holds: the files and folders in it (ls in a terminal, the folder shown in the file manager)",
        KIND_ACTION,
        &split_aliases("list,ls,show contents,show the contents,show directory listing"),
    );
    for id in ["folder", "desktop.file-manager", "desktop.terminal"] {
        if !has(id) {
            continue;
        }
        e(id, "act.cd", REL_AFFORDS, 0.9, None);
        e(id, "act.list", REL_AFFORDS, 0.9, None);
    }
    e("act.cd", "terminal.cwd", REL_CAUSES, 0.9, Some(json!({"note": "the shell is in another folder"})));
    // In a terminal both are shell commands typed at its prompt.
    e("act.cd", "act.run", REL_MEANS, 0.8, Some(json!({"scope": "desktop.terminal", "host": true, "command": true, "in": "desktop.terminal", "note": "cd in the terminal"})));
    e("act.list", "act.run", REL_MEANS, 0.8, Some(json!({"scope": "desktop.terminal", "host": true, "command": true, "in": "desktop.terminal", "note": "ls in the terminal"})));
    // The terminal programs are terminals: a Konsole (KDE's), GNOME Terminal
    // or Xfce Terminal window is a terminal window — its window is matched as
    // one (a terminal at a shell prompt is where a command can be typed).
    if has("desktop.terminal") {
        for id in [
            "app.konsole",
            "app.gnome-terminal",
            "app.xfce4-terminal",
            "app.xterm",
            "app.alacritty",
            "app.kitty",
            "app.tilix",
            "app.terminator",
        ] {
            if has(id) {
                e(id, "desktop.terminal", REL_IS_A, 0.95, None);
            }
        }
    }
    addc(
        "python.repl",
        "Python REPL",
        "the interactive prompt (>>>) Python shows in a terminal when it is running",
        KIND_DESKTOP,
        &split_aliases("python repl prompt,repl prompt,interactive prompt,python prompt line,python >>> prompt,>>> prompt"),
    );
    if has("desktop.prompt") {
        e("python.repl", "desktop.prompt", REL_IS_A, 0.9, None);
    }
    if has("desktop.terminal") {
        e("python.repl", "desktop.terminal", REL_REQUIRES, 0.95, Some(json!({"note": "the prompt is in a terminal window"})));
    }
    addc(
        "app.python",
        "Python",
        "the Python programming language's interactive prompt (REPL): type Python code at >>> and it runs",
        KIND_SOFTWARE,
        &split_aliases("python,python3,python repl,python shell,python interpreter,interactive python,python prompt,python console,repl,py"),
    );
    if has("program") {
        e("app.python", "program", REL_IS_A, 0.95, None);
    }
    if has("code.interpreter") {
        // Is an interpreter (not a kind of it: "tool" is an action in the
        // space's vocabulary, and a program is not an action).
        e("app.python", "code.interpreter", REL_IS, 0.9, None);
    }
    if has("code.interpreter") {
        e("code.interpreter", "python.repl", REL_SHOWS, 0.8, None);
    }
    e("app.python", "python.repl", REL_SHOWS, 0.9, None);
    e("app.python", "python.repl", REL_EXPECT, 0.9, Some(json!({"after": ["act.open"], "minMs": 300, "maxMs": 8000, "note": "the >>> prompt appears when Python is running"})));
    e("app.python", "act.open", REL_AFFORDS, 0.95, None);
    e("app.python", "act.close", REL_AFFORDS, 0.85, None);
    e("app.python", "command", REL_DONE_BY, 0.9, Some(json!({"cmd": "python3", "note": "the interactive Python 3 prompt"})));
    e("app.python", "command", REL_DONE_BY, 0.7, Some(json!({"cmd": "python", "note": "Python 2 or a system where python is Python 3"})));
}
