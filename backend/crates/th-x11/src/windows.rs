//! The host window list (port of `internal/x11/windows.go`):
//! `get_x11_windows_with_display` returns the JSON the `/api/windows` endpoint
//! and the session view consume — every mapped, minimized or shaded managed
//! window with its geometry, class, state, type, PID, stacking rank and
//! approximated title-bar buttons.

use serde::{Deserialize, Serialize};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as XprotoExt, MapState, Window};

use crate::conn::{shared_connection, XConnection};
use crate::error::X11Error;
use crate::serde_util::{
    deserialize_null_default, is_zero_i32, is_zero_u32, serialize_null_if_empty,
};

/// The window manager's work area (`_NET_WORKAREA`): the desktop with its
/// panels/struts already excluded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkArea {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// A window position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowPosition {
    pub x: i32,
    pub y: i32,
}

/// A window size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowSize {
    pub width: i32,
    pub height: i32,
}

/// An approximated window control button.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowButton {
    pub name: String,
    pub position: WindowPosition,
    pub size: WindowSize,
    /// `"close"`, `"minimize"`, `"maximize"` or `"roll-up"`.
    #[serde(rename = "type")]
    pub button_type: String,
}

/// A single window with all its properties.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct X11Window {
    pub id: u32,
    pub title: String,
    pub class: String,
    pub name: String,
    pub position: WindowPosition,
    pub size: WindowSize,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        serialize_with = "serialize_null_if_empty"
    )]
    pub buttons: Vec<WindowButton>,
    pub visible: bool,
    pub active: bool,
    pub desktop: i64,
    #[serde(default)]
    pub state: Vec<String>,
    #[serde(rename = "windowType")]
    pub window_type: String,
    /// The process id (`_NET_WM_PID`), 0 when unknown (omitted).
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub pid: i32,
    /// The window's place in the stacking order (1-based, bottom to top).
    #[serde(rename = "stackRank", default, skip_serializing_if = "is_zero_i32")]
    pub stack_rank: i32,
    /// The window this one is a transient of (0 when none).
    #[serde(rename = "transientFor", default, skip_serializing_if = "is_zero_u32")]
    pub transient_for: u32,
}

/// The whole desktop window list.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct X11WindowInfo {
    #[serde(rename = "workArea", default, skip_serializing_if = "Option::is_none")]
    pub work_area: Option<WorkArea>,
    /// The current virtual desktop (0-based).
    pub desktop: i64,
    /// How many virtual desktops there are.
    pub desktops: i64,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        serialize_with = "serialize_null_if_empty"
    )]
    pub windows: Vec<X11Window>,
}

/// Retrieve all visible windows using X11 APIs (the `$DISPLAY` display).
pub fn get_x11_windows() -> Result<String, X11Error> {
    get_x11_windows_with_display("")
}

/// Retrieve all visible windows using X11 APIs with the specified display.
pub fn get_x11_windows_with_display(display: &str) -> Result<String, X11Error> {
    let info = x11_window_info_with_display(display)?;
    serde_json::to_string_pretty(&info).map_err(|e| X11Error::Json(e.to_string()))
}

