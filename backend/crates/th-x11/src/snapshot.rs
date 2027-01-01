//! The compact X11 window snapshot used by the engine's X11 prober (port of
//! `backend/internal/execution-engine/concept-space/v1/x11.go`).
//!
//! Unlike the host's window list, [`x11_snapshot`] walks the root window tree
//! as well as the window manager's client list, so it keeps untitled windows
//! such as panels and override-redirect popup menus, and it reports stacking
//! order, transient parents, desktops, opacity and workspace state.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use x11rb::protocol::xproto::{ConnectionExt as XprotoExt, MapState, Window};

use crate::conn::{shared_connection, XConnection};
use crate::error::X11Error;
use crate::serde_util::{
    deserialize_null_default, is_false, is_zero_f64, is_zero_i32, is_zero_u32,
    serialize_null_if_empty,
};
use crate::windows::{x11_hidden_state, x11_shaded_state, WorkArea};

/// The compact description of a mapped X11 window used by the X11 prober.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct X11SnapshotWindow {
    pub id: u32,
    pub title: String,
    pub class: String,
    pub instance: String,
    #[serde(rename = "type")]
    pub window_type: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    #[serde(rename = "overrideRedirect")]
    pub override_redirect: bool,
    pub active: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub state: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub minimized: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub maximized: bool,
    /// Rolled up into its header: the client is unmapped, the frame stays.
    #[serde(default, skip_serializing_if = "is_false")]
    pub shaded: bool,
    /// 1-based bottom-to-top in the real X11 stacking order (root tree, with
    /// `_NET_CLIENT_LIST_STACKING` as a fallback); 0 means the snapshot did
    /// not carry stacking information.
    #[serde(rename = "stackRank", default, skip_serializing_if = "is_zero_i32")]
    pub stack_rank: i32,
    #[serde(rename = "transientFor", default, skip_serializing_if = "is_zero_u32")]
    pub transient_for: u32,
    /// -2 unknown, -1 all desktops, >= 0 workspace.
    pub desktop: i32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub modal: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub above: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub below: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub fullscreen: bool,
    /// 0..1 when `opacity_known`, else unknown/opaque.
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub opacity: f64,
    #[serde(rename = "opacityKnown", default, skip_serializing_if = "is_false")]
    pub opacity_known: bool,
}

/// The whole snapshot: the mapped windows plus the workspace state.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct X11Snapshot {
    pub desktop: i32,
    pub desktops: i32,
    pub stacking: Vec<u32>,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        serialize_with = "serialize_null_if_empty"
    )]
    pub windows: Vec<X11SnapshotWindow>,
    #[serde(rename = "workArea", default)]
    pub work_area: Option<WorkArea>,
}

/// One window the window manager manages, with the virtual desktop it is on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct X11DeskClient {
    pub id: u32,
    /// -1 on every desktop, -2 unknown.
    pub desktop: i32,
    pub class: String,
    pub instance: String,
    pub title: String,
}

fn read_u32(bytes: &[u8]) -> Option<u32> {
    let chunk: [u8; 4] = bytes.get(0..4)?.try_into().ok()?;
    Some(u32::from_ne_bytes(chunk))
}

/// The JSON list of the mapped top-level windows of a display (Go's
/// `X11Snapshot`).
pub fn x11_snapshot(display: &str) -> Result<String, X11Error> {
    let snapshot = x11_snapshot_struct(display)?;
    serde_json::to_string(&snapshot).map_err(|e| X11Error::Json(e.to_string()))
}

