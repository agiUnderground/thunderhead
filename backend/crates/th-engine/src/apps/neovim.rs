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

use std::sync::{Arc, LazyLock};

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
        NvimHotkey {
            id: String::from("dd"),
            name: String::from("delete line"),
            aliases: vec![
                String::from("delete line with dd"),
                String::from("cut line with dd"),
            ],
            keys: String::from("dd"),
            mode: String::from("normal"),
            action: String::from("act.delete"),
            scope: String::from(""),
            desc: String::from(
                "d + d deletes the current line (dd = operator d + line motion d); the line goes to the unnamed register",
            ),
        },
        NvimHotkey {
            id: String::from("yy"),
            name: String::from("yank line"),
            aliases: vec![String::from("copy line"), String::from("yank line with yy")],
            keys: String::from("yy"),
            mode: String::from("normal"),
            action: String::from("act.copy"),
            scope: String::from(""),
            desc: String::from("y + y yanks (copies) the current line into the unnamed register"),
        },
        NvimHotkey {
            id: String::from("cc"),
            name: String::from("change line"),
            aliases: vec![String::from("change the line")],
            keys: String::from("cc"),
            mode: String::from("normal"),
            action: String::from("act.replace"),
            scope: String::from(""),
            desc: String::from("c + c clears the current line and enters insert mode"),
        },
        NvimHotkey {
            id: String::from("dw"),
            name: String::from("delete word"),
            aliases: vec![String::from("delete a word with dw")],
            keys: String::from("dw"),
            mode: String::from("normal"),
            action: String::from("act.delete"),
            scope: String::from(""),
            desc: String::from("d + w deletes to the start of the next word"),
        },
        NvimHotkey {
            id: String::from("diw"),
            name: String::from("delete inner word"),
            aliases: vec![String::from("delete the word under the cursor")],
            keys: String::from("diw"),
            mode: String::from("normal"),
            action: String::from("act.delete"),
            scope: String::from(""),
            desc: String::from("d + iw deletes the word under the cursor (inner word text object)"),
        },
        NvimHotkey {
            id: String::from("ciw"),
            name: String::from("change inner word"),
            aliases: vec![String::from("change the word under the cursor")],
            keys: String::from("ciw"),
            mode: String::from("normal"),
            action: String::from("act.replace"),
            scope: String::from(""),
            desc: String::from(
                "c + iw changes the word under the cursor: the new text is typed, then Esc",
            ),
        },
        NvimHotkey {
            id: String::from("D"),
            name: String::from("delete to end of line"),
            aliases: vec![String::from("delete to the end of the line")],
            keys: String::from("D"),
            mode: String::from("normal"),
            action: String::from("act.delete"),
            scope: String::from(""),
            desc: String::from("D deletes from the cursor to the end of the line"),
        },
        NvimHotkey {
            id: String::from("x"),
            name: String::from("delete character"),
            aliases: vec![
                String::from("delete character"),
                String::from("delete the character under the cursor"),
            ],
            keys: String::from("x"),
            mode: String::from("normal"),
            action: String::from("act.delete"),
            scope: String::from(""),
            desc: String::from("x deletes the character under the cursor"),
        },
        NvimHotkey {
            id: String::from("p"),
            name: String::from("paste"),
            aliases: vec![
                String::from("paste after the cursor"),
                String::from("put the register after the cursor"),
            ],
            keys: String::from("p"),
            mode: String::from("normal"),
            action: String::from("act.paste"),
            scope: String::from(""),
            desc: String::from("p puts the register's text after the cursor (P before it)"),
        },
        NvimHotkey {
            id: String::from("P"),
            name: String::from("paste before"),
            aliases: vec![String::from("paste before the cursor")],
            keys: String::from("P"),
            mode: String::from("normal"),
            action: String::from("act.paste"),
            scope: String::from(""),
            desc: String::from("P puts the register's text before the cursor"),
        },
        NvimHotkey {
            id: String::from("u"),
            name: String::from("undo"),
            aliases: vec![String::from("undo the last change")],
            keys: String::from("u"),
            mode: String::from("normal"),
            action: String::from("act.undo"),
            scope: String::from(""),
            desc: String::from("u undoes the last change (Ctrl-R redoes it)"),
        },
        NvimHotkey {
            id: String::from("ctrl+r"),
            name: String::from("redo"),
            aliases: vec![String::from("redo the undone change")],
            keys: String::from("ctrl+r"),
            mode: String::from("normal"),
            action: String::from("act.redo"),
            scope: String::from(""),
            desc: String::from("Ctrl-R redoes what was undone"),
        },
        NvimHotkey {
            id: String::from("dot"),
            name: String::from("repeat"),
            aliases: vec![String::from("repeat the last change")],
            keys: String::from("."),
            mode: String::from("normal"),
            action: String::from("act.repeat"),
            scope: String::from(""),
            desc: String::from(". repeats the last change"),
        },
        NvimHotkey {
            id: String::from("r"),
            name: String::from("replace character"),
            aliases: vec![String::from("replace the character under the cursor")],
            keys: String::from("r"),
            mode: String::from("normal"),
            action: String::from("act.replace"),
            scope: String::from(""),
            desc: String::from("r<char> replaces the character under the cursor"),
        },
        NvimHotkey {
            id: String::from("tilde"),
            name: String::from("toggle case"),
            aliases: vec![String::from("toggle the case of the character")],
            keys: String::from("~"),
            mode: String::from("normal"),
            action: String::from("act.replace"),
            scope: String::from(""),
            desc: String::from("~ toggles the case of the character under the cursor"),
        },
        NvimHotkey {
            id: String::from("indent"),
            name: String::from("indent line"),
            aliases: vec![String::from("indent the line")],
            keys: String::from(">>"),
            mode: String::from("normal"),
            action: String::from("act.set"),
            scope: String::from(""),
            desc: String::from(">> indents the current line (<< outdents it)"),
        },
        NvimHotkey {
            id: String::from("outdent"),
            name: String::from("outdent line"),
            aliases: vec![String::from("outdent the line")],
            keys: String::from("<<"),
            mode: String::from("normal"),
            action: String::from("act.set"),
            scope: String::from(""),
            desc: String::from("<< outdents the current line"),
        },
        NvimHotkey {
            id: String::from("comment-line"),
            name: String::from("comment line"),
            aliases: vec![
                String::from("comment this line"),
                String::from("comment out the line"),
            ],
            keys: String::from("I#"),
            mode: String::from("normal"),
            action: String::from("act.type"),
            scope: String::from(""),
            desc: String::from(
                "I#<Esc> puts a # at the first non-blank of the line (I inserts at the line start, type #, Esc back to normal mode); built into Neovim — gc/gcc are plugin keymaps, I# needs no plugin",
            ),
        },
        NvimHotkey {
            id: String::from("duplicate-line"),
            name: String::from("duplicate line"),
            aliases: vec![
                String::from("duplicate this line"),
                String::from("duplicate the line"),
            ],
            keys: String::from("yyp"),
            mode: String::from("normal"),
            action: String::from("act.copy"),
            scope: String::from(""),
            desc: String::from(
                "yyp yanks the current line (yy) and puts it below the cursor (p): the line is duplicated (yy alone only yanks it, p pastes it)",
            ),
        },
        NvimHotkey {
            id: String::from("gg"),
            name: String::from("go to first line"),
            aliases: vec![String::from("go to the top of the file")],
            keys: String::from("gg"),
            mode: String::from("normal"),
            action: String::from("act.scroll"),
            scope: String::from(""),
            desc: String::from("gg moves the cursor to the first line of the file"),
        },
        NvimHotkey {
            id: String::from("G"),
            name: String::from("go to last line"),
            aliases: vec![String::from("go to the end of the file")],
            keys: String::from("G"),
            mode: String::from("normal"),
            action: String::from("act.scroll"),
            scope: String::from(""),
            desc: String::from("G moves the cursor to the last line of the file"),
        },
        NvimHotkey {
            id: String::from("ngG"),
            name: String::from("go to line"),
            aliases: vec![String::from("go to a numbered line")],
            keys: String::from("{n}G"),
            mode: String::from("normal"),
            action: String::from("act.scroll"),
            scope: String::from(""),
            desc: String::from("{n}G moves the cursor to line n"),
        },
        NvimHotkey {
            id: String::from("line-motions"),
            name: String::from("line motions"),
            aliases: vec![String::from("go to the beginning of the line")],
            keys: String::from("0/^/$"),
            mode: String::from("normal"),
            action: String::from("act.scroll"),
            scope: String::from(""),
            desc: String::from("0 start of line, ^ first non-blank, $ end of line"),
        },
        NvimHotkey {
            id: String::from("word-motions"),
            name: String::from("word motions"),
            aliases: vec![String::from("move by words")],
            keys: String::from("w/W/b/B/e/ge"),
            mode: String::from("normal"),
            action: String::from("act.scroll"),
            scope: String::from(""),
            desc: String::from("w/W forward to the next word, b/B back, e/ge to the end of a word"),
        },
        NvimHotkey {
            id: String::from("hljk"),
            name: String::from("cursor movement"),
            aliases: vec![String::from("move the cursor")],
            keys: String::from("j/k/h/l"),
            mode: String::from("normal"),
            action: String::from("act.scroll"),
            scope: String::from(""),
            desc: String::from("h left, j down, k up, l right"),
        },
        NvimHotkey {
            id: String::from("find-char"),
            name: String::from("find character"),
            aliases: vec![String::from("find the next character")],
            keys: String::from("f/t"),
            mode: String::from("normal"),
            action: String::from("act.find"),
            scope: String::from(""),
            desc: String::from("f<char> jumps forward to the next <char>, t to just before it"),
        },
        NvimHotkey {
            id: String::from("gofile"),
            name: String::from("go to file end marker"),
            aliases: vec![String::from("jump to the matching bracket")],
            keys: String::from("%/{}/()"),
            mode: String::from("normal"),
            action: String::from("act.scroll"),
            scope: String::from(""),
            desc: String::from("% jumps to the matching bracket; { } paragraphs; ( ) sentences"),
        },
        NvimHotkey {
            id: String::from("i"),
            name: String::from("insert"),
            aliases: vec![String::from("insert before the cursor")],
            keys: String::from("i"),
            mode: String::from("insert"),
            action: String::from("act.type"),
            scope: String::from(""),
            desc: String::from(
                "i enters insert mode before the cursor; Esc returns to normal mode",
            ),
        },
        NvimHotkey {
            id: String::from("I"),
            name: String::from("insert at line start"),
            aliases: vec![String::from("insert at the beginning of the line")],
            keys: String::from("I"),
            mode: String::from("insert"),
            action: String::from("act.type"),
            scope: String::from(""),
            desc: String::from("I enters insert mode at the first non-blank of the line"),
        },
        NvimHotkey {
            id: String::from("a"),
            name: String::from("append"),
            aliases: vec![String::from("append after the cursor")],
            keys: String::from("a"),
            mode: String::from("insert"),
            action: String::from("act.type"),
            scope: String::from(""),
            desc: String::from("a enters insert mode after the cursor"),
        },
        NvimHotkey {
            id: String::from("A"),
            name: String::from("append at line end"),
            aliases: vec![String::from("append at the end of the line")],
            keys: String::from("A"),
            mode: String::from("insert"),
            action: String::from("act.type"),
            scope: String::from(""),
            desc: String::from("A enters insert mode at the end of the line"),
        },
        NvimHotkey {
            id: String::from("o"),
            name: String::from("open line below"),
            aliases: vec![String::from("insert a new line below")],
            keys: String::from("o"),
            mode: String::from("insert"),
            action: String::from("act.type"),
            scope: String::from(""),
            desc: String::from("o opens a new line below the cursor and enters insert mode"),
        },
        NvimHotkey {
            id: String::from("O"),
            name: String::from("open line above"),
            aliases: vec![String::from("insert a new line above")],
            keys: String::from("O"),
            mode: String::from("insert"),
            action: String::from("act.type"),
            scope: String::from(""),
            desc: String::from("O opens a new line above the cursor and enters insert mode"),
        },
        NvimHotkey {
            id: String::from("esc"),
            name: String::from("leave insert mode"),
            aliases: vec![
                String::from("return to normal mode"),
                String::from("escape insert mode"),
            ],
            keys: String::from("esc"),
            mode: String::from("normal"),
            action: String::from("act.key"),
            scope: String::from(""),
            desc: String::from("Esc (or Ctrl-[) returns to normal mode from any other mode"),
        },
        NvimHotkey {
            id: String::from("v"),
            name: String::from("visual select"),
            aliases: vec![String::from("visual mode")],
            keys: String::from("v"),
            mode: String::from("normal"),
            action: String::from("act.select"),
            scope: String::from(""),
            desc: String::from(
                "v starts characterwise visual selection; V linewise; Ctrl-V blockwise",
            ),
        },
        NvimHotkey {
            id: String::from("viw"),
            name: String::from("select word"),
            aliases: vec![
                String::from("select the current word"),
                String::from("select the word under the cursor"),
            ],
            keys: String::from("viw"),
            mode: String::from("normal"),
            action: String::from("act.select"),
            scope: String::from(""),
            desc: String::from("viw selects the word under the cursor in visual mode"),
        },
        NvimHotkey {
            id: String::from("V"),
            name: String::from("visual line select"),
            aliases: vec![String::from("select the current line")],
            keys: String::from("V"),
            mode: String::from("normal"),
            action: String::from("act.select"),
            scope: String::from(""),
            desc: String::from("V selects the current line in visual-line mode"),
        },
        NvimHotkey {
            id: String::from("visual-ops"),
            name: String::from("visual operations"),
            aliases: vec![String::from("act on the visual selection")],
            keys: String::from("v{select}/d/y/p"),
            mode: String::from("normal"),
            action: String::from("act.delete"),
            scope: String::from(""),
            desc: String::from(
                "in visual mode d deletes the selection, y yanks it, p pastes over it, c changes it",
            ),
        },
        NvimHotkey {
            id: String::from("search"),
            name: String::from("search"),
            aliases: vec![
                String::from("search for a pattern"),
                String::from("search the file"),
            ],
            keys: String::from("/{pattern}"),
            mode: String::from("normal"),
            action: String::from("act.find"),
            scope: String::from(""),
            desc: String::from(
                "/pattern<Enter> searches forward, ?pattern<Enter> backward; n next, N previous",
            ),
        },
        NvimHotkey {
            id: String::from("next-match"),
            name: String::from("next match"),
            aliases: vec![String::from("next search match")],
            keys: String::from("n"),
            mode: String::from("normal"),
            action: String::from("act.find"),
            scope: String::from(""),
            desc: String::from("n jumps to the next match of the last search (N to the previous)"),
        },
        NvimHotkey {
            id: String::from("prev-match"),
            name: String::from("previous match"),
            aliases: vec![String::from("previous search match")],
            keys: String::from("N"),
            mode: String::from("normal"),
            action: String::from("act.find"),
            scope: String::from(""),
            desc: String::from("N jumps to the previous match"),
        },
        NvimHotkey {
            id: String::from("substitute"),
            name: String::from("substitute"),
            aliases: vec![
                String::from("search and replace"),
                String::from("find and replace"),
                String::from("replace all"),
            ],
            keys: String::from(":%s/{pattern}/{replacement}/g"),
            mode: String::from("command-line"),
            action: String::from("act.replace"),
            scope: String::from(""),
            desc: String::from(
                ":%s/pat/rep/g<Enter> replaces every pat in the file (the g flag = every match on every line); :s/pat/rep/g on the current line only",
            ),
        },
        NvimHotkey {
            id: String::from("save"),
            name: String::from("save"),
            aliases: vec![String::from("write the buffer")],
            keys: String::from(":w"),
            mode: String::from("command-line"),
            action: String::from("act.save"),
            scope: String::from(""),
            desc: String::from(":w<Enter> writes the buffer to its file"),
        },
        NvimHotkey {
            id: String::from("save-quit"),
            name: String::from("save and quit"),
            aliases: vec![
                String::from("write and quit"),
                String::from("save and exit"),
            ],
            keys: String::from(":wqa"),
            mode: String::from("command-line"),
            action: String::from("act.save"),
            scope: String::from(""),
            desc: String::from(
                ":wqa<Enter> writes every modified buffer and quits Neovim — all windows and tabs (:wq only writes and closes the current window)",
            ),
        },
        NvimHotkey {
            id: String::from("quit"),
            name: String::from("quit"),
            aliases: vec![String::from("quit neovim"), String::from("exit neovim")],
            keys: String::from(":qa"),
            mode: String::from("command-line"),
            action: String::from("act.close"),
            scope: String::from(""),
            desc: String::from(
                ":qa<Enter> quits all windows and tabs (a plain :q closes only the current window, so Neovim would stay open after a :split or :tabnew)",
            ),
        },
        NvimHotkey {
            id: String::from("quit-discard"),
            name: String::from("quit without saving"),
            aliases: vec![
                String::from("quit and discard changes"),
                String::from("force quit"),
            ],
            keys: String::from(":qa!"),
            mode: String::from("command-line"),
            action: String::from("act.close"),
            scope: String::from(""),
            desc: String::from(
                ":qa!<Enter> quits every window and tab and discards the changes (:q! only closes the current window)",
            ),
        },
        NvimHotkey {
            id: String::from("edit"),
            name: String::from("edit file"),
            aliases: vec![String::from("open a file in the buffer")],
            keys: String::from(":e {file}"),
            mode: String::from("command-line"),
            action: String::from("act.open"),
            scope: String::from(""),
            desc: String::from(":e path<Enter> edits the file in the current window's buffer"),
        },
        NvimHotkey {
            id: String::from("next-buffer"),
            name: String::from("next buffer"),
            aliases: vec![String::from("switch to the next buffer")],
            keys: String::from(":bn"),
            mode: String::from("command-line"),
            action: String::from("act.switch-window"),
            scope: String::from(""),
            desc: String::from(
                ":bn<Enter> shows the next buffer (:bp the previous; :ls lists them)",
            ),
        },
        NvimHotkey {
            id: String::from("prev-buffer"),
            name: String::from("previous buffer"),
            aliases: vec![String::from("switch to the previous buffer")],
            keys: String::from(":bp"),
            mode: String::from("command-line"),
            action: String::from("act.switch-window"),
            scope: String::from(""),
            desc: String::from(":bp<Enter> shows the previous buffer"),
        },
        NvimHotkey {
            id: String::from("list-buffers"),
            name: String::from("list buffers"),
            aliases: vec![String::from("list the buffers")],
            keys: String::from(":ls"),
            mode: String::from("command-line"),
            action: String::from("act.list"),
            scope: String::from(""),
            desc: String::from(":ls<Enter> lists the buffers with their numbers"),
        },
        NvimHotkey {
            id: String::from("split"),
            name: String::from("horizontal split"),
            aliases: vec![
                String::from("split horizontally"),
                String::from("split the window"),
            ],
            keys: String::from(":split"),
            mode: String::from("command-line"),
            action: String::from("act.tile"),
            scope: String::from("neovim.split.horizontal"),
            desc: String::from(
                ":split<Enter> splits the window into two, one above the other (Ctrl-W s)",
            ),
        },
        NvimHotkey {
            id: String::from("vsplit"),
            name: String::from("vertical split"),
            aliases: vec![
                String::from("split vertically"),
                String::from("split the window vertically"),
            ],
            keys: String::from(":vsplit"),
            mode: String::from("command-line"),
            action: String::from("act.tile"),
            scope: String::from("neovim.split.vertical"),
            desc: String::from(":vsplit<Enter> splits the window side by side (Ctrl-W v)"),
        },
        NvimHotkey {
            id: String::from("winmove"),
            name: String::from("move between splits"),
            aliases: vec![
                String::from("switch split"),
                String::from("move to the next window"),
            ],
            keys: String::from("ctrl+w h/j/k/l/w"),
            mode: String::from("normal"),
            action: String::from("act.switch-window"),
            scope: String::from(""),
            desc: String::from(
                "Ctrl-W h/j/k/l moves between splits, Ctrl-W w goes to the next window, Ctrl-W c closes the current one",
            ),
        },
        NvimHotkey {
            id: String::from("tabnew"),
            name: String::from("new tab"),
            aliases: vec![String::from("open a new tab")],
            keys: String::from(":tabnew"),
            mode: String::from("command-line"),
            action: String::from("act.new-tab"),
            scope: String::from(""),
            desc: String::from(
                ":tabnew<Enter> opens a new tab page; gt / gT move between tab pages",
            ),
        },
        NvimHotkey {
            id: String::from("tabnext"),
            name: String::from("next tab"),
            aliases: vec![String::from("next tab page")],
            keys: String::from("gt"),
            mode: String::from("normal"),
            action: String::from("act.switch-window"),
            scope: String::from(""),
            desc: String::from("gt shows the next tab page (gT the previous)"),
        },
        NvimHotkey {
            id: String::from("tabprev"),
            name: String::from("previous tab"),
            aliases: vec![String::from("previous tab page")],
            keys: String::from("gT"),
            mode: String::from("normal"),
            action: String::from("act.switch-window"),
            scope: String::from(""),
            desc: String::from("gT shows the previous tab page"),
        },
        NvimHotkey {
            id: String::from("terminal"),
            name: String::from("terminal"),
            aliases: vec![String::from("open a terminal in neovim")],
            keys: String::from(":terminal"),
            mode: String::from("command-line"),
            action: String::from("act.open"),
            scope: String::from(""),
            desc: String::from(":terminal<Enter> opens a shell in a terminal buffer"),
        },
        NvimHotkey {
            id: String::from("lcd"),
            name: String::from("local working directory"),
            aliases: vec![String::from("set the window working directory")],
            keys: String::from(":lcd {dir}"),
            mode: String::from("command-line"),
            action: String::from("act.cd"),
            scope: String::from(""),
            desc: String::from(
                ":lcd dir<Enter> sets the working directory for this window (:cd sets it for all)",
            ),
        },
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
        "change-word" | "change-line" | "replace-char" | "toggle-case" | "substitute" => {
            "act.replace"
        }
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
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\bline\s+(\d+)\b").expect("static regex"));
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
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""([^"]*)"|'([^']*)'"#).expect("static regex"));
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
        "" | "text" | "some text" | "a text" | "some" | "something" | "a line" | "a new line"
        | "new line" | "text at the top" | "at the top" => String::new(),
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
        return Some(plan(
            "quit-discard",
            &nvim_keys("quit-discard"),
            true,
            "",
            false,
        ));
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
    ]) || (re_nvim_replace_with().is_match(&masked) && !has(&["word", "character", "line"]))
    {
        let mut pat = String::new();
        let mut rep = String::new();
        if let Some(m) = re_nvim_replace_with().captures(&masked) {
            pat = m
                .get(1)
                .map(|x| x.as_str().trim().to_string())
                .unwrap_or_default();
            rep = m
                .get(2)
                .map(|x| x.as_str().trim().to_string())
                .unwrap_or_default();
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
            p.what =
                format!("searches the file for {pat:?} (n for the next match, N for the previous)");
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
            return Some(plan(
                "duplicate-line",
                &nvim_keys("duplicate-line"),
                false,
                "",
                false,
            ));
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
        return Some(plan(
            "next-buffer",
            &nvim_keys("next-buffer"),
            true,
            "",
            false,
        ));
    }
    if has(&["previous buffer", "prev buffer"]) {
        return Some(plan(
            "prev-buffer",
            &nvim_keys("prev-buffer"),
            true,
            "",
            false,
        ));
    }
    if has(&["list buffers"]) {
        return Some(plan(
            "list-buffers",
            &nvim_keys("list-buffers"),
            true,
            "",
            false,
        ));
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
    pub fn neovim_edit_step(&mut self, ctx: &Ctx, res: &Resolution) -> (bool, anyhow::Result<()>) {
        if self.deps.actuator.is_none() || res.action_id.is_empty() {
            return (false, Ok(()));
        }
        let request = self.deps.request.trim().to_string();
        if request.is_empty() {
            return (false, Ok(()));
        }
        let Some(plan) = neovim_plan_for(&request) else {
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
            "vim" | "vi" | "nano" | "emacs" | "gedit" | "kate" | "mousepad" | "vscode" | "code"
            | "xed" => return true,
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_table_is_complete_and_consistent() {
        let specs = nvim_hotkey_specs();
        assert_eq!(specs.len(), 58);
        let mut ids: Vec<&str> = specs.iter().map(|h| h.id.as_str()).collect();
        ids.sort();
        let before = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), before, "hotkey ids must be unique");
        for h in &specs {
            assert!(!h.id.is_empty());
            assert!(!h.name.is_empty());
            assert!(!h.keys.is_empty(), "{} has no keys", h.id);
            assert!(!h.desc.is_empty(), "{} has no description", h.id);
            assert!(matches!(
                h.mode.as_str(),
                "normal" | "command-line" | "insert"
            ));
        }
        let dd = specs.iter().find(|h| h.id == "dd").unwrap();
        assert_eq!(
            (dd.name.as_str(), dd.keys.as_str(), dd.action.as_str()),
            ("delete line", "dd", "act.delete")
        );
        let dup = specs.iter().find(|h| h.id == "duplicate-line").unwrap();
        assert_eq!(dup.keys, "yyp");
        let comment = specs.iter().find(|h| h.id == "comment-line").unwrap();
        assert_eq!(comment.keys, "I#");
        let sub = specs.iter().find(|h| h.id == "substitute").unwrap();
        assert!(
            sub.aliases.iter().any(|a| a.contains("find and replace")),
            "substitute alias: {:?}",
            sub.aliases
        );
        assert_eq!(nvim_keys("dd"), "dd");
        assert_eq!(nvim_keys("save-quit"), ":wqa");
        assert_eq!(nvim_keys("nope"), "");
    }

    #[test]
    fn plan_action_maps_ids_to_actions() {
        assert_eq!(nvim_plan_action("delete-line"), "act.delete");
        assert_eq!(nvim_plan_action("change-word"), "act.replace");
        assert_eq!(nvim_plan_action("yank-line"), "act.copy");
        assert_eq!(nvim_plan_action("paste"), "act.paste");
        assert_eq!(nvim_plan_action("undo"), "act.undo");
        assert_eq!(nvim_plan_action("redo"), "act.redo");
        assert_eq!(nvim_plan_action("repeat"), "act.repeat");
        assert_eq!(nvim_plan_action("insert-top"), "act.type");
        assert_eq!(nvim_plan_action("goto-line"), "act.scroll");
        assert_eq!(nvim_plan_action("search"), "act.find");
        assert_eq!(nvim_plan_action("indent"), "act.set");
        assert_eq!(nvim_plan_action("select-word"), "act.select");
        assert_eq!(nvim_plan_action("save"), "act.save");
        assert_eq!(nvim_plan_action("quit"), "act.close");
        assert_eq!(nvim_plan_action("split"), "act.tile");
        assert_eq!(nvim_plan_action("tabnew"), "act.switch-window");
        assert_eq!(nvim_plan_action("list-buffers"), "act.list");
        assert_eq!(nvim_plan_action("edit"), "act.open");
        assert_eq!(nvim_plan_action("lcd"), "act.cd");
        assert_eq!(nvim_plan_action("terminal"), "act.open");
        assert_eq!(nvim_plan_action("unknown"), "act.key");
        for (id, quits) in [
            ("quit", true),
            ("quit-discard", true),
            ("save-quit", true),
            ("save", false),
            ("delete-line", false),
        ] {
            let p = NvimPlan {
                id: id.to_string(),
                ..NvimPlan::default()
            };
            assert_eq!(p.quits(), quits, "{id}.Quits()");
        }
    }

    #[test]
    fn plan_for_key_requests() {
        let cases: &[(&str, &str)] = &[
            ("delete this line", "dd"),
            ("delete a line in neovim", "dd"),
            ("delete the current word in neovim", "diw"),
            ("go to the first line and insert", "ggI"),
            ("insert at the top in neovim", "ggI"),
            ("insert hello at the top in neovim", "ggIhello<Esc>"),
            ("insert a new line below in neovim", "o"),
            ("append at the end of the line in neovim", "A"),
            ("search for foo", "/foo<Enter>"),
            ("search for foo in neovim", "/foo<Enter>"),
            ("next match in neovim", "n"),
            ("save the file and quit", ":wqa<Enter>"),
            ("save and quit in neovim", ":wqa<Enter>"),
            ("save the file in neovim", ":w<Enter>"),
            ("quit without saving in neovim", ":qa!<Enter>"),
            ("undo in neovim", "u"),
            ("redo in neovim", "<C-R>"),
            ("select the current word and replace it", "ciw"),
            (
                "select the current word and replace it with bar",
                "ciwbar<Esc>",
            ),
            ("change the current word to baz in neovim", "ciwbaz<Esc>"),
            ("go to line 42 in neovim", "42G"),
            ("go to line 3 in neovim", "3G"),
            ("go to the last line in neovim", "G"),
            ("go to the end of the file in neovim", "G"),
            ("yank the current line in neovim", "yy"),
            ("yank this line in neovim", "yy"),
            ("duplicate this line in neovim", "yyp"),
            ("duplicate the current line in neovim", "yyp"),
            ("paste in neovim", "p"),
            (
                "search and replace foo with bar in neovim",
                ":%s/foo/bar/g<Enter>",
            ),
            ("replace all foo with bar in neovim", ":%s/foo/bar/g<Enter>"),
            (
                "find and replace foo with bar in neovim",
                ":%s/foo/bar/g<Enter>",
            ),
            ("replace foo with bar in neovim", ":%s/foo/bar/g<Enter>"),
            ("split vertically in neovim", ":vsplit<Enter>"),
            ("split horizontally in neovim", ":split<Enter>"),
            ("split the window in neovim", ":split<Enter>"),
            ("open a new tab in neovim", ":tabnew<Enter>"),
            ("next buffer in neovim", ":bn<Enter>"),
            ("go to the beginning of the line in neovim", "0"),
            ("delete to the end of the line in neovim", "D"),
            ("repeat the last change in neovim", "."),
            ("replace the current word with cat in neovim", "ciwcat<Esc>"),
            ("delete the current word in neovim", "diw"),
            ("comment this line in neovim", "I#<Esc>"),
            ("indent this line in neovim", ">>"),
            (
                "go to the first line and insert hello at the top in neovim",
                "ggIhello<Esc>",
            ),
        ];
        for (request, seq) in cases {
            match neovim_plan_for(request) {
                None => panic!("{request:?}: no Neovim plan"),
                Some(p) => {
                    if p.seq != *seq {
                        panic!(
                            "{request:?} -> {:?} (keys {:?} text {:?}), want {seq:?}",
                            p.seq, p.keys, p.text
                        );
                    }
                }
            }
        }
        // A request that is not an edit has no plan (so the engine is not
        // hijacked).
        for request in ["open a browser", "take a screenshot", "what time is it"] {
            assert!(
                neovim_plan_for(request).is_none(),
                "{request:?} was read as a Neovim edit"
            );
        }
    }

    #[test]
    fn plan_keys_text_and_modes() {
        for (request, keys, text, esc, enter, motion) in [
            ("go to line 3 in neovim", "3G", "", false, false, true),
            (
                "go to the end of the file in neovim",
                "G",
                "",
                false,
                false,
                true,
            ),
            (
                "replace the current word with cat in neovim",
                "ciw",
                "cat",
                true,
                false,
                false,
            ),
            (
                "delete the current word in neovim",
                "diw",
                "",
                false,
                false,
                false,
            ),
            ("undo in neovim", "u", "", false, false, false),
            ("redo in neovim", "ctrl+r", "", false, false, false),
            ("comment this line in neovim", "I#", "", true, false, false),
            ("indent this line in neovim", ">>", "", false, false, false),
            (
                "find and replace foo with bar in neovim",
                ":%s/foo/bar/g",
                "",
                false,
                true,
                false,
            ),
            (
                "split the window in neovim",
                ":split",
                "",
                false,
                true,
                false,
            ),
            (
                "open a new tab in neovim",
                ":tabnew",
                "",
                false,
                true,
                false,
            ),
            (
                "duplicate this line in neovim",
                "yyp",
                "",
                false,
                false,
                false,
            ),
        ] {
            let p = neovim_plan_for(request).unwrap_or_else(|| panic!("{request:?}: no plan"));
            assert_eq!(
                (p.keys.as_str(), p.text.as_str(), p.esc, p.enter, p.motion),
                (keys, text, esc, enter, motion),
                "{request:?} plan"
            );
        }
        // An insert-mode edit always ends with Esc in its reported sequence.
        for request in [
            "replace the current word with cat in neovim",
            "comment this line in neovim",
            "insert hello at the top in neovim",
        ] {
            let p = neovim_plan_for(request).unwrap_or_else(|| panic!("{request:?}: no plan"));
            assert!(
                p.esc && p.seq.ends_with("<Esc>"),
                "{request:?} leaves insert mode open: {p:?}"
            );
        }
    }

    #[test]
    fn mentions_and_other_editors() {
        assert!(neovim_mentioned("delete this line in neovim"));
        assert!(neovim_mentioned("open nvim"));
        assert!(!neovim_mentioned("delete this line"));
        assert!(names_other_editor("open this in vim"));
        assert!(names_other_editor("type it in gedit"));
        assert!(names_other_editor("use VS Code"));
        assert!(!names_other_editor("delete this line in neovim"));
    }

    #[test]
    fn insert_text_is_taken_only_when_concrete() {
        assert_eq!(
            nvim_insert_text("insert hello at the top", "insert hello at the top"),
            "hello"
        );
        assert_eq!(
            nvim_insert_text("insert text at the top", "insert text at the top"),
            ""
        );
        assert_eq!(nvim_insert_text("insert something", "insert something"), "");
        assert_eq!(
            nvim_insert_text("insert a new line", "insert a new line"),
            ""
        );
        // Quoted text is honoured as written.
        assert_eq!(
            nvim_insert_text(
                "insert \"hello world\" at the top",
                "insert \"hello world\" at the top"
            ),
            "hello world"
        );
    }

    #[test]
    fn body_strips_the_editor_name() {
        assert_eq!(nvim_body("delete this line in neovim"), "delete this line");
        assert_eq!(
            nvim_body("delete this line in the neovim editor"),
            "delete this line"
        );
        assert_eq!(nvim_body("open nvim"), "open");
    }
}

/// The Neovim knowledge and edit tests (Go: neovim_test.go).
#[cfg(test)]
mod neovim_knowledge_tests {
    use super::*;
    use crate::apps::terminalfs::test_harness as th;

    use std::sync::Mutex;

    /// The concept space knows Neovim's structure, modes and edit grammar,
    /// not just how to open the program (Go: TestNeovimKnowledge).
    #[test]
    fn neovim_knowledge() {
        let g = seed_graph();
        for id in [
            "neovim.screen",
            "neovim.window",
            "neovim.buffer",
            "neovim.tab-page",
            "neovim.split",
            "neovim.split.horizontal",
            "neovim.split.vertical",
            "neovim.command-line",
            "neovim.messages",
            "neovim.statusline",
            "neovim.filetype",
            "neovim.cwd",
            "neovim.modified-flag",
            "neovim.register",
            "neovim.count",
            "neovim.operator",
            "neovim.motion",
            "neovim.text-object",
            "neovim.mode",
            "neovim.mode.normal",
            "neovim.mode.insert",
            "neovim.mode.visual",
            "neovim.mode.visual-line",
            "neovim.mode.visual-block",
            "neovim.mode.replace",
            "neovim.mode.command-line",
            "neovim.mode.terminal",
            "neovim.mode.operator-pending",
        ] {
            assert!(
                g.get(id).is_some(),
                "neovim concept {id} missing from the seed graph"
            );
        }
        // The hierarchy: program shows screen; a tab page holds windows; a
        // window shows a buffer; a buffer is a file and carries
        // statusline/filetype marks.
        for (from, to) in [
            ("neovim.mode.normal", "neovim.mode"),
            ("neovim.mode.insert", "neovim.mode"),
            ("neovim.mode.visual", "neovim.mode"),
            ("neovim.mode.command-line", "neovim.mode"),
            ("neovim.split.horizontal", "neovim.split"),
            ("neovim.split.vertical", "neovim.split"),
        ] {
            assert!(g.is_a(from, to), "{from} is not a {to}");
        }
        let has_edge =
            |from: &str, to: &str, rel: &str| g.out(from, rel).iter().any(|e| e.to == to);
        for (from, to, rel) in [
            ("app.neovim", "neovim.screen", REL_SHOWS),
            ("neovim.screen", "neovim.window", REL_HAS_PART),
            ("neovim.tab-page", "neovim.window", REL_HAS_PART),
            ("neovim.window", "neovim.buffer", REL_SHOWS),
            ("neovim.window", "neovim.statusline", REL_HAS_PART),
            ("neovim.screen", "neovim.command-line", REL_HAS_PART),
            ("neovim.buffer", "file", REL_IS_A),
            ("neovim.operator", "neovim.motion", REL_REQUIRES),
            ("neovim.operator", "neovim.text-object", REL_REQUIRES),
        ] {
            assert!(has_edge(from, to, rel), "missing {from} -{rel}-> {to}");
        }
        // Key sequences are means edges scoped to Neovim, and the hotkey
        // concepts carry their keys.
        for (action, keys) in [
            ("act.delete", vec!["dd", "diw", "x"]),
            ("act.save", vec![":w"]),
            ("act.close", vec![":qa", ":qa!"]),
            ("act.replace", vec!["ciw"]),
            ("act.undo", vec!["u"]),
            ("act.redo", vec!["ctrl+r"]),
        ] {
            let mut got: Vec<String> = Vec::new();
            for e in g.out(action, REL_MEANS) {
                if e.meta_string("scope") == "app.neovim" && e.to == "act.key" {
                    got.push(e.meta_string("keys"));
                }
            }
            for k in &keys {
                assert!(
                    got.iter().any(|g| g == k),
                    "no Neovim means edge for {action} with keys {k:?} (got {got:?})"
                );
            }
        }
        let dd = g.get("neovim.hotkey.dd").expect("neovim.hotkey.dd");
        assert!(
            dd.description.contains("dd") && dd.description.contains("operator"),
            "neovim.hotkey.dd = {:?}",
            dd.description
        );
        // The round-3 hotkeys: duplicate line (yyp) and comment line (I#) are
        // concepts with their keys, and the copy/type means edges carry them.
        for (id, keys) in [
            ("neovim.hotkey.duplicate-line", "yyp"),
            ("neovim.hotkey.comment-line", "I#"),
        ] {
            let Some(hk) = g.get(id) else {
                panic!("hotkey concept {id} missing");
            };
            let got = hk
                .attributes
                .get("keys")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            assert_eq!(got, keys, "{id} keys");
        }
        let found = g
            .out("act.copy", REL_MEANS)
            .iter()
            .any(|e| e.meta_string("scope") == "app.neovim" && e.meta_string("keys") == "yyp");
        assert!(found, "no Neovim means edge for act.copy with keys \"yyp\"");
        let grep = g
            .out("act.type", REL_MEANS)
            .iter()
            .any(|e| e.meta_string("scope") == "app.neovim" && e.meta_string("keys") == "I#");
        assert!(grep, "no Neovim means edge for act.type with keys \"I#\"");
        if let Some(sub) = g.get("neovim.hotkey.substitute") {
            assert!(
                sub.aliases.iter().any(|a| a.contains("find and replace")),
                "substitute hotkey has no \"find and replace\" alias: {:?}",
                sub.aliases
            );
        }
        let buffer = g.get("neovim.buffer").expect("neovim.buffer");
        assert!(
            buffer.description.contains("[No Name]") && buffer.description.contains("[+]"),
            "buffer knowledge does not mention the unnamed buffer or the modified flag: {:?}",
            buffer.description
        );
        let normal = g.get("neovim.mode.normal").expect("neovim.mode.normal");
        assert!(
            normal.description.contains("Ctrl-[") || normal.description.contains("Esc"),
            "normal mode does not say Esc returns to it: {:?}",
            normal.description
        );
    }

    /// A Neovim edit whose words name no desktop concept of their own
    /// ("comment this line in neovim", "split the window in neovim") still
    /// resolves (Go: TestNeovimEditResolution).
    #[test]
    fn neovim_edit_resolution() {
        let s = th::new_test_space();
        for (request, action) in [
            ("comment this line in neovim", "act.type"),
            ("duplicate this line in neovim", "act.copy"),
            ("indent this line in neovim", "act.set"),
            ("split the window in neovim", "act.tile"),
        ] {
            let Some(res) = resolve_local_ctx(s.graph(), request, &ResolveContext::default())
            else {
                panic!("{request:?} did not resolve");
            };
            assert_eq!(
                (
                    res.concept_id.as_str(),
                    res.action_id.as_str(),
                    res.act_on.as_str()
                ),
                ("app.neovim", action, "app.neovim"),
                "{request:?}"
            );
        }
        // A request that does not mention Neovim is not read as a Neovim edit.
        if let Some(res) =
            resolve_local_ctx(s.graph(), "comment this line", &ResolveContext::default())
        {
            assert_ne!(
                res.concept_id, "app.neovim",
                "\"comment this line\" resolved to app.neovim: {res:?}"
            );
        }
    }

    fn nvim_on_host() -> bool {
        command_works_cached("nvim")
    }

    fn fake_desktop() -> Option<(
        th::TempDir,
        th::HomeGuard,
        Arc<Space>,
        Arc<Mutex<th::FakeFsDesktop>>,
    )> {
        let home = th::TempDir::short();
        let guard = th::set_home(&home.s());
        let s = th::new_test_space();
        let draw = th::TextDrawer::new()?;
        let d = th::FakeFsDesktop::new(&home.s(), draw);
        Some((home, guard, s, d))
    }

    /// An edit in Neovim is typed in the terminal that shows nvim and
    /// confirmed by the screen (Go: TestNeovimEditStepInTerminal).
    #[test]
    fn neovim_edit_step_in_terminal() {
        if !nvim_on_host() {
            return;
        }
        let Some((home, _guard, s, d)) = fake_desktop() else {
            return;
        };
        d.lock().unwrap().open_terminal(&home.s());
        let (mut r, rep) = th::runner(&d, &s, "open neovim", false);
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("open: {e}");
        }
        {
            let g = d.lock().unwrap();
            let tui = g.term.as_ref().map(|t| t.tui.clone()).unwrap_or_default();
            assert_eq!(tui, "nvim", "nvim is not running ({})", rep.detail());
        }
        // A search: /foo then Enter — the terminal shows nvim and the screen
        // changes (the search line is drawn).
        let (mut r2, rep2) = th::runner(&d, &s, "search for foo in neovim", false);
        if let Err(e) = r2.run(&Ctx::background()) {
            panic!("search: {e}");
        }
        assert_eq!(
            r2.episode().outcome,
            STATUS_COMPLETED,
            "search outcome ({})",
            rep2.detail()
        );
        assert!(
            d.lock().unwrap().tui_typed.join("|").contains("/foo"),
            "the search keys were not typed in the Neovim terminal: {:?} ({})",
            d.lock().unwrap().tui_typed,
            rep2.detail()
        );
        // A normal-mode edit: "delete this line in neovim" types dd (no Enter).
        let (mut r3a, rep3a) = th::runner(&d, &s, "delete this line in neovim", false);
        if let Err(e) = r3a.run(&Ctx::background()) {
            panic!("delete line: {e}");
        }
        assert_eq!(
            r3a.episode().outcome,
            STATUS_COMPLETED,
            "delete line outcome ({})",
            rep3a.detail()
        );
        assert!(
            d.lock().unwrap().tui_typed.join("|").contains("dd"),
            "dd was not typed in the Neovim terminal: {:?} ({})",
            d.lock().unwrap().tui_typed,
            rep3a.detail()
        );
        // Save and quit: :wq leaves Neovim and the terminal is at its shell
        // prompt.
        let (mut r3, rep3) = th::runner(&d, &s, "save the file and quit in neovim", false);
        if let Err(e) = r3.run(&Ctx::background()) {
            panic!("save and quit: {e}");
        }
        assert_eq!(
            r3.episode().outcome,
            STATUS_COMPLETED,
            "save and quit outcome ({})",
            rep3.detail()
        );
        {
            let g = d.lock().unwrap();
            let tui = g.term.as_ref().map(|t| t.tui.clone()).unwrap_or_default();
            assert!(
                g.term.is_some() && tui.is_empty(),
                "nvim is still running after :wq: {tui:?}"
            );
        }
        assert!(
            rep3.detail().contains(":wq"),
            "detail does not report the key sequence: {:?}",
            rep3.detail()
        );
    }

    /// The round-3 edits typed in the Neovim terminal
    /// (Go: TestNeovimEditStepNewEdits).
    #[test]
    fn neovim_edit_step_new_edits() {
        if !nvim_on_host() {
            return;
        }
        let Some((home, _guard, s, d)) = fake_desktop() else {
            return;
        };
        d.lock().unwrap().open_terminal(&home.s());
        let (mut r, rep) = th::runner(&d, &s, "open neovim", false);
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("open: {e}");
        }
        {
            let g = d.lock().unwrap();
            let tui = g.term.as_ref().map(|t| t.tui.clone()).unwrap_or_default();
            assert_eq!(tui, "nvim", "nvim is not running ({})", rep.detail());
        }
        // Replace the current word with cat: ciw, the text, then Esc.
        {
            let mut g = d.lock().unwrap();
            g.tui_typed.clear();
            g.keys.clear();
        }
        let (mut r2, rep2) =
            th::runner(&d, &s, "replace the current word with cat in neovim", false);
        if let Err(e) = r2.run(&Ctx::background()) {
            panic!("change word: {e}");
        }
        assert_eq!(
            r2.episode().outcome,
            STATUS_COMPLETED,
            "change word outcome ({})",
            rep2.detail()
        );
        {
            let g = d.lock().unwrap();
            let typed = g.tui_typed.join("|");
            assert!(
                typed.contains("ciw") && typed.contains("cat"),
                "ciw and the new word were not typed: {:?} ({})",
                g.tui_typed,
                rep2.detail()
            );
            assert_eq!(
                g.keys.last().map(|k| k.as_str()),
                Some("esc"),
                "insert mode was not left with Esc after typing the word: keys {:?}",
                g.keys
            );
        }
        assert!(
            rep2.detail().contains("ciwcat<Esc>"),
            "detail does not report ciwcat<Esc>: {:?}",
            rep2.detail()
        );
        // Comment the line: I#, then Esc.
        {
            let mut g = d.lock().unwrap();
            g.tui_typed.clear();
            g.keys.clear();
        }
        let (mut r3, rep3) = th::runner(&d, &s, "comment this line in neovim", false);
        if let Err(e) = r3.run(&Ctx::background()) {
            panic!("comment: {e}");
        }
        assert_eq!(
            r3.episode().outcome,
            STATUS_COMPLETED,
            "comment outcome ({})",
            rep3.detail()
        );
        {
            let g = d.lock().unwrap();
            assert!(
                g.tui_typed.join("|").contains("I#"),
                "I# was not typed: {:?} ({})",
                g.tui_typed,
                rep3.detail()
            );
            assert_eq!(
                g.keys.last().map(|k| k.as_str()),
                Some("esc"),
                "comment did not leave insert mode with Esc: keys {:?}",
                g.keys
            );
        }
        // Find and replace: :%s/foo/bar/g on the command line, then Enter.
        {
            let mut g = d.lock().unwrap();
            g.tui_typed.clear();
            g.keys.clear();
        }
        let (mut r4, rep4) = th::runner(&d, &s, "find and replace foo with bar in neovim", false);
        if let Err(e) = r4.run(&Ctx::background()) {
            panic!("find and replace: {e}");
        }
        assert_eq!(
            r4.episode().outcome,
            STATUS_COMPLETED,
            "find and replace outcome ({})",
            rep4.detail()
        );
        assert!(
            d.lock()
                .unwrap()
                .tui_typed
                .join("|")
                .contains("%s/foo/bar/g"),
            "the substitute command was not typed: {:?} ({})",
            d.lock().unwrap().tui_typed,
            rep4.detail()
        );
        // :split and :tabnew.
        for (req, keys) in [
            ("split the window in neovim", "split"),
            ("open a new tab in neovim", "tabnew"),
        ] {
            {
                let mut g = d.lock().unwrap();
                g.tui_typed.clear();
                g.keys.clear();
            }
            let (mut rx, repx) = th::runner(&d, &s, req, false);
            if let Err(e) = rx.run(&Ctx::background()) {
                panic!("{req}: {e}");
            }
            assert_eq!(
                rx.episode().outcome,
                STATUS_COMPLETED,
                "{req} outcome ({})",
                repx.detail()
            );
            assert!(
                d.lock().unwrap().tui_typed.join("|").contains(keys),
                "{req}: {keys:?} was not typed: {:?} ({})",
                d.lock().unwrap().tui_typed,
                repx.detail()
            );
        }
        // Go to line 3: 3G is a move (no text changes) and completes.
        {
            let mut g = d.lock().unwrap();
            g.tui_typed.clear();
            g.keys.clear();
        }
        let (mut r5, rep5) = th::runner(&d, &s, "go to line 3 in neovim", false);
        if let Err(e) = r5.run(&Ctx::background()) {
            panic!("goto line: {e}");
        }
        assert_eq!(
            r5.episode().outcome,
            STATUS_COMPLETED,
            "goto line outcome ({})",
            rep5.detail()
        );
        assert!(
            d.lock().unwrap().tui_typed.join("|").contains("3G"),
            "3G was not typed: {:?} ({})",
            d.lock().unwrap().tui_typed,
            rep5.detail()
        );
    }

    /// A Neovim edit request is not run in a different editor's window, and
    /// the key sequence is only typed when nvim is actually on screen in a
    /// terminal (Go: TestNeovimEditStepNeedsNeovimOnScreen).
    #[test]
    fn neovim_edit_step_needs_neovim_on_screen() {
        let Some((_home, _guard, s, d)) = fake_desktop() else {
            return;
        };
        let (mut r, _rep) = th::runner(&d, &s, "delete this line in neovim", false);
        let Some(res) = resolve_local_ctx(
            s.graph(),
            "delete this line in neovim",
            &ResolveContext::default(),
        ) else {
            panic!("delete this line in neovim did not resolve");
        };
        let (did, err) = r.neovim_edit_step(&Ctx::background(), &res);
        assert!(
            did == false && err.is_ok(),
            "neovimEditStep with no Neovim on screen = ({did}, {err:?}), want (false, ok)"
        );
        let g = d.lock().unwrap();
        assert!(
            g.tui_typed.is_empty() && g.typed.is_empty(),
            "keys were typed with no Neovim on screen: {:?} {:?}",
            g.typed,
            g.tui_typed
        );
    }
}

