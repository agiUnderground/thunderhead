//! Port of `backend/internal/execution-engine/concept-space/v1/seed_terminal_programs.go`.
//!
//! seedTerminalPrograms marks the programs that run inside a terminal window
//! (a TUI: vim, neovim, nano, htop, btop).
//!
//! Such a program has no window of its own: the window the window manager
//! lists is the terminal's, which keeps the terminal's name ("Terminal - host:
//! /dir", class Xfce4-terminal). Opening one therefore goes into a terminal
//! (an idle one reused), and it is confirmed by the program's own screen read
//! off that terminal — vim's "VIM - Vi IMproved" and its ~ frame, neovim's
//! "NVIM v0.11.6" / "Nvim is open source", nano's "GNU nano", htop's header —
//! never by a window titled after the program. The seeded "expect a window"
//! edge is replaced with one on the terminal's content for the same reason.
//!
//! Neovim's distribution package is named neovim while its binary is nvim:
//! the package manager's way names the package, not the command.

use crate::*;
use serde_json::{Value, json};

/// seedTerminalPrograms marks the programs that run inside a terminal window.
pub fn seed_terminal_programs(g: &Graph) {
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(g, from, to, relation, p, meta);
    };
    for id in ["app.vim", "app.neovim", "app.nano", "app.htop", "app.btop"] {
        if !has(g, id) {
            continue;
        }
        with_concept(g, id, |c| {
            c.attributes.insert("terminal".into(), json!(true));
        });
        if g.is_a(id, "program") {
            // The window that appears is the terminal's, not the program's.
            g.remove_edge(id, "desktop.window", REL_EXPECT);
            e(
                id,
                "terminal.content",
                REL_EXPECT,
                0.8,
                Some(json!({
                    "after": ["act.open"], "minMs": 300, "maxMs": 8000,
                    "note": "the program's screen is shown inside a terminal window (no window of its own)"})),
            );
        }
    }
    // Neovim's package is neovim; the binary it installs is nvim.
    e(
        "app.neovim",
        "command",
        REL_DONE_BY,
        0.3,
        Some(json!({
            "action": "act.install",
            "cmd":    "{installer} install -y neovim",
            "note":   "Neovim's distribution package is named neovim (its binary is nvim)"})),
    );
    // htop is its own program (a TUI process viewer), not a GUI system
    // monitor under another name.
    with_concept(g, "app.system-monitor", |c| {
        c.aliases.retain(|a| a != "htop" && a != "btop");
    });
}
