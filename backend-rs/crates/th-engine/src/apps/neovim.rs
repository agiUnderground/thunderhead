//! Port of `backend/internal/execution-engine/concept-space/v1/neovim.go`.
//!
//! Neovim edits: turning "delete this line in neovim" into keys. The keys of
//! Neovim are a grammar (operator + motion/text object, counts, registers,
//! modes) and the everyday jobs are short key sequences typed in the terminal
//! that shows nvim: `dd` deletes the line, `ggI` inserts at the top, `ciw`
//! changes the word under the cursor, `/foo<Enter>` searches, `:wq<Enter>`
//! writes and quits, `:%s/foo/bar/g<Enter>` replaces through the file. The
//! concept space records each (`seed_neovim`) and this file turns a request
//! into the sequence, runs it in the Neovim terminal and confirms it on the
//! screen.

use std::sync::LazyLock;

use chrono::Utc;
use regex::Regex;

use crate::*;

/// One Neovim key sequence the concept space knows.
#[derive(Clone, Debug, Default)]
pub struct NvimHotkey {
    pub id: String,
    pub name: String,
    pub aliases: Vec<String>,
    pub keys: String,
    /// "normal", "command-line", "insert"
    pub mode: String,
    /// The concept-space action it does ("" for a pure motion).
    pub action: String,
    /// The concept it acts on ("" when the action is the whole story).
    pub scope: String,
    pub desc: String,
}