/// The typed form of [`x11_snapshot`].
pub fn x11_snapshot_struct(display: &str) -> Result<X11Snapshot, X11Error> {
    let cx = shared_connection(display)?;
    let root = cx.root();
    let tree = cx
        .conn()
        .query_tree(root)?
        .reply()
        .map_err(|e| X11Error::QueryTree(e.to_string()))?;
    let (sw, sh) = (i32::from(cx.width()), i32::from(cx.height()));
    let active_id = cx.property_u32(root, cx.atoms()._NET_ACTIVE_WINDOW).unwrap_or(0);
    let clients = cx.property_windows(root, cx.atoms()._NET_CLIENT_LIST);
    let client_set: HashSet<Window> = clients.iter().copied().collect();

    // XQueryTree returns the root's children in stacking order, bottom-most
    // first. That is the true interleaving of managed frames and
    // override-redirect popups (menus, panels, the session dialog).
    let mut root_rank: HashMap<Window, i32> = HashMap::with_capacity(tree.children.len());
    for (i, win) in tree.children.iter().enumerate() {
        root_rank.insert(*win, i as i32 + 1);
    }

    // Windows reparented under a WM frame live below a root child: map each
    // client to its top-level ancestor so it inherits that frame's rank.
    let mut frame_of: HashMap<Window, Window> = HashMap::new();
    let mut frames: HashSet<Window> = HashSet::new();
    for win in clients.iter().copied() {
        let top = x11_top_level_ancestor(&cx, win, root);
        if top != 0 && top != win {
            frame_of.insert(win, top);
            frames.insert(top);
        }
    }

    // _NET_CLIENT_LIST_STACKING is authoritative for managed clients when the
    // root tree has no frame for one (some WMs keep clients elsewhere).
    let stacking = cx.property_windows(root, cx.atoms()._NET_CLIENT_LIST_STACKING);
    let mut stack_fallback: HashMap<Window, i32> = HashMap::new();
    for (i, win) in stacking.iter().enumerate() {
        stack_fallback.insert(*win, i as i32 + 1);
    }

    // The window manager's own list of managed clients (_NET_CLIENT_LIST —
    // what wmctrl reads) comes first; the root children are walked too, for
    // override-redirect popups (menus, the session's dialog).
    let mut ids: Vec<Window> = Vec::new();
    let mut seen: HashSet<Window> = HashSet::new();
    for id in clients.iter().copied() {
        if id != 0 && seen.insert(id) {
            ids.push(id);
        }
    }
    for win in tree.children.iter().copied() {
        if seen.insert(win) {
            ids.push(win);
        }
    }

    let mut windows: Vec<X11SnapshotWindow> = Vec::new();
    for win in ids {
        // The WM's frame around a client is not itself a window: it would
        // duplicate the client at the same place. Override-redirect popups
        // are direct root children and are kept.
        if !client_set.contains(&win) && frames.contains(&win) {
            continue;
        }
        let Ok(attrs) = cx.window_attributes(win) else { continue };
        let states = x11_window_states(&cx, win);
        // A minimized (iconic) window is unmapped but still exists: it is
        // listed as minimized, so a running program is never "not open".
        let minimized = attrs.map_state != MapState::VIEWABLE && x11_wm_state_iconic(&cx, win);
        // A shaded (rolled up) window: the window manager unmaps the client
        // and keeps the frame with the title — it is on screen, as a header.
        let shaded = attrs.map_state != MapState::VIEWABLE && !minimized && x11_shaded_state(&states);
        if attrs.map_state != MapState::VIEWABLE && !minimized && !shaded {
            continue;
        }
        let Ok(geom) = cx.window_geometry(win) else { continue };
        let Some((x, y)) = cx.translate_to_root(win, 0, 0) else { continue };
        let mut w = X11SnapshotWindow {
            id: win,
            x,
            y,
            width: i32::from(geom.width),
            height: i32::from(geom.height),
            override_redirect: attrs.override_redirect,
            active: win == active_id,
            desktop: -2,
            ..Default::default()
        };
        if w.width < 20
            || w.height < 20
            || w.x + w.width <= 0
            || w.y + w.height <= 0
            || w.x >= sw
            || w.y >= sh
            || w.x + w.width <= -50
            || w.y + w.height <= -50
        {
            continue;
        }
        // Never include a plain WM frame as a window if it has no client
        // identity and is not an override-redirect popup.
        let (instance, class) = x11_wm_class(&cx, win);
        w.instance = instance;
        w.class = class;
        w.title = x11_wm_name(&cx, win);
        w.shaded = shaded;
        w.window_type = x11_window_type(&cx, win);
        if !client_set.contains(&win)
            && !attrs.override_redirect
            && w.title.is_empty()
            && w.class.is_empty()
            && w.instance.is_empty()
        {
            continue;
        }
        w.minimized = minimized || x11_hidden_state(&states);
        w.maximized = x11_maximized_state(&states);
        w.modal = x11_state_has(&states, "MODAL");
        w.above = x11_state_has(&states, "ABOVE") || x11_state_has(&states, "STAYS_ON_TOP");
        w.below = x11_state_has(&states, "BELOW");
        w.fullscreen = x11_state_has(&states, "FULLSCREEN");
        w.state = states;
        if let Some(id) = cx.property_u32(win, cx.atoms().WM_TRANSIENT_FOR)
            && id != 0
            && id != win
        {
            w.transient_for = id;
        }
        if let Some(d) = cx.property_u32(win, cx.atoms()._NET_WM_DESKTOP) {
            if d == 0xffff_ffff {
                w.desktop = -1;
            } else if d < (1 << 20) {
                w.desktop = d as i32;
            }
        }
        if let Some(op) = cx.property_u32(win, cx.atoms()._NET_WM_WINDOW_OPACITY)
            && op < 0xffff_ffff
        {
            w.opacity = f64::from(op) / f64::from(0xffff_ffffu32);
            w.opacity_known = true;
        }
        // Stacking: root child order is the real scene order; resolve the
        // client's frame when it was reparented; fall back to the EWMH list.
        if let Some(&rank) = root_rank.get(&win) {
            w.stack_rank = rank;
        } else if let Some(frame) = frame_of.get(&win)
            && let Some(&rank) = root_rank.get(frame)
        {
            w.stack_rank = rank;
        }
        if w.stack_rank == 0
            && let Some(&rank) = stack_fallback.get(&win)
        {
            w.stack_rank = 10000 + rank;
        }
        // The frame (title bar and borders) around the client: what a person
        // sees as the window.
        let fe = cx.property(win, cx.atoms()._NET_FRAME_EXTENTS);
        if fe.len() >= 16 {
            let l = read_u32(&fe[0..]).unwrap_or(0) as i32;
            let r = read_u32(&fe[4..]).unwrap_or(0) as i32;
            let t = read_u32(&fe[8..]).unwrap_or(0) as i32;
            let b = read_u32(&fe[12..]).unwrap_or(0) as i32;
            if l + r + t + b > 0 && l < 200 && r < 200 && t < 200 && b < 200 {
                w.x -= l;
                w.y -= t;
                w.width += l + r;
                w.height += t + b;
                if shaded {
                    // Only the title bar is on screen.
                    w.height = t;
                }
            }
        }
        windows.push(w);
    }

    // The virtual desktops: which one is current and how many there are (what
    // switching workspaces goes by).
    let desktop = cx.current_desktop();
    let desktops = cx.number_of_desktops();

    Ok(X11Snapshot {
        desktop,
        desktops,
        stacking: stacking.into_iter().collect(),
        windows,
        work_area: cx.work_area(),
    })
}

