//! Port of `backend/internal/execution-engine/concept-space/v1/x11.go`.
//!
//! The engine's view of the X11 window snapshot plus the desktop lookups it
//! uses. The low-level snapshot walk (`QueryTree`, window properties, frame
//! extents, stacking, work area) lives in the `th-x11` crate (its
//! `snapshot.rs` is the port of this Go file); this module keeps the engine's
//! own compact [`X11Window`] type, the desktop/workspace lookups and the
//! state helpers, and adds the test seam for the client-list lookup.

use crate::*;

use std::sync::Mutex;

use serde::{Deserialize, Serialize};

pub use th_x11::{
    X11DeskClient, X11Snapshot, X11SnapshotWindow, x11_desktop_of_window, x11_hidden_state,
    x11_maximized_state, x11_shaded_state, x11_state_has, x11_window_desktops,
};

fn is_false(v: &bool) -> bool {
    !*v
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}


/// The compact description of a mapped X11 window used by the X11 prober
/// (Go's `x11Window`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct X11Window {
    pub id: u32,
    pub title: String,
    pub class: String,
    pub instance: String,
    /// The `_NET_WM_WINDOW_TYPE` ("normal", "dock", "dialog", …); Go's `Type`
    /// field (`type` is a Rust keyword).
    #[serde(rename = "type")]
    pub type_: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub override_redirect: bool,
    pub active: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub state: Vec<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub minimized: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub maximized: bool,
    /// Rolled up into its header: the client is unmapped, the frame stays.
    #[serde(skip_serializing_if = "is_false")]
    pub shaded: bool,

    /// 1-based bottom-to-top in the real X11 stacking order (root tree, with
    /// `_NET_CLIENT_LIST_STACKING` as a fallback); 0 means the snapshot did
    /// not carry stacking information.
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub stack_rank: i32,
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub transient_for: u32,
    /// -2 unknown, -1 all desktops, >= 0 workspace.
    pub desktop: i32,
    #[serde(skip_serializing_if = "is_false")]
    pub modal: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub above: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub below: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub fullscreen: bool,
    /// 0..1 when `opacity_known`, else unknown/opaque.
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub opacity: f64,
    #[serde(skip_serializing_if = "is_false")]
    pub opacity_known: bool,
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

/// The JSON list of the mapped top-level windows of a display (Go's
/// `X11Snapshot`): unlike the host's window list it keeps untitled windows
/// such as panels and popup menus.
pub fn x11_snapshot(display: &str) -> anyhow::Result<String> {
    th_x11::x11_snapshot(display).map_err(|e| anyhow::anyhow!("{e}"))
}

/// The client-list lookup (Go's `x11WindowDesktopsFn`): a seam so tests can
/// answer for a fake desktop with no X server.
type WindowDesktopsFn = fn(&str) -> Vec<X11DeskClient>;

static X11_WINDOW_DESKTOPS_OVERRIDE: Mutex<Option<WindowDesktopsFn>> = Mutex::new(None);

/// Replace the client-list lookup (`x11_window_desktops_fn`) for tests;
/// `None` restores the real X server lookup.
pub fn set_x11_window_desktops_fn(f: Option<WindowDesktopsFn>) {
    let mut guard = X11_WINDOW_DESKTOPS_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner());
    *guard = f;
}

/// Lists every managed top-level window with the workspace it is on, through
/// the installed test seam when one is set (Go's `x11WindowDesktopsFn`).
pub fn x11_window_desktops_fn(display: &str) -> Vec<X11DeskClient> {
    let f = X11_WINDOW_DESKTOPS_OVERRIDE.lock().ok().and_then(|g| *g);
    match f {
        Some(f) => f(display),
        None => x11_window_desktops(display),
    }
}

/// The current virtual desktop (0-based) and how many there are, as the
/// window manager reports them on a frame (Go's `x11Desktops`).
pub fn x11_desktops(obs: &Observation) -> (i32, i32) {
    let windows = obs.windows();
    if windows.is_empty() {
        return (-1, 0);
    }
    th_x11::x11_desktops(&windows)
}

/// Lists the visible windows the way Xfce's own tools do (`wmctrl -lGx`,
/// falling back to `xdotool`), as the engine's own window type. Empty when
/// the tools are absent.
pub fn x11_windows_cli(display: &str) -> Vec<X11Window> {
    th_x11::x11_windows_cli(display)
        .into_iter()
        .map(|w| X11Window {
            id: w.id,
            title: w.title,
            class: w.class,
            instance: w.instance,
            type_: if w.window_type.is_empty() { "normal".to_string() } else { w.window_type },
            x: w.x,
            y: w.y,
            width: w.width,
            height: w.height,
            active: w.active,
            state: w.state,
            minimized: w.minimized,
            maximized: w.maximized,
            shaded: w.shaded,
            stack_rank: w.stack_rank,
            transient_for: w.transient_for,
            desktop: w.desktop,
            ..Default::default()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x11_window_json_uses_go_field_names() {
        let w = X11Window {
            id: 0x1200007,
            title: "Terminal".into(),
            class: "Xfce4-terminal".into(),
            instance: "xfce4-terminal".into(),
            type_: "normal".into(),
            x: 10,
            y: 20,
            width: 800,
            height: 600,
            override_redirect: false,
            active: true,
            state: vec!["_NET_WM_STATE_ABOVE".into()],
            minimized: true,
            maximized: false,
            shaded: true,
            stack_rank: 3,
            transient_for: 42,
            desktop: -1,
            modal: true,
            above: true,
            below: false,
            fullscreen: true,
            opacity: 0.75,
            opacity_known: true,
        };
        let v = serde_json::to_value(&w).expect("serialize");
        assert_eq!(v["id"], 0x1200007);
        assert_eq!(v["overrideRedirect"], false);
        assert_eq!(v["type"], "normal");
        assert_eq!(v["stackRank"], 3);
        assert_eq!(v["transientFor"], 42);
        assert_eq!(v["desktop"], -1);
        assert_eq!(v["opacity"], 0.75);
        assert_eq!(v["opacityKnown"], true);
        let back: X11Window = serde_json::from_value(v).expect("deserialize");
        assert_eq!(back, w);

        // Zero-value optional fields are omitted, like Go's omitempty.
        let plain = X11Window { id: 1, ..Default::default() };
        let v = serde_json::to_value(&plain).expect("serialize");
        assert!(v.get("state").is_none());
        assert!(v.get("minimized").is_none());
        assert!(v.get("stackRank").is_none());
        assert!(v.get("opacity").is_none());
        assert_eq!(v["desktop"], 0);
        assert_eq!(v["type"], "");
    }

    #[test]
    fn x11_desktops_reads_the_snapshot_json() {
        let obs = Observation::new_shared(0, None, None);
        assert_eq!(x11_desktops(&obs), (-1, 0), "no window list → (-1, 0)");
        obs.set_windows("not json");
        assert_eq!(x11_desktops(&obs), (-1, 0));
        obs.set_windows(r#"{"desktop":2,"desktops":4,"windows":[]}"#);
        assert_eq!(x11_desktops(&obs), (2, 4));
    }

    #[test]
    fn window_desktops_seam_can_be_replaced() {
        fn fake(_display: &str) -> Vec<X11DeskClient> {
            vec![X11DeskClient { id: 7, desktop: 1, class: "Xfce4-terminal".into(), ..Default::default() }]
        }
        set_x11_window_desktops_fn(Some(fake));
        let got = x11_window_desktops_fn(":99");
        set_x11_window_desktops_fn(None);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, 7);
        assert_eq!(got[0].desktop, 1);
    }
}