/// The typed form of [`get_x11_windows_with_display`].
pub fn x11_window_info_with_display(display: &str) -> Result<X11WindowInfo, X11Error> {
    let cx = shared_connection(display)?;
    let root = cx.root();

    // Get all managed windows via EWMH (_NET_CLIENT_LIST_STACKING /
    // _NET_CLIENT_LIST), falling back to QueryTree.
    let window_ids = match client_window_list(&cx, root) {
        Some(ids) => ids,
        None => cx
            .conn()
            .query_tree(root)?
            .reply()
            .map_err(|e| X11Error::WindowTree(e.to_string()))?
            .children,
    };

    let active_window_id = active_window(&cx, root).unwrap_or(0);

    let mut windows: Vec<X11Window> = Vec::new();

    // The client list is in stacking order, bottom to top: its index is the
    // window's stacking rank.
    for (i, window_id) in window_ids.iter().copied().enumerate() {
        let Ok(mut window) = get_window_info(&cx, window_id, active_window_id) else {
            continue;
        };
        window.stack_rank = i as i32 + 1;

        // Windows with titles: the visible ones, the minimized ones (a
        // minimized program still runs and still has its panel entry; the
        // engine must not report it as not open — Visible stays false for
        // them) and the shaded (rolled up) ones, which are on screen as their
        // title bar. A dialog the window manager lists is kept even without a
        // title: a failed child's error box inside a terminal ("Failed to
        // execute child process www-browser") and other GtkDialogs have an
        // empty title, and the engine must see them on screen.
        let keep = (!window.title.is_empty()
            || x11_dialog_window(&window)
            || x11_modal_window(&window.state))
            && (window.visible
                || x11_hidden_state(&window.state)
                || x11_shaded_state(&window.state));
        if keep {
            windows.push(window);
        }
    }

    // The current virtual desktop and how many there are (switching
    // workspaces goes by them).
    //
    // Go reads a uint32 and converts it to int; when the property is absent
    // the sentinel is 0xffffffff and the `v >= 0` check is always true for a
    // uint32, so the sentinel value is what ends up in the JSON. Mirror that
    // conversion as-is.
    let desktop = i64::from(get_root_cardinal(&cx, root, cx.atoms()._NET_CURRENT_DESKTOP));
    let v = get_root_cardinal(&cx, root, cx.atoms()._NET_NUMBER_OF_DESKTOPS);
    let desktops = if v > 0 { i64::from(v) } else { 0 };

    Ok(X11WindowInfo {
        work_area: cx.work_area(),
        desktop,
        desktops,
        windows,
    })
}

/// Read a single 32-bit root-window property (`0xffffffff` when absent).
fn get_root_cardinal(cx: &XConnection, root: Window, atom: u32) -> u32 {
    cx.property_u32(root, atom).unwrap_or(u32::MAX)
}

/// Managed client windows from EWMH (`_NET_CLIENT_LIST_STACKING`, then
/// `_NET_CLIENT_LIST`), `None` when neither property is present.
fn client_window_list(cx: &XConnection, root: Window) -> Option<Vec<Window>> {
    for atom in [cx.atoms()._NET_CLIENT_LIST_STACKING, cx.atoms()._NET_CLIENT_LIST] {
        let windows = cx.property_windows(root, atom);
        if !windows.is_empty() {
            return Some(windows);
        }
    }
    None
}

/// The currently focused window id from `_NET_ACTIVE_WINDOW`.
fn active_window(cx: &XConnection, root: Window) -> Result<Window, X11Error> {
    cx.property_u32(root, cx.atoms()._NET_ACTIVE_WINDOW)
        .ok_or_else(|| X11Error::Property("active window not found".to_string()))
}

/// `_NET_FRAME_EXTENTS` (left, right, top, bottom); zeros when absent.
fn frame_extents(cx: &XConnection, window: Window) -> (i32, i32, i32, i32) {
    let value = cx.property(window, cx.atoms()._NET_FRAME_EXTENTS);
    if value.len() < 16 {
        return (0, 0, 0, 0);
    }
    let read = |i: usize| -> i32 {
        value[i..i + 4]
            .try_into()
            .map(|b| u32::from_ne_bytes(b) as i32)
            .unwrap_or(0)
    };
    (read(0), read(4), read(8), read(12))
}