/// The direct child of root that contains `win` (win itself when it is a root
/// child), or 0 when it cannot be determined.
fn x11_top_level_ancestor(cx: &XConnection, win: Window, root: Window) -> Window {
    let mut cur = win;
    for _ in 0..32 {
        let Ok(cookie) = cx.conn().query_tree(cur) else { return 0 };
        let Ok(tree) = cookie.reply() else { return 0 };
        let parent = tree.parent;
        if parent == root {
            return cur;
        }
        if parent == 0 || parent == cur {
            return 0;
        }
        cur = parent;
    }
    0
}

/// Whether a `_NET_WM_STATE` list contains a state atom suffix (e.g.
/// `"MODAL"`, `"ABOVE"`, `"FULLSCREEN"`).
pub fn x11_state_has(states: &[String], suffix: &str) -> bool {
    states.iter().any(|st| st.to_uppercase().ends_with(suffix))
}

/// Whether the states mark the window maximized (in at least one direction).
pub fn x11_maximized_state(states: &[String]) -> bool {
    states.iter().any(|st| st.contains("MAXIMIZED"))
}

/// Whether the window is in the iconic (minimized) state according to
/// `WM_STATE`.
fn x11_wm_state_iconic(cx: &XConnection, win: Window) -> bool {
    let value = cx.property(win, cx.atoms().WM_STATE);
    matches!(read_u32(&value), Some(3)) // IconicState
}

/// Read `_NET_WM_STATE` of a window (empty when absent).
pub fn x11_window_states(cx: &XConnection, win: Window) -> Vec<String> {
    cx.property_atom_names(win, cx.atoms()._NET_WM_STATE)
}

/// `WM_CLASS` as `(instance, class)` the way the engine's snapshot reads it.
fn x11_wm_class(cx: &XConnection, win: Window) -> (String, String) {
    let value = cx.property(win, cx.atoms().WM_CLASS);
    let text = String::from_utf8_lossy(&value);
    let trimmed = text.trim_end_matches('\0');
    let parts: Vec<&str> = trimmed.split('\0').collect();
    if parts.len() >= 2 {
        return (parts[0].to_string(), parts[1].to_string());
    }
    if parts.len() == 1 {
        return (String::new(), parts[0].to_string());
    }
    (String::new(), String::new())
}

