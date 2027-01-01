//! The session-view mouse control helpers (port of the non-HTTP parts of
//! `internal/mouse/control.go`).
//!
//! The Go package's `http.HandlerFunc`s live in the server crate; the pure
//! logic they are built on — the button normalisation, the cursor position
//! (raw and JSON) and the `{"result":"ok"}` body with its no-store headers —
//! lives here so the handlers stay thin.

use serde::{Deserialize, Serialize};

use crate::error::X11Error;
use crate::input;

/// The cursor position as JSON: `{"X":<x>,"y":<y>}` (the Go struct's field
/// tags are `X` and `y`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coordinate {
    #[serde(rename = "X")]
    pub x: i32,
    #[serde(rename = "y")]
    pub y: i32,
}

/// The JSON body every mouse control endpoint returns on success (Go's
/// `writeOK` marshals `[]map[string]interface{}{{"result": "ok"}}`).
pub const OK_JSON: &str = r#"[{"result":"ok"}]"#;

/// The headers `writeOK` sets: never cached, JSON content type.
pub const OK_HEADERS: [(&str, &str); 2] =
    [("Cache-Control", "no-store"), ("Content-Type", "application/json")];

/// The body written by `writeOK`.
pub fn write_ok_body() -> &'static str {
    OK_JSON
}

/// Look up one of the [`OK_HEADERS`] by name (case-sensitive, as written).
pub fn ok_header(name: &str) -> Option<&'static str> {
    OK_HEADERS.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
}

/// Normalize the button query parameter to the two buttons the session view
/// controls (anything else is the left button).
pub fn mouse_button(raw: &str) -> &'static str {
    if raw == "right" { "right" } else { "left" }
}

/// The current cursor position from the X server; `(0, 0)` on failure
/// (robotgo's `Location`).
pub fn get_cursor_position(display: &str) -> (i32, i32) {
    input::pointer_position(display).unwrap_or((0, 0))
}

/// The current cursor position as JSON (`getCursorPositionJSON`).
pub fn get_cursor_position_json(display: &str) -> Result<String, X11Error> {
    let (x, y) = input::pointer_position(display)?;
    serde_json::to_string(&Coordinate { x, y }).map_err(|e| X11Error::Json(e.to_string()))
}

/// Parse an integer query parameter, falling back to `default` (Go's
/// `atoiDefault`; `strconv.Atoi` on an empty or invalid value).
pub fn atoi_default(s: &str, default: i32) -> i32 {
    if s.is_empty() {
        return default;
    }
    s.parse::<i32>().unwrap_or(default)
}

/// `MouseInputHandler`: move the cursor relative to its current position
/// (`robotgo.MoveSmoothRelative(x, y)`).
pub fn mouse_move_relative(display: &str, x: i32, y: i32) -> Result<(), X11Error> {
    input::move_smooth_relative(display, x, y)
}

/// `MouseMoveHandler`: move the cursor to an absolute screen position.
pub fn mouse_move_to(display: &str, x: i32, y: i32) -> Result<(), X11Error> {
    input::move_to(display, x, y)
}

/// `MouseClickHandler`: click at the current cursor position.
pub fn mouse_click(display: &str, button: &str) -> Result<(), X11Error> {
    input::click(display, mouse_button(button))
}

/// `MousePressHandler`: press a mouse button at the current cursor position.
pub fn mouse_press(display: &str, button: &str) -> Result<(), X11Error> {
    input::toggle(display, mouse_button(button), "down")
}

/// `MouseReleaseHandler`: release the pressed mouse button.
pub fn mouse_release(display: &str, button: &str) -> Result<(), X11Error> {
    input::toggle(display, mouse_button(button), "up")
}

/// Clamp a wheel event so a runaway wheel cannot spin hundreds of notches
/// (Go's `MouseScrollHandler` clamps to +-10).
pub fn clamp_wheel(n: i32) -> i32 {
    n.clamp(-10, 10)
}

/// `MouseScrollHandler`: turn the wheel at a point of the screen — `x`/`y`
/// move the pointer there first when both are present, `dy > 0` scrolls down
/// and `dx > 0` scrolls right.
pub fn mouse_scroll(
    display: &str,
    x: Option<i32>,
    y: Option<i32>,
    dx: i32,
    dy: i32,
) -> Result<(), X11Error> {
    let dy = clamp_wheel(dy);
    let dx = clamp_wheel(dx);
    if let (Some(x), Some(y)) = (x, y) {
        input::move_to(display, x, y)?;
    }
    if dy != 0 {
        // robotgo's Scroll: negative y is the wheel down (X11 button 5).
        input::scroll(display, 0, -dy)?;
    }
    if dx != 0 {
        // Negative x is the wheel right (X11 button 7).
        input::scroll(display, -dx, 0)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_button_normalizes_to_left_or_right() {
        let cases = [
            ("", "left"),
            ("left", "left"),
            ("right", "right"),
            ("center", "left"),
            ("garbage", "left"),
        ];
        for (input, want) in cases {
            assert_eq!(mouse_button(input), want, "mouseButton({input:?})");
        }
    }

    #[test]
    fn write_ok_is_not_cached() {
        assert_eq!(write_ok_body(), r#"[{"result":"ok"}]"#);
        assert_eq!(ok_header("Cache-Control"), Some("no-store"));
        assert!(
            ok_header("Content-Type").is_some_and(|v| v.starts_with("application/json")),
            "Content-Type must be application/json"
        );
    }

    #[test]
    fn coordinate_json_uses_go_field_names() {
        let json = serde_json::to_string(&Coordinate { x: 12, y: 34 }).expect("json");
        assert_eq!(json, r#"{"X":12,"y":34}"#);
    }

    #[test]
    fn atoi_default_and_wheel_clamp() {
        assert_eq!(atoi_default("", 7), 7);
        assert_eq!(atoi_default("42", 7), 42);
        assert_eq!(atoi_default("nope", 7), 7);
        assert_eq!(clamp_wheel(100), 10);
        assert_eq!(clamp_wheel(-100), -10);
        assert_eq!(clamp_wheel(3), 3);
    }
}