/// The knowledge table: the seed turns it into concepts and means edges so
/// the graph says which keys do what, and `neovim_plan_for` builds the same
/// sequences from it.
pub fn nvim_hotkey_specs() -> Vec<NvimHotkey> {
		vec![
            NvimHotkey { id: "dd", name: "delete line", aliases: vec!["delete line with dd", "cut line with dd"], keys: "dd", mode: "normal", action: "act.delete", scope: "", desc: "d + d deletes the current line (dd = operator d + line motion d); the line goes to the unnamed register" },
            NvimHotkey { id: "yy", name: "yank line", aliases: vec!["copy line", "yank line with yy"], keys: "yy", mode: "normal", action: "act.copy", scope: "", desc: "y + y yanks (copies) the current line into the unnamed register" },
            NvimHotkey { id: "cc", name: "change line", aliases: vec!["change the line"], keys: "cc", mode: "normal", action: "act.replace", scope: "", desc: "c + c clears the current line and enters insert mode" },
            NvimHotkey { id: "dw", name: "delete word", aliases: vec!["delete a word with dw"], keys: "dw", mode: "normal", action: "act.delete", scope: "", desc: "d + w deletes to the start of the next word" },
            NvimHotkey { id: "diw", name: "delete inner word", aliases: vec!["delete the word under the cursor"], keys: "diw", mode: "normal", action: "act.delete", scope: "", desc: "d + iw deletes the word under the cursor (inner word text object)" },
            NvimHotkey { id: "ciw", name: "change inner word", aliases: vec!["change the word under the cursor"], keys: "ciw", mode: "normal", action: "act.replace", scope: "", desc: "c + iw changes the word under the cursor: the new text is typed, then Esc" },
            NvimHotkey { id: "D", name: "delete to end of line", aliases: vec!["delete to the end of the line"], keys: "D", mode: "normal", action: "act.delete", scope: "", desc: "D deletes from the cursor to the end of the line" },
            NvimHotkey { id: "x", name: "delete character", aliases: vec!["delete character", "delete the character under the cursor"], keys: "x", mode: "normal", action: "act.delete", scope: "", desc: "x deletes the character under the cursor" },
            NvimHotkey { id: "p", name: "paste", aliases: vec!["paste after the cursor", "put the register after the cursor"], keys: "p", mode: "normal", action: "act.paste", scope: "", desc: "p puts the register's text after the cursor (P before it)" },
            NvimHotkey { id: "P", name: "paste before", aliases: vec!["paste before the cursor"], keys: "P", mode: "normal", action: "act.paste", scope: "", desc: "P puts the register's text before the cursor" },
            NvimHotkey { id: "u", name: "undo", aliases: vec!["undo the last change"], keys: "u", mode: "normal", action: "act.undo", scope: "", desc: "u undoes the last change (Ctrl-R redoes it)" },
            NvimHotkey { id: "ctrl+r", name: "redo", aliases: vec!["redo the undone change"], keys: "ctrl+r", mode: "normal", action: "act.redo", scope: "", desc: "Ctrl-R redoes what was undone" },
            NvimHotkey { id: "dot", name: "repeat", aliases: vec!["repeat the last change"], keys: ".", mode: "normal", action: "act.repeat", scope: "", desc: ". repeats the last change" },
            NvimHotkey { id: "r", name: "replace character", aliases: vec!["replace the character under the cursor"], keys: "r", mode: "normal", action: "act.replace", scope: "", desc: "r<char> replaces the character under the cursor" },
            NvimHotkey { id: "tilde", name: "toggle case", aliases: vec!["toggle the case of the character"], keys: "~", mode: "normal", action: "act.replace", scope: "", desc: "~ toggles the case of the character under the cursor" },
            NvimHotkey { id: "indent", name: "indent line", aliases: vec!["indent the line"], keys: ">>", mode: "normal", action: "act.set", scope: "", desc: ">> indents the current line (<< outdents it)" },
            NvimHotkey { id: "outdent", name: "outdent line", aliases: vec!["outdent the line"], keys: "<<", mode: "normal", action: "act.set", scope: "", desc: "<< outdents the current line" },
            NvimHotkey { id: "comment-line", name: "comment line", aliases: vec!["comment this line", "comment out the line"], keys: "I#", mode: "normal", action: "act.type", scope: "", desc: "I#<Esc> puts a # at the first non-blank of the line (I inserts at the line start, type #, Esc back to normal mode); built into Neovim — gc/gcc are plugin keymaps, I# needs no plugin" },
            NvimHotkey { id: "duplicate-line", name: "duplicate line", aliases: vec!["duplicate this line", "duplicate the line"], keys: "yyp", mode: "normal", action: "act.copy", scope: "", desc: "yyp yanks the current line (yy) and puts it below the cursor (p): the line is duplicated (yy alone only yanks it, p pastes it)" },
            NvimHotkey { id: "gg", name: "go to first line", aliases: vec!["go to the top of the file"], keys: "gg", mode: "normal", action: "act.scroll", scope: "", desc: "gg moves the cursor to the first line of the file" },
            NvimHotkey { id: "G", name: "go to last line", aliases: vec!["go to the end of the file"], keys: "G", mode: "normal", action: "act.scroll", scope: "", desc: "G moves the cursor to the last line of the file" },
            NvimHotkey { id: "ngG", name: "go to line", aliases: vec!["go to a numbered line"], keys: "{n}G", mode: "normal", action: "act.scroll", scope: "", desc: "{n}G moves the cursor to line n" },
            NvimHotkey { id: "line-motions", name: "line motions", aliases: vec!["go to the beginning of the line"], keys: "0/^/$", mode: "normal", action: "act.scroll", scope: "", desc: "0 start of line, ^ first non-blank, $ end of line" },
            NvimHotkey { id: "word-motions", name: "word motions", aliases: vec!["move by words"], keys: "w/W/b/B/e/ge", mode: "normal", action: "act.scroll", scope: "", desc: "w/W forward to the next word, b/B back, e/ge to the end of a word" },
            NvimHotkey { id: "hljk", name: "cursor movement", aliases: vec!["move the cursor"], keys: "j/k/h/l", mode: "normal", action: "act.scroll", scope: "", desc: "h left, j down, k up, l right" },
            NvimHotkey { id: "find-char", name: "find character", aliases: vec!["find the next character"], keys: "f/t", mode: "normal", action: "act.find", scope: "", desc: "f<char> jumps forward to the next <char>, t to just before it" },
            NvimHotkey { id: "gofile", name: "go to file end marker", aliases: vec!["jump to the matching bracket"], keys: "%/{}/()", mode: "normal", action: "act.scroll", scope: "", desc: "% jumps to the matching bracket; { } paragraphs; ( ) sentences" },
            NvimHotkey { id: "i", name: "insert", aliases: vec!["insert before the cursor"], keys: "i", mode: "insert", action: "act.type", scope: "", desc: "i enters insert mode before the cursor; Esc returns to normal mode" },
            NvimHotkey { id: "I", name: "insert at line start", aliases: vec!["insert at the beginning of the line"], keys: "I", mode: "insert", action: "act.type", scope: "", desc: "I enters insert mode at the first non-blank of the line" },
            NvimHotkey { id: "a", name: "append", aliases: vec!["append after the cursor"], keys: "a", mode: "insert", action: "act.type", scope: "", desc: "a enters insert mode after the cursor" },
            NvimHotkey { id: "A", name: "append at line end", aliases: vec!["append at the end of the line"], keys: "A", mode: "insert", action: "act.type", scope: "", desc: "A enters insert mode at the end of the line" },
            NvimHotkey { id: "o", name: "open line below", aliases: vec!["insert a new line below"], keys: "o", mode: "insert", action: "act.type", scope: "", desc: "o opens a new line below the cursor and enters insert mode" },
            NvimHotkey { id: "O", name: "open line above", aliases: vec!["insert a new line above"], keys: "O", mode: "insert", action: "act.type", scope: "", desc: "O opens a new line above the cursor and enters insert mode" },
            NvimHotkey { id: "esc", name: "leave insert mode", aliases: vec!["return to normal mode", "escape insert mode"], keys: "esc", mode: "normal", action: "act.key", scope: "", desc: "Esc (or Ctrl-[) returns to normal mode from any other mode" },
            NvimHotkey { id: "v", name: "visual select", aliases: vec!["visual mode"], keys: "v", mode: "normal", action: "act.select", scope: "", desc: "v starts characterwise visual selection; V linewise; Ctrl-V blockwise" },
            NvimHotkey { id: "viw", name: "select word", aliases: vec!["select the current word", "select the word under the cursor"], keys: "viw", mode: "normal", action: "act.select", scope: "", desc: "viw selects the word under the cursor in visual mode" },
            NvimHotkey { id: "V", name: "visual line select", aliases: vec!["select the current line"], keys: "V", mode: "normal", action: "act.select", scope: "", desc: "V selects the current line in visual-line mode" },
            NvimHotkey { id: "visual-ops", name: "visual operations", aliases: vec!["act on the visual selection"], keys: "v{select}/d/y/p", mode: "normal", action: "act.delete", scope: "", desc: "in visual mode d deletes the selection, y yanks it, p pastes over it, c changes it" },
            NvimHotkey { id: "search", name: "search", aliases: vec!["search for a pattern", "search the file"], keys: "/{pattern}", mode: "normal", action: "act.find", scope: "", desc: "/pattern<Enter> searches forward, ?pattern<Enter> backward; n next, N previous" },
            NvimHotkey { id: "next-match", name: "next match", aliases: vec!["next search match"], keys: "n", mode: "normal", action: "act.find", scope: "", desc: "n jumps to the next match of the last search (N to the previous)" },
            NvimHotkey { id: "prev-match", name: "previous match", aliases: vec!["previous search match"], keys: "N", mode: "normal", action: "act.find", scope: "", desc: "N jumps to the previous match" },
            NvimHotkey { id: "substitute", name: "substitute", aliases: vec!["search and replace", "find and replace", "replace all"], keys: ":%s/{pattern}/{replacement}/g", mode: "command-line", action: "act.replace", scope: "", desc: ":%s/pat/rep/g<Enter> replaces every pat in the file (the g flag = every match on every line); :s/pat/rep/g on the current line only" },
            NvimHotkey { id: "save", name: "save", aliases: vec!["write the buffer"], keys: ":w", mode: "command-line", action: "act.save", scope: "", desc: ":w<Enter> writes the buffer to its file" },
            NvimHotkey { id: "save-quit", name: "save and quit", aliases: vec!["write and quit", "save and exit"], keys: ":wqa", mode: "command-line", action: "act.save", scope: "", desc: ":wqa<Enter> writes every modified buffer and quits Neovim — all windows and tabs (:wq only writes and closes the current window)" },
            NvimHotkey { id: "quit", name: "quit", aliases: vec!["quit neovim", "exit neovim"], keys: ":qa", mode: "command-line", action: "act.close", scope: "", desc: ":qa<Enter> quits all windows and tabs (a plain :q closes only the current window, so Neovim would stay open after a :split or :tabnew)" },
            NvimHotkey { id: "quit-discard", name: "quit without saving", aliases: vec!["quit and discard changes", "force quit"], keys: ":qa!", mode: "command-line", action: "act.close", scope: "", desc: ":qa!<Enter> quits every window and tab and discards the changes (:q! only closes the current window)" },
            NvimHotkey { id: "edit", name: "edit file", aliases: vec!["open a file in the buffer"], keys: ":e {file}", mode: "command-line", action: "act.open", scope: "", desc: ":e path<Enter> edits the file in the current window's buffer" },
            NvimHotkey { id: "next-buffer", name: "next buffer", aliases: vec!["switch to the next buffer"], keys: ":bn", mode: "command-line", action: "act.switch-window", scope: "", desc: ":bn<Enter> shows the next buffer (:bp the previous; :ls lists them)" },
            NvimHotkey { id: "prev-buffer", name: "previous buffer", aliases: vec!["switch to the previous buffer"], keys: ":bp", mode: "command-line", action: "act.switch-window", scope: "", desc: ":bp<Enter> shows the previous buffer" },
            NvimHotkey { id: "list-buffers", name: "list buffers", aliases: vec!["list the buffers"], keys: ":ls", mode: "command-line", action: "act.list", scope: "", desc: ":ls<Enter> lists the buffers with their numbers" },
            NvimHotkey { id: "split", name: "horizontal split", aliases: vec!["split horizontally", "split the window"], keys: ":split", mode: "command-line", action: "act.tile", scope: "neovim.split.horizontal", desc: ":split<Enter> splits the window into two, one above the other (Ctrl-W s)" },
            NvimHotkey { id: "vsplit", name: "vertical split", aliases: vec!["split vertically", "split the window vertically"], keys: ":vsplit", mode: "command-line", action: "act.tile", scope: "neovim.split.vertical", desc: ":vsplit<Enter> splits the window side by side (Ctrl-W v)" },
            NvimHotkey { id: "winmove", name: "move between splits", aliases: vec!["switch split", "move to the next window"], keys: "ctrl+w h/j/k/l/w", mode: "normal", action: "act.switch-window", scope: "", desc: "Ctrl-W h/j/k/l moves between splits, Ctrl-W w goes to the next window, Ctrl-W c closes the current one" },
            NvimHotkey { id: "tabnew", name: "new tab", aliases: vec!["open a new tab"], keys: ":tabnew", mode: "command-line", action: "act.new-tab", scope: "", desc: ":tabnew<Enter> opens a new tab page; gt / gT move between tab pages" },
            NvimHotkey { id: "tabnext", name: "next tab", aliases: vec!["next tab page"], keys: "gt", mode: "normal", action: "act.switch-window", scope: "", desc: "gt shows the next tab page (gT the previous)" },
            NvimHotkey { id: "tabprev", name: "previous tab", aliases: vec!["previous tab page"], keys: "gT", mode: "normal", action: "act.switch-window", scope: "", desc: "gT shows the previous tab page" },
            NvimHotkey { id: "terminal", name: "terminal", aliases: vec!["open a terminal in neovim"], keys: ":terminal", mode: "command-line", action: "act.open", scope: "", desc: ":terminal<Enter> opens a shell in a terminal buffer" },
            NvimHotkey { id: "lcd", name: "local working directory", aliases: vec!["set the window working directory"], keys: ":lcd {dir}", mode: "command-line", action: "act.cd", scope: "", desc: ":lcd dir<Enter> sets the working directory for this window (:cd sets it for all)" },
		]
}