/// The window title (`_NET_WM_NAME` or `WM_NAME`).
fn x11_wm_name(cx: &XConnection, win: Window) -> String {
    let value = cx.property(win, cx.atoms()._NET_WM_NAME);
    if !value.is_empty() {
        return String::from_utf8_lossy(&value).trim_end_matches('\0').to_string();
    }
    let value = cx.property(win, cx.atoms().WM_NAME);
    String::from_utf8_lossy(&value).trim_end_matches('\0').to_string()
}

/// The lower-cased `_NET_WM_WINDOW_TYPE` (`"normal"` by default).
fn x11_window_type(cx: &XConnection, win: Window) -> String {
    let value = cx.property(win, cx.atoms()._NET_WM_WINDOW_TYPE);
    let Some(atom) = read_u32(&value) else { return "normal".to_string() };
    match cx.atom_name(atom) {
        Some(name) => name
            .strip_prefix("_NET_WM_WINDOW_TYPE_")
            .unwrap_or(&name)
            .to_lowercase(),
        None => "normal".to_string(),
    }
}

/// One window's `_NET_WM_DESKTOP` (Go's `x11DesktopOfWindow`): a window moved
/// to another workspace is unmapped and leaves the window list, so its
/// desktop property is the only way to tell where it went.
pub fn x11_desktop_of_window(display: &str, id: u32) -> Option<i32> {
    if id == 0 {
        return None;
    }
    let cx = shared_connection(display).ok()?;
    let d = cx.property_u32(id, cx.atoms()._NET_WM_DESKTOP)?;
    if d == 0xffff_ffff {
        return Some(-1);
    }
    if d >= (1 << 20) {
        return None;
    }
    Some(d as i32)
}

/// List every managed top-level window (`_NET_CLIENT_LIST`) with the
/// workspace it is on (`_NET_WM_DESKTOP`).
pub fn x11_window_desktops(display: &str) -> Vec<X11DeskClient> {
    let Ok(cx) = shared_connection(display) else { return Vec::new() };
    let mut out: Vec<X11DeskClient> = Vec::new();
    for id in cx.property_windows(cx.root(), cx.atoms()._NET_CLIENT_LIST) {
        let mut c = X11DeskClient { id, desktop: -2, ..Default::default() };
        if let Some(d) = cx.property_u32(id, cx.atoms()._NET_WM_DESKTOP) {
            if d == 0xffff_ffff {
                c.desktop = -1;
            } else if d < (1 << 20) {
                c.desktop = d as i32;
            }
        }
        let (instance, class) = x11_wm_class(&cx, id);
        c.instance = instance;
        c.class = class;
        c.title = x11_wm_name(&cx, id);
        out.push(c);
    }
    out
}

/// The current virtual desktop (0-based) and how many there are, read from a
/// window snapshot JSON string (Go's `x11Desktops`). Returns `(-1, 0)` when
/// the snapshot is missing or invalid.
pub fn x11_desktops(windows_json: &str) -> (i32, i32) {
    if windows_json.is_empty() {
        return (-1, 0);
    }
    #[derive(Deserialize)]
    struct Snap {
        #[serde(default)]
        desktop: i32,
        #[serde(default)]
        desktops: i32,
    }
    match serde_json::from_str::<Snap>(windows_json) {
        Ok(snap) => (snap.desktop, snap.desktops),
        Err(_) => (-1, 0),
    }
}