/// Go: `neovim_test.go` — the Neovim plans for key requests and their keys,
/// insert text and modes (`neovimPlanForKeyRequests`,
/// `neovimPlanKeysTextAndModes`).
#[cfg(test)]
mod neovim_plan_tests {
    use super::*;

    /// Go: `TestNeovimPlanForKeyRequests`.
    #[test]
    fn neovim_plan_for_key_requests() {
        for (request, want) in [
            ("delete this line", "dd"),
            ("delete a line in neovim", "dd"),
            ("delete the current word in neovim", "diw"),
            ("go to the first line and insert", "ggI"),
            ("insert at the top in neovim", "ggI"),
            ("insert hello at the top in neovim", "ggIhello<Esc>"),
            ("insert a new line below in neovim", "o"),
            ("append at the end of the line in neovim", "A"),
            ("search for foo", "/foo<Enter>"),
            ("search for foo in neovim", "/foo<Enter>"),
            ("next match in neovim", "n"),
            ("save the file and quit", ":wqa<Enter>"),
            ("save and quit in neovim", ":wqa<Enter>"),
            ("save the file in neovim", ":w<Enter>"),
            ("quit without saving in neovim", ":qa!<Enter>"),
            ("undo in neovim", "u"),
            ("redo in neovim", "<C-R>"),
            ("select the current word and replace it", "ciw"),
            (
                "select the current word and replace it with bar",
                "ciwbar<Esc>",
            ),
            ("change the current word to baz in neovim", "ciwbaz<Esc>"),
            ("go to line 42 in neovim", "42G"),
            ("go to line 3 in neovim", "3G"),
            ("go to the last line in neovim", "G"),
            ("go to the end of the file in neovim", "G"),
            ("yank the current line in neovim", "yy"),
            ("yank this line in neovim", "yy"),
            ("duplicate this line in neovim", "yyp"),
            ("duplicate the current line in neovim", "yyp"),
            ("paste in neovim", "p"),
            (
                "search and replace foo with bar in neovim",
                ":%s/foo/bar/g<Enter>",
            ),
            ("replace all foo with bar in neovim", ":%s/foo/bar/g<Enter>"),
            (
                "find and replace foo with bar in neovim",
                ":%s/foo/bar/g<Enter>",
            ),
            ("replace foo with bar in neovim", ":%s/foo/bar/g<Enter>"),
            ("split vertically in neovim", ":vsplit<Enter>"),
            ("split horizontally in neovim", ":split<Enter>"),
            ("split the window in neovim", ":split<Enter>"),
            ("open a new tab in neovim", ":tabnew<Enter>"),
            ("next buffer in neovim", ":bn<Enter>"),
            ("go to the beginning of the line in neovim", "0"),
            ("delete to the end of the line in neovim", "D"),
            ("repeat the last change in neovim", "."),
            ("replace the current word with cat in neovim", "ciwcat<Esc>"),
            ("delete the current word in neovim", "diw"),
            ("comment this line in neovim", "I#<Esc>"),
            ("indent this line in neovim", ">>"),
            (
                "go to the first line and insert hello at the top in neovim",
                "ggIhello<Esc>",
            ),
        ] {
            let Some(p) = neovim_plan_for(request) else {
                panic!("{request:?}: no Neovim plan");
            };
            assert_eq!(
                p.seq, want,
                "{request:?} -> {:?} (keys {:?} text {:?}), want {want:?}",
                p.seq, p.keys, p.text
            );
        }
        // A request that is not an edit has no plan (so the engine is not
        // hijacked).
        for req in ["open a browser", "take a screenshot", "what time is it"] {
            if let Some(p) = neovim_plan_for(req) {
                panic!("{req:?} was read as a Neovim edit: {p:?}");
            }
        }
    }