/// Returns the key sequence of a known hotkey ("" when unknown).
pub fn nvim_keys(id: &str) -> String {
    for h in nvim_hotkey_specs() {
        if h.id == id {
            return h.keys;
        }
    }
    String::new()
}

/// One Neovim edit ready to type: `keys` in normal/command-line mode,
/// optionally Enter, then `text` (in insert mode) and Esc.
#[derive(Clone, Debug, Default)]
pub struct NvimPlan {
    pub id: String,
    pub keys: String,
    pub enter: bool,
    pub text: String,
    pub esc: bool,
    pub seq: String,
    pub what: String,
    /// Only moves the cursor: no buffer text changes.
    pub motion: bool,
    /// The concept-space action the edit is (act.delete, act.type, ...).
    pub action: String,
}

impl NvimPlan {
    /// Whether the plan leaves Neovim (`:q`, `:q!`, `:wq`, `:x`).
    pub fn quits(&self) -> bool {
        self.id == "quit" || self.id == "quit-discard" || self.id == "save-quit"
    }
}

/// Maps a plan to the act.* concept its hotkeys mean: the same action the
/// seed's means edges carry for the key sequence.
pub fn nvim_plan_action(id: &str) -> &'static str {
    match id {
        "delete-line" | "delete-word" | "delete-char" | "delete-to-end" => "act.delete",
        "change-word" | "change-line" | "replace-char" | "toggle-case" | "substitute" => "act.replace",
        "yank-line" | "duplicate-line" => "act.copy",
        "paste" | "paste-before" => "act.paste",
        "undo" => "act.undo",
        "redo" => "act.redo",
        "repeat" => "act.repeat",
        "insert" | "insert-top" | "insert-above" | "insert-below" | "append"
        | "append-line-end" | "comment-line" => "act.type",
        "goto-first" | "goto-last" | "goto-line" | "goto-line-start" | "goto-line-end" => {
            "act.scroll"
        }
        "search" | "next-match" | "prev-match" => "act.find",
        "indent" | "outdent" => "act.set",
        "select-word" | "select-line" => "act.select",
        "save" | "save-quit" | "save-as" => "act.save",
        "quit" | "quit-discard" => "act.close",
        "split" | "vsplit" => "act.tile",
        "tabnew" | "tabnext" | "tabprev" | "next-buffer" | "prev-buffer" => "act.switch-window",
        "list-buffers" => "act.list",
        "edit" => "act.open",
        "lcd" => "act.cd",
        "terminal" => "act.open",
        _ => "act.key",
    }
}