/// Detailed information about a single window.
fn get_window_info(
    cx: &XConnection,
    window_id: Window,
    active_window_id: Window,
) -> Result<X11Window, X11Error> {
    let mut window = X11Window {
        id: window_id,
        visible: true,
        active: window_id == active_window_id && active_window_id != 0,
        ..Default::default()
    };

    // Get window geometry.
    let geom = cx
        .window_geometry(window_id)
        .map_err(|e| X11Error::Geometry(e.to_string()))?;

    // Translate to absolute screen coordinates relative to root.
    let mut abs_x = i32::from(geom.x);
    let mut abs_y = i32::from(geom.y);
    if let Some((x, y)) = cx.translate_to_root(window_id, 0, 0) {
        abs_x = x;
        abs_y = y;
    }

    // Include WM frame extents if present so position/size cover the title
    // bar and borders.
    let (frame_left, frame_right, frame_top, frame_bottom) = frame_extents(cx, window_id);
    window.position = WindowPosition { x: abs_x - frame_left, y: abs_y - frame_top };
    window.size = WindowSize {
        width: i32::from(geom.width) + frame_left + frame_right,
        height: i32::from(geom.height) + frame_top + frame_bottom,
    };

    // Get window attributes.
    let attrs = cx.window_attributes(window_id)?;
    window.visible = attrs.map_state == MapState::VIEWABLE;

    // Window title.
    if let Ok(name) = get_window_name(cx, window_id) {
        window.title = name;
    }

    // Window class (class, instance).
    if let Ok((class, name)) = get_window_class(cx, window_id) {
        window.class = class;
        window.name = name;
    }

    // Window state.
    if let Ok(states) = get_window_state(cx, window_id) {
        window.visible = window.visible && !states.iter().any(|s| s == "_NET_WM_STATE_HIDDEN");
        window.state = states;
    }

    // Window type.
    if let Ok(window_type) = get_window_type(cx, window_id) {
        window.window_type = window_type;
    }

    // Desktop / workspace.
    if let Ok(desktop) = get_window_desktop(cx, window_id) {
        window.desktop = i64::from(desktop);
    }

    // The window this one is transient for (a dialog of its parent window).
    if let Ok(parent) = get_window_transient_for(cx, window_id) {
        window.transient_for = parent;
    }

    // PID if available.
    if let Ok(pid) = get_window_pid(cx, window_id) {
        window.pid = pid;
    }

    // Detect window buttons using the actual WM frame top height when available.
    window.buttons = detect_window_buttons(window.position, window.size, frame_top);

    Ok(window)
}

/// Reports whether a window manager entry is a dialog, a popup or another
/// transient window (by its `_NET_WM_WINDOW_TYPE`): such a window is kept even
/// when it has no title.
pub fn x11_dialog_window(window: &X11Window) -> bool {
    let t = window.window_type.to_lowercase();
    ["dialog", "popup", "utility", "notification", "splash"].iter().any(|k| t.contains(k))
}

/// Reports whether a window's state list marks it modal: a modal window
/// blocks its parent, so it is kept even with no title.
pub fn x11_modal_window(states: &[String]) -> bool {
    states.iter().any(|s| s.to_uppercase().ends_with("MODAL"))
}

/// Reports whether a window state list marks the window as hidden
/// (minimized, on another desktop or shaded).
pub fn x11_hidden_state(states: &[String]) -> bool {
    states.iter().any(|s| s == "_NET_WM_STATE_HIDDEN")
}

/// Reports whether a window state list marks the window as shaded (rolled up
/// into its title bar).
pub fn x11_shaded_state(states: &[String]) -> bool {
    states.iter().any(|s| s.contains("SHADED"))
}

/// `WM_TRANSIENT_FOR`: the window this one is a dialog / transient of (0 when
/// none).
fn get_window_transient_for(cx: &XConnection, window_id: Window) -> Result<u32, X11Error> {
    let value = cx.property(window_id, cx.atoms().WM_TRANSIENT_FOR);
    if value.len() < 4 {
        return Err(X11Error::Property("no WM_TRANSIENT_FOR property".to_string()));
    }
    let id = u32::from_ne_bytes(value[0..4].try_into().unwrap_or([0; 4]));
    if id == window_id {
        return Ok(0);
    }
    Ok(id)
}

/// The window title/name: `_NET_WM_NAME` (UTF-8), then `WM_NAME`.
fn get_window_name(cx: &XConnection, window_id: Window) -> Result<String, X11Error> {
    let value = cx.property(window_id, cx.atoms()._NET_WM_NAME);
    if !value.is_empty() {
        return Ok(String::from_utf8_lossy(&value).into_owned());
    }
    let value = cx.property(window_id, cx.atoms().WM_NAME);
    if !value.is_empty() {
        return Ok(String::from_utf8_lossy(&value).into_owned());
    }
    Err(X11Error::Property("window name not found".to_string()))
}