/// List the visible windows the way Xfce's own tools do: `wmctrl -lGx` (id
/// desktop x y w h host class title), falling back to `xdotool search
/// --onlyvisible` per window. Empty when the tools are absent.
pub fn x11_windows_cli(display: &str) -> Vec<X11SnapshotWindow> {
    let run = |name: &str, args: &[&str]| -> Option<String> {
        let output = std::process::Command::new(name)
            .args(args)
            .env("DISPLAY", display)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    };

    let mut out: Vec<X11SnapshotWindow> = Vec::new();
    if let Some(rows) = run("wmctrl", &["-lGx"]) {
        for line in rows.split('\n') {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 9 {
                continue;
            }
            let x: i32 = fields[2].parse().unwrap_or(0);
            let y: i32 = fields[3].parse().unwrap_or(0);
            let w: i32 = fields[4].parse().unwrap_or(0);
            let h: i32 = fields[5].parse().unwrap_or(0);
            if w <= 0 || h <= 0 {
                continue;
            }
            out.push(X11SnapshotWindow {
                title: fields[8..].join(" "),
                class: fields[7].to_string(),
                window_type: "normal".to_string(),
                x,
                y,
                width: w,
                height: h,
                ..Default::default()
            });
        }
    }
    if !out.is_empty() {
        return out;
    }
    let Some(ids) = run("xdotool", &["search", "--onlyvisible", "--name", "."]) else {
        return Vec::new();
    };
    for (n, id) in ids.split_whitespace().enumerate() {
        if n >= 40 {
            break;
        }
        let Some(geometry) = run("xdotool", &["getwindowgeometry", "--shell", id]) else {
            continue;
        };
        let mut w = X11SnapshotWindow::default();
        for kv in geometry.split('\n') {
            let Some((key, value)) = kv.split_once('=') else { continue };
            match key {
                "X" => w.x = value.parse().unwrap_or(0),
                "Y" => w.y = value.parse().unwrap_or(0),
                "WIDTH" => w.width = value.parse().unwrap_or(0),
                "HEIGHT" => w.height = value.parse().unwrap_or(0),
                _ => {}
            }
        }
        if w.width <= 0 || w.height <= 0 {
            continue;
        }
        if let Some(title) = run("xdotool", &["getwindowname", id]) {
            w.title = title.trim().to_string();
        }
        w.window_type = "normal".to_string();
        out.push(w);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_helpers() {
        let states = vec![
            "_NET_WM_STATE_MAXIMIZED_VERT".to_string(),
            "_NET_WM_STATE_MODAL".to_string(),
            "_NET_WM_STATE_ABOVE".to_string(),
        ];
        assert!(x11_maximized_state(&states));
        assert!(x11_state_has(&states, "MODAL"));
        assert!(x11_state_has(&states, "ABOVE"));
        assert!(!x11_state_has(&states, "STAYS_ON_TOP"));
        assert!(x11_state_has(&["_NET_WM_STATE_STAYS_ON_TOP".to_string()], "STAYS_ON_TOP"));
        assert!(!x11_state_has(&states, "FULLSCREEN"));
    }

    #[test]
    fn snapshot_window_json_matches_go() {
        let w = X11SnapshotWindow {
            id: 77,
            title: "Browser".to_string(),
            class: "Chromium".to_string(),
            instance: "chromium".to_string(),
            window_type: "normal".to_string(),
            x: 0,
            y: 30,
            width: 1280,
            height: 720,
            override_redirect: false,
            active: true,
            state: vec!["_NET_WM_STATE_FULLSCREEN".to_string()],
            minimized: false,
            maximized: false,
            shaded: false,
            stack_rank: 3,
            transient_for: 0,
            desktop: 0,
            modal: false,
            above: false,
            below: false,
            fullscreen: true,
            opacity: 0.0,
            opacity_known: false,
        };
        let json = serde_json::to_value(&w).expect("to json");
        assert_eq!(json["id"], 77);
        assert_eq!(json["type"], "normal");
        assert_eq!(json["overrideRedirect"], false);
        assert_eq!(json["active"], true);
        assert_eq!(json["state"], serde_json::json!(["_NET_WM_STATE_FULLSCREEN"]));
        assert_eq!(json["stackRank"], 3);
        assert_eq!(json["desktop"], 0);
        assert_eq!(json["fullscreen"], true);
        assert!(json.get("minimized").is_none(), "minimized must be omitted when false");
        assert!(json.get("transientFor").is_none());
        assert!(json.get("opacity").is_none());
        assert!(json.get("opacityKnown").is_none());
    }

    #[test]
    fn snapshot_json_shape_matches_go() {
        let snap = X11Snapshot {
            desktop: 0,
            desktops: 2,
            stacking: vec![10, 20],
            windows: vec![],
            work_area: Some(WorkArea { x: 0, y: 0, width: 1920, height: 1080 }),
        };
        let text = serde_json::to_string(&snap).expect("to json");
        assert_eq!(
            text,
            r#"{"desktop":0,"desktops":2,"stacking":[10,20],"windows":null,"workArea":{"x":0,"y":0,"width":1920,"height":1080}}"#
        );
        // The Go engine unmarshals `windows: null` and `workArea: null`.
        let back: X11Snapshot =
            serde_json::from_str(r#"{"windows":null,"desktop":1,"desktops":4,"stacking":[],"workArea":null}"#)
                .expect("from json");
        assert_eq!(back.desktop, 1);
        assert_eq!(back.desktops, 4);
        assert!(back.windows.is_empty());
        assert!(back.work_area.is_none());
    }

    #[test]
    fn desktops_from_snapshot_json() {
        assert_eq!(x11_desktops(""), (-1, 0));
        assert_eq!(x11_desktops("not json"), (-1, 0));
        assert_eq!(x11_desktops(r#"{"desktop":1,"desktops":4}"#), (1, 4));
        assert_eq!(x11_desktops(r#"{}"#), (0, 0));
    }
}
