//! Port of `backend/internal/execution-engine/concept-space/v1/seed_functions.go`.

use crate::*;
use serde_json::{Value, json};
use std::sync::Arc;

/// Relation names of this part of the space.
pub const REL_DESIGNED_FOR: &str = "designed-for";
pub const REL_CAN: &str = "can";
pub const REL_SERVES_AS: &str = "serves-as";

/// seedFunctionsAndStates gives things what they are for, what they can do,
/// what they are inside, and how long their doing takes.
///
/// A thing made by someone is made for a purpose (a calculator for
/// computation): designed-for names that purpose. What it can do in detail
/// beyond the bare purpose are its capabilities (adding, subtracting,
/// remembering a number). Being a physical object, it also serves purposes
/// nobody designed it for — it is flat and heavy, so it can press papers,
/// prop a window open, be thrown: serves-as. A thing with an inner structure
/// (a state: the calculator's display value and pending operation, the
/// terminal's directory and running command) does not change in an instant:
/// the result shows a moment after the keys, a command's output after the
/// Enter — the duration sits on the function and on the thing's edge to it,
/// and every expectation after an action on the thing is given at least that
/// long.
pub fn seed_functions_and_states(g: &Graph) {
    let add = |id: &str, name: &str, desc: &str, _kind: &str, parent: &str, alias: &[String]| -> Arc<Concept> {
        let c = add_concept(g, id, name, desc, KIND_ABSTRACT, &[aliases(alias)]);
        if !parent.is_empty() && has(g, parent) {
            add_edge(g, id, parent, REL_IS_A, 0.95, None);
        }
        c
    };
        if !has(g, "function") {
        add(
            "function",
            "function",
            "what a thing does or is for",
            KIND_ABSTRACT,
            "",
            &strs(&["function", "purpose", "use"]),
        );
    }

    // ---- Purposes (designed for) and capabilities --------------------------
    let purposes: [(&str, &str, &str, &str, &[&str]); 12] = [
        ("fn.compute", "computation", "compute,computation,calculate,calculation,arithmetic,do math,mathematics", "producing the result of arithmetic on numbers", &["fn.add", "fn.subtract", "fn.multiply", "fn.divide", "fn.percent", "fn.square-root", "fn.remember-number"]),
        ("fn.run-command", "running commands", "run commands,run a command,execute commands,command line,shell commands", "having the operating system execute command lines and show their output", &["fn.clear-screen", "fn.navigate-folders", "fn.edit-text"]),
        ("fn.edit-text", "editing text", "edit text,write text,text editing,typing text,write code", "entering and changing text", &[]),
        ("fn.organize-files", "managing files", "manage files,organize files,file management,browse files,move files,copy files", "finding, moving, copying, renaming and deleting files and folders", &["fn.navigate-folders"]),
        ("fn.browse-web", "browsing the web", "browse the web,web browsing,surf the web,open a website,search the web", "loading and showing web pages", &["fn.search-web"]),
        ("fn.play-media", "playing media", "play media,playback,play music,play video,play a file", "playing audio and video", &["fn.pause", "fn.resume", "fn.set-volume"]),
        ("fn.show-time", "showing the time", "show the time,tell the time,show the clock,what time is it", "showing what time it is", &[]),
        ("fn.compose-document", "writing documents", "write a document,word processing,compose text,write a letter", "writing and formatting documents", &[]),
        ("fn.compute-tables", "spreadsheets", "spreadsheet,spreadsheets,calculate a table,table of numbers,excel", "computing over tables of numbers", &[]),
        ("fn.edit-image", "editing images", "edit an image,image editing,draw,paint,retouch,photoshop", "creating and changing images", &[]),
        ("fn.send-message", "messaging", "send a message,messaging,chat,email,mail,instant messaging", "sending messages to other people", &[]),
        ("fn.switch-workspace", "switching workspaces", "switch workspaces,change workspace,virtual desktops", "going to another virtual desktop", &[]),
    ];
    for &(id, name, alias, desc, _caps) in &purposes {
        add(id, name, desc, KIND_ABSTRACT, "function", &split_aliases(alias));
    }
    let caps: [(&str, &str, &str, &str, &str); 13] = [
        ("fn.add", "adding", "add,plus,sum,addition", "summing numbers", "fn.compute"),
        ("fn.subtract", "subtracting", "subtract,minus,subtraction,difference", "taking one number from another", "fn.compute"),
        ("fn.multiply", "multiplying", "multiply,times,multiplication,product", "multiplying numbers", "fn.compute"),
        ("fn.divide", "dividing", "divide,division,quotient,over", "dividing numbers", "fn.compute"),
        ("fn.percent", "percent", "percent,percentage", "a share of a hundred", "fn.compute"),
        ("fn.square-root", "square root", "square root,sqrt,root", "the root of a number", "fn.compute"),
        ("fn.remember-number", "number memory", "memory,remember number,memory recall,m+", "keeping a number to use later", "fn.compute"),
        ("fn.clear-screen", "clearing the screen", "clear screen,clear the terminal,clear output", "wiping what a terminal shows", "fn.run-command"),
        ("fn.navigate-folders", "navigating folders", "navigate folders,open folder,go to folder,change directory,cd", "going into another folder", "fn.organize-files"),
        ("fn.search-web", "searching the web", "search web,web search,google,search online", "finding pages by words", "fn.browse-web"),
        ("fn.pause", "pausing", "pause,pausing", "stopping playback for a moment", "fn.play-media"),
        ("fn.resume", "resuming", "resume,continue playback,unpause", "continuing playback", "fn.play-media"),
        ("fn.set-volume", "setting the volume", "set volume,volume,turn up,turn down,mute,unmute", "how loud playback is", "fn.play-media"),
    ];
    for &(id, name, alias, desc, of) in &caps {
        add(id, name, desc, KIND_ABSTRACT, "function", &split_aliases(alias));
        if has(g, of) {
            // a purpose is met by its capabilities
            add_edge(g, of, id, REL_HAS_PART, 0.85, None);
        }
    }
    // How long a function takes (the state of the thing changes in that time).
    let durations: [(&str, &str, i64, i64); 12] = [
        ("fn.compute", "a computation shows a moment after the keys", 80, 600),
        ("fn.run-command", "a command's output takes as long as the command", 200, 8000),
        ("fn.edit-text", "typed text appears at once", 30, 300),
        ("fn.organize-files", "opening a folder takes a moment", 150, 2500),
        ("fn.browse-web", "a page loads in a to several seconds", 500, 10000),
        ("fn.play-media", "playback starts in a moment", 100, 3000),
        ("fn.show-time", "the time is there at once", 50, 300),
        ("fn.compose-document", "a document opens in a moment", 300, 3000),
        ("fn.compute-tables", "a spreadsheet opens in a moment", 300, 3000),
        ("fn.edit-image", "an image editor takes seconds", 500, 8000),
        ("fn.send-message", "a message is sent in a moment", 100, 2000),
        ("fn.switch-workspace", "the desktop changes in a blink", 80, 800),
    ];
    for &(id, note, min, max) in &durations {
        add_edge(
            g,
            id,
            "duration",
            REL_DURATION,
            0.9,
            Some(json!({"minMs": json_num(min as f64), "maxMs": json_num(max as f64), "note": note})),
        );
    }

    // ---- Internal state ------------------------------------------------------
    let states: [(&str, &str, &str, &str, &[&str]); 6] = [
        ("calc.state", "the calculator's state", "calculator state,calculator memory,calculator display,what the calculator shows", "what the calculator holds inside: the number shown, the operation waiting, the number remembered", &["calc.display", "calc.pending-op", "calc.memory"]),
        ("terminal.state", "the terminal's state", "terminal state,shell state,terminal session", "what the terminal holds inside: the folder it is in, the command running, what scrolled away", &["terminal.cwd", "terminal.foreground", "terminal.scrollback"]),
        ("editor.state", "the editor's state", "editor state,document state,unsaved changes", "what the editor holds inside: the text being edited, where the caret is, whether it is saved", &["editor.document", "editor.modified"]),
        ("fm.state", "the file manager's state", "file manager state,current folder,selection", "what the file manager holds inside: the folder shown and what is selected in it", &["fm.location", "fm.selection"]),
        ("player.state", "the player's state", "player state,playback state", "what a media player holds inside: whether it plays, where in the file it is, how loud", &["media.playback", "player.position", "player.volume"]),
        ("browser.state", "the browser's state", "browser state,tabs,open pages", "what a browser holds inside: the pages open, the page shown, where one has been", &["browser.page", "browser.tabs", "browser.history"]),
    ];
    let parts_table: [(&str, &str, &str, &str); 14] = [
        ("calc.display", "what the calculator shows", "calculator display,display value,shown result", "the number on the calculator's display"),
        ("calc.pending-op", "pending operation", "pending operation,pending operator", "the operation waiting for its second number"),
        ("calc.memory", "the remembered number", "calculator memory,memory value", "the number kept in the calculator's memory"),
        ("terminal.cwd", "current directory", "current directory,working directory,current folder,where the shell is", "the folder the shell is in"),
        ("terminal.foreground", "the running command", "running command,foreground command,foreground process", "the command the shell is running, if any"),
        ("editor.document", "the document", "document,text being edited,buffer,file contents", "the text the editor holds"),
        ("editor.modified", "unsaved changes", "unsaved changes,modified,dirty buffer,not saved", "whether the document differs from the file"),
        ("fm.location", "current folder", "current folder,open folder,shown folder", "the folder the file manager shows"),
        ("fm.selection", "the selection", "selection,selected files,selected items", "the files selected in the file manager"),
        ("player.position", "playback position", "playback position,position in the file,seek position", "where in the file playback is"),
        ("player.volume", "volume", "volume,loudness", "how loud the player plays"),
        ("browser.page", "the current page", "current page,open page,web page shown", "the page the browser shows"),
        ("browser.tabs", "open tabs", "tabs,open tabs,tab strip", "the pages open in the browser"),
        ("browser.history", "browsing history", "history,browsing history,visited pages", "the pages visited before"),
    ];
    for &(id, name, alias, desc, _parts) in &states {
        add(id, name, desc, KIND_ABSTRACT, "state", &split_aliases(alias));
    }
    for &(id, name, alias, desc) in &parts_table {
        if !has(g, id) {
            add(id, name, desc, KIND_ABSTRACT, "information", &split_aliases(alias));
        }
    }
    for &(s_id, _name, _alias, _desc, sparts) in &states {
        for p in sparts {
            if has(g, p) {
                add_edge(g, s_id, p, REL_HAS_PART, 0.85, None);
            }
        }
    }

    // ---- Many instances of one program ----------------------------------------
    // N windows of one program may lie exactly on one another: the pixels
    // show one window whether one or three are open. Three things know: the
    // window manager lists every one; the taskbar groups them under one
    // button that carries their count (a small number — a digit to read);
    // and dragging the top one aside shows the next. A program's instances
    // are part of its state.
    add("rel.stacked-on", "stacked on", "lying exactly over another window of the same program", KIND_RELATION, "", &strs(&["stacked on", "exactly behind", "one on top of another"]));
    add("program.instances", "instances of a program", "how many windows of the program are open, stacked or apart", KIND_ABSTRACT, "state", &strs(&["instances", "window count", "number of windows", "copies of the program", "how many are open"]));
    add("desktop.taskbar-group", "taskbar group button", "the taskbar's one button for a program, standing for all of its windows", KIND_DESKTOP, C_PANEL_BUTTON, &strs(&["taskbar group button", "grouped taskbar button", "taskbar button group", "program's taskbar button"]));
    add("desktop.badge-count", "instance count badge", "the small number on a taskbar group button: how many windows of the program are open", KIND_DESKTOP, "desktop.label", &strs(&["instance count badge", "count badge", "taskbar count", "number on the taskbar button", "group count"]));
    if has(g, "program") {
        add_edge(g, "program", "program.instances", REL_HAS_STATE, 0.9, Some(json!({"note": "a program has as many instances as it has windows"})));
        add_edge(g, "program", "desktop.badge-count", REL_SHOWS, 0.7, Some(json!({"optional": true, "note": "the taskbar shows how many are open"})));
    }
    if has(g, "desktop.taskbar-group") {
        add_edge(g, "desktop.taskbar-group", "desktop.badge-count", REL_HAS_PART, 0.7, Some(json!({"optional": true, "note": "shown when more than one is open"})));
        add_edge(g, "desktop.taskbar-group", "program", REL_REPRESENTS, 0.9, None);
    }
    if has(g, "desktop.badge-count") {
        if has(g, "text.number") {
            add_edge(g, "desktop.badge-count", "text.number", REL_HAS_PART, 0.9, None);
        }
    }
    if has(g, "desktop.window") {
        add_edge(g, "desktop.window", "rel.stacked-on", REL_LOCATED, 0.5, Some(json!({"optional": true, "note": "a window may lie exactly on another window of its program: the pixels cannot tell"})));
    }
    // Revealing what is behind: the top window is dragged aside; the next one
    // shows where the first one was.
    if has(g, "act.reveal") {
        add_edge(g, "act.reveal", "act.drag", REL_MEANS, 0.7, Some(json!({"scope": "desktop.window", "target": "desktop.window-header", "note": "drag the top window aside: a window exactly behind it shows"})));
        if has(g, "desktop.window") {
            add_edge(g, "act.reveal", "desktop.window", REL_EXPECT, 0.7, Some(json!({"after": ["act.reveal"], "spatial": "rel.stacked-on", "minMs": 200, "maxMs": 3000, "note": "another window of the program at the place the top one left"})));
        }
    }

    // ---- Natural functions (what a thing serves as though not made for it) --
    let natural: [(&str, &str, &str, &str); 4] = [
        ("nat.flat-weight", "a flat heavy object", "flat heavy object,paperweight,press something down,prop something up", "something flat and heavy: it presses papers, holds a door, props a window"),
        ("nat.throwable", "something to throw", "be thrown,throwing,throw it", "any object of a hand's size can be thrown"),
        ("nat.surface", "a surface to put things on", "surface,put something on it,stand something on", "a flat top on which other things can stand"),
        ("nat.space-heater", "a space heater", "space heater,warm the room,heat", "a running computer warms the room"),
    ];
    for &(id, name, alias, desc) in &natural {
        add(id, name, desc, KIND_ABSTRACT, "function", &split_aliases(alias));
    }

    // ---- Things: what they are for, can do, hold inside, and also serve as --
    let things: [(&str, &str, &str, &[&str]); 10] = [
        ("app.calculator", "fn.compute", "calc.state", &["nat.flat-weight", "nat.throwable", "nat.surface"]),
        ("desktop.terminal", "fn.run-command", "terminal.state", &[]),
        ("desktop.text-editor", "fn.edit-text", "editor.state", &[]),
        ("desktop.file-manager", "fn.organize-files", "fm.state", &[]),
        ("desktop.web-browser", "fn.browse-web", "browser.state", &[]),
        ("de.panel-clock", "fn.show-time", "", &[]),
        ("app.word-processor", "fn.compose-document", "editor.state", &[]),
        ("app.spreadsheet", "fn.compute-tables", "editor.state", &[]),
        ("app.image-editor", "fn.edit-image", "editor.state", &[]),
        ("computer", "fn.run-command", "", &["nat.space-heater", "nat.flat-weight", "nat.surface"]),
    ];
    for &(id, purpose, state, natural_of) in &things {
        if !has(g, id) {
            continue;
        }
        if has(g, purpose) {
            // The purpose names how long the thing takes to do it: its state
            // (the result) is not there in an instant.
            let mut min_ms = 0.0f64;
            let mut max_ms = 0.0f64;
            for &(d_id, _d_note, d_min, d_max) in &durations {
                if d_id == purpose {
                    min_ms = d_min as f64;
                    max_ms = d_max as f64;
                }
            }
            add_edge(
                g,
                id,
                purpose,
                REL_DESIGNED_FOR,
                0.95,
                Some(json!({"stateChange": "inner", "minMs": json_num(min_ms), "maxMs": json_num(max_ms), "note": "made for this; its inner state changes in that time"})),
            );
            // Capabilities of the purpose are capabilities of the thing.
            for cp in g.out(purpose, REL_HAS_PART) {
                add_edge(g, id, &cp.to, REL_CAN, 0.9, None);
            }
        }
        if !state.is_empty() && has(g, state) {
            add_edge(g, id, state, REL_HAS_STATE, 0.9, Some(json!({"note": "an inner structure: many parts and connections that change"})));
        }
        for n in natural_of {
            if has(g, n) {
                add_edge(g, id, n, REL_SERVES_AS, 0.6, Some(json!({"note": "not what it was made for; it serves anyway"})));
            }
        }
    }
    // Media players: whatever plays media is made for it and holds a player's state.
    for id in [
        "app.vlc",
        "app.mpv",
        "media.player",
        "app.music-player",
        "app.video-player",
    ] {
        if has(g, id) {
            add_edge(g, id, "fn.play-media", REL_DESIGNED_FOR, 0.95, Some(json!({"stateChange": "inner", "minMs": 100, "maxMs": 3000, "note": "made for this; playback starts in that time"})));
            add_edge(g, id, "player.state", REL_HAS_STATE, 0.9, None);
        }
    }
    // What the state's parts show after the thing's keys: the display of a
    // calculator changes when a digit is pressed; a terminal's shown text
    // changes when a command runs.
    if has(g, "app.calculator") {
        add_edge(g, "app.calculator", "calc.display", REL_EXPECT, 0.85, Some(json!({"after": ["act.key", "act.type", "act.click"], "spatial": "content-changed", "minMs": 80, "maxMs": 800, "note": "a key changes what the calculator shows (the inner state's visible part)"})));
        add_edge(g, "app.calculator", "calc.state", REL_EXPECT, 0.7, Some(json!({"after": ["act.key", "act.type"], "spatial": "content-changed", "minMs": 80, "maxMs": 800, "note": "the state changed: shown by the display"})));
    }
    if has(g, "desktop.terminal") {
        add_edge(g, "desktop.terminal", "terminal.state", REL_EXPECT, 0.75, Some(json!({"after": ["act.type", "act.key"], "spatial": "content-changed", "minMs": 200, "maxMs": 8000, "note": "a command changes the terminal: its output, its directory, what runs"})));
    }
    if has(g, "desktop.text-editor") {
        add_edge(g, "desktop.text-editor", "editor.document", REL_EXPECT, 0.85, Some(json!({"after": ["act.type"], "spatial": "content-changed", "minMs": 30, "maxMs": 500, "note": "typed text appears in the document"})));
    }
    if has(g, "desktop.file-manager") {
        add_edge(g, "desktop.file-manager", "fm.location", REL_EXPECT, 0.8, Some(json!({"after": ["act.double-click", "act.click"], "spatial": "content-changed", "minMs": 150, "maxMs": 2500, "note": "a folder opened: the file manager shows another folder"})));
    }
}

/// splitAliases splits a comma-separated alias list.
pub fn split_aliases(list: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for a in list.split(',') {
        let a = a.trim();
        if !a.is_empty() {
            out.push(a.to_string());
        }
    }
    out
}