/// Reports whether a request names Neovim (or its binary nvim).
pub fn neovim_mentioned(request: &str) -> bool {
    for w in tokenize(&request.to_lowercase()) {
        if w == "neovim" || w == "nvim" {
            return true;
        }
    }
    false
}

fn re_nvim_line_no() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bline\s+(\d+)\b").expect("static regex"));
    &RE
}

fn re_nvim_replace_with() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"\breplace(?:\s+all)?\s+["']?([^"']+?)["']?\s+(?:with|by)\s+["']?([^"']+?)["']?(?:\s+(?:in|on|across|for)\b|$)"#)
            .expect("static regex")
    });
    &RE
}

fn re_nvim_path() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\S*/\S*").expect("static regex"));
    &RE
}

fn quoted_re() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#""([^"]*)"|'([^']*)'"#).expect("static regex")
    });
    &RE
}

/// Strips the editor's own name from a lowercased request so the edit's words
/// are left: "delete this line in neovim" -> "delete this line".
fn nvim_body(l: &str) -> String {
    let mut s = l.to_string();
    for p in [
        " in the neovim editor",
        " in neovim",
        " in nvim",
        " with neovim",
        " using neovim",
        " in the editor",
        " neovim",
        " nvim",
    ] {
        s = s.replace(p, " ");
    }
    s = s.replace("  ", " ");
    s.trim().to_string()
}

/// Returns the text after the first phrase met (up to a trailing clause or
/// punctuation), unquoted.
fn nvim_arg_after(s: &str, prefixes: &[&str]) -> String {
    for p in prefixes {
        let Some(i) = s.find(p) else {
            continue;
        };
        let mut a = s[i + p.len()..].trim().to_string();
        for cut in [
            " and save",
            " and quit",
            " and exit",
            " and close",
            " then ",
            " at the top",
            " at the beginning",
            " at the end",
            " on the first line",
            " on the last line",
            " into the file",
            " to the file",
            " in the file",
            " in the buffer",
            " below",
            " above",
            " please",
            ",",
            ";",
            ".",
        ] {
            if let Some(j) = a.find(cut) {
                a = a[..j].trim().to_string();
            }
        }
        let a = a.trim_matches(|c: char| c == '"' || c == '\'' || c == '`' || c == ' ');
        return a.to_string();
    }
    String::new()
}

/// Finds the text a request asks to insert ("insert hello at the top", "type
/// the line foo", with quotes honoured); "" when the request names no
/// concrete text ("insert text at the top").
fn nvim_insert_text(body: &str, raw: &str) -> String {
    let q = quoted_text(raw).trim().to_string();
    if !q.is_empty() {
        return q;
    }
    let t = nvim_arg_after(body, &["insert ", "type ", "add ", "put ", "write "]);
    match t.to_lowercase().as_str() {
        "" | "text" | "some text" | "a text" | "some" | "something" | "a line"
        | "a new line" | "new line" | "text at the top" | "at the top" => String::new(),
        _ => t,
    }
}