/// `WM_CLASS` as `(class, instance)`.
fn get_window_class(cx: &XConnection, window_id: Window) -> Result<(String, String), X11Error> {
    let cookie = cx.conn().get_property(
        false,
        window_id,
        cx.atoms().WM_CLASS,
        AtomEnum::STRING,
        0,
        u32::MAX,
    )?;
    let prop = cookie.reply().map_err(|e| X11Error::Property(e.to_string()))?;
    if prop.value.is_empty() {
        return Err(X11Error::Property("window class not found".to_string()));
    }
    // WM_CLASS contains two null-terminated strings: instance and class.
    let text = String::from_utf8_lossy(&prop.value).into_owned();
    let parts: Vec<&str> = text.split('\0').collect();
    if parts.len() >= 2 {
        return Ok((parts[1].to_string(), parts[0].to_string()));
    }
    if parts.len() == 1 {
        return Ok((parts[0].to_string(), parts[0].to_string()));
    }
    Err(X11Error::Property("invalid WM_CLASS format".to_string()))
}

/// The window state atoms (`_NET_WM_STATE`).
fn get_window_state(cx: &XConnection, window_id: Window) -> Result<Vec<String>, X11Error> {
    Ok(cx.property_atom_names(window_id, cx.atoms()._NET_WM_STATE))
}

/// The window type (`_NET_WM_WINDOW_TYPE`), `"NORMAL"` by default.
fn get_window_type(cx: &XConnection, window_id: Window) -> Result<String, X11Error> {
    let value = cx.property(window_id, cx.atoms()._NET_WM_WINDOW_TYPE);
    if value.len() < 4 {
        return Ok("NORMAL".to_string());
    }
    let atom_id = u32::from_ne_bytes(value[0..4].try_into().unwrap_or([0; 4]));
    Ok(cx.atom_name(atom_id).unwrap_or_else(|| "NORMAL".to_string()))
}

/// The desktop / workspace number (`_NET_WM_DESKTOP`), 0 when absent.
fn get_window_desktop(cx: &XConnection, window_id: Window) -> Result<u32, X11Error> {
    Ok(cx.property_u32(window_id, cx.atoms()._NET_WM_DESKTOP).unwrap_or(0))
}

/// The process id of the window (`_NET_WM_PID`), 0 when absent.
fn get_window_pid(cx: &XConnection, window_id: Window) -> Result<i32, X11Error> {
    Ok(cx.property_u32(window_id, cx.atoms()._NET_WM_PID).unwrap_or(0) as i32)
}

