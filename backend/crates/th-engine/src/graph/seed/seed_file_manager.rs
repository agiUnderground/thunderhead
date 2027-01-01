//! Port of `backend/internal/execution-engine/concept-space/v1/seed_file_manager.go`.

use crate::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::sync::Arc;

/// One way to reach a function of the file manager: the primitive, where it
/// applies, the key or target it uses, what it does and how likely it is
/// (Go's anonymous struct inside `fnDef`).
type FnWay = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    f64,
);

/// A function of the file manager and the ways to reach it (Go `fnDef`).
struct FnDef {
    id: &'static str,
    name: &'static str,
    alias: &'static str,
    desc: &'static str,
    prior: f64,
    freq: f64,
    means: &'static [FnWay],
}

/// A file manager program and what it has of its own (Go `fmApp`).
struct FmApp {
    id: &'static str,
    name: &'static str,
    alias: &'static str,
    desc: &'static str,
    has_tabs: bool,
    has_split: bool,
    has_tree_view: bool,
    has_terminal_pane: bool,
    has_bulk_rename: bool,
    notes: &'static [&'static str],
}

/// seedFileManager adds the file manager to the concept space in depth: what a
/// file manager window is made of and where each part sits, what the things a
/// person does with it are (browse, open, create, rename, copy, move, delete,
/// search, sort, change view, bookmarks, properties, open in terminal,
/// compress, mount), how the file manager is connected to the file system it
/// shows (paths, folders, files, mounts, devices, permissions, trash, mime
/// types, default applications) and what the file managers of the common Linux
/// desktops (Thunar, Nautilus, Dolphin, Nemo, Caja, PCManFM) have of their own.
///
/// The existing fm.* vocabulary from the bulk seeds is named, not connected;
/// this seed gives those concepts their kinds, parts, positions, affordances,
/// means and outcomes.
pub fn seed_file_manager(g: &Graph) {
    let addc = |id: &str, name: &str, desc: &str, kind: &str, opts: &[ConceptOpt]| -> Arc<Concept> {
        if let Some(c) = g.get(id) {
            return c;
        }
        add_concept(g, id, name, desc, kind, opts)
    };
    let pending: RefCell<Vec<(String, String, String, f64, Option<Value>)>> = RefCell::new(Vec::new());
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        pending
            .borrow_mut()
            .push((from.into(), to.into(), relation.into(), p, meta));
    };
    // part declares a visual part of a whole and where in the whole it sits
    // (a rel.* concept and the whole it belongs to).
    let part = |whole: &str, child: &str, loc: &str, p: f64| {
        e(
            whole,
            child,
            REL_HAS_PART,
            p,
            Some(json!({"optional": true})),
        );
        if !loc.is_empty() {
            e(child, loc, REL_LOCATED, p, Some(json!({"of": whole})));
        }
    };
    // afford says what a control takes and what it brings about.
    let afford = |control: &str, action: &str, p: f64| {
        e(control, action, REL_AFFORDS, p, None);
    };
    // means records a way to reach a goal: the primitive, where it is for,
    // and the parameters that make the way work.
    let means = |goal: &str, primitive: &str, p: f64, scope: &str, meta: Option<Value>| {
        let mut m = match meta {
            Some(Value::Object(o)) => o,
            _ => serde_json::Map::new(),
        };
        if !scope.is_empty() {
            m.insert("scope".into(), json!(scope));
        }
        e(goal, primitive, REL_MEANS, p, Some(Value::Object(m)));
    };
    // loc places a concept inside another one (a static fact, not a part).
    let loc = |child: &str, relation: &str, whole: &str, p: f64| {
        e(child, relation, REL_LOCATED, p, Some(json!({"of": whole})));
    };

    // ==========================================================================
    // 1. The file manager window and its layout
    // ==========================================================================

    addc("fm.window", "file manager window", "the window of a file manager: its menus and toolbar on top, the places on the left, the files in the middle and the status bar below", KIND_DESKTOP, &[]);
    e("fm.window", C_WINDOW, REL_IS_A, 0.95, None);
    e("desktop.file-manager", "fm.window", REL_SHOWS, 0.95, None);
    e("fm.window", "desktop.file-manager", REL_LOCATED, 0.8, Some(json!({"of": "desktop.file-manager"})));
    e("fm.window", "fm.working-area", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("fm.window", "fm.menu-bar", REL_HAS_PART, 0.75, Some(json!({"optional": true})));
    e("fm.window", "fm.toolbar", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("fm.window", "fm.path-bar", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("fm.window", "fm.sidebar", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("fm.window", "fm.status-bar", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("fm.window", "fm.search-field", REL_HAS_PART, 0.4, Some(json!({"optional": true})));
    e("fm.window", "fm.view-mode", REL_HAS_PART, 0.6, Some(json!({"optional": true})));
    e("fm.window", "fm.sort-menu", REL_HAS_PART, 0.5, Some(json!({"optional": true})));
    e("fm.window", "fm.zoom-level", REL_HAS_PART, 0.4, Some(json!({"optional": true})));

    addc("fm.menu-bar", "file manager menu bar", "the menu bar of a file manager: File, Edit, View, Go, Bookmarks, Help", KIND_DESKTOP, &[]);
    e("fm.menu-bar", "ui.menu-bar", REL_IS_A, 0.95, None);
    part("fm.window", "fm.menu-bar", "rel.top", 0.75);
    addc("fm.toolbar", "file manager toolbar", "the row of buttons under the menu bar: back, forward, up, home, refresh, the location bar, search, view mode, sort", KIND_DESKTOP, &[]);
    e("fm.toolbar", "desktop.toolbar", REL_IS_A, 0.95, None);
    part("fm.window", "fm.toolbar", "rel.top", 0.9);

    let buttons: [(&str, &str, &str, &str); 5] = [
        ("fm.back-button", "back button", "go back to the folder shown before", "back button of the file manager,go back arrow"),
        ("fm.forward-button", "forward button", "go forward again after going back", "forward button of the file manager,go forward arrow"),
        ("fm.up-button", "up button", "go to the parent folder", "up button,parent folder button,go up arrow"),
        ("fm.home-button", "home button", "go to the home folder", "home button of the file manager"),
        ("fm.refresh-button", "refresh button", "read the folder again from disk", "refresh button of the file manager,reload folder button"),
    ];
    for &(id, name, desc, alias) in &buttons {
        addc(
            id,
            name,
            &format!("a file manager toolbar button: {desc}"),
            KIND_DESKTOP,
            &[aliases([alias])],
        );
        e(id, "desktop.button", REL_IS_A, 0.95, None);
        afford(id, "act.click", 0.95);
        e(
            "fm.toolbar",
            id,
            REL_HAS_PART,
            0.9,
            Some(json!({"optional": true})),
        );
    }

    addc("fm.location-toggle", "location bar toggle", "the button (or Ctrl+L) that switches between the breadcrumb path bar and a field where a path is typed", KIND_DESKTOP, &[aliases(["location bar toggle", "edit location button", "location selector"])]);
    e("fm.location-toggle", "desktop.button", REL_IS_A, 0.85, None);
    afford("fm.location-toggle", "act.click", 0.9);
    e("fm.location-toggle", "act.key", REL_MEANS, 0.9, Some(json!({"key": "ctrl+l", "scope": "desktop.file-manager", "note": "Ctrl+L opens the location entry"})));
    e("fm.location-toggle", "fm.location-entry", REL_EXPECT, 0.85, Some(json!({"after": ["act.key", "act.click"], "minMs": 50, "maxMs": 1500})));

    addc("fm.path-segment", "path segment", "one breadcrumb of the path bar: the folder it names; clicking it opens that folder", KIND_DESKTOP, &[aliases(["breadcrumb", "path crumb", "folder crumb"])]);
    e("fm.path-segment", C_LABEL, REL_IS_A, 0.9, None);
    afford("fm.path-segment", "act.click", 0.95);
    e("fm.path-segment", "folder", REL_REPRESENTS, 0.9, None);
    e("fm.path-bar", "fm.path-segment", REL_HAS_PART, 0.9, Some(json!({"optional": true, "count": -1})));
    e("fm.path-bar", "desktop.address-bar", REL_IS_A, 0.9, None);
    e("fm.path-bar", "fm.breadcrumb-dropdown", REL_HAS_PART, 0.5, Some(json!({"optional": true})));
    e("fm.breadcrumb-dropdown", "desktop.dropdown", REL_IS_A, 0.85, None);
    afford("fm.breadcrumb-dropdown", "act.click", 0.9);
    e("fm.path-bar", "folder", REL_SHOWS, 0.9, None);
    afford("fm.path-bar", "act.click", 0.85);

    addc("fm.sidebar", "file manager sidebar", "the pane at the left of a file manager that lists the places: Home, Documents, Downloads, Trash, drives", KIND_DESKTOP, &[aliases(["file manager sidebar", "sidebar of the file manager"])]);
    e("fm.sidebar", "desktop.sidebar", REL_IS_A, 0.95, None);
    afford("fm.sidebar", "act.click", 0.9);
    e("fm.sidebar", "folder", REL_SHOWS, 0.85, None);
    addc("fm.tab-bar", "file manager tab bar", "the row of tabs at the top of a file manager that has tabs, one per open folder", KIND_DESKTOP, &[aliases(["file manager tab bar", "folder tabs"])]);
    e("fm.tab-bar", "desktop.toolbar", REL_IS_A, 0.85, None);

    addc("fm.places-section", "places section", "a titled group of the sidebar: Places, Bookmarks, Devices, Network", KIND_DESKTOP, &[aliases(["sidebar section", "places group"])]);
    e("fm.places-section", C_LABEL, REL_IS_A, 0.85, None);
    e("fm.places", "fm.places-section", REL_HAS_PART, 0.6, Some(json!({"optional": true, "count": -1})));
    e("fm.places", "desktop.sidebar", REL_IS_A, 0.9, None);
    e("fm.places", "fm.sidebar", REL_IS_A, 0.95, None);
    part("fm.window", "fm.sidebar", "rel.left", 0.8);


    // The places the sidebar lists, in the order they usually appear.
    let places: [(&str, &str, &str); 11] = [
        ("fm.home-folder", "Home", "home,home folder,my home"),
        ("fm.recent-files", "Recent", "recent,recent files,recently used"),
        ("fm.documents", "Documents", "documents"),
        ("fm.downloads", "Downloads", "downloads"),
        ("fm.music", "Music", "music folder"),
        ("fm.pictures", "Pictures", "pictures folder"),
        ("fm.videos", "Videos", "videos folder"),
        ("fm.trash", "Trash", "trash,trash bin,rubbish bin,recycle bin"),
        ("fm.mounts", "Mounted drives", "mounts,mounted drives,devices,removable drives"),
        ("fm.network-places", "Network", "network places,network,other locations,network shares"),
        ("fm.bookmarks", "Bookmarks", "bookmarks,bookmarked folders,shortcuts"),
    ];
    for (i, &(id, name, _alias)) in places.iter().enumerate() {
        let _c = addc(
            id,
            name,
            &format!("a place listed in the file manager's sidebar: {name}"),
            KIND_DESKTOP,
            &[],
        );
        e(id, "folder", REL_IS_A, 0.85, None);
        afford(id, "act.click", 0.95);
        e(
            "fm.sidebar",
            id,
            REL_HAS_PART,
            0.6,
            Some(json!({"optional": true})),
        );
        // reading order down the sidebar
        if i > 0 {
            e(
                id,
                "rel.below",
                REL_LOCATED,
                0.6,
                Some(json!({"of": places[i - 1].0})),
            );
        }
    }
    e("fm.trash", "place.trash", REL_IS_A, 0.95, None);
    e("fm.trash", "act.delete", REL_AFFORDS, 0.8, None);

    addc("fm.file-area", "file area", "the main area of a file manager where the folder's files are shown", KIND_DESKTOP, &[aliases(["file area", "file view area"])]);
    e("fm.file-area", "desktop.window-content", REL_IS_A, 0.95, None);
    part("fm.window", "fm.file-area", "rel.center", 0.95);
    e("fm.file-area", "file", REL_SHOWS, 0.95, None);
    e("fm.file-area", "folder", REL_SHOWS, 0.9, None);
    afford("fm.file-area", "act.right-click", 0.95);
    afford("fm.file-area", "act.click", 0.85);
    afford("fm.file-area", "act.drag", 0.8);
    afford("fm.file-area", "act.select-all", 0.85);
    e("fm.file-area", "desktop.context-menu", REL_EXPECT, 0.85, Some(json!({"after": ["act.right-click"], "minMs": 80, "maxMs": 1500, "spatial": "rel.near"})));
    // The views of the file area.

    // The views of the file area.
    let views: [(&str, &str, &str); 4] = [
        ("fm.details-view", "details view", "detailed list view,details view,list view"),
        ("fm.file-grid", "icon view", "icon view,grid view,icons view"),
        ("fm.compact-view", "compact view", "compact view"),
        ("fm.item-view", "item view", "item view"),
    ];
    for &(id, name, alias) in &views {
        addc(
            id,
            name,
            &format!("a way the file area shows the folder: {name}"),
            KIND_DESKTOP,
            &[aliases([alias])],
        );
        e(id, "desktop.list", REL_IS_A, 0.85, None);
        e(
            "fm.file-area",
            id,
            REL_HAS_PART,
            0.5,
            Some(json!({"optional": true})),
        );
    }
    e("fm.details-view", "fm.column-header", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("fm.details-view", "fm.file-row", REL_HAS_PART, 0.9, Some(json!({"optional": true, "count": -1})));
    e("fm.file-grid", "fm.file-row", REL_HAS_PART, 0.7, Some(json!({"optional": true, "count": -1})));
    e("fm.file-grid", "fm.folder-icon", REL_HAS_PART, 0.6, Some(json!({"optional": true, "count": -1})));
    e("fm.file-pane", "fm.file-area", REL_IS_A, 0.9, None);
    e("fm.folder-view", "fm.file-area", REL_IS_A, 0.9, None);
    e("fm.content-pane", "fm.file-area", REL_IS_A, 0.9, None);
    loc("fm.file-area", "rel.center", "fm.window", 0.9);
    loc("fm.sidebar", "rel.left", "fm.window", 0.8);
    loc("fm.status-bar", "rel.bottom", "fm.window", 0.9);
    loc("fm.menu-bar", "rel.top", "fm.window", 0.9);
    loc("fm.toolbar", "rel.top", "fm.window", 0.85);
    loc("fm.path-bar", "rel.top", "fm.window", 0.85);
    loc("fm.search-field", "rel.top-right", "fm.window", 0.4);

    // Columns of the details view.

    // Columns of the details view.
    let columns: [(&str, &str, &str); 4] = [
        ("fm.column-name", "Name column", "name column"),
        ("fm.column-size", "Size column", "size column"),
        ("fm.column-type", "Type column", "type column"),
        ("fm.column-modified", "Modified column", "modified column,date column"),
    ];
    for &(id, name, alias) in &columns {
        addc(
            id,
            name,
            &format!("a column of the file manager's details view: {name}"),
            KIND_DESKTOP,
            &[aliases([alias])],
        );
        e(id, "fm.column-header", REL_IS_A, 0.9, None);
        e(
            "fm.column-header",
            id,
            REL_HAS_PART,
            0.5,
            Some(json!({"optional": true})),
        );
        afford(id, "act.click", 0.9);
        e(id, "fm.sort-by-name", REL_CAUSES, 0.5, None);
    }
    e("fm.column-header", "desktop.label", REL_IS_A, 0.9, None);
    e("fm.column-header", "act.click", REL_AFFORDS, 0.9, None);
    e("fm.column-header", "fm.sort-order", REL_CAUSES, 0.85, None);
    e("fm.sort-order", "act.click", REL_AFFORDS, 0.85, None);

    let sorts: [(&str, &str, &str); 3] = [
        ("fm.sort-by-name", "sort by name", "sort by name,sort name"),
        ("fm.sort-by-size", "sort by size", "sort by size"),
        ("fm.sort-by-date", "sort by date", "sort by date,sort by modification date"),
    ];
    for &(id, name, alias) in &sorts {
        addc(
            id,
            name,
            &format!("a sorting of the file manager's list: {name}"),
            KIND_DESKTOP,
            &[aliases([alias])],
        );
        e(id, "fm.sort-order", REL_IS_A, 0.8, None);
        e(id, "desktop.menu-entry", REL_IS_A, 0.7, None);
    }
    e("fm.ascending", "fm.sort-order", REL_IS_A, 0.85, None);
    e("fm.descending", "fm.sort-order", REL_IS_A, 0.85, None);
    e("fm.sort-menu", "desktop.dropdown", REL_IS_A, 0.9, None);
    afford("fm.sort-menu", "act.click", 0.9);
    e("fm.sort-menu", "fm.sort-by-name", REL_HAS_PART, 0.4, Some(json!({"optional": true})));
    e("fm.sort-menu", "fm.sort-by-size", REL_HAS_PART, 0.4, Some(json!({"optional": true})));
    e("fm.sort-menu", "fm.sort-by-date", REL_HAS_PART, 0.4, Some(json!({"optional": true})));
    e("fm.sort-menu", "fm.ascending", REL_HAS_PART, 0.4, Some(json!({"optional": true})));
    e("fm.sort-menu", "fm.descending", REL_HAS_PART, 0.4, Some(json!({"optional": true})));

    // The view-mode control: icon / list / compact / tree.
    e("fm.view-mode", "desktop.button", REL_IS_A, 0.9, None);
    afford("fm.view-mode", "act.click", 0.9);
    e("fm.view-mode", "fm.details-view", REL_CAUSES, 0.8, None);
    e("fm.view-mode", "fm.file-grid", REL_CAUSES, 0.8, None);
    e("fm.view-mode", "fm.compact-view", REL_CAUSES, 0.5, None);
    e("fm.view-toggle", "fm.view-mode", REL_IS_A, 0.9, None);
    e("fm.view-menu", "desktop.menu", REL_IS_A, 0.85, None);
    e("fm.view-mode", "fm.view-menu", REL_EXPECT, 0.75, Some(json!({"after": ["act.click"], "minMs": 80, "maxMs": 1500, "spatial": "rel.near"})));
    e("fm.zoom-level", "desktop.slider", REL_IS_A, 0.85, None);
    afford("fm.zoom-level", "act.drag", 0.85);
    e("fm.zoom-level", "fm.folder-icon", REL_CAUSES, 0.5, None);
    e("fm.zoom-level", "fm.icon-caption", REL_CAUSES, 0.5, None);

    // The status bar: how many items are shown and how much space is free.
    e("fm.status-bar", "desktop.status-bar", REL_IS_A, 0.95, None);
    e("fm.status-bar", "text", REL_SHOWS, 0.85, None);
    e("fm.status-bar", "fm.disk-usage", REL_SHOWS, 0.7, None);
    e("fm.disk-usage", "file-system", REL_REQUIRES, 0.9, Some(json!({"optional": true})));

    // Hidden files: a toggle, a shortcut, and what a hidden file is.
    e("fm.hidden-files-toggle", "ui.toggle-button", REL_IS_A, 0.9, None);
    afford("fm.hidden-files-toggle", "act.click", 0.9);
    e("fm.hidden-files-toggle", "fm.hidden-file", REL_CAUSES, 0.85, None);
    e("fm.show-hidden-files", "fm.hidden-files-toggle", REL_IS_A, 0.85, None);
    e("fm.show-hidden-files", "act.key", REL_MEANS, 0.85, Some(json!({"key": "ctrl+h", "scope": "desktop.file-manager", "note": "Ctrl+H shows or hides hidden files"})));
    e("fm.hidden-file", "file", REL_IS_A, 0.95, None);
    e("fm.hidden-folder", "folder", REL_IS_A, 0.95, None);
    e("fm.hidden-file", "file.config", REL_IS_A, 0.5, None);

    // Selection: a click, Ctrl+click, drag a rectangle, select all, invert.
    e("fm.selection", "state.selected", REL_IS_A, 0.9, None);
    e("fm.selection", "fm.file-row", REL_HAS_PART, 0.8, Some(json!({"optional": true, "count": -1})));
    e("fm.rubber-band", "fm.selection", REL_CAUSES, 0.85, None);
    e("fm.rubber-band", "act.drag", REL_AFFORDS, 0.7, None);
    e("fm.invert-selection", "fm.selection", REL_CAUSES, 0.9, None);
    e("fm.select-by-pattern", "fm.selection", REL_CAUSES, 0.9, None);
    e("fm.invert-selection", "act.key", REL_MEANS, 0.6, Some(json!({"key": "ctrl+i", "scope": "desktop.file-manager"})));

    // Drag and drop inside the file manager: a file row carried to a folder.
    e("fm.file-row", "act.drag", REL_AFFORDS, 0.85, None);
    e("fm.file-row", "act.drag", REL_MEANS, 0.85, Some(json!({"scope": "file", "note": "a file is moved or copied by dragging it onto a folder"})));
    e("fm.drop-target", "folder", REL_IS_A, 0.85, None);
    e("fm.drop-target", "fm.move-here", REL_CAUSES, 0.8, None);
    e("fm.drop-target", "fm.copy-here", REL_CAUSES, 0.6, None);
    e("folder", "fm.drop-target", REL_IS_A, 0.6, None);

    // ==========================================================================
    // 2. What the file manager is for: the things people do with it
    // ==========================================================================

    // The functions, most common first (their Prior is how often they are
    // what a person opened the file manager to do).

    // The functions, most common first (their Prior is how often they are
    // what a person opened the file manager to do).
    let fns: [FnDef; 27] = [
        FnDef {
            id: "fn.browse-files",
            name: "browsing folders",
            alias: "browse files,browse folders,navigate files,open a folder,go to folder,go to a folder",
            desc: "going from folder to folder and seeing what is in them",
            prior: 0.95,
            freq: 1.0,
            means: &[
                ("act.double-click", "folder", "", "", "a folder is opened by double-clicking it", 0.9),
                ("act.key", "desktop.file-manager", "alt+left", "", "Alt+Left goes back", 0.8),
                ("act.key", "desktop.file-manager", "alt+right", "", "Alt+Right goes forward", 0.75),
                ("act.key", "desktop.file-manager", "alt+up", "", "Alt+Up goes to the parent folder", 0.75),
                ("act.key", "desktop.file-manager", "alt+home", "", "Alt+Home goes to the home folder", 0.7),
                ("act.type", "desktop.file-manager", "ctrl+l", "fm.location-entry", "Ctrl+L, type the path, Enter", 0.8),
            ],
        },
        FnDef {
            id: "fn.open-file",
            name: "opening files",
            alias: "open file,open files,open document,view file",
            desc: "opening a file in the program made for its type",
            prior: 0.9,
            freq: 0.95,
            means: &[
                ("act.double-click", "file", "", "fm.file-row", "a file is opened by double-clicking it", 0.95),
                ("act.key", "file", "return", "", "Enter opens the selected file", 0.7),
            ],
        },
        FnDef {
            id: "fn.create-folder",
            name: "creating folders",
            alias: "create folder,new folder,make a folder,add folder,create a directory,mkdir",
            desc: "making a new folder in the folder shown",
            prior: 0.85,
            freq: 0.9,
            means: &[
                ("act.key", "desktop.file-manager", "ctrl+shift+n", "", "Ctrl+Shift+N opens the new-folder name field", 0.75),
                ("act.click", "desktop.file-manager", "", "fm.new-folder-button", "the New Folder button", 0.7),
            ],
        },
        FnDef {
            id: "fn.rename-file",
            name: "renaming files",
            alias: "rename,rename file,change name,give another name",
            desc: "giving a file or folder another name in place",
            prior: 0.75,
            freq: 0.85,
            means: &[
                ("act.key", "file", "f2", "", "F2 renames the selected item in place", 0.9),
            ],
        },
        FnDef {
            id: "fn.delete-file",
            name: "deleting files",
            alias: "delete,delete file,remove file,move to trash,throw away",
            desc: "moving a file to the trash (or deleting it for good)",
            prior: 0.75,
            freq: 0.8,
            means: &[
                ("act.key", "file", "delete", "", "Delete moves the selection to the trash", 0.9),
            ],
        },
        FnDef {
            id: "fn.copy-file",
            name: "copying files",
            alias: "copy,copy file,copy files,duplicate",
            desc: "putting a copy of a file on the clipboard",
            prior: 0.7,
            freq: 0.8,
            means: &[
                ("act.key", "file", "ctrl+c", "", "Ctrl+C copies the selection", 0.9),
            ],
        },
        FnDef {
            id: "fn.move-file",
            name: "moving files",
            alias: "move file,move files,cut and paste,relocate file",
            desc: "moving a file to another folder",
            prior: 0.65,
            freq: 0.75,
            means: &[
                ("act.key", "file", "ctrl+x", "", "Ctrl+X cuts the selection, Ctrl+V pastes it elsewhere", 0.85),
            ],
        },
        FnDef {
            id: "fn.paste-file",
            name: "pasting files",
            alias: "paste paste file,paste here",
            desc: "putting what was copied or cut into the folder shown",
            prior: 0.65,
            freq: 0.7,
            means: &[
                ("act.key", "desktop.file-manager", "ctrl+v", "", "Ctrl+V pastes into the folder shown", 0.9),
            ],
        },
        FnDef {
            id: "fn.search-files",
            name: "searching files",
            alias: "search files,find file,find files,search in folder,look for a file",
            desc: "finding a file by its name inside the folder (or below it)",
            prior: 0.7,
            freq: 0.75,
            means: &[
                ("act.key", "desktop.file-manager", "ctrl+f", "", "Ctrl+F opens the search field", 0.85),
                ("act.click", "desktop.file-manager", "", "fm.search-button", "the magnifier button opens search", 0.8),
            ],
        },
        FnDef {
            id: "fn.sort-files",
            name: "sorting files",
            alias: "sort,sort files,sort by name,sort by size,sort by date,order files",
            desc: "ordering the list by name, size, type or date",
            prior: 0.6,
            freq: 0.65,
            means: &[
                ("act.click", "desktop.file-manager", "", "fm.column-header", "click a column header to sort by it", 0.9),
            ],
        },
        FnDef {
            id: "fn.change-view",
            name: "changing the view",
            alias: "change view,view mode,icon view,list view,details view,grid view",
            desc: "showing the folder as icons, a detailed list or compact",
            prior: 0.55,
            freq: 0.6,
            means: &[
                ("act.click", "desktop.file-manager", "", "fm.view-mode", "the view-mode button", 0.85),
            ],
        },
        FnDef {
            id: "fn.toggle-hidden",
            name: "showing hidden files",
            alias: "show hidden files,hidden files,show dotfiles,dotfiles",
            desc: "showing the files and folders whose name starts with a dot",
            prior: 0.5,
            freq: 0.55,
            means: &[
                ("act.key", "desktop.file-manager", "ctrl+h", "", "Ctrl+H shows or hides hidden files", 0.9),
                ("act.click", "desktop.file-manager", "", "fm.hidden-files-toggle", "the hidden-files toggle", 0.75),
            ],
        },
        FnDef {
            id: "fn.open-in-terminal",
            name: "opening a terminal in a folder",
            alias: "open terminal here,open in terminal,terminal in folder",
            desc: "opening a terminal whose working directory is the folder shown",
            prior: 0.45,
            freq: 0.5,
            means: &[
                ("act.click", "desktop.file-manager", "", "fm.open-in-terminal", "the context menu's Open in Terminal", 0.85),
            ],
        },
        FnDef {
            id: "fn.show-properties",
            name: "showing file properties",
            alias: "properties,file properties,permissions,owner,size of file",
            desc: "showing a file's size, type, permissions, owner and dates",
            prior: 0.45,
            freq: 0.5,
            means: &[
                ("act.key", "file", "alt+return", "", "Alt+Return opens the properties dialog", 0.85),
            ],
        },
        FnDef {
            id: "fn.copy-path",
            name: "copying a path",
            alias: "copy path,copy location,copy file path",
            desc: "copying the path of the folder or file",
            prior: 0.4,
            freq: 0.45,
            means: &[
                ("act.click", "desktop.file-manager", "", "fm.copy-path", "the context menu's Copy Path", 0.85),
            ],
        },
        FnDef {
            id: "fn.compress-files",
            name: "compressing files",
            alias: "compress,zip,make archive,create archive",
            desc: "packing files into an archive",
            prior: 0.35,
            freq: 0.4,
            means: &[
                ("act.click", "desktop.file-manager", "", "fm.compress", "the context menu's Compress", 0.85),
            ],
        },
        FnDef {
            id: "fn.extract-archive",
            name: "extracting archives",
            alias: "extract,unzip,extract here,unpack",
            desc: "unpacking an archive into the folder",
            prior: 0.35,
            freq: 0.4,
            means: &[
                ("act.click", "desktop.file-manager", "", "fm.extract-here", "the context menu's Extract Here", 0.85),
            ],
        },
        FnDef {
            id: "fn.bookmark-folder",
            name: "bookmarking folders",
            alias: "bookmark folder,add bookmark,bookmark this folder,save folder",
            desc: "adding the folder shown to the sidebar's bookmarks",
            prior: 0.3,
            freq: 0.35,
            means: &[
                ("act.key", "desktop.file-manager", "ctrl+d", "", "Ctrl+D bookmarks the folder shown", 0.85),
            ],
        },
        FnDef {
            id: "fn.empty-trash",
            name: "emptying the trash",
            alias: "empty trash,empty the trash,delete all trash,clear trash",
            desc: "deleting everything that is in the trash",
            prior: 0.3,
            freq: 0.35,
            means: &[
                ("act.click", "desktop.file-manager", "", "fm.empty-trash-confirmation", "Empty Trash asks for confirmation first", 0.8),
            ],
        },
        FnDef {
            id: "fn.mount-drive",
            name: "mounting drives",
            alias: "mount,mount drive,mount usb,open drive",
            desc: "making a drive's file system available at a mount point",
            prior: 0.35,
            freq: 0.4,
            means: &[
                ("act.click", "desktop.file-manager", "", "fm.mounts", "the sidebar's Mounted drives / Devices", 0.8),
            ],
        },
        FnDef {
            id: "fn.unmount-drive",
            name: "unmounting drives",
            alias: "unmount,eject,safely remove,safely remove drive",
            desc: "taking a drive out of use before it is unplugged",
            prior: 0.3,
            freq: 0.35,
            means: &[
                ("act.click", "desktop.file-manager", "", "fm.mounts", "the eject button next to the drive in the sidebar", 0.8),
            ],
        },
        FnDef {
            id: "fn.open-with",
            name: "opening with another program",
            alias: "open with,open with another program,open with other application,choose application",
            desc: "opening a file in a program chosen by name",
            prior: 0.4,
            freq: 0.45,
            means: &[
                ("act.click", "file", "", "fm.open-with", "the context menu's Open With", 0.85),
            ],
        },
        FnDef {
            id: "fn.preview-file",
            name: "previewing files",
            alias: "preview,preview file,quick look,look at file",
            desc: "seeing a file's content beside the list without opening it",
            prior: 0.3,
            freq: 0.35,
            means: &[
                ("act.click", "desktop.file-manager", "", "fm.preview", "the preview pane", 0.8),
            ],
        },
        FnDef {
            id: "fn.select-files",
            name: "selecting files",
            alias: "select files,select multiple,select all,select by pattern",
            desc: "marking files for the next action",
            prior: 0.4,
            freq: 0.45,
            means: &[
                ("act.key", "desktop.file-manager", "ctrl+a", "", "Ctrl+A selects everything in the folder", 0.9),
            ],
        },
        FnDef {
            id: "fn.new-tab",
            name: "opening another tab",
            alias: "new tab,open new tab,another folder in a tab",
            desc: "opening another folder in a new tab of the file manager",
            prior: 0.3,
            freq: 0.35,
            means: &[
                ("act.key", "desktop.file-manager", "ctrl+t", "", "Ctrl+T opens another tab (Nautilus, Dolphin, Nemo, Caja, PCManFM — Thunar has no tabs)", 0.8),
            ],
        },
        FnDef {
            id: "fn.change-permissions",
            name: "changing permissions",
            alias: "permissions,chmod,make executable,change permissions,file permissions",
            desc: "changing who may read, write or run a file",
            prior: 0.25,
            freq: 0.3,
            means: &[
                ("act.click", "file", "", "fm.permissions-tab", "the Properties dialog's Permissions tab", 0.8),
            ],
        },
        FnDef {
            id: "fn.restore-from-trash",
            name: "restoring from the trash",
            alias: "restore,restore file,restore from trash,undelete,put back",
            desc: "putting a file from the trash back where it was",
            prior: 0.25,
            freq: 0.3,
            means: &[
                ("act.click", "desktop.file-manager", "", "fm.restore", "the trashed file's context menu: Restore", 0.85),
            ],
        },
    ];

    for f in &fns {
        addc(
            f.id,
            f.name,
            &format!("a thing a person does with a file manager: {}", f.desc),
            KIND_ABSTRACT,
            &[aliases([f.alias]), attr("frequency", json_num(f.freq))],
        );
        e(f.id, "fn.organize-files", REL_IS_A, 0.95, None);
        e("desktop.file-manager", f.id, REL_CAN, f.freq, None);
        e("desktop.file-manager", f.id, REL_DESIGNED_FOR, 0.5, None);
        for &(prim, scope, key, target, note, p) in f.means {
            let mut meta = json!({});
            if !key.is_empty() {
                meta["key"] = json!(key);
            }
            if !target.is_empty() {
                meta["target"] = json!(target);
            }
            if !note.is_empty() {
                meta["note"] = json!(note);
            }
            // The ways that open a dialog say which dialog they expect: it
            // is never an interruption to dismiss (interrupt.go), and the way
            // goes on to fill it in and confirm it.
            match f.id {
                "fn.rename-file" => {
                    meta["expect"] = json!("fm.rename-dialog");
                    meta["expectGroup"] = json!("dialog");
                }
                "fn.delete-file" => {
                    meta["expect"] = json!("fm.delete-confirmation");
                    meta["expectGroup"] = json!("dialog");
                }
                "fn.create-folder" => {
                    meta["expect"] = json!("fm.create-folder-dialog");
                    meta["expectGroup"] = json!("dialog");
                }
                _ => {}
            }
            means(f.id, prim, p, scope, Some(meta));
        }
    }
    // The commonest functions of a file manager, named the way a person says them.
    e("fn.organize-files", "fn.browse-files", REL_HAS_PART, 0.95, Some(json!({"note": "the commonest thing a file manager is for"})));
    e("fn.organize-files", "fn.open-file", REL_HAS_PART, 0.9, None);
    e("fn.organize-files", "fn.create-folder", REL_HAS_PART, 0.8, None);
    e("fn.organize-files", "fn.rename-file", REL_HAS_PART, 0.75, None);
    e("fn.organize-files", "fn.delete-file", REL_HAS_PART, 0.75, None);
    e("fn.organize-files", "fn.copy-file", REL_HAS_PART, 0.7, None);
    e("fn.organize-files", "fn.move-file", REL_HAS_PART, 0.65, None);
    e("fn.organize-files", "fn.search-files", REL_HAS_PART, 0.65, None);
    e("fn.navigate-folders", "fn.browse-files", REL_HAS_PART, 0.9, None);

    // ==========================================================================
    // 3. Context menu entries, dialogs and what each action brings about
    // ==========================================================================


    let entries: [(&str, &str, &str, &str); 21] = [
        ("fm.entry.open", "Open", "open entry", "opens the file with the program made for its type"),
        ("fm.entry.open-with", "Open With", "open with entry,open with other application entry", "picks the program to open the file with"),
        ("fm.entry.cut", "Cut", "cut entry", "takes the selection for moving"),
        ("fm.entry.copy", "Copy", "copy entry", "puts a copy of the selection on the clipboard"),
        ("fm.entry.paste", "Paste", "paste entry", "puts what is on the clipboard into the folder"),
        ("fm.entry.delete", "Move to Trash", "move to trash entry,delete entry,trash entry", "moves the selection to the trash"),
        ("fm.entry.delete-permanently", "Delete Permanently", "delete permanently entry,shift delete entry", "deletes the selection for good"),
        ("fm.entry.rename", "Rename", "rename entry", "renames the selection in place"),
        ("fm.entry.properties", "Properties", "properties entry", "opens the properties dialog of the file"),
        ("fm.entry.new-folder", "New Folder", "new folder entry,create new folder entry", "creates a folder in the folder shown"),
        ("fm.entry.new-file", "New Empty File", "new file entry,empty file entry,create file entry", "creates an empty file in the folder shown"),
        ("fm.entry.compress", "Compress", "compress entry,create archive entry", "packs the selection into an archive"),
        ("fm.entry.extract", "Extract Here", "extract here entry,extract to entry", "unpacks an archive into the folder shown"),
        ("fm.entry.copy-path", "Copy Path", "copy path entry,copy location entry", "puts the file's path on the clipboard"),
        ("fm.entry.open-in-terminal", "Open in Terminal", "open in terminal entry", "opens a terminal in the folder shown"),
        ("fm.entry.open-containing-folder", "Open Containing Folder", "open containing folder entry", "opens the folder that holds the file"),
        ("fm.entry.send-to", "Send To", "send to entry", "offers destinations (a drive, an archive, mail)"),
        ("fm.entry.open-as-root", "Open as Root", "open as root entry,open as administrator entry", "opens the folder in a file manager with root rights"),
        ("fm.entry.paste-into-folder", "Paste Into Folder", "paste into folder entry", "pastes the clipboard into the folder"),
        ("fm.entry.empty-trash", "Empty Trash", "empty trash entry", "deletes everything in the trash (asks first)"),
        ("fm.entry.restore", "Restore", "restore entry,put back entry", "puts a trashed file back where it was"),
    ];
    for &(id, name, alias, desc) in &entries {
        addc(
            id,
            name,
            &format!("an entry of the file manager's context menu: {desc}"),
            KIND_DESKTOP,
            &[passive(), aliases([alias])],
        );
        e(id, "desktop.menu-entry", REL_IS_A, 0.9, None);
        e(
            id,
            "desktop.context-menu",
            REL_LOCATED,
            0.8,
            Some(json!({"of": "desktop.context-menu"})),
        );
        e(
            "desktop.context-menu",
            id,
            REL_HAS_PART,
            0.35,
            Some(json!({"optional": true})),
        );
    }
    // What each entry does.
    e("fm.entry.open", "act.open", REL_CAUSES, 0.95, None);
    e("fm.entry.open-with", "fm.open-with", REL_CAUSES, 0.95, None);
    e("fm.entry.cut", "act.cut", REL_CAUSES, 0.95, None);
    e("fm.entry.copy", "act.copy", REL_CAUSES, 0.95, None);
    e("fm.entry.paste", "act.paste", REL_CAUSES, 0.95, None);
    e("fm.entry.delete", "act.delete", REL_CAUSES, 0.95, None);
    e("fm.entry.delete-permanently", "act.delete", REL_CAUSES, 0.95, None);
    e("fm.entry.rename", "act.rename", REL_CAUSES, 0.95, None);
    e("fm.entry.properties", "act.properties", REL_CAUSES, 0.95, None);
    e("fm.entry.new-folder", "act.create", REL_CAUSES, 0.95, None);
    e("fm.entry.new-file", "act.create", REL_CAUSES, 0.9, None);
    e("fm.entry.compress", "fm.compress", REL_CAUSES, 0.95, None);
    e("fm.entry.extract", "fm.extract-here", REL_CAUSES, 0.95, None);
    e("fm.entry.copy-path", "fm.copy-path", REL_CAUSES, 0.95, None);
    e("fm.entry.open-in-terminal", "fm.open-in-terminal", REL_CAUSES, 0.95, None);
    e("fm.entry.open-containing-folder", "fm.open-containing-folder", REL_CAUSES, 0.95, None);
    e("fm.entry.send-to", "fm.send-to", REL_CAUSES, 0.9, None);
    e("fm.entry.open-as-root", "fm.open-as-root", REL_CAUSES, 0.9, None);
    e("fm.entry.empty-trash", "fm.empty-trash-confirmation", REL_CAUSES, 0.9, None);
    e("fm.entry.restore", "fm.restore", REL_CAUSES, 0.95, None);
    // The dialogs the entries open.
    e("fm.entry.new-folder", "fm.create-folder-dialog", REL_CAUSES, 0.5, Some(json!({"note": "some file managers ask for the name in a dialog; others type it in place"})));
    e("fm.entry.rename", "fm.inline-rename", REL_CAUSES, 0.8, None);
    e("fm.entry.properties", "fm.properties-dialog", REL_CAUSES, 0.95, None);
    e("fm.entry.empty-trash", "fm.empty-trash-confirmation", REL_CAUSES, 0.9, None);
    e("fm.create-folder-dialog", "desktop.dialog", REL_IS_A, 0.95, None);
    // The rename dialog (Thunar asks for the new name in a dialog titled
    // Rename "name") and the delete confirmation (Thunar: Attention — Are you
    // sure that you want to delete "name"?). Unlike the inline rename field,
    // these are windows of their own: the window manager lists them as
    // dialogs and they take the keyboard focus.
    addc("fm.rename-dialog", "rename dialog", "the file manager's dialog asking for a new name: Thunar's Rename \"name\" window with an entry holding the old name and Rename / Cancel buttons", KIND_DESKTOP, &[aliases(["rename dialog", "rename file dialog", "rename folder dialog"])]);
    e("fm.rename-dialog", "desktop.dialog", REL_IS_A, 0.95, None);
    e("fm.rename-dialog", "fm.rename-field", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("fm.rename-dialog", "desktop.entry.ok", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("fm.rename-dialog", "desktop.entry.cancel", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("act.rename", "fm.rename-dialog", REL_CAUSES, 0.7, None);
    e("fm.entry.rename", "fm.rename-dialog", REL_CAUSES, 0.5, Some(json!({"note": "some file managers rename in place (inline), others in a dialog"})));
    addc("fm.delete-confirmation", "delete confirmation", "the file manager's dialog asking to confirm deleting a file: Thunar's Attention window (Are you sure that you want to permanently delete \"name\"?) with Cancel and Delete buttons", KIND_DESKTOP, &[aliases(["delete confirmation", "delete dialog", "confirm delete", "trash confirmation"])]);
    e("fm.delete-confirmation", "desktop.dialog", REL_IS_A, 0.95, None);
    e("fm.delete-confirmation", "desktop.entry.ok", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("fm.delete-confirmation", "desktop.entry.cancel", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("act.delete", "fm.delete-confirmation", REL_CAUSES, 0.6, None);
    e("fm.entry.delete", "fm.delete-confirmation", REL_CAUSES, 0.6, None);
    e("fm.entry.delete-permanently", "fm.delete-confirmation", REL_CAUSES, 0.7, None);
    e("fm.properties-dialog", "desktop.dialog", REL_IS_A, 0.95, None);
    e("fm.empty-trash-confirmation", "desktop.dialog", REL_IS_A, 0.95, None);
    e("fm.name-conflict", "desktop.dialog", REL_IS_A, 0.9, None);
    e("fm.replace-dialog", "desktop.dialog", REL_IS_A, 0.9, None);
    e("fm.merge-dialog", "desktop.dialog", REL_IS_A, 0.85, None);
    e("fm.skip-dialog", "desktop.dialog", REL_IS_A, 0.8, None);
    e("fm.open-location-dialog", "desktop.dialog", REL_IS_A, 0.9, None);
    e("fm.properties-dialog", "fm.general-tab", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("fm.properties-dialog", "fm.permissions-tab", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("fm.properties-dialog", "fm.open-with-tab", REL_HAS_PART, 0.6, Some(json!({"optional": true})));
    e("fm.properties-dialog", "fm.share-tab", REL_HAS_PART, 0.4, Some(json!({"optional": true})));
    e("fm.file-properties", "file", REL_IS_A, 0.85, None);
    e("fm.file-properties", "fm.properties-dialog", REL_SHOWS, 0.9, None);
    e("fm.permissions", "file", REL_REQUIRES, 0.8, Some(json!({"optional": true})));
    e("fm.owner", "file", REL_REQUIRES, 0.8, Some(json!({"optional": true})));
    e("fm.file-size", "number", REL_IS_A, 0.8, None);
    e("fm.file-size", "file", REL_REQUIRES, 0.8, Some(json!({"optional": true})));
    e("fm.modification-date", "time.date", REL_IS_A, 0.8, None);
    e("fm.file-type", "file", REL_REQUIRES, 0.8, Some(json!({"optional": true})));
    e("fm.file-extension", "file", REL_REQUIRES, 0.85, Some(json!({"optional": true})));
    e("fm.file-extension", "fm.file-type", REL_CAUSES, 0.9, None);
    e("fm.file-name", "file", REL_REQUIRES, 0.9, Some(json!({"optional": true})));
    e("fm.file-icon", "file", REL_REQUIRES, 0.8, Some(json!({"optional": true})));
    e("fm.folder-icon", "folder", REL_REQUIRES, 0.85, Some(json!({"optional": true})));
    e("fm.icon-caption", "fm.file-name", REL_SHOWS, 0.9, None);
    e("fm.symbolic-link", "file", REL_IS_A, 0.95, None);
    e("fm.symbolic-link", "fm.symbolic-link-arrow", REL_HAS_PART, 0.7, Some(json!({"optional": true})));
    e("fm.read-only-file", "file", REL_IS_A, 0.9, None);
    e("fm.executable-bit", "fm.permissions", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("fm.read-write-execute", "fm.permissions", REL_IS_A, 0.85, None);
    e("fm.owner-group-others", "fm.permissions", REL_IS_A, 0.85, None);

    // ==========================================================================
    // 4. Files, folders and the file system they live in
    // ==========================================================================

    // A file belongs to a folder, a folder to its parent, and everything to a
    // file system on a device, reachable through a path.
    e("folder", "file", REL_SHOWS, 0.9, None);
    e("folder", "folder", REL_SHOWS, 0.8, None);
    e("folder", "fm.parent-folder", REL_HAS_PART, 0.5, Some(json!({"optional": true})));
    // (A file sits in a folder: that is the folder's has-part above, not a
    // requirement added to "file" — a requirement that is never confirmed
    // would cost every file recognition.)
    e("file", "fm.file-name", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("file", "fm.file-size", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("file", "fm.file-type", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("file", "fm.modification-date", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("file", "fm.permissions", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("file", "fm.owner", REL_HAS_PART, 0.7, Some(json!({"optional": true})));
    e("file", "file-system", REL_USES, 0.95, None);
    e("folder", "file-system", REL_USES, 0.95, None);
    e("file", "fm.file-icon", REL_SHOWS, 0.85, None);

    // The file system concepts. The Linux vocabulary already names the
    // devices, the mount verbs and the top-level directories (os.*, dir.*,
    // act.mount/act.unmount): this section connects the file manager to those
    // rather than naming them a second time.
    addc("fs.path", "file path", "the name of a place in the file system: slash-separated folders from the root (or from home)", KIND_ABSTRACT, &[aliases(["file path", "file system path"])]);
    e("fs.path", "information", REL_IS_A, 0.9, None);
    e("fs.path", "fs.absolute-path", REL_HAS_PART, 0.7, Some(json!({"optional": true})));
    e("fs.path", "fs.relative-path", REL_HAS_PART, 0.3, Some(json!({"optional": true})));
    e("fs.path", "dir.root", REL_REQUIRES, 0.8, Some(json!({"optional": true})));
    e("fs.path", "file", REL_REPRESENTS, 0.85, None);
    e("fs.path", "folder", REL_REPRESENTS, 0.85, None);
    e("fs.path", "fm.path-bar", REL_SHOWS, 0.9, None);
    e("fs.path", "fm.location-entry", REL_SHOWS, 0.9, None);
    e("fs.path", "net.url", REL_IS_A, 0.5, None);
    addc("fs.absolute-path", "absolute path", "a path that starts at the root: /home/user/notes", KIND_ABSTRACT, &[aliases(["absolute path", "full path"])]);
    e("fs.absolute-path", "fs.path", REL_IS_A, 0.95, None);
    e("fs.absolute-path", "dir.root", REL_REQUIRES, 0.9, Some(json!({"optional": true})));
    addc("fs.relative-path", "relative path", "a path read from the folder shown: ./notes or ../photos", KIND_ABSTRACT, &[aliases(["relative path"])]);
    e("fs.relative-path", "fs.path", REL_IS_A, 0.95, None);

    // The top-level directories the file manager browses, and where they are.
    // The top-level directories the file manager browses, and where they are.
    for d in [
        "dir.root",
        "dir.home",
        "dir.etc",
        "dir.usr",
        "dir.opt",
        "dir.tmp",
        "dir.var",
        "dir.proc",
        "dir.dev",
        "dir.media",
        "dir.mnt",
    ] {
        e(d, "folder", REL_IS_A, 0.9, None);
        e(d, "fs.path", REL_CAUSES, 0.5, None);
        e(
            "file-system",
            d,
            REL_HAS_PART,
            0.3,
            Some(json!({"optional": true, "count": -1})),
        );
    }
    e("dir.root", "fm.root-folder", REL_REPRESENTS, 0.9, None);
    e("dir.home", "fm.home-folder", REL_REPRESENTS, 0.9, None);

    // Devices, partitions, file systems, mounts: a partition of a block device
    // is formatted with a file system, mounted at a mount point, listed in the
    // mount table, and its files are reached through a path.
    addc("fs.mount-point", "mount point", "the folder where a file system is attached to the tree (/mnt/usb, /media/name)", KIND_ABSTRACT, &[aliases(["mount point", "mountpoint", "mount directory"])]);
    e("fs.mount-point", "folder", REL_IS_A, 0.95, None);
    e("fs.mount-point", "fs.mount-table", REL_LOCATED, 0.6, Some(json!({"of": "fs.mount-table"})));
    e("fs.mount-point", "file-system", REL_SHOWS, 0.95, None);
    e("dir.media", "fs.mount-point", REL_IS_A, 0.7, None);
    e("dir.mnt", "fs.mount-point", REL_IS_A, 0.8, None);
    e("act.mount", "fs.mount-point", REL_CAUSES, 0.95, None);
    e("act.mount", "os.block-device", REL_REQUIRES, 0.9, Some(json!({"optional": true})));
    e("act.mount", "os.partition", REL_REQUIRES, 0.8, Some(json!({"optional": true})));
    e("act.unmount", "fs.mount-point", REL_CAUSES, 0.9, None);
    e("act.unmount", "hw.usb", REL_REQUIRES, 0.5, Some(json!({"optional": true})));
    addc("fs.mount-table", "mount table", "the kernel's list of what is mounted where (/proc/mounts, the output of mount)", KIND_ABSTRACT, &[aliases(["mount table", "mount list", "mounted file systems"])]);
    e("fs.mount-table", "information", REL_IS_A, 0.9, None);
    e("os.fstab", "fs.mount-table", REL_REPRESENTS, 0.8, None);
    e("os.fstab", "file.config", REL_IS_A, 0.95, None);

    e("os.partition", "os.block-device", REL_IS_A, 0.9, None);
    e("os.block-device", "os.partition", REL_HAS_PART, 0.8, Some(json!({"optional": true, "count": -1})));
    e("os.inode", "file", REL_REPRESENTS, 0.9, None);
    e("os.inode", "os.permission", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("os.inode", "fm.file-size", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("os.inode", "os.owner", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("os.inode", "fm.modification-date", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("os.disk", "fs.free-space", REL_SHOWS, 0.8, None);
    e("fm.disk-usage", "os.disk", REL_HAS_PART, 0.6, Some(json!({"optional": true})));

    addc("fs.symlink-target", "symlink target", "the file a symbolic link points to", KIND_ABSTRACT, &[aliases(["symlink target", "link target"])]);
    e("fs.symlink-target", "file", REL_IS_A, 0.85, None);
    e("fm.symbolic-link", "fs.symlink-target", REL_REQUIRES, 0.8, Some(json!({"optional": true})));
    addc("fs.hardlink", "hard link", "another name for the same inode", KIND_ABSTRACT, &[aliases(["hard link", "hardlink"])]);
    e("fs.hardlink", "os.inode", REL_REQUIRES, 0.9, Some(json!({"optional": true})));
    addc("fs.trash-directory", "trash directory", "where deleted files wait: ~/.local/share/Trash", KIND_ABSTRACT, &[aliases(["trash directory", "trash folder"])]);
    e("fs.trash-directory", "folder", REL_IS_A, 0.9, None);
    e("fs.trash-directory", "fm.trash", REL_REPRESENTS, 0.9, None);
    e("fs.trash-directory", "dir.home", REL_LOCATED, 0.8, Some(json!({"of": "dir.home"})));
    addc("fs.free-space", "free space", "how much room is left on a file system", KIND_ABSTRACT, &[aliases(["free space", "available space", "disk space left"])]);
    e("fs.free-space", "number", REL_IS_A, 0.85, None);
    e("fs.free-space", "os.block-device", REL_LOCATED, 0.6, Some(json!({"of": "os.block-device"})));
    addc("fs.mime-type", "MIME type", "the kind of content a file holds, as the system names it (text/plain, image/png)", KIND_ABSTRACT, &[aliases(["mime type", "content type", "media type"])]);
    e("fs.mime-type", "information", REL_IS_A, 0.9, None);
    e("fs.mime-type", "fm.file-type", REL_REPRESENTS, 0.85, None);
    e("fs.mime-type", "fs.default-application", REL_REQUIRES, 0.8, Some(json!({"optional": true})));
    addc("fs.default-application", "default application", "the program the system opens a MIME type with (xdg-open)", KIND_ABSTRACT, &[aliases(["default application", "default app", "default program", "associated application"])]);
    e("fs.default-application", "program", REL_IS_A, 0.85, None);
    e("fs.default-application", "fs.mime-type", REL_REQUIRES, 0.85, Some(json!({"optional": true})));
    e("fn.open-file", "fs.default-application", REL_USES, 0.9, None);
    addc("fs.desktop-entry", "desktop entry", "a .desktop file that tells the desktop a program's name, icon and command", KIND_ABSTRACT, &[aliases(["desktop entry file", ".desktop file", "application launcher file"])]);
    e("fs.desktop-entry", "file.desktop", REL_IS_A, 0.95, None);
    e("fs.desktop-entry", "program", REL_REPRESENTS, 0.85, None);
    addc("fs.removable-media", "removable media", "a USB stick, an SD card, an external drive or an optical disc", KIND_ABSTRACT, &[aliases(["removable media", "external drive", "sd card"])]);
    e("fs.removable-media", "os.block-device", REL_IS_A, 0.9, None);
    e("fs.removable-media", "act.mount", REL_REQUIRES, 0.85, Some(json!({"optional": true})));
    e("fs.removable-media", "fm.mounts", REL_REPRESENTS, 0.85, None);
    addc("fs.network-share", "network share", "a folder on another computer reached over the network (SMB, NFS, SFTP)", KIND_ABSTRACT, &[aliases(["network share", "network drive", "smb share", "nfs share"])]);
    e("fs.network-share", "folder", REL_IS_A, 0.85, None);
    e("fs.network-share", "fm.network-places", REL_REPRESENTS, 0.85, None);
    e("fs.network-share", "net.connection", REL_REQUIRES, 0.9, Some(json!({"optional": true})));

    // The file systems themselves (what a partition is formatted with).

    // The file systems themselves (what a partition is formatted with).
    let filesystems: [(&str, &str, &str, &str); 10] = [
        ("fs.ext4", "ext4", "ext4,ext3,ext2,fourth extended filesystem", "the common Linux file system"),
        ("fs.btrfs", "btrfs", "btrfs,b-tree file system", "a Linux file system with snapshots and subvolumes"),
        ("fs.xfs", "xfs", "xfs", "a fast Linux file system for large volumes"),
        ("fs.fat", "FAT32", "fat32,fat,vfat,msdos", "the simple file system of USB sticks and memory cards"),
        ("fs.exfat", "exFAT", "exfat", "a file system for USB sticks that holds files over 4 GB"),
        ("fs.ntfs", "NTFS", "ntfs", "the Windows file system"),
        ("fs.iso9660", "ISO 9660", "iso9660,iso file system,cd file system", "the file system of a CD or DVD image"),
        ("fs.tmpfs", "tmpfs", "tmpfs,ram disk,ramdisk", "a file system in memory"),
        ("fs.overlayfs", "overlayfs", "overlayfs,overlay,union file system", "layers of file systems joined into one (containers)"),
        ("fs.fuse", "FUSE", "fuse,filesystem in userspace", "a file system implemented by a program"),
    ];
    for &(id, name, alias, desc) in &filesystems {
        addc(
            id,
            name,
            &format!("a file system: {desc}"),
            KIND_ABSTRACT,
            &[aliases([alias])],
        );
        e(id, "information", REL_IS_A, 0.8, None);
        e(
            id,
            "os.partition",
            REL_LOCATED,
            0.7,
            Some(json!({"of": "os.partition"})),
        );
        e(id, "fs.mount-point", REL_CAUSES, 0.6, None);
        e(
            "file-system",
            id,
            REL_HAS_PART,
            0.3,
            Some(json!({"optional": true})),
        );
    }
    // ==========================================================================
    // 5. The file managers of the common desktops and what they have of their own
    // ==========================================================================


    // ==========================================================================
    // 5. The file managers of the common desktops and what they have of their own
    // ==========================================================================

    let apps: [FmApp; 6] = [
        FmApp {
            id: "app.thunar", name: "Thunar", alias: "thunar,xfce file manager", desc: "Xfce's file manager: light, no tabs, path bar or location entry (Ctrl+L), Bulk Rename, Open in Terminal",
            has_tabs: false, has_split: false, has_tree_view: false, has_terminal_pane: false, has_bulk_rename: true,
            notes: &["no tabs", "path bar toggle ctrl+l", "open in terminal", "bulk rename", "custom actions", "no toolbar icons by default"],
        },
        FmApp {
            id: "app.nautilus", name: "Nautilus", alias: "nautilus,gnome files,files,gnome file manager", desc: "GNOME Files: path bar with Ctrl+L, tabs, starred and other locations, grid or list view",
            has_tabs: true, has_split: false, has_tree_view: false, has_terminal_pane: false, has_bulk_rename: false,
            notes: &["tabs", "starred", "other locations", "grid view", "list view", "connect to server"],
        },
        FmApp {
            id: "app.dolphin", name: "Dolphin", alias: "dolphin,kde file manager", desc: "KDE's file manager: split view (F3), terminal panel (F4), filter bar, places and information panels",
            has_tabs: true, has_split: true, has_tree_view: false, has_terminal_pane: true, has_bulk_rename: false,
            notes: &["split view", "terminal panel", "filter bar", "information panel", "places panel"],
        },
        FmApp {
            id: "app.nemo", name: "Nemo", alias: "nemo,cinnamon file manager", desc: "Cinnamon's file manager: tabs, tree view (F8), Open as Root, Open in Terminal",
            has_tabs: true, has_split: false, has_tree_view: true, has_terminal_pane: false, has_bulk_rename: false,
            notes: &["tabs", "tree view", "open as root", "open in terminal"],
        },
        FmApp {
            id: "app.caja", name: "Caja", alias: "caja,mate file manager", desc: "MATE's file manager: tabs, tree view, Open as Administrator",
            has_tabs: true, has_split: false, has_tree_view: true, has_terminal_pane: false, has_bulk_rename: false,
            notes: &["tabs", "tree view", "open as administrator"],
        },
        FmApp {
            id: "app.pcmanfm", name: "PCManFM", alias: "pcmanfm,lxde file manager,lxqt file manager", desc: "LXDE/LXQt's file manager: tabs, light, path bar and location entry",
            has_tabs: true, has_split: false, has_tree_view: false, has_terminal_pane: false, has_bulk_rename: false,
            notes: &["tabs", "path bar", "location entry"],
        },
    ];

    let add_alias = |id: &str, more: &[&str]| {
        for a in more {
            let a = a.trim().to_lowercase();
            if a.is_empty() {
                continue;
            }
            with_concept(g, id, |c| {
                if !list_contains(&c.aliases, &a) {
                    c.aliases.push(a.clone());
                }
            });
        }
    };
    for a in &apps {
        addc(a.id, a.name, a.desc, KIND_SOFTWARE, &[]);
        add_alias(a.id, &split_comma(a.alias));
        // (Not an is-a and not "shows" of desktop.file-manager: a request naming
        // the job ("open the files", "rename the file") must stay the job, not
        // be handed to whichever program is installed; the app is a file
        // manager by a statement and runs its own command.)
        e(a.id, "desktop.file-manager", REL_IS, 0.95, None);
        e(a.id, "program", REL_IS_A, 0.95, None);
        e(a.id, "fm.window", REL_SHOWS, 0.9, None);
        e("desktop.file-manager", a.id, REL_REPRESENTS, 0.7, None);
        if !a.has_tabs {
            e(a.id, "fm.tab", REL_EXCLUDES, 0.7, None);
        } else {
            addc(
                "fm.tab",
                "file manager tab",
                "one folder open in a tab of a file manager that has tabs",
                KIND_DESKTOP,
                &[aliases(["file manager tab", "folder tab"])],
            );
            e("fm.tab", "desktop.tab", REL_IS_A, 0.95, None);
            e("fm.tab", "folder", REL_SHOWS, 0.9, None);
            e(
                "fm.tab-bar",
                "fm.tab",
                REL_HAS_PART,
                0.9,
                Some(json!({"optional": true, "count": -1})),
            );
            e(a.id, "fm.tab", REL_SHOWS, 0.85, None);
        }
        if a.has_split {
            e(a.id, "fm.dual-pane", REL_SHOWS, 0.9, None);
            e(a.id, "fm.extra-pane", REL_SHOWS, 0.8, None);
        }
        if a.has_tree_view {
            e(a.id, "ui.tree-view", REL_SHOWS, 0.8, None);
            e(a.id, "fm.folder-view", REL_SHOWS, 0.85, None);
        }
        if a.has_terminal_pane {
            e(a.id, "fm.open-in-terminal", REL_SHOWS, 0.85, None);
        }
        if a.has_bulk_rename {
            e(a.id, "fm.bulk-rename", REL_SHOWS, 0.9, None);
        }
    }
    // Thunar's own concepts (the file manager the Xfce desktop ships).
    addc("fm.bulk-rename", "Bulk Rename", "Thunar's dialog that renames many files at once by a pattern", KIND_DESKTOP, &[aliases(["bulk rename", "batch rename", "rename many files"])]);
    e("fm.bulk-rename", "desktop.dialog", REL_IS_A, 0.9, None);
    e("fm.bulk-rename", "act.rename", REL_CAUSES, 0.9, None);
    addc("fm.custom-actions", "custom actions", "Thunar's user-defined right-click commands (Configure Custom Actions)", KIND_DESKTOP, &[aliases(["custom actions", "configure custom actions"])]);
    e("fm.custom-actions", "desktop.menu-entry", REL_IS_A, 0.8, None);
    e("fm.custom-actions", "command", REL_SHOWS, 0.9, None);
    e("fm.open-in-terminal", "fm.custom-actions", REL_IS_A, 0.7, None);
    addc("fm.preferences", "file manager preferences", "the file manager's preferences dialog: view, behaviour, advanced options", KIND_DESKTOP, &[aliases(["file manager preferences", "preferences of the file manager", "thunar preferences"])]);
    e("fm.preferences", "desktop.dialog", REL_IS_A, 0.9, None);
    e("app.thunar", "fm.preferences", REL_SHOWS, 0.9, None);

    e("app.thunar", "fm.window", REL_SHOWS, 0.95, None);
    e("app.thunar", "fm.bulk-rename", REL_SHOWS, 0.95, None);
    e("app.thunar", "fm.custom-actions", REL_SHOWS, 0.9, None);
    e("app.thunar", "fm.open-in-terminal", REL_SHOWS, 0.95, None);
    e("app.thunar", "fm.path-bar", REL_SHOWS, 0.9, None);
    e("app.thunar", "fm.location-entry", REL_SHOWS, 0.9, None);
    e("app.thunar", "fm.details-view", REL_SHOWS, 0.9, None);
    e("app.thunar", "fm.file-grid", REL_SHOWS, 0.9, None);
    e("app.thunar", "fm.compact-view", REL_SHOWS, 0.9, None);
    e("app.thunar", "fm.sidebar", REL_SHOWS, 0.9, None);
    e("app.thunar", "fm.hidden-files-toggle", REL_SHOWS, 0.85, None);
    e("app.thunar", "fm.zoom-level", REL_SHOWS, 0.85, None);
    e("app.nautilus", "fm.tab-bar", REL_SHOWS, 0.9, None);
    e("app.nautilus", "fm.file-grid", REL_SHOWS, 0.9, None);
    e("app.nautilus", "fm.details-view", REL_SHOWS, 0.9, None);
    e("app.dolphin", "fm.tab-bar", REL_SHOWS, 0.85, None);
    e("app.dolphin", "fm.filter-bar", REL_SHOWS, 0.9, None);
    e("app.dolphin", "fm.preview", REL_SHOWS, 0.85, None);
    e("app.nemo", "fm.tab-bar", REL_SHOWS, 0.85, None);
    e("app.caja", "fm.tab-bar", REL_SHOWS, 0.85, None);
    e("app.pcmanfm", "fm.tab-bar", REL_SHOWS, 0.8, None);

    // ==========================================================================
    // 6. How a file manager is used: outcomes the engine can verify
    // ==========================================================================

    // Opening a folder: the location shown changes, the list shows what is in it.
    e("fm.location", "folder", REL_REPRESENTS, 0.9, None);
    e("fm.location", "fm.path-bar", REL_SHOWS, 0.9, None);
    e("fm.file-area", "fm.location", REL_SHOWS, 0.9, None);
    e("folder", "fm.location", REL_CAUSES, 0.8, None);
    e("fm.file-row", "folder", REL_LOCATED, 0.6, Some(json!({"of": "fm.file-area"})));

    // Creating, renaming, deleting: what each brings about to verify.
    e("fm.create-folder-dialog", "fm.folder-name-field", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("fm.folder-name-field", "desktop.text-field", REL_IS_A, 0.95, None);
    afford("fm.folder-name-field", "act.type", 0.95);
    e("fm.create-folder-dialog", "desktop.entry.ok", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("fm.create-folder-dialog", "desktop.entry.cancel", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("fm.inline-rename", "fm.rename-field", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("fm.rename-field", "desktop.text-field", REL_IS_A, 0.95, None);
    afford("fm.rename-field", "act.type", 0.95);
    e("fm.rename-field", "change", REL_EXPECT, 0.8, Some(json!({"after": ["act.type"], "spatial": "content-changed", "minMs": 50, "maxMs": 1500})));
    e("fm.name-conflict", "fm.replace-dialog", REL_IS_A, 0.85, None);

    // Folders show their files: the file list changes when the folder changes.
    e("fm.file-list", "change", REL_EXPECT, 0.8, Some(json!({"after": ["act.click", "act.type", "act.key"], "spatial": "content-changed", "minMs": 80, "maxMs": 2500})));
    e("fm.file-grid", "change", REL_EXPECT, 0.75, Some(json!({"after": ["act.click", "act.type", "act.key"], "spatial": "content-changed", "minMs": 80, "maxMs": 2500})));

    // The file manager's own command and its aliases to the program.
    e("desktop.file-manager", "fm.window", REL_EXPECT, 0.85, Some(json!({"after": ["act.open"], "minMs": 300, "maxMs": 5000})));
    e("file", "fm.file-name", REL_SHOWS, 0.85, None);


    // Ways that open a dialog expect that dialog: F2 opens the rename dialog,
    // Delete asks for confirmation, the new-folder key/button asks for the
    // name. It is expected — never an interruption to dismiss — and the way
    // fills it in, confirms it and verifies the result.
    let expect_means = |goal: &str, to: &str, dlg: &str, only: &dyn Fn(&Edge) -> bool| {
        for ed in g.out(goal, REL_MEANS) {
            if ed.to != to || !only(&ed) {
                continue;
            }
            g.update_edge(&ed.id, |ed| {
                ed.meta.insert("expect".into(), json!(dlg));
                ed.meta.insert("expectGroup".into(), json!("dialog"));
            });
        }
    };
    let key_is = |k: &str| {
        let k = k.to_string();
        move |ed: &Edge| {
            let key = ed.meta_string("key");
            let key = key.strip_prefix('+').unwrap_or(&key);
            key == k
        }
    };
    expect_means("act.rename", "act.key", "fm.rename-dialog", &key_is("f2"));
    expect_means(
        "act.delete",
        "act.key",
        "fm.delete-confirmation",
        &key_is("delete"),
    );
    expect_means(
        "act.create",
        "act.type",
        "fm.create-folder-dialog",
        &key_is("ctrl+shift+n"),
    );
    expect_means(
        "act.create",
        "act.key",
        "fm.create-folder-dialog",
        &key_is("ctrl+shift+n"),
    );
    expect_means(
        "act.create",
        "act.click",
        "fm.create-folder-dialog",
        &|ed: &Edge| ed.meta_string("target") == "fm.new-folder-button",
    );

    for (from, to, rel, p, meta) in pending.into_inner() {
        if !has(g, &from) || !has(g, &to) {
            continue;
        }
        add_edge(g, &from, &to, &rel, p, meta);
    }
}
