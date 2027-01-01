//! Port of `backend/internal/execution-engine/concept-space/v1/seed_common_desktop.go`.

use crate::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::sync::Arc;

/// seedCommonDesktop adds the visual anatomy and the everyday relations of the
/// programs a Linux desktop is used through most: the terminal (its prompt,
/// line, output and the states a running command leaves on screen), the panel
/// and its task buttons, the file manager (its list, columns, path bar and
/// sidebar) and the dialogs that appear over them. These are the concepts
/// requests name most often ("open the terminal", "type in the terminal",
/// "open the file manager", "close the window", "change the background"), so
/// their parts and what each action brings about are spelled out rather than
/// left to the generic controls.
pub fn seed_common_desktop(g: &Graph) {
    let addc = |id: &str, name: &str, desc: &str, kind: &str, opts: &[ConceptOpt]| -> Arc<Concept> {
        if let Some(c) = g.concept(id) {
            return c;
        }
        add_concept(g, id, name, desc, kind, opts)
    };
    // Edges are collected while the concepts they connect are still being
    // added, and only stored at the end for the pairs that both exist.
    let pending: RefCell<Vec<(String, String, String, f64, Option<Value>)>> = RefCell::new(Vec::new());
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        pending
            .borrow_mut()
            .push((from.into(), to.into(), relation.into(), p, meta));
    };

    // ==========================================================================
    // The terminal
    // ==========================================================================

    // A terminal window is a window; inside it the last line is the prompt the
    // shell waits at, and above it the output of what was run.
    addc("terminal.window", "terminal window", "the window of a terminal emulator: its prompt, the line being typed and the output above", KIND_DESKTOP, &[]);
    e("terminal.window", C_WINDOW, REL_IS_A, 0.95, None);
    e("desktop.terminal", "terminal.window", REL_HAS_PART, 0.9, Some(json!({"optional": true})));

    addc("terminal.prompt", "shell prompt", "the line a shell prints when it waits for a command (user@host:~$)", KIND_DESKTOP, &[aliases(["shell prompt", "command prompt line", "terminal prompt", "prompt line"])]);
    e("terminal.prompt", "terminal.content", REL_LOCATED, 0.95, Some(json!({"of": "terminal.content"})));
    e("terminal.prompt", "desktop.label", REL_IS_A, 0.85, None);
    e("terminal.prompt", "rel.bottom", REL_LOCATED, 0.7, Some(json!({"of": "terminal.content"})));
    e("terminal.prompt", "terminal.awaiting-command", REL_SHOWS, 0.9, None);

    addc("terminal.caret", "terminal cursor", "the block or bar caret of a terminal where the next character goes", KIND_DESKTOP, &[aliases(["terminal cursor", "block cursor", "terminal caret"])]);
    e("terminal.caret", "desktop.caret", REL_IS_A, 0.9, None);
    e("terminal.caret", "rel.bottom", REL_LOCATED, 0.7, Some(json!({"of": "terminal.content"})));

    addc("terminal.command-line", "command line", "the line being typed at the prompt: the command and its arguments", KIND_DESKTOP, &[aliases(["typed command", "terminal command line", "command being typed"])]);
    e("terminal.command-line", "terminal.content", REL_LOCATED, 0.9, Some(json!({"of": "terminal.content"})));
    e("terminal.command-line", "act.type", REL_AFFORDS, 0.95, None);
    e("terminal.command-line", "act.key", REL_AFFORDS, 0.9, None);

    addc("terminal.awaiting-command", "terminal at a prompt", "the shell waits for a command: the prompt is the last line and nothing is running", KIND_ABSTRACT, &[aliases(["waiting at prompt", "shell ready", "terminal idle"])]);
    e("terminal.awaiting-command", "state", REL_IS_A, 0.85, None);
    addc("terminal.command-running", "command running", "a command is running in the terminal: its output is coming and no new prompt has appeared", KIND_ABSTRACT, &[aliases(["command is running", "terminal busy", "command in progress"])]);
    e("terminal.command-running", "state", REL_IS_A, 0.85, None);
    e("terminal.command-running", "desktop.terminal", REL_LOCATED, 0.8, Some(json!({"of": "desktop.terminal"})));
    e("terminal.awaiting-command", "terminal.command-running", REL_EXCLUDES, 0.95, None);
    e("terminal.command-running", "terminal.awaiting-command", REL_EXCLUDES, 0.95, None);

    // What typing at the prompt does: the line fills, Enter runs it, output
    // appears, and a prompt returns when the command ends.
    e("desktop.terminal", "terminal.output-region", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    addc("terminal.output-region", "terminal output", "the output a command printed above the prompt", KIND_DESKTOP, &[aliases(["output region", "terminal output area"])]);
    e("terminal.output-region", "terminal.content", REL_IS_A, 0.95, None);
    e("terminal.content", "change", REL_EXPECT, 0.85, Some(json!({"after": ["act.type", "act.key"], "spatial": "content-changed", "minMs": 80, "maxMs": 5000, "note": "what is typed and what it prints show in the content"})));
    e("desktop.terminal", "terminal.awaiting-command", REL_HAS_STATE, 0.7, None);
    e("desktop.terminal", "terminal.command-running", REL_HAS_STATE, 0.5, None);

    // The parts every terminal window has: a tab bar with its new-tab button, a
    // title, a context menu (copy/paste), a find bar, zoom.
    addc("terminal.tab-bar", "terminal tab bar", "the row of tabs at the top of a terminal window", KIND_DESKTOP, &[]);
    e("terminal.tab-bar", "desktop.toolbar", REL_IS_A, 0.8, None);
    e("terminal.tab-bar", "terminal.tab", REL_HAS_PART, 0.9, Some(json!({"optional": true, "count": -1})));
    e("terminal.tab-bar", "terminal.new-tab-button", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("terminal.tab", "desktop.tab", REL_IS_A, 0.95, None);
    addc("terminal.new-tab-button", "terminal new tab button", "the + at the end of a terminal's tab bar", KIND_DESKTOP, &[]);
    e("terminal.new-tab-button", "desktop.button", REL_IS_A, 0.9, None);
    e("terminal.new-tab-button", "act.click", REL_AFFORDS, 0.95, None);
    e("terminal.new-tab-button", "terminal.tab", REL_EXPECT, 0.85, Some(json!({"after": ["act.click"], "minMs": 80, "maxMs": 2000})));
    addc("terminal.title", "terminal title", "the text in a terminal window's header: the running program or the shell", KIND_DESKTOP, &[]);
    e("terminal.title", "desktop.window-title", REL_IS_A, 0.95, None);
    e("terminal.title", "desktop.terminal", REL_LOCATED, 0.85, Some(json!({"of": "desktop.window-header"})));
    addc("terminal.context-menu", "terminal context menu", "the menu a right-click in a terminal opens: copy, paste, open link, split", KIND_DESKTOP, &[]);
    e("terminal.context-menu", "desktop.context-menu", REL_IS_A, 0.95, None);
    e("desktop.terminal", "terminal.context-menu", REL_EXPECT, 0.85, Some(json!({"after": ["act.right-click"], "minMs": 80, "maxMs": 1500, "spatial": "rel.near"})));
    addc("terminal.find-bar", "terminal find bar", "the bar that searches the terminal's scrollback (Ctrl+Shift+F)", KIND_DESKTOP, &[]);
    e("terminal.find-bar", "desktop.toolbar", REL_IS_A, 0.85, None);
    e("terminal.find-bar", "desktop.text-field", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("terminal.find-bar", "act.find", REL_AFFORDS, 0.85, None);
    addc("terminal.link", "terminal link", "a URL or path in a terminal's output that opens on Ctrl+click", KIND_DESKTOP, &[]);
    e("terminal.link", "desktop.link", REL_IS_A, 0.9, None);
    e("terminal.link", "web.url", REL_REQUIRES, 0.5, Some(json!({"optional": true})));
    e("terminal.link", "act.click", REL_AFFORDS, 0.7, None);
    addc("terminal.bell", "terminal bell", "the flash or sound a terminal gives when a command rings the bell", KIND_ABSTRACT, &[]);
    e("terminal.bell", "state", REL_IS_A, 0.85, None);
    addc("terminal.selection", "terminal selection", "the text selected in a terminal, ready to copy", KIND_DESKTOP, &[]);
    e("terminal.selection", "ui.text-selection", REL_IS_A, 0.95, None);
    e("terminal.selection", "act.copy", REL_AFFORDS, 0.9, None);

    // ==========================================================================
    // The panel, its task buttons, tray and workspace cells
    // ==========================================================================

    addc("desktop.taskbar-button", "taskbar button", "a panel button for one open window: its icon and title; clicking it focuses or minimizes the window", KIND_DESKTOP, &[aliases(["task button", "window button in the panel", "taskbar item", "panel window button"])]);
    e("desktop.taskbar-button", C_PANEL_BUTTON, REL_IS_A, 0.95, None);
    e("desktop.taskbar-button", "desktop.window", REL_REPRESENTS, 0.85, None);
    e("desktop.taskbar-button", "act.click", REL_AFFORDS, 0.95, None);
    e("desktop.taskbar-button", "state.focused", REL_HAS_STATE, 0.4, None);
    e("desktop.taskbar-button", "state.minimized", REL_HAS_STATE, 0.4, None);
    e("desktop.taskbar", "desktop.panel-button", REL_IS_A, 0.8, None);

    addc("desktop.system-tray-icon", "tray icon", "a small icon in the panel's notification area (volume, network, battery, an application's status)", KIND_DESKTOP, &[aliases(["notification area icon", "status icon"])]);
    e("desktop.system-tray-icon", C_ICON, REL_IS_A, 0.85, None);
    e("desktop.system-tray-icon", "act.click", REL_AFFORDS, 0.85, None);
    e("desktop.system-tray", "desktop.notification", REL_EXPECT, 0.5, Some(json!({"after": ["act.click"], "minMs": 100, "maxMs": 2000, "spatial": "rel.near"})));

    addc("desktop.panel-clock", "panel clock", "the clock in a panel: the time as text, often with a calendar popup on click", KIND_DESKTOP, &[aliases(["panel time", "desktop clock"])]);
    e("desktop.panel-clock", "de.panel-clock", REL_IS_A, 0.95, None);
    e("desktop.panel-clock", "desktop.panel", REL_LOCATED, 0.85, Some(json!({"of": C_PANEL})));
    e("desktop.panel-clock", "time.clock-time", REL_SHOWS, 0.95, None);
    e("desktop.panel-clock", "act.click", REL_AFFORDS, 0.9, None);
    e("desktop.panel-clock", "desktop.popup", REL_EXPECT, 0.7, Some(json!({"after": ["act.click"], "minMs": 100, "maxMs": 2000, "spatial": "rel.near"})));

    addc("workspace.cell", "workspace cell", "one cell of the workspace switcher: a small rectangle standing for a virtual desktop", KIND_DESKTOP, &[aliases(["workspace cell", "desktop cell", "virtual desktop cell"])]);
    e("workspace.cell", C_PANEL_BUTTON, REL_IS_A, 0.9, None);
    e("workspace.cell", "workspace", REL_REPRESENTS, 0.9, None);
    e("workspace.cell", "act.click", REL_AFFORDS, 0.95, None);
    e("workspace", "workspace.current", REL_HAS_STATE, 0.8, None);
    addc("workspace.current", "current workspace", "the workspace shown now: its cell is marked in the switcher", KIND_ABSTRACT, &[]);
    e("workspace.current", "state.focused", REL_IS_A, 0.8, None);

    addc("desktop.show-desktop-button", "show desktop button", "the small strip at the far end of a panel that hides every window", KIND_DESKTOP, &[]);
    e("desktop.show-desktop-button", C_PANEL_BUTTON, REL_IS_A, 0.9, None);
    e("desktop.show-desktop-button", "act.show-desktop", REL_CAUSES, 0.9, None);
    e("desktop.show-desktop-button", "act.click", REL_AFFORDS, 0.9, None);

    // ==========================================================================
    // The file manager in everyday use
    // ==========================================================================

    addc("fm.file-row", "file row", "one line of the file manager's list: an icon, the name, type, size and date", KIND_DESKTOP, &[aliases(["file row", "file entry row", "list row of files"])]);
    e("fm.file-row", "desktop.list", REL_IS_A, 0.8, None);
    e("fm.file-row", "file", REL_REPRESENTS, 0.85, None);
    e("fm.file-row", "act.click", REL_AFFORDS, 0.95, None);
    e("fm.file-row", "act.double-click", REL_AFFORDS, 0.9, None);
    e("fm.file-list", "fm.file-row", REL_HAS_PART, 0.9, Some(json!({"optional": true, "count": -1})));
    e("fm.file-grid", "fm.file-row", REL_HAS_PART, 0.5, Some(json!({"optional": true, "count": -1})));
    addc("fm.column-header", "column header", "the clickable header of a file-list column (name, size, type, modified): clicking sorts", KIND_DESKTOP, &[aliases(["column header", "list header", "sort header", "name column header"])]);
    e("fm.column-header", "desktop.label", REL_IS_A, 0.85, None);
    e("fm.column-header", "act.click", REL_AFFORDS, 0.9, None);
    addc("fm.status-bar", "file manager status bar", "the bottom strip of a file manager: how many items are shown and how much space is free", KIND_DESKTOP, &[]);
    e("fm.status-bar", "desktop.status-bar", REL_IS_A, 0.95, None);
    e("fm.status-bar", "text", REL_SHOWS, 0.8, None);
    addc("fm.sort-indicator", "sort indicator", "the small arrow in a column header showing which way the list is sorted", KIND_DESKTOP, &[]);
    e("fm.sort-indicator", "desktop.icon", REL_IS_A, 0.8, None);
    e("fm.sort-indicator", "act.click", REL_AFFORDS, 0.85, None);
    addc("fm.search-field", "file manager search field", "the search box of the file manager: narrows the list to matching names", KIND_DESKTOP, &[aliases(["file manager search", "search files field"])]);
    e("fm.search-field", "desktop.text-field", REL_IS_A, 0.95, None);
    e("fm.search-field", "act.type", REL_AFFORDS, 0.95, None);
    e("fm.search-field", "fm.file-list", REL_EXPECT, 0.7, Some(json!({"after": ["act.type"], "spatial": "content-changed", "minMs": 150, "maxMs": 2500})));
    e("fm.search-field", "file", REL_SHOWS, 0.85, None);
    e("desktop.file-manager", "fm.search-field", REL_HAS_PART, 0.5, Some(json!({"optional": true})));
    e("desktop.file-manager", "fm.status-bar", REL_HAS_PART, 0.7, Some(json!({"optional": true})));
    e("desktop.file-manager", "fm.sidebar", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("desktop.file-manager", "fm.path-bar", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("desktop.file-manager", "fm.location-entry", REL_HAS_PART, 0.5, Some(json!({"optional": true})));
    e("fm.path-bar", "folder", REL_SHOWS, 0.9, None);
    e("fm.path-bar", "desktop.address-bar", REL_IS_A, 0.9, None);
    e("fm.location-entry", "desktop.text-field", REL_IS_A, 0.95, None);
    addc("fm.sidebar-item", "sidebar item", "a place in the file manager's sidebar (Home, Desktop, Documents, Downloads, Trash)", KIND_DESKTOP, &[]);
    e("fm.sidebar-item", "desktop.list", REL_IS_A, 0.8, None);
    e("fm.sidebar-item", "act.click", REL_AFFORDS, 0.95, None);
    e("fm.sidebar", "fm.sidebar-item", REL_HAS_PART, 0.85, Some(json!({"optional": true, "count": -1})));
    e("fm.sidebar", "desktop.sidebar", REL_IS_A, 0.9, None);
    addc("fm.new-folder-button", "new folder button", "the toolbar button that creates a folder in the folder shown", KIND_DESKTOP, &[aliases(["create folder button", "new folder toolbar button"])]);
    e("fm.new-folder-button", "desktop.button", REL_IS_A, 0.9, None);
    e("fm.new-folder-button", "act.click", REL_AFFORDS, 0.95, None);
    e("fm.new-folder-button", "folder", REL_EXPECT, 0.75, Some(json!({"after": ["act.click"], "minMs": 100, "maxMs": 2500, "spatial": "content-changed"})));
    e("desktop.file-manager", "fm.new-folder-button", REL_HAS_PART, 0.5, Some(json!({"optional": true})));

    // ==========================================================================
    // Dialogs in everyday use
    // ==========================================================================

    addc("dialog.message", "dialog message", "the text a dialog shows: what happened or what it asks", KIND_DESKTOP, &[aliases(["dialog message", "dialog text", "message text"])]);
    e("dialog.message", C_LABEL, REL_IS_A, 0.9, None);
    addc("dialog.title", "dialog title", "the title bar text of a dialog naming it", KIND_DESKTOP, &[aliases(["title of a dialog", "dialog caption"])]);
    e("dialog.title", "desktop.window-title", REL_IS_A, 0.95, None);
    addc("dialog.button-row", "dialog button row", "the row of buttons at the bottom of a dialog (OK/Cancel, Yes/No)", KIND_DESKTOP, &[aliases(["dialog buttons", "button row of a dialog"])]);
    e("dialog.button-row", "desktop.button-group", REL_IS_A, 0.9, None);
    e("dialog.button-row", "act.click", REL_AFFORDS, 0.9, None);
    // (The dialog's own parts are not added to desktop.dialog as requirements:
    // a requirement that is not confirmed costs a recognised dialog belief, and
    // every dialog would need the message, title and button row to be seen as
    // one. They stay the parts of the concrete dialog kinds below.)
    e("dialog.message", "desktop.dialog", REL_LOCATED, 0.8, Some(json!({"of": "desktop.dialog"})));
    e("dialog.button-row", "desktop.dialog", REL_LOCATED, 0.8, Some(json!({"of": "desktop.dialog"})));

    // A file chooser: places on the left, the files in the middle, a name field
    // and the Open/Save buttons.
    addc("dlg.places-sidebar", "places sidebar", "the left column of a file chooser listing Home, Desktop, Documents, Downloads", KIND_DESKTOP, &[]);
    e("dlg.places-sidebar", "desktop.sidebar", REL_IS_A, 0.9, None);
    e("ui.file-chooser", "dlg.places-sidebar", REL_HAS_PART, 0.7, Some(json!({"optional": true})));
    e("ui.file-chooser", "desktop.text-field", REL_HAS_PART, 0.7, Some(json!({"optional": true})));
    e("ui.file-chooser", "desktop.entry.ok", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("ui.file-chooser", "desktop.entry.cancel", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("ui.file-chooser", "file", REL_SHOWS, 0.9, None);
    e("ui.file-chooser", "folder", REL_SHOWS, 0.9, None);

    // ==========================================================================
    // Expectation methods: what typing, toggling, dragging and scrolling change
    // ==========================================================================

    // A text field that receives typing shows it: the field's own box changes.
    e("desktop.text-field", "change", REL_EXPECT, 0.9, Some(json!({"after": ["act.type", "act.paste"], "spatial": "content-changed", "minMs": 80, "maxMs": 2000, "note": "what is typed shows in the field"})));
    e("desktop.text-area", "change", REL_EXPECT, 0.85, Some(json!({"after": ["act.type", "act.paste"], "spatial": "content-changed", "minMs": 80, "maxMs": 2000})));
    e("desktop.checkbox", "change", REL_EXPECT, 0.85, Some(json!({"after": ["act.click"], "spatial": "content-changed", "minMs": 50, "maxMs": 1500, "note": "a checkbox is ticked or unticked by its click"})));
    e("desktop.radio-button", "change", REL_EXPECT, 0.8, Some(json!({"after": ["act.click"], "spatial": "content-changed", "minMs": 50, "maxMs": 1500})));
    e("desktop.slider", "change", REL_EXPECT, 0.8, Some(json!({"after": ["act.drag", "act.click"], "spatial": "content-changed", "minMs": 50, "maxMs": 1500})));
    e("desktop.progress-bar", "change", REL_EXPECT, 0.7, Some(json!({"after": ["act.click", "act.type", "act.key"], "spatial": "content-changed", "minMs": 100, "maxMs": 5000})));
    e("desktop.list", "change", REL_EXPECT, 0.75, Some(json!({"after": ["act.click", "act.type", "act.key"], "spatial": "content-changed", "minMs": 80, "maxMs": 2000})));
    e("desktop.table", "change", REL_EXPECT, 0.75, Some(json!({"after": ["act.click", "act.type", "act.key"], "spatial": "content-changed", "minMs": 80, "maxMs": 2000})));

    // The keyboard works what has the focus: a window or a field, not the
    // screen at large (the display is only a target when nothing else is named).
    e("desktop.window", "act.key", REL_AFFORDS, 0.9, None);

    // A right-click on the things one right-clicks most opens their menu near.

    for id in [
        "desktop.icon",
        "desktop.launcher",
        "file",
        "folder",
        "desktop.window",
        "desktop.terminal",
        "desktop.file-manager",
    ] {
        e(
            id,
            "desktop.context-menu",
            REL_EXPECT,
            0.75,
            Some(json!({"after": ["act.right-click"], "minMs": 80, "maxMs": 1500, "spatial": "rel.near"})),
        );
    }

    for (from, to, rel, p, meta) in pending.into_inner() {
        if !has(g, &from) || !has(g, &to) {
            continue;
        }
        add_edge(g, &from, &to, &rel, p, meta);
    }
}