    /// Go: `TestNeovimPlanKeysTextAndModes`.
    #[test]
    fn neovim_plan_keys_text_and_modes() {
        for (request, keys, text, esc, enter, motion) in [
            ("go to line 3 in neovim", "3G", "", false, false, true),
            (
                "go to the end of the file in neovim",
                "G",
                "",
                false,
                false,
                true,
            ),
            (
                "replace the current word with cat in neovim",
                "ciw",
                "cat",
                true,
                false,
                false,
            ),
            (
                "delete the current word in neovim",
                "diw",
                "",
                false,
                false,
                false,
            ),
            ("undo in neovim", "u", "", false, false, false),
            ("redo in neovim", "ctrl+r", "", false, false, false),
            ("comment this line in neovim", "I#", "", true, false, false),
            ("indent this line in neovim", ">>", "", false, false, false),
            (
                "find and replace foo with bar in neovim",
                ":%s/foo/bar/g",
                "",
                false,
                true,
                false,
            ),
            (
                "split the window in neovim",
                ":split",
                "",
                false,
                true,
                false,
            ),
            (
                "open a new tab in neovim",
                ":tabnew",
                "",
                false,
                true,
                false,
            ),
            (
                "duplicate this line in neovim",
                "yyp",
                "",
                false,
                false,
                false,
            ),
        ] {
            let Some(p) = neovim_plan_for(request) else {
                panic!("{request:?}: no Neovim plan");
            };
            assert!(
                p.keys == keys
                    && p.text == text
                    && p.esc == esc
                    && p.enter == enter
                    && p.motion == motion,
                "{request:?} plan = keys {:?} text {:?} esc {} enter {} motion {}, want keys {keys:?} text {text:?} esc {esc} enter {enter} motion {motion}",
                p.keys,
                p.text,
                p.esc,
                p.enter,
                p.motion
            );
        }
        // An insert-mode edit always ends with Esc in its reported sequence.
        for req in [
            "replace the current word with cat in neovim",
            "comment this line in neovim",
            "insert hello at the top in neovim",
        ] {
            let Some(p) = neovim_plan_for(req) else {
                panic!("{req:?}: no Neovim plan");
            };
            assert!(
                p.esc && p.seq.ends_with("<Esc>"),
                "{req:?} leaves insert mode open: {p:?}"
            );
        }
    }
}
