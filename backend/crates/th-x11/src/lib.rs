//! X11 for the Thunderhead backend: the shared connection per display, the
//! EWMH window list and the compact window snapshot, screen capture, window
//! actions and pointer/keyboard input injection over XTEST.
//!
//! Port of `backend/internal/x11` (windows), `internal/xconn`,
//! `internal/mouse` (control), `internal/screenshot` (capture) and the
//! engine's `x11.go` snapshot, plus robotgo's X11 input backend that the
//! Go engine drives through `robotgo` and XTEST.
//!
//! Every function takes a `display` string: an empty value uses `$DISPLAY`,
//! a non-empty value (for example `:0` or `:99`) connects to that display.
//! Connections are cached per display for the lifetime of the process (the
//! engine connects many times a second while it watches the screen).

pub mod actions;
pub mod capture;
pub mod conn;
pub mod error;
pub mod input;
pub mod mouse_control;
pub mod serde_util;
pub mod snapshot;
pub mod windows;

pub use actions::{
    activate_window, close_window, maximize_window, minimize_window, move_resize_window,
    set_window_desktop, set_window_shaded, set_window_state, switch_desktop,
};
pub use capture::{
    GrayFrame, binarize_image, capture_x11_frame, capture_x11_screenshot, convert_to_grayscale,
    encode_to_png,
};
pub use conn::{Atoms, XConnection, shared_connection};
pub use error::X11Error;
pub use input::{
    Input, click, drag, drag_smooth, key_keysym, key_tap, mouse_to, move_pointer, move_relative,
    move_smooth, move_smooth_relative, move_to, multi_click, pointer_grabbed, pointer_position,
    resolve_button, rune_keysym, scroll, scroll_smooth, scroll_smooth_full, toggle, type_str,
    warp_pointer, x11_cursor_position,
};
pub use mouse_control::{
    Coordinate, OK_HEADERS, OK_JSON, atoi_default, clamp_wheel, get_cursor_position,
    get_cursor_position_json, mouse_button, mouse_click, mouse_move_relative, mouse_move_to,
    mouse_press, mouse_release, mouse_scroll, ok_header, write_ok_body,
};
pub use snapshot::{
    X11DeskClient, X11Snapshot, X11SnapshotWindow, x11_desktop_of_window, x11_desktops,
    x11_maximized_state, x11_snapshot, x11_snapshot_struct, x11_state_has, x11_window_desktops,
    x11_window_states, x11_windows_cli,
};
pub use windows::{
    WindowButton, WindowPosition, WindowSize, WorkArea, X11Window, X11WindowInfo,
    detect_window_buttons, get_x11_windows, get_x11_windows_with_display, x11_dialog_window,
    x11_hidden_state, x11_modal_window, x11_shaded_state, x11_window_info_with_display,
};

#[cfg(test)]
mod live_tests {
    //! Tests that need a running X server; run them with `--ignored` on a
    //! desktop (or an Xvfb display via `DISPLAY=:99`).

    use super::*;

    #[test]
    #[ignore = "needs a live X server"]
    fn snapshot_live_x11() {
        let json = x11_snapshot("").expect("x11 snapshot");
        let snap: X11Snapshot = serde_json::from_str(&json).expect("snapshot json");
        assert!(snap.desktops >= 0);
        for w in &snap.windows {
            assert!(w.width >= 20 && w.height >= 20, "window too small: {w:?}");
        }
    }

    #[test]
    #[ignore = "needs a live X server"]
    fn window_list_live_x11() {
        let json = get_x11_windows_with_display("").expect("window list");
        let info: X11WindowInfo = serde_json::from_str(&json).expect("window list json");
        assert!(info.desktops >= 0);
    }

    #[test]
    #[ignore = "needs a live X server"]
    fn capture_live_x11() {
        let frame = capture_x11_frame("").expect("capture");
        assert!(frame.w > 0 && frame.h > 0);
        assert_eq!(frame.data.len(), (frame.w as usize) * (frame.h as usize) * 4);
    }

    #[test]
    #[ignore = "needs a live X server"]
    fn cursor_live_x11() {
        let (x, y) = pointer_position("").expect("pointer position");
        assert!(x >= 0 && y >= 0);
    }
}