/// Reads a request and returns the Neovim key sequence for the edit it asks
/// for — the knowledge of `seed_neovim`'s grammar in use.
pub fn neovim_plan_for(request: &str) -> Option<NvimPlan> {
    let raw = request.trim();
    let l = raw.to_lowercase();
    if l.is_empty() {
        return None;
    }
    let body = nvim_body(&l);
    if body.is_empty() {
        return None;
    }
    let quoted = quoted_text(raw).trim().to_string();
    // Words inside a path (/root/nvim_split.txt) or quoted text ("undo
    // this") are not the edit's keywords: "open /root/nvim_split.txt in
    // neovim" is opening a file, not :split. The keywords are matched on the
    // request with paths and quoted literals masked out.
    let mut masked = re_nvim_path().replace_all(&body, " ").into_owned();
    masked = quoted_re().replace_all(&masked, " ").into_owned();
    let has = |words: &[&str]| -> bool {
        for w in words {
            if masked.contains(w) {
                return true;
            }
        }
        false
    };
    let plan = |id: &str, keys: &str, enter: bool, text: &str, esc: bool| -> NvimPlan {
        let mut p = NvimPlan {
            id: id.to_string(),
            keys: keys.to_string(),
            enter,
            text: text.to_string(),
            esc,
            ..NvimPlan::default()
        };
        p.seq = if !text.is_empty() {
            if esc {
                format!("{keys}{text}<Esc>")
            } else {
                format!("{keys}{text}")
            }
        } else if enter {
            format!("{keys}<Enter>")
        } else {
            keys.to_string()
        };
        p.what = nvim_plan_what(id, text);
        p.action = nvim_plan_action(id).to_string();
        p
    };

    // Saving and quitting, in the ways a person asks for it.
    if has(&[
        "save and quit",
        "write and quit",
        "save and exit",
        "save & quit",
        "wq",
    ]) || (has(&["save", "write"]) && has(&["quit", "exit"]))
    {
        return Some(plan("save-quit", &nvim_keys("save-quit"), true, "", false));
    }
    if has(&["quit", "exit", "close"])
        && has(&[
            "without saving",
            "without writing",
            "discard",
            "no save",
            "without save",
            "force",
        ])
    {
        return Some(plan("quit-discard", &nvim_keys("quit-discard"), true, "", false));
    }
    if has(&["save as"]) {
        let name = nvim_arg_after(&body, &["save as "]);
        if !name.is_empty() {
            return Some(plan("save-as", &format!(":saveas {name}"), true, "", false));
        }
    }
    if has(&["save", "write"]) {
        return Some(plan("save", &nvim_keys("save"), true, "", false));
    }
    if has(&["quit", "exit"])
        && !has(&[
            "insert", "delete", "change", "search", "replace", "select", "go to",
        ])
    {
        return Some(plan("quit", &nvim_keys("quit"), true, "", false));
    }

    // Search and replace through the file: :%s/pat/rep/g<Enter>. "find and
    // replace foo with bar" and a plain "replace foo with bar" (neither the
    // current word nor a line) are the same ex command; "replace the current
    // word with cat" is handled below as ciw.
    if has(&[
        "search and replace",
        "replace all",
        "replace every",
        "substitute",
        "find and replace",
    ]) || (re_nvim_replace_with().is_match(&masked)
        && !has(&["word", "character", "line"]))
    {
        let mut pat = String::new();
        let mut rep = String::new();
        if let Some(m) = re_nvim_replace_with().captures(&masked) {
            pat = m.get(1).map(|x| x.as_str().trim().to_string()).unwrap_or_default();
            rep = m.get(2).map(|x| x.as_str().trim().to_string()).unwrap_or_default();
        }
        if pat.is_empty() {
            if let Some(i) = masked.find("search for ") {
                pat = nvim_arg_after(&body[i..], &["search for "]);
            }
        }
        if pat.is_empty() {
            pat = quoted.clone();
        }
        if !pat.is_empty() {
            if rep.is_empty() {
                rep = nvim_arg_after(&body, &[" with ", " by ", " to "]);
            }
            return Some(plan(
                "substitute",
                &format!(":%s/{pat}/{rep}/g"),
                true,
                "",
                false,
            ));
        }
    }
    // Search: /pattern<Enter>.
    if has(&["search for", "look for", "find "]) && !has(&["replace", "and replace"]) {
        let pat = nvim_arg_after(&body, &["search for ", "look for ", "find "]);
        if !pat.is_empty() {
            let mut p = plan("search", &format!("/{pat}"), true, "", false);
            p.what = format!(
                "searches the file for {pat:?} (n for the next match, N for the previous)"
            );
            return Some(p);
        }
    }
    if has(&["next match", "next occurrence", "next result"]) {
        let mut p = plan("next-match", &nvim_keys("next-match"), false, "", false);
        p.motion = true;
        return Some(p);
    }
    if has(&["previous match", "prev match", "previous occurrence"]) {
        let mut p = plan("prev-match", &nvim_keys("prev-match"), false, "", false);
        p.motion = true;
        return Some(p);
    }

    // Undo and redo.
    if has(&["undo"]) && !has(&["redo"]) {
        return Some(plan("undo", &nvim_keys("u"), false, "", false));
    }
    if has(&["redo"]) {
        let mut p = plan("redo", "ctrl+r", false, "", false);
        p.seq = "<C-R>".to_string();
        return Some(p);
    }

    // Commenting the current line: I#<Esc> puts a # at the first non-blank
    // (so indented code stays indented and the comment lines up). This is
    // built into Neovim — the gc/gcc operators come from a plugin — so the
    // plan uses I and #, and Esc leaves insert mode again.
    if has(&["comment"]) && has(&["line"]) {
        let mut p = plan("comment-line", &nvim_keys("comment-line"), false, "", true);
        p.seq = format!("{}<Esc>", nvim_keys("comment-line"));
        return Some(p);
    }

    // A word: select it, change it, delete it.
    if has(&["word"]) {
        if has(&["replace", "change"]) || (has(&["select"]) && has(&["replace"])) {
            let mut text = nvim_arg_after(&body, &[" with ", " by ", " to "]);
            if text.is_empty() {
                text = quoted.clone();
            }
            return Some(plan(
                "change-word",
                &nvim_keys("ciw"),
                false,
                &text,
                !text.is_empty(),
            ));
        }
        if has(&["delete", "remove", "cut"]) {
            return Some(plan("delete-word", &nvim_keys("diw"), false, "", false));
        }
        if has(&["select"]) {
            return Some(plan("select-word", &nvim_keys("viw"), false, "", false));
        }
    }
    if has(&["replace the character", "replace character"]) && !has(&["with "]) {
        let mut ch = nvim_arg_after(&body, &["with "]);
        if ch.is_empty() {
            ch = quoted.clone();
        }
        if !ch.is_empty() {
            return Some(plan("replace-char", &format!("r{ch}"), false, "", false));
        }
    }
    if has(&["delete the character", "delete character", "delete char"]) {
        return Some(plan("delete-char", &nvim_keys("x"), false, "", false));
    }

    // Inserting at the top / first line: ggI (first line, before the text).
    if has(&["insert", "add", "put", "type", "write"])
        && has(&["top", "beginning", "start", "first line"])
    {
        let text = nvim_insert_text(&body, raw);
        return Some(plan("insert-top", "ggI", false, &text, true));
    }
    if has(&["insert", "add", "put"]) && has(&["above"]) {
        let text = nvim_insert_text(&body, raw);
        return Some(plan("insert-above", &nvim_keys("O"), false, &text, true));
    }
    if has(&["insert", "add", "put"]) && has(&["below", "new line"]) {
        let text = nvim_insert_text(&body, raw);
        return Some(plan("insert-below", &nvim_keys("o"), false, &text, true));
    }
    if has(&["end of the line", "end of line"])
        && has(&["append", "insert", "type", "add"])
        && !has(&["delete", "remove", "cut"])
    {
        let text = nvim_insert_text(&body, raw);
        return Some(plan("append-line-end", &nvim_keys("A"), false, &text, true));
    }
    if has(&["append"]) && !has(&["end of the line", "end of line"]) {
        let text = nvim_insert_text(&body, raw);
        return Some(plan("append", &nvim_keys("a"), false, &text, true));
    }
    if has(&["insert"]) && !has(&["mode"]) {
        let text = nvim_insert_text(&body, raw);
        return Some(plan("insert", &nvim_keys("i"), false, &text, true));
    }

    // Moving around the file.
    if let Some(m) = re_nvim_line_no().captures(&masked) {
        let n = m.get(1).map(|x| x.as_str()).unwrap_or("");
        let mut p = plan("goto-line", &format!("{n}G"), false, "", false);
        p.motion = true;
        return Some(p);
    }
    if has(&[
        "first line",
        "top of the file",
        "beginning of the file",
        "start of the file",
    ]) && !has(&["insert", "add", "put", "type"])
    {
        let mut p = plan("goto-first", &nvim_keys("gg"), false, "", false);
        p.motion = true;
        return Some(p);
    }
    if has(&["last line", "end of the file", "bottom of the file"]) {
        let mut p = plan("goto-last", &nvim_keys("G"), false, "", false);
        p.motion = true;
        return Some(p);
    }
    if has(&["beginning of the line", "start of the line"]) {
        let mut p = plan("goto-line-start", "0", false, "", false);
        p.motion = true;
        return Some(p);
    }
    if has(&["delete to the end of the line", "delete to end of line"]) {
        return Some(plan("delete-to-end", &nvim_keys("D"), false, "", false));
    }
    if has(&["end of the line", "end of line"]) && !has(&["append", "insert", "type", "add"]) {
        return Some(plan("goto-line-end", "$", false, "", false));
    }

    // Lines: delete, change, yank. ("delete to the end of the line" was
    // handled above as D, not as deleting the whole line.)
    if has(&["line"]) {
        if has(&["duplicate"]) {
            return Some(plan("duplicate-line", &nvim_keys("duplicate-line"), false, "", false));
        }
        if has(&["delete", "remove", "cut"]) && !has(&["end of the line", "end of line"]) {
            return Some(plan("delete-line", &nvim_keys("dd"), false, "", false));
        }
        if has(&["change"]) {
            let mut text = nvim_arg_after(&body, &[" with ", " to "]);
            if text.is_empty() {
                text = quoted.clone();
            }
            return Some(plan(
                "change-line",
                &nvim_keys("cc"),
                false,
                &text,
                !text.is_empty(),
            ));
        }
        if has(&["yank", "copy"]) {
            return Some(plan("yank-line", &nvim_keys("yy"), false, "", false));
        }
        if has(&["select"]) {
            return Some(plan("select-line", &nvim_keys("V"), false, "", false));
        }
    }
    if has(&["delete to the end of the line", "delete to end of line"]) {
        return Some(plan("delete-to-end", &nvim_keys("D"), false, "", false));
    }
    if has(&["paste"]) {
        if has(&["before"]) {
            return Some(plan("paste-before", &nvim_keys("P"), false, "", false));
        }
        return Some(plan("paste", &nvim_keys("p"), false, "", false));
    }
    if has(&["indent"]) {
        return Some(plan("indent", &nvim_keys("indent"), false, "", false));
    }
    if has(&["outdent"]) {
        return Some(plan("outdent", &nvim_keys("outdent"), false, "", false));
    }
    if has(&["toggle case"]) {
        return Some(plan("toggle-case", &nvim_keys("tilde"), false, "", false));
    }
    if has(&["repeat the last change", "repeat last change", "repeat"]) && !has(&["search"]) {
        return Some(plan("repeat", &nvim_keys("dot"), false, "", false));
    }

    // Windows, tabs, buffers and files (the command-line).
    if has(&["vertical split", "split vertically", "vsplit"]) {
        return Some(plan("vsplit", &nvim_keys("vsplit"), true, "", false));
    }
    if has(&[
        "horizontal split",
        "split horizontally",
        "split the window",
        "split",
    ]) {
        return Some(plan("split", &nvim_keys("split"), true, "", false));
    }
    if has(&["new tab", "tabnew"]) {
        return Some(plan("tabnew", &nvim_keys("tabnew"), true, "", false));
    }
    if has(&["next tab"]) {
        return Some(plan("tabnext", &nvim_keys("tabnext"), false, "", false));
    }
    if has(&["previous tab", "prev tab"]) {
        return Some(plan("tabprev", &nvim_keys("tabprev"), false, "", false));
    }
    if has(&["next buffer"]) {
        return Some(plan("next-buffer", &nvim_keys("next-buffer"), true, "", false));
    }
    if has(&["previous buffer", "prev buffer"]) {
        return Some(plan("prev-buffer", &nvim_keys("prev-buffer"), true, "", false));
    }
    if has(&["list buffers"]) {
        return Some(plan("list-buffers", &nvim_keys("list-buffers"), true, "", false));
    }
    if has(&["working directory", "lcd"]) && has(&["window"]) {
        let dir = nvim_arg_after(&body, &["to ", " "]);
        if !dir.is_empty() {
            return Some(plan("lcd", &format!(":lcd {dir}"), true, "", false));
        }
    }
    if has(&["open a terminal", "neovim terminal", ":terminal"]) {
        return Some(plan("terminal", &nvim_keys("terminal"), true, "", false));
    }
    if (has(&["open", "edit", "load"]) && (has(&["file", "path"]) || body.contains('/')))
        || has(&["edit "])
    {
        let mut f = nvim_arg_after(&body, &["edit ", "open ", "load ", "file "]);
        if body.contains('/') {
            if let Some(i) = body.rfind('/') {
                let start = path_word_start(&body[..i]);
                f = body[start..].trim().to_string();
                for cut in [" in ", " and ", ",", ";"] {
                    if let Some(j) = f.find(cut) {
                        f = f[..j].trim().to_string();
                    }
                }
            }
        }
        if !f.is_empty() && f.contains('/') {
            return Some(plan("edit", &format!(":e {f}"), true, "", false));
        }
    }
    None
}

