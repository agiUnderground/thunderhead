//! Host input used by the action handlers (Go's `executor.go` calls the
//! global `robotgo` functions directly).
//!
//! The trait keeps the same best-effort semantics (Go drops robotgo's errors)
//! while letting tests mock the host and letting a deployment bind another
//! input backend. [`X11Actuator`] drives the real X11 display through
//! `th_x11`'s XTEST input layer and ignores failures the same way Go's
//! executor does (logging a warning to stderr).

/// The host input operations the action handlers perform.
pub trait Actuator: Send + Sync {
    /// Move the cursor smoothly to absolute `(x, y)` (`mm`).
    fn move_smooth(&self, x: i32, y: i32);
    /// Move the cursor smoothly by a relative offset (`mr`).
    fn move_smooth_relative(&self, dx: i32, dy: i32);
    /// Left click at the cursor (`cl`).
    fn click_left(&self);
    /// Double left click at the cursor (`cd`).
    fn click_left_double(&self);
    /// Right click at the cursor (`cr`).
    fn click_right(&self);
    /// Drag smoothly to `(x, y)` holding the left button (`dr`).
    fn drag_smooth(&self, x: i32, y: i32);
    /// Scroll vertically by `amount`, negative = down (`sc`).
    fn scroll_smooth(&self, amount: i32);
    /// Type `text`, pausing `delay_ms` after each character (`tp`).
    fn type_str_delay(&self, text: &str, delay_ms: u64);
    /// Tap a key (`kt`).
    fn key_tap(&self, key: &str);
    /// Hold a key down (`kd`).
    fn key_down(&self, key: &str);
    /// Release a key (`ku`).
    fn key_up(&self, key: &str);
}

/// An actuator that does nothing (tests, headless deployments).
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopActuator;

impl Actuator for NoopActuator {
    fn move_smooth(&self, _x: i32, _y: i32) {}
    fn move_smooth_relative(&self, _dx: i32, _dy: i32) {}
    fn click_left(&self) {}
    fn click_left_double(&self) {}
    fn click_right(&self) {}
    fn drag_smooth(&self, _x: i32, _y: i32) {}
    fn scroll_smooth(&self, _amount: i32) {}
    fn type_str_delay(&self, _text: &str, _delay_ms: u64) {}
    fn key_tap(&self, _key: &str) {}
    fn key_down(&self, _key: &str) {}
    fn key_up(&self, _key: &str) {}
}

/// The X11 (XTEST) actuator: the robotgo calls of the Go executor bound to
/// one display.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct X11Actuator {
    display: String,
}

impl X11Actuator {
    /// Binds the actuator to a display ("" uses `$DISPLAY`).
    pub fn new(display: impl Into<String>) -> X11Actuator {
        X11Actuator { display: display.into() }
    }

    /// Binds the actuator to the configured display (`th_config::display()`).
    pub fn from_config() -> X11Actuator {
        X11Actuator::new(th_config::display())
    }

    /// The display this actuator is bound to.
    pub fn display(&self) -> &str {
        &self.display
    }
}

fn warn(what: &str, err: impl std::fmt::Display) {
    eprintln!("action: {what} failed: {err}");
}

impl Actuator for X11Actuator {
    fn move_smooth(&self, x: i32, y: i32) {
        if let Err(e) = th_x11::move_smooth(&self.display, x, y) {
            warn(&format!("move_smooth({x},{y})"), e);
        }
    }

    fn move_smooth_relative(&self, dx: i32, dy: i32) {
        if let Err(e) = th_x11::move_smooth_relative(&self.display, dx, dy) {
            warn(&format!("move_smooth_relative({dx},{dy})"), e);
        }
    }

    fn click_left(&self) {
        if let Err(e) = th_x11::click(&self.display, "left") {
            warn("click left", e);
        }
    }

    fn click_left_double(&self) {
        if let Err(e) = th_x11::multi_click(&self.display, "left", 2) {
            warn("multi_click left 2", e);
        }
    }

    fn click_right(&self) {
        if let Err(e) = th_x11::click(&self.display, "right") {
            warn("click right", e);
        }
    }

    fn drag_smooth(&self, x: i32, y: i32) {
        if let Err(e) = th_x11::drag_smooth(&self.display, x, y) {
            warn(&format!("drag_smooth({x},{y})"), e);
        }
    }

    fn scroll_smooth(&self, amount: i32) {
        if let Err(e) = th_x11::scroll_smooth(&self.display, amount) {
            warn(&format!("scroll_smooth({amount})"), e);
        }
    }

    fn type_str_delay(&self, text: &str, delay_ms: u64) {
        if let Err(e) = crate::x11_keys::x11_type_str_delay(&self.display, text, delay_ms) {
            warn("type_str_delay", e);
        }
    }

    fn key_tap(&self, key: &str) {
        if let Err(e) = th_x11::key_tap(&self.display, key, &[]) {
            warn(&format!("key_tap({key})"), e);
        }
    }

    fn key_down(&self, key: &str) {
        if let Err(e) = crate::x11_keys::x11_key_down(&self.display, key) {
            warn(&format!("key_down({key})"), e);
        }
    }

    fn key_up(&self, key: &str) {
        if let Err(e) = crate::x11_keys::x11_key_up(&self.display, key) {
            warn(&format!("key_up({key})"), e);
        }
    }
}
