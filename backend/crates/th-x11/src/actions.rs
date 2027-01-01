//! Window and desktop actions over EWMH client messages.
//!
//! The Go engine performs these through `wmctrl`/`xdotool` shell-outs
//! (`wmctrl -i -a 0x<id> || xdotool windowactivate <id>`,
//! `wmctrl -i -c 0x<id> || xdotool windowclose <id>`,
//! `xdotool windowminimize <id> || wmctrl -i -r 0x<id> -b add,hidden`,
//! `wmctrl -i -r 0x<id> -e 0,x,y,w,h`,
//! `wmctrl -i -r 0x<id> -b add,maximized_vert,maximized_horz`,
//! `wmctrl -i -r 0x<id> -b add,shaded`,
//! `wmctrl -i -r 0x<id> -t <desktop> || xdotool set_desktop_for_window <id> <desktop>`,
//! `wmctrl -s <n> || xdotool set_desktop <n>`). The same requests are sent
//! here directly to the window manager, without spawning any process.
//!
//! Per the EWMH specification these messages are sent to the root window with
//! `SubstructureRedirectMask|SubstructureNotifyMask`; the target window (for
//! per-window messages) is the ClientMessage's `window` field.

use x11rb::protocol::xproto::{
    Atom, ClientMessageEvent, ConnectionExt as XprotoExt, EventMask, Window,
};

use crate::conn::{shared_connection, XConnection};
use crate::error::X11Error;

/// `_NET_WM_STATE` add/remove mode.
const STATE_REMOVE: u32 = 0;
const STATE_ADD: u32 = 1;
/// EWMH source indication: 2 = pager / direct user action.
const SOURCE_PAGER: u32 = 2;
/// ICCCM `IconicState`.
const ICONIC_STATE: u32 = 3;
/// `_NET_MOVERESIZE_WINDOW` flags.
const MOVERESIZE_FLAG_X: u32 = 1 << 8;
const MOVERESIZE_FLAG_Y: u32 = 1 << 9;
const MOVERESIZE_FLAG_WIDTH: u32 = 1 << 10;
const MOVERESIZE_FLAG_HEIGHT: u32 = 1 << 11;

/// `SubstructureRedirect | SubstructureNotify`.
fn root_event_mask() -> EventMask {
    EventMask::from(
        u32::from(EventMask::SUBSTRUCTURE_REDIRECT) | u32::from(EventMask::SUBSTRUCTURE_NOTIFY),
    )
}

/// Send a format-32 client message to the root window; `window` is the event's
/// window field (the target window, or the root for desktop-wide messages).
fn send_message(
    cx: &XConnection,
    window: Window,
    message_type: Atom,
    data: [u32; 5],
) -> Result<(), X11Error> {
    let root = cx.root();
    let event = ClientMessageEvent::new(32, window, message_type, data);
    cx.conn()
        .send_event(false, root, root_event_mask(), event)?
        .check()
        .map_err(|e| X11Error::Request(e.to_string()))
}

/// De-iconify and activate a window (`wmctrl -i -a`).
pub fn activate_window(display: &str, id: u32) -> Result<(), X11Error> {
    let cx = shared_connection(display)?;
    send_message(&cx, id, cx.atoms()._NET_ACTIVE_WINDOW, [SOURCE_PAGER, 0, 0, 0, 0])
}

/// Ask the window manager to close a window (`wmctrl -i -c` /
/// `_NET_CLOSE_WINDOW`).
pub fn close_window(display: &str, id: u32) -> Result<(), X11Error> {
    let cx = shared_connection(display)?;
    send_message(&cx, id, cx.atoms()._NET_CLOSE_WINDOW, [0, SOURCE_PAGER, 0, 0, 0])
}

/// Minimize (iconify) a window (`xdotool windowminimize` / ICCC
/// `WM_CHANGE_STATE`).
pub fn minimize_window(display: &str, id: u32) -> Result<(), X11Error> {
    let cx = shared_connection(display)?;
    send_message(&cx, id, cx.atoms().WM_CHANGE_STATE, [ICONIC_STATE, 0, 0, 0, 0])
}

/// Move and resize a window (`wmctrl -i -r 0x<id> -e 0,x,y,w,h`).
pub fn move_resize_window(
    display: &str,
    id: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> Result<(), X11Error> {
    let cx = shared_connection(display)?;
    let flags =
        MOVERESIZE_FLAG_X | MOVERESIZE_FLAG_Y | MOVERESIZE_FLAG_WIDTH | MOVERESIZE_FLAG_HEIGHT;
    send_message(
        &cx,
        id,
        cx.atoms()._NET_MOVERESIZE_WINDOW,
        [flags, x as u32, y as u32, width as u32, height as u32],
    )
}

/// Add or remove a `_NET_WM_STATE` atom pair on a window.
pub fn set_window_state(
    display: &str,
    id: u32,
    first: Atom,
    second: Atom,
    add: bool,
) -> Result<(), X11Error> {
    let cx = shared_connection(display)?;
    let action = if add { STATE_ADD } else { STATE_REMOVE };
    send_message(&cx, id, cx.atoms()._NET_WM_STATE, [action, first, second, SOURCE_PAGER, 0])
}

/// Maximize a window horizontally and/or vertically (`wmctrl -b
/// add,maximized_vert,maximized_horz`); `restore` removes the state instead.
pub fn maximize_window(
    display: &str,
    id: u32,
    horizontal: bool,
    vertical: bool,
    restore: bool,
) -> Result<(), X11Error> {
    let cx = shared_connection(display)?;
    let atoms = cx.atoms();
    let first = if vertical { atoms._NET_WM_STATE_MAXIMIZED_VERT } else { 0 };
    let second = if horizontal { atoms._NET_WM_STATE_MAXIMIZED_HORZ } else { 0 };
    set_window_state(display, id, first, second, !restore)
}

/// Roll a window up into its title bar (`wmctrl -b add,shaded`) or restore it.
pub fn set_window_shaded(display: &str, id: u32, shaded: bool) -> Result<(), X11Error> {
    let cx = shared_connection(display)?;
    set_window_state(display, id, cx.atoms()._NET_WM_STATE_SHADED, 0, shaded)
}

/// Move a window to a virtual desktop (`wmctrl -r -t <n>` /
/// `xdotool set_desktop_for_window`).
pub fn set_window_desktop(display: &str, id: u32, desktop: u32) -> Result<(), X11Error> {
    let cx = shared_connection(display)?;
    send_message(&cx, id, cx.atoms()._NET_WM_DESKTOP, [desktop, SOURCE_PAGER, 0, 0, 0])
}

/// Switch the current virtual desktop (`wmctrl -s <n>` / `xdotool set_desktop`).
pub fn switch_desktop(display: &str, desktop: u32) -> Result<(), X11Error> {
    let cx = shared_connection(display)?;
    let root = cx.root();
    send_message(&cx, root, cx.atoms()._NET_CURRENT_DESKTOP, [desktop, 0, 0, 0, 0])
}