/// The index just after the last space or tab in `s` (the start of the word
/// ending at `s`).
fn path_word_start(s: &str) -> usize {
    match s.rfind(|c: char| c == ' ' || c == '\t') {
        Some(i) => i + 1,
        None => 0,
    }
}

fn nvim_plan_what(id: &str, text: &str) -> String {
    match id {
        "delete-line" => "deletes the current line".to_string(),
        "comment-line" => "comments the current line by putting # at its first non-blank (I#<Esc>; built-in keys, no plugin)".to_string(),
        "duplicate-line" => "duplicates the current line (yyp: yank the line, paste it below)".to_string(),
        "delete-word" => "deletes the word under the cursor".to_string(),
        "change-word" => {
            if !text.is_empty() {
                format!("changes the word under the cursor to {text:?}")
            } else {
                "starts changing the word under the cursor (insert mode)".to_string()
            }
        }
        "select-word" => "selects the word under the cursor in visual mode".to_string(),
        "delete-to-end" => "deletes to the end of the line".to_string(),
        "delete-char" => "deletes the character under the cursor".to_string(),
        "change-line" => "changes the current line".to_string(),
        "yank-line" => "yanks (copies) the current line".to_string(),
        "select-line" => "selects the current line in visual-line mode".to_string(),
        "paste" => "pastes after the cursor".to_string(),
        "paste-before" => "pastes before the cursor".to_string(),
        "undo" => "undoes the last change".to_string(),
        "redo" => "redoes the undone change".to_string(),
        "repeat" => "repeats the last change".to_string(),
        "insert" => "enters insert mode before the cursor".to_string(),
        "insert-top" => {
            if !text.is_empty() {
                format!("inserts {text:?} at the top of the file (ggI)")
            } else {
                "goes to the first line and enters insert mode (ggI)".to_string()
            }
        }
        "insert-above" => "opens a line above and enters insert mode (O)".to_string(),
        "insert-below" => "opens a line below and enters insert mode (o)".to_string(),
        "append" => "enters insert mode after the cursor (a)".to_string(),
        "append-line-end" => "appends at the end of the line (A)".to_string(),
        "goto-first" => "moves the cursor to the first line (gg)".to_string(),
        "goto-last" => "moves the cursor to the last line (G)".to_string(),
        "goto-line" => "moves the cursor to the numbered line ({n}G)".to_string(),
        "goto-line-start" => "moves the cursor to the start of the line (0)".to_string(),
        "goto-line-end" => "moves the cursor to the end of the line ($)".to_string(),
        "indent" => "indents the current line (>>)".to_string(),
        "outdent" => "outdents the current line (<<)".to_string(),
        "toggle-case" => "toggles the case of the character (~)".to_string(),
        "replace-char" => "replaces the character under the cursor (r)".to_string(),
        "search" => "searches the file (/pattern<Enter>)".to_string(),
        "next-match" => "jumps to the next search match (n)".to_string(),
        "prev-match" => "jumps to the previous search match (N)".to_string(),
        "substitute" => "replaces every match through the file (:%s/pat/rep/g)".to_string(),
        "save" => "writes the buffer to its file (:w)".to_string(),
        "save-quit" => "writes every modified buffer and quits Neovim — all windows and tabs (:wqa)".to_string(),
        "save-as" => "writes the buffer under a new name (:saveas)".to_string(),
        "quit" => "quits Neovim — all windows and tabs (:qa)".to_string(),
        "quit-discard" => "quits every window and tab of Neovim, discarding the changes (:qa!)".to_string(),
        "split" => "splits the window horizontally (:split)".to_string(),
        "vsplit" => "splits the window vertically (:vsplit)".to_string(),
        "tabnew" => "opens a new tab page (:tabnew)".to_string(),
        "tabnext" => "shows the next tab page (gt)".to_string(),
        "tabprev" => "shows the previous tab page (gT)".to_string(),
        "next-buffer" => "shows the next buffer (:bn)".to_string(),
        "prev-buffer" => "shows the previous buffer (:bp)".to_string(),
        "list-buffers" => "lists the buffers (:ls)".to_string(),
        "edit" => "edits the file in the current window (:e)".to_string(),
        "lcd" => "sets the window's working directory (:lcd)".to_string(),
        "terminal" => "opens a shell in a terminal buffer (:terminal)".to_string(),
        _ => format!("runs the Neovim edit {id}"),
    }
}