/// Approximate window button positions based on the window geometry.
pub fn detect_window_buttons(pos: WindowPosition, size: WindowSize, frame_top: i32) -> Vec<WindowButton> {
    let mut buttons: Vec<WindowButton> = Vec::new();

    // Standard window button size and positioning.
    let button_width = 24;
    let mut button_height = 24;
    let button_spacing = 8;
    let mut header_height = frame_top;
    if header_height <= 0 {
        header_height = 32;
    }
    if button_height > header_height {
        button_height = header_height;
    }

    // Only add buttons if the window is large enough to have a title bar.
    if size.height < header_height + 50 || size.width < button_width * 4 {
        return buttons;
    }

    // Button positions are right-aligned.
    let mut right_edge = pos.x + size.width - 8;
    let y = pos.y + (header_height - button_height) / 2;
    let button_size = WindowSize { width: button_width, height: button_height };

    // Close button (red, usually rightmost).
    buttons.push(WindowButton {
        name: "close".to_string(),
        position: WindowPosition { x: right_edge - button_width, y },
        size: button_size,
        button_type: "close".to_string(),
    });

    // Maximize button (green).
    right_edge -= button_width + button_spacing;
    buttons.push(WindowButton {
        name: "maximize".to_string(),
        position: WindowPosition { x: right_edge - button_width, y },
        size: button_size,
        button_type: "maximize".to_string(),
    });

    // Minimize button (yellow).
    right_edge -= button_width + button_spacing;
    buttons.push(WindowButton {
        name: "minimize".to_string(),
        position: WindowPosition { x: right_edge - button_width, y },
        size: button_size,
        button_type: "minimize".to_string(),
    });

    // Roll-up/shade button (if space permits).
    if size.width > button_width * 5 {
        right_edge -= button_width + button_spacing;
        buttons.push(WindowButton {
            name: "roll-up".to_string(),
            position: WindowPosition { x: right_edge - button_width, y },
            size: button_size,
            button_type: "roll-up".to_string(),
        });
    }

    buttons
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_window_buttons_requires_a_title_bar() {
        let pos = WindowPosition { x: 10, y: 20 };
        let size = WindowSize { width: 300, height: 40 };
        assert!(detect_window_buttons(pos, size, 0).is_empty());
    }

    #[test]
    fn detect_window_buttons_places_buttons_right_aligned() {
        let pos = WindowPosition { x: 100, y: 50 };
        let size = WindowSize { width: 400, height: 300 };
        let buttons = detect_window_buttons(pos, size, 32);
        assert_eq!(buttons.len(), 4);
        assert_eq!(buttons[0].name, "close");
        assert_eq!(buttons[0].button_type, "close");
        // rightEdge = 100 + 400 - 8 = 492; close at 492 - 24 = 468.
        assert_eq!(buttons[0].position.x, 468);
        // Vertically centred in the 32 px title bar: 50 + (32 - 24) / 2 = 54.
        assert_eq!(buttons[0].position.y, 54);
        assert_eq!(buttons[0].size.width, 24);
        assert_eq!(buttons[0].size.height, 24);
        // maximize: rightEdge 492 - 32 = 460 -> x = 436.
        assert_eq!(buttons[1].position.x, 436);
        assert_eq!(buttons[2].position.x, 404);
        assert_eq!(buttons[3].position.x, 372);
        assert_eq!(buttons[3].name, "roll-up");
    }

    #[test]
    fn dialog_and_modal_window_filters() {
        let mut w = X11Window::default();
        assert!(!x11_dialog_window(&w));
        w.window_type = "_NET_WM_WINDOW_TYPE_DIALOG".to_string();
        assert!(x11_dialog_window(&w));
        assert!(x11_modal_window(&["_NET_WM_STATE_MODAL".to_string()]));
        assert!(!x11_modal_window(&["_NET_WM_STATE_ABOVE".to_string()]));
        assert!(x11_hidden_state(&["_NET_WM_STATE_HIDDEN".to_string()]));
        assert!(x11_shaded_state(&["_NET_WM_STATE_SHADED".to_string()]));
    }

    #[test]
    fn window_info_json_shape_matches_go() {
        let info = X11WindowInfo {
            work_area: Some(WorkArea { x: 0, y: 0, width: 1920, height: 1080 }),
            desktop: 0,
            desktops: 2,
            windows: vec![X11Window {
                id: 123,
                title: "Terminal".to_string(),
                class: "Xfce4-terminal".to_string(),
                name: "xfce4-terminal".to_string(),
                position: WindowPosition { x: 10, y: 20 },
                size: WindowSize { width: 800, height: 600 },
                buttons: vec![],
                visible: true,
                active: true,
                desktop: 0,
                state: vec![],
                window_type: "NORMAL".to_string(),
                pid: 42,
                stack_rank: 1,
                transient_for: 0,
            }],
        };
        let json: serde_json::Value = serde_json::to_value(&info).expect("to json");
        assert_eq!(json["workArea"], serde_json::json!({"x":0,"y":0,"width":1920,"height":1080}));
        assert_eq!(json["desktop"], 0);
        assert_eq!(json["desktops"], 2);
        let w = &json["windows"][0];
        assert_eq!(w["id"], 123);
        assert_eq!(w["title"], "Terminal");
        assert_eq!(w["windowType"], "NORMAL");
        assert_eq!(w["pid"], 42);
        assert_eq!(w["stackRank"], 1);
        assert!(w.get("transientFor").is_none(), "transientFor must be omitted when 0");
        // Empty button list marshals as null, like the Go nil slice.
        assert!(w["buttons"].is_null(), "buttons = {}", w["buttons"]);
        assert_eq!(w["state"], serde_json::json!([]));
    }
}