/// Does an edit in Neovim when nvim is on screen in a terminal and the
/// request asks for one of its edits (and, unless it says "neovim", only when
/// the session's last opened program is Neovim): the keys are typed in the
/// terminal that shows nvim and the screen is checked to have changed (or,
/// for :w / :wq, that the write happened and the editor quit).
impl Runner {
    pub fn neovim_edit_step(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
    ) -> (bool, anyhow::Result<()>) {
        if self.deps.actuator.is_none() || res.action_id.is_empty() {
            return (false, Ok(()));
        }
        let request = self.deps.request.trim().to_string();
        if request.is_empty() {
            return (false, Ok(()));
        }
        let Some(mut plan) = neovim_plan_for(&request) else {
            return (false, Ok(()));
        };
        let mentions = neovim_mentioned(&request);
        let Some(obs) = self.observe(ctx, false) else {
            return (false, Ok(()));
        };
        let Some((mut term, ev)) = self.terminal_program_on_screen(&obs, "app.neovim") else {
            return (false, Ok(())); // no Neovim on screen: the usual path opens it (or says so)
        };
        if !mentions {
            // Without the editor's name the request must be about what is on
            // screen: Neovim opened last in this session, and no other editor
            // named.
            let last_is_neovim = self
                .s
                .memory()
                .get_fact("last.opened")
                .map(|f| f.concept_id == "app.neovim")
                .unwrap_or(false);
            if !last_is_neovim {
                return (false, Ok(()));
            }
            if names_other_editor(&request) {
                return (false, Ok(()));
            }
        }
        if let Some(cur) = self.raise_terminal(ctx, &term) {
            term = cur;
        }
        let tr = term.rect();
        self.last_action_at = Utc::now();
        // Focus the terminal without clicking inside its content: Neovim
        // enables the mouse by default (mouse=nvi), so a click in the buffer
        // moves the cursor away from where the edit starts (a search match,
        // the current word). The window manager activates the window; the
        // title bar is the only else clicked.
        if term.id != 0 {
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.run_sync(
                    ctx,
                    &format!(
                        "wmctrl -i -a 0x{:x} 2>/dev/null || xdotool windowactivate {}",
                        term.id, term.id
                    ),
                );
            }
            sleep_ctx(ctx, std::time::Duration::from_millis(350));
        }
        if !self.terminal_focused(ctx, tr) {
            let ty = tr.y0 + 8.max(14.min(tr.h() / 24));
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.click(ctx, tr.x0 + tr.w() / 2, ty);
            }
            sleep_ctx(ctx, std::time::Duration::from_millis(250));
        }
        if !self.terminal_focused(ctx, tr) {
            let msg = format!(
                "the Neovim terminal did not take the keyboard focus: {} was not typed",
                plan.seq
            );
            return (true, Err(self.fail(ctx, &msg)));
        }
        let before = self.observe(ctx, false);
        let sig_before = match &before {
            Some(b) => terminal_text_signature(b, &term),
            None => String::new(),
        };
        self.event(
            "act",
            "app.neovim",
            "desktop.output",
            &format!("edit in Neovim ({ev}): {} — {}", plan.seq, plan.what),
        );
        self.subtask(
            3,
            &format!("type {} in the Neovim terminal ({})", plan.seq, plan.what),
            true,
            None,
        );
        // Every edit starts from normal mode: Esc leaves insert/visual/command
        // line (and is harmless in normal mode).
        let Some(act) = self.deps.actuator.clone() else {
            return (false, Ok(()));
        };
        if let Err(e) = act.tap_key(ctx, "esc", None) {
            let msg = format!("could not send Esc to Neovim: {e}");
            return (true, Err(self.fail(ctx, &msg)));
        }
        sleep_ctx(ctx, std::time::Duration::from_millis(120));
        if plan.keys == "ctrl+r" {
            if let Err(e) = act.tap_key(ctx, "r", Some(&["ctrl".to_string()])) {
                let msg = format!("could not type {} in Neovim: {e}", plan.seq);
                return (true, Err(self.fail(ctx, &msg)));
            }
        } else if !plan.keys.is_empty() {
            if let Err(e) = act.type_text(ctx, &plan.keys) {
                let msg = format!("could not type {} in Neovim: {e}", plan.seq);
                return (true, Err(self.fail(ctx, &msg)));
            }
        }
        if plan.enter {
            sleep_ctx(ctx, std::time::Duration::from_millis(200));
            if let Err(e) = act.tap_key(ctx, "enter", None) {
                let msg = format!("could not press Enter for {}: {e}", plan.seq);
                return (true, Err(self.fail(ctx, &msg)));
            }
        }
        if !plan.text.is_empty() {
            sleep_ctx(ctx, std::time::Duration::from_millis(200));
            if let Err(e) = act.type_text(ctx, &plan.text) {
                let msg = format!("could not type {:?} in Neovim: {e}", plan.text);
                return (true, Err(self.fail(ctx, &msg)));
            }
        }
        if plan.esc {
            sleep_ctx(ctx, std::time::Duration::from_millis(150));
            let _ = act.tap_key(ctx, "esc", None);
        }
        // The screen is the proof: the editor quit (shell prompt back), or
        // the buffer shows the change (the screen changed and nvim is still
        // there). A slow machine (a full load) can take a few seconds to draw
        // the shell prompt after :qa: wait longer before calling the quit a
        // failure.
        let deadline = scaled_deadline(std::time::Duration::from_secs(12));
        while Utc::now() < deadline && !ctx.is_done() {
            sleep_ctx(ctx, std::time::Duration::from_millis(300));
            let Some(cur) = self.observe(ctx, false) else {
                continue;
            };
            let Some(w) = self.terminal_by_id_in(&cur, term.id) else {
                if plan.quits() {
                    self.s.memory().set_fact(
                        "last.opened",
                        "",
                        serde_json::json!(""),
                        0.5,
                        "action",
                        std::time::Duration::ZERO,
                    );
                    let msg = format!(
                        "{}: typed {} in the Neovim terminal — {}",
                        self.deps.request, plan.seq, plan.what
                    );
                    return (true, self.finish(STATUS_COMPLETED, &msg));
                }
                break;
            };
            let still = self
                .terminal_program_evidence(&cur, &w, "app.neovim")
                .is_some();
            if plan.quits() {
                if !terminal_tilde_frame(&cur, &w) && self.terminal_at_prompt(&cur, &w) {
                    let msg = format!(
                        "{}: typed {} in the Neovim terminal — {}; Neovim has quit and the terminal is at its shell prompt",
                        self.deps.request, plan.seq, plan.what
                    );
                    return (true, self.finish(STATUS_COMPLETED, &msg));
                }
                continue;
            }
            if !still {
                continue;
            }
            if plan.motion {
                // Moving the cursor changes no text: the keys reached the
                // terminal (it had the focus) and Neovim is still on screen.
                let msg = format!(
                    "{}: typed {} in the Neovim terminal — {}",
                    self.deps.request, plan.seq, plan.what
                );
                return (true, self.finish(STATUS_COMPLETED, &msg));
            }
            let sig = terminal_text_signature(&cur, &w);
            if sig != sig_before {
                // The buffer's text on screen changed (a line
                // inserted/deleted/changed, a search or a write message
                // shown): the edit landed.
                let msg = format!(
                    "{}: typed {} in the Neovim terminal — {} (the screen shows the change)",
                    self.deps.request, plan.seq, plan.what
                );
                return (true, self.finish(STATUS_COMPLETED, &msg));
            }
        }
        if plan.quits() {
            let (said, _, _) = self.terminal_tail(ctx, 2);
            let msg = format!(
                "{} was typed in Neovim but the editor is still open: the terminal shows {:?}",
                plan.seq,
                said.trim()
            );
            return (true, Err(self.fail(ctx, &msg)));
        }
        let msg = format!(
            "{} was typed in Neovim but the screen shows no change for {:?}",
            plan.seq, plan.what
        );
        (true, Err(self.fail(ctx, &msg)))
    }
}

/// The text a terminal window shows right now (its lines read with the
/// geometric letter reader, lowercased): an edit is confirmed by this
/// changing — a blinking cursor or a move of it does not change any line.
pub fn terminal_text_signature(obs: &Arc<Observation>, term: &X11Window) -> String {
    let mut b = String::new();
    for line in terminal_screen_reads(obs, term, 10) {
        b.push_str(&line.trim().to_lowercase());
        b.push('|');
    }
    b
}

/// Reports whether a request names an editor other than Neovim (a request
/// about vim, gedit, VS Code … is not a Neovim edit).
pub fn names_other_editor(request: &str) -> bool {
    for w in tokenize(&request.to_lowercase()) {
        match w.as_str() {
            "vim" | "vi" | "nano" | "emacs" | "gedit" | "kate" | "mousepad" | "vscode"
            | "code" | "xed" => return true,
            _ => {}
        }
    }
    false
}
