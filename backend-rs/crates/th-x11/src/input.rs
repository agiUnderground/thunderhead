//! Pointer and keyboard input injection via the XTEST extension, plus the
//! pointer helpers the engine's actuator uses (port of robotgo's X11 backend,
//! `internal/mouse/control.go`'s robotgo calls and the engine's `x11mouse.go`).
//!
//! The pointer is moved with XTEST motion events (and `WarpPointer` for the
//! verified move), read back with `QueryPointer`; keys are mapped through the
//! server's keyboard mapping so arbitrary Unicode text can be typed by
//! temporarily remapping a spare keycode.

use std::sync::Mutex;
use std::time::Duration;

use th_core::Point;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    ConnectionExt as XprotoExt, EventMask, GrabMode, GrabStatus, BUTTON_PRESS_EVENT,
    BUTTON_RELEASE_EVENT, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT,
};
use x11rb::protocol::xtest::ConnectionExt as XtestExt;

use crate::conn::{shared_connection, XConnection};
use crate::error::X11Error;

/// Button press and release are 5 ms apart (robotgo's `keyDelay`).
const KEY_DELAY: Duration = Duration::from_millis(5);
/// The pause after a key tap / after each typed character (robotgo's
/// `KeySleep`).
const KEY_SLEEP: Duration = Duration::from_millis(10);
/// Steps of a smooth move and the pause between them (robotgo's X11 backend).
const SMOOTH_STEPS: i32 = 20;
const SMOOTH_SLEEP_MS: u64 = 5;

// Pointer buttons.
const BTN_LEFT: u8 = 1;
const BTN_MIDDLE: u8 = 2;
const BTN_RIGHT: u8 = 3;
const BTN_WHEEL_UP: u8 = 4;
const BTN_WHEEL_DOWN: u8 = 5;
const BTN_WHEEL_LEFT: u8 = 6;
const BTN_WHEEL_RIGHT: u8 = 7;

// Modifier bits returned by `keysym_to_keycode`.
const MOD_SHIFT: u8 = 1 << 0;
const MOD_LEVEL3: u8 = 1 << 1;

// Special keysyms (from <X11/keysymdef.h>); printable Latin-1 keysyms equal
// their code point.
const XK_BACKSPACE: u32 = 0xff08;
const XK_TAB: u32 = 0xff09;
const XK_RETURN: u32 = 0xff0d;
const XK_ESCAPE: u32 = 0xff1b;
const XK_DELETE: u32 = 0xffff;
const XK_HOME: u32 = 0xff50;
const XK_LEFT: u32 = 0xff51;
const XK_UP: u32 = 0xff52;
const XK_RIGHT: u32 = 0xff53;
const XK_DOWN: u32 = 0xff54;
const XK_PAGE_UP: u32 = 0xff55;
const XK_PAGE_DOWN: u32 = 0xff56;
const XK_END: u32 = 0xff57;
const XK_INSERT: u32 = 0xff63;
const XK_SPACE: u32 = 0x0020;
const XK_MENU: u32 = 0xff67;
const XK_PRINT: u32 = 0xff61;
const XK_SCROLL_LOCK: u32 = 0xff14;
const XK_PAUSE: u32 = 0xff13;
const XK_NUM_LOCK: u32 = 0xff7f;
const XK_CAPS_LOCK: u32 = 0xffe5;
const XK_SHIFT_L: u32 = 0xffe1;
const XK_SHIFT_R: u32 = 0xffe2;
const XK_CONTROL_L: u32 = 0xffe3;
const XK_CONTROL_R: u32 = 0xffe4;
const XK_ALT_L: u32 = 0xffe9;
const XK_ALT_R: u32 = 0xffea;
const XK_SUPER_L: u32 = 0xffeb;
const XK_SUPER_R: u32 = 0xffec;
const XK_ISO_LEVEL3_SHIFT: u32 = 0xfe03;
const XK_MODE_SWITCH: u32 = 0xff7e;
const XK_KP0: u32 = 0xffb0;
const XK_KP_DECIMAL: u32 = 0xffae;
const XK_KP_ADD: u32 = 0xffab;
const XK_KP_SUBTRACT: u32 = 0xffad;
const XK_KP_MULTIPLY: u32 = 0xffaa;
const XK_KP_DIVIDE: u32 = 0xffaf;
const XK_KP_ENTER: u32 = 0xff8d;
const XK_KP_EQUAL: u32 = 0xffbd;
const XK_F1: u32 = 0xffbe;
const XK_AUDIO_LOWER_VOLUME: u32 = 0x1008ff11;
const XK_AUDIO_MUTE: u32 = 0x1008ff12;
const XK_AUDIO_RAISE_VOLUME: u32 = 0x1008ff13;
const XK_AUDIO_PLAY: u32 = 0x1008ff14;
const XK_AUDIO_STOP: u32 = 0x1008ff15;
const XK_AUDIO_PREV: u32 = 0x1008ff16;
const XK_AUDIO_NEXT: u32 = 0x1008ff17;
const XK_AUDIO_REWIND: u32 = 0x1008ff3e;
const XK_AUDIO_FORWARD: u32 = 0x1008ff97;
const XK_AUDIO_REPEAT: u32 = 0x1008ff3d;
const XK_AUDIO_RANDOM_PLAY: u32 = 0x1008ff99;
const XK_MON_BRIGHTNESS_UP: u32 = 0x1008ff02;
const XK_MON_BRIGHTNESS_DN: u32 = 0x1008ff03;
const XK_KBD_LIGHT_ON_OFF: u32 = 0x1008ff04;
const XK_KBD_BRIGHTNESS_UP: u32 = 0x1008ff05;
const XK_KBD_BRIGHTNESS_DN: u32 = 0x1008ff06;

/// Serializes pointer warps (Go's `mouseMu`).
static MOVE_LOCK: Mutex<()> = Mutex::new(());
/// Serializes keyboard operations (robotgo holds its connection mutex for the
/// whole of `KeyTap` / `Type`).
static KEY_LOCK: Mutex<()> = Mutex::new(());

/// Map a robotgo mouse button name to its X11 button number.
pub fn resolve_button(button: &str) -> u8 {
    match button {
        "right" => BTN_RIGHT,
        "center" | "middle" => BTN_MIDDLE,
        "wheelUp" => BTN_WHEEL_UP,
        "wheelDown" => BTN_WHEEL_DOWN,
        "wheelLeft" => BTN_WHEEL_LEFT,
        "wheelRight" => BTN_WHEEL_RIGHT,
        _ => BTN_LEFT,
    }
}

/// Map a robotgo key name to an X11 keysym.
pub fn key_keysym(name: &str) -> Option<u32> {
    if name.is_empty() {
        return None;
    }
    if let Some(ks) = special_keysym(name) {
        return Some(ks);
    }
    let bytes = name.as_bytes();
    // f1..f35
    if (bytes[0] == b'f' || bytes[0] == b'F')
        && name.len() <= 3
        && let Ok(n) = name[1..].parse::<u32>()
        && (1..=35).contains(&n)
    {
        return Some(XK_F1 + n - 1);
    }
    // Single rune (letters, digits, punctuation).
    let mut chars = name.chars();
    let first = chars.next()?;
    if chars.next().is_none() {
        return Some(rune_keysym(first));
    }
    None
}

fn special_keysym(name: &str) -> Option<u32> {
    Some(match name {
        "backspace" => XK_BACKSPACE,
        "delete" => XK_DELETE,
        "enter" | "return" => XK_RETURN,
        "tab" => XK_TAB,
        "esc" | "escape" => XK_ESCAPE,
        "up" => XK_UP,
        "down" => XK_DOWN,
        "right" => XK_RIGHT,
        "left" => XK_LEFT,
        "home" => XK_HOME,
        "end" => XK_END,
        "pageup" => XK_PAGE_UP,
        "pagedown" => XK_PAGE_DOWN,
        "space" => XK_SPACE,
        "capslock" | "caps" => XK_CAPS_LOCK,
        "print" | "printscreen" => XK_PRINT,
        "insert" => XK_INSERT,
        "menu" => XK_MENU,
        "scroll_lock" => XK_SCROLL_LOCK,
        "pause_break" => XK_PAUSE,
        // Modifiers.
        "cmd" | "cmdl" | "command" => XK_SUPER_L,
        "cmdr" => XK_SUPER_R,
        "alt" | "altl" => XK_ALT_L,
        "altr" => XK_ALT_R,
        "ctrl" | "ctrll" | "control" => XK_CONTROL_L,
        "ctrlr" => XK_CONTROL_R,
        "shift" | "shiftl" => XK_SHIFT_L,
        "shiftr" | "right_shift" => XK_SHIFT_R,
        // Audio / media.
        "audio_mute" => XK_AUDIO_MUTE,
        "audio_vol_down" => XK_AUDIO_LOWER_VOLUME,
        "audio_vol_up" => XK_AUDIO_RAISE_VOLUME,
        "audio_play" | "audio_pause" => XK_AUDIO_PLAY,
        "audio_stop" => XK_AUDIO_STOP,
        "audio_prev" => XK_AUDIO_PREV,
        "audio_next" => XK_AUDIO_NEXT,
        "audio_rewind" => XK_AUDIO_REWIND,
        "audio_forward" => XK_AUDIO_FORWARD,
        "audio_repeat" => XK_AUDIO_REPEAT,
        "audio_random" => XK_AUDIO_RANDOM_PLAY,
        // Brightness / backlight.
        "lights_mon_up" => XK_MON_BRIGHTNESS_UP,
        "lights_mon_down" => XK_MON_BRIGHTNESS_DN,
        "lights_kbd_toggle" => XK_KBD_LIGHT_ON_OFF,
        "lights_kbd_up" => XK_KBD_BRIGHTNESS_UP,
        "lights_kbd_down" => XK_KBD_BRIGHTNESS_DN,
        // Numpad.
        "num0" | "numpad_0" => XK_KP0,
        "num1" | "numpad_1" => XK_KP0 + 1,
        "num2" | "numpad_2" => XK_KP0 + 2,
        "num3" | "numpad_3" => XK_KP0 + 3,
        "num4" | "numpad_4" => XK_KP0 + 4,
        "num5" | "numpad_5" => XK_KP0 + 5,
        "num6" | "numpad_6" => XK_KP0 + 6,
        "num7" | "numpad_7" => XK_KP0 + 7,
        "num8" | "numpad_8" => XK_KP0 + 8,
        "num9" | "numpad_9" => XK_KP0 + 9,
        "num." => XK_KP_DECIMAL,
        "num+" => XK_KP_ADD,
        "num-" => XK_KP_SUBTRACT,
        "num*" => XK_KP_MULTIPLY,
        "num/" => XK_KP_DIVIDE,
        "num_enter" => XK_KP_ENTER,
        "num_equal" => XK_KP_EQUAL,
        "num_lock" | "numpad_lock" => XK_NUM_LOCK,
        _ => return None,
    })
}

/// Map a Unicode rune to its X11 keysym: Latin-1 maps directly, everything
/// else uses the X11 Unicode keysym range.
pub fn rune_keysym(r: char) -> u32 {
    let code = r as u32;
    if code <= 0xff { code } else { 0x0100_0000 | code }
}

/// The keyboard mapping snapshot used to resolve keysyms to keycodes.
struct Keymap {
    min_keycode: u8,
    keysyms_per_keycode: u8,
    keysyms: Vec<u32>,
    shift_keycode: Option<u8>,
    level3_keycode: Option<u8>,
    scratch_keycode: Option<u8>,
}

impl Keymap {
    /// The keycode producing `ks` and the modifier bits needed to reach it.
    /// In the XKB core-compatibility map a single-group key is laid out as
    /// `[L1 L2 L1 L2 L3 L4 L3 ...]`: columns 0/1 are the plain and Shift
    /// levels, 4/5 the AltGr and AltGr+Shift levels.
    fn keysym_to_keycode(&self, ks: u32) -> Option<(u8, u8)> {
        let per = self.keysyms_per_keycode as usize;
        if per == 0 {
            return None;
        }
        for (col, mods) in [(0usize, 0u8), (1, MOD_SHIFT), (4, MOD_LEVEL3), (5, MOD_LEVEL3 | MOD_SHIFT)] {
            if col >= per {
                break;
            }
            let mut i = 0;
            while i * per + per <= self.keysyms.len() {
                if self.keysyms[i * per + col] == ks {
                    return Some((self.min_keycode.wrapping_add(i as u8), mods));
                }
                i += 1;
            }
        }
        None
    }

    /// A keycode whose every column is NoSymbol (safe to remap temporarily
    /// for Unicode typing).
    fn find_scratch_keycode(&self) -> Option<u8> {
        let per = self.keysyms_per_keycode as usize;
        if per == 0 {
            return None;
        }
        let mut i = 0;
        while i * per + per <= self.keysyms.len() {
            if self.keysyms[i * per..i * per + per].iter().all(|&ks| ks == 0) {
                return Some(self.min_keycode.wrapping_add(i as u8));
            }
            i += 1;
        }
        None
    }

    fn mod_keycodes_for(&self, mods: u8) -> Vec<u8> {
        let mut out = Vec::new();
        if mods & MOD_LEVEL3 != 0
            && let Some(kc) = self.level3_keycode
        {
            out.push(kc);
        }
        if mods & MOD_SHIFT != 0
            && let Some(kc) = self.shift_keycode
        {
            out.push(kc);
        }
        out
    }

    fn can_reach(&self, mods: u8) -> bool {
        mods & MOD_LEVEL3 == 0 || self.level3_keycode.is_some()
    }
}

fn load_keymap(cx: &XConnection) -> Result<Keymap, X11Error> {
    let min = cx.min_keycode();
    let count = cx.max_keycode().wrapping_sub(min).wrapping_add(1);
    let reply = cx
        .conn()
        .get_keyboard_mapping(min, count)?
        .reply()
        .map_err(|e| X11Error::Input(format!("get keyboard mapping: {e}")))?;
    let mut km = Keymap {
        min_keycode: min,
        keysyms_per_keycode: reply.keysyms_per_keycode,
        keysyms: reply.keysyms,
        shift_keycode: None,
        level3_keycode: None,
        scratch_keycode: None,
    };
    if let Some((kc, _)) = km.keysym_to_keycode(XK_SHIFT_L) {
        km.shift_keycode = Some(kc);
    }
    for ks in [XK_ISO_LEVEL3_SHIFT, XK_MODE_SWITCH] {
        if let Some((kc, _)) = km.keysym_to_keycode(ks) {
            km.level3_keycode = Some(kc);
            break;
        }
    }
    km.scratch_keycode = km.find_scratch_keycode();
    Ok(km)
}

/// Send one XTEST event as a checked request and wait for the server to
/// process it.
fn fake_input(cx: &XConnection, event_type: u8, detail: u8, x: i16, y: i16) -> Result<(), X11Error> {
    let cookie = cx
        .conn()
        .xtest_fake_input(event_type, detail, 0, cx.root(), x, y, 0)
        .map_err(|e| X11Error::Input(e.to_string()))?;
    cookie.check().map_err(|e| X11Error::Input(e.to_string()))
}

fn send_button(cx: &XConnection, button: u8, press: bool) -> Result<(), X11Error> {
    let event = if press { BUTTON_PRESS_EVENT } else { BUTTON_RELEASE_EVENT };
    fake_input(cx, event, button, 0, 0)
}

fn send_keycode(cx: &XConnection, keycode: u8, press: bool) -> Result<(), X11Error> {
    let event = if press { KEY_PRESS_EVENT } else { KEY_RELEASE_EVENT };
    fake_input(cx, event, keycode, 0, 0)
}

/// XTEST motion to absolute (x, y).
fn motion(cx: &XConnection, x: i32, y: i32) -> Result<(), X11Error> {
    fake_input(cx, MOTION_NOTIFY_EVENT, 0, x as i16, y as i16)
}

// ---- Pointer ---------------------------------------------------------------------

/// The pointer's position on the root window, from the server.
pub fn pointer_position(display: &str) -> Result<(i32, i32), X11Error> {
    let cx = shared_connection(display)?;
    let reply = cx.query_pointer()?;
    Ok((i32::from(reply.root_x), i32::from(reply.root_y)))
}

/// The cursor as the X server reports it (Go's `X11CursorPosition`).
pub fn x11_cursor_position(display: &str) -> Result<Point, X11Error> {
    let (x, y) = pointer_position(display)?;
    Ok(Point::new(x, y))
}

/// Move the pointer on the root window with `WarpPointer`.
pub fn warp_pointer(display: &str, x: i32, y: i32) -> Result<(), X11Error> {
    let cx = shared_connection(display)?;
    let root = cx.root();
    cx.conn()
        .warp_pointer(0u32, root, 0, 0, 0, 0, x as i16, y as i16)?
        .check()
        .map_err(|e| X11Error::Input(e.to_string()))
}

/// Move the cursor to (x, y) and confirm it against the server; a few
/// attempts, each verified — never a click on an unconfirmed position.
pub fn move_pointer(display: &str, x: i32, y: i32) -> Result<(), X11Error> {
    let _guard = MOVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut last = String::new();
    for _attempt in 0..4 {
        let warp_err = warp_pointer(display, x, y).err().map(|e| e.to_string());
        std::thread::sleep(Duration::from_millis(15));
        match pointer_position(display) {
            Ok((cx, cy)) if (cx - x).abs() <= 1 && (cy - y).abs() <= 1 => return Ok(()),
            Ok((cx, cy)) => last = format!("pointer at ({cx},{cy}), not ({x},{y})"),
            Err(e) => last = warp_err.unwrap_or_else(|| e.to_string()),
        }
        // A warp can be refused while a button is held or a grab is active:
        // release any stuck button, then try the library's own motion.
        let _ = toggle(display, "left", "up");
        let _ = move_to(display, x, y);
        let _ = move_smooth(display, x, y);
        std::thread::sleep(Duration::from_millis(30));
    }
    Err(X11Error::Input(format!("could not move the mouse to ({x},{y}): {last}")))
}

/// Put the cursor on a point and report whether it got there.
pub fn mouse_to(display: &str, x: i32, y: i32) -> bool {
    move_pointer(display, x, y).is_ok()
}

/// Reports whether another client holds the pointer (an active grab): while
/// one does, every click goes to that client and nothing on screen reacts.
pub fn pointer_grabbed(display: &str) -> bool {
    let Ok(cx) = shared_connection(display) else { return false };
    let root = cx.root();
    let Ok(cookie) = cx.conn().grab_pointer(
        false,
        root,
        EventMask::NO_EVENT,
        GrabMode::ASYNC,
        GrabMode::ASYNC,
        0u32,
        0u32,
        x11rb::CURRENT_TIME,
    ) else {
        return false;
    };
    let Ok(reply) = cookie.reply() else { return false };
    if reply.status == GrabStatus::SUCCESS {
        let _ = cx.conn().ungrab_pointer(x11rb::CURRENT_TIME);
        return false;
    }
    true
}

/// Move the mouse to absolute position (x, y) with an XTEST motion event
/// (robotgo's `Move`).
pub fn move_to(display: &str, x: i32, y: i32) -> Result<(), X11Error> {
    let cx = shared_connection(display)?;
    motion(&cx, x, y)
}

/// Move the mouse relative to its current position.
pub fn move_relative(display: &str, dx: i32, dy: i32) -> Result<(), X11Error> {
    let (cx, cy) = pointer_position(display).unwrap_or((0, 0));
    move_to(display, cx + dx, cy + dy)
}

/// Move the mouse smoothly to (x, y) with an ease-in-out curve (robotgo's
/// `MoveSmooth`).
pub fn move_smooth(display: &str, x: i32, y: i32) -> Result<(), X11Error> {
    let cx = shared_connection(display)?;
    let (sx, sy) = pointer_position(display).unwrap_or((0, 0));
    for i in 1..=SMOOTH_STEPS {
        let t = f64::from(i) / f64::from(SMOOTH_STEPS);
        let t = if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 };
        let cx_now = sx + (f64::from(x - sx) * t) as i32;
        let cy_now = sy + (f64::from(y - sy) * t) as i32;
        motion(&cx, cx_now, cy_now)?;
        std::thread::sleep(Duration::from_millis(SMOOTH_SLEEP_MS));
    }
    Ok(())
}

/// Move the mouse smoothly relative to its current position.
pub fn move_smooth_relative(display: &str, dx: i32, dy: i32) -> Result<(), X11Error> {
    let (mx, my) = pointer_position(display).unwrap_or((0, 0));
    move_smooth(display, mx + dx, my + dy)
        .map_err(|_| X11Error::Input("robotgo: smooth move failed".to_string()))
}

/// Click a mouse button (default left). The press and the release are 10 ms
/// apart.
pub fn click(display: &str, button: &str) -> Result<(), X11Error> {
    let cx = shared_connection(display)?;
    let button = resolve_button(button);
    send_button(&cx, button, true)?;
    std::thread::sleep(Duration::from_millis(10));
    send_button(&cx, button, false)
}

/// Click a mouse button `count` times (50 ms between clicks).
pub fn multi_click(display: &str, button: &str, count: usize) -> Result<(), X11Error> {
    for i in 0..count {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(50));
        }
        click(display, button)?;
    }
    Ok(())
}

/// Press or release a mouse button: `state` is `"down"` (default) or `"up"`.
pub fn toggle(display: &str, button: &str, state: &str) -> Result<(), X11Error> {
    let cx = shared_connection(display)?;
    let button = resolve_button(button);
    send_button(&cx, button, state != "up")
}

// ---- Wheel -----------------------------------------------------------------------

/// Emit `n` press/release pairs of a scroll button.
fn wheel(cx: &XConnection, button: u8, n: i32) -> Result<(), X11Error> {
    for _ in 0..n {
        send_button(cx, button, true)?;
        send_button(cx, button, false)?;
    }
    Ok(())
}

/// Scroll the mouse (robotgo's `Scroll(x, y)`): positive `y` scrolls up and
/// negative scrolls down; positive `x` scrolls left and negative scrolls
/// right.
pub fn scroll(display: &str, x: i32, y: i32) -> Result<(), X11Error> {
    let cx = shared_connection(display)?;
    if y != 0 {
        let (btn, n) = if y < 0 { (BTN_WHEEL_DOWN, -y) } else { (BTN_WHEEL_UP, y) };
        wheel(&cx, btn, n)?;
    }
    if x != 0 {
        let (btn, n) = if x < 0 { (BTN_WHEEL_RIGHT, -x) } else { (BTN_WHEEL_LEFT, x) };
        wheel(&cx, btn, n)?;
    }
    std::thread::sleep(Duration::from_millis(10));
    Ok(())
}

/// Scroll smoothly by `to` steps: robotgo's `ScrollSmooth` repeats the scroll
/// 5 times with 100 ms between steps.
pub fn scroll_smooth(display: &str, to: i32) -> Result<(), X11Error> {
    scroll_smooth_full(display, to, 5, 100, 0)
}

/// The general form of robotgo's `ScrollSmooth(to, num, tm, tox)`.
pub fn scroll_smooth_full(display: &str, to: i32, num: u32, tm_ms: u64, tox: i32) -> Result<(), X11Error> {
    for _ in 0..num {
        scroll(display, tox, to)?;
        std::thread::sleep(Duration::from_millis(tm_ms));
    }
    Ok(())
}

// ---- Keyboard --------------------------------------------------------------------

fn press_keycodes(cx: &XConnection, kcs: &[u8]) -> Result<(), X11Error> {
    for (i, kc) in kcs.iter().enumerate() {
        if let Err(e) = send_keycode(cx, *kc, true) {
            let _ = release_keycodes(cx, &kcs[..i]);
            return Err(e);
        }
    }
    Ok(())
}

fn release_keycodes(cx: &XConnection, kcs: &[u8]) -> Result<(), X11Error> {
    let mut first_err: Option<X11Error> = None;
    for kc in kcs.iter().rev() {
        if let Err(e) = send_keycode(cx, *kc, false)
            && first_err.is_none()
        {
            first_err = Some(e);
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// Temporarily remap the spare keycode to `ks`, tap it, and restore it.
fn press_scratch(cx: &XConnection, km: &Keymap, ks: u32) -> Result<(), X11Error> {
    let Some(scratch) = km.scratch_keycode else {
        return Err(X11Error::Input("robotgo: operation not supported".to_string()));
    };
    let per = km.keysyms_per_keycode;
    let syms = vec![ks; usize::from(per)];
    cx.conn()
        .change_keyboard_mapping(1, scratch, per, &syms)?
        .check()
        .map_err(|e| X11Error::Input(e.to_string()))?;
    let _ = cx.conn().flush();

    let mut result = send_keycode(cx, scratch, true);
    if result.is_ok() {
        std::thread::sleep(KEY_DELAY);
        result = send_keycode(cx, scratch, false);
    }

    // Restore the scratch keycode to NoSymbol so we leave the map as we found it.
    let zeros = vec![0u32; usize::from(per)];
    let restore = match cx.conn().change_keyboard_mapping(1, scratch, per, &zeros) {
        Ok(cookie) => cookie.check().map_err(|e| X11Error::Input(e.to_string())),
        Err(e) => Err(X11Error::Input(e.to_string())),
    };
    let _ = cx.conn().flush();
    result?;
    restore
}

/// Press and release a keysym, holding the modifiers (Shift, AltGr) its level
/// on the layout needs.
fn press_keysym(cx: &XConnection, km: &Keymap, ks: u32) -> Result<(), X11Error> {
    if let Some((kc, mods)) = km.keysym_to_keycode(ks)
        && km.can_reach(mods)
    {
        let mut keys = km.mod_keycodes_for(mods);
        keys.push(kc);
        press_keycodes(cx, &keys)?;
        std::thread::sleep(KEY_DELAY);
        return release_keycodes(cx, &keys);
    }
    press_scratch(cx, km, ks)
}

/// Resolve modifier names ("ctrl", "shift", "alt", "cmd", ...) to keycodes.
fn mod_keycodes(km: &Keymap, mods: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for m in mods {
        if let Some(ks) = key_keysym(m)
            && let Some((kc, _)) = km.keysym_to_keycode(ks)
        {
            out.push(kc);
        }
    }
    out
}

/// Tap a key, optionally with modifiers (for example `key_tap(display, "f4",
/// &["alt"])`).
pub fn key_tap(display: &str, key: &str, mods: &[&str]) -> Result<(), X11Error> {
    let _guard = KEY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cx = shared_connection(display)?;
    let km = load_keymap(&cx)?;
    let ks = key_keysym(key)
        .ok_or_else(|| X11Error::Input(format!("robotgo: unknown key {key:?}")))?;

    let mkc = mod_keycodes(&km, mods);
    press_keycodes(&cx, &mkc)?;
    let press = press_keysym(&cx, &km, ks);
    // Release the modifiers even if the key failed, so none stays held.
    let release = release_keycodes(&cx, &mkc);
    std::thread::sleep(KEY_SLEEP);
    press?;
    release
}

/// Type a string of (possibly Unicode) characters. Every character goes
/// through the keyboard mapping; characters not on the layout are typed by
/// temporarily remapping a spare keycode.
pub fn type_str(display: &str, text: &str) -> Result<(), X11Error> {
    let _guard = KEY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cx = shared_connection(display)?;
    let km = load_keymap(&cx)?;
    for ch in text.chars() {
        press_keysym(&cx, &km, rune_keysym(ch))
            .map_err(|e| X11Error::Input(format!("type {ch:?} failed: {e}")))?;
        std::thread::sleep(KEY_SLEEP);
    }
    Ok(())
}

// ---- Drag ------------------------------------------------------------------------

/// Press at (x, y), drag in smooth steps, and release at (to_x, to_y): the
/// engine's `HostActuator.DragTo`.
pub fn drag(display: &str, x: i32, y: i32, to_x: i32, to_y: i32) -> Result<(), X11Error> {
    if !mouse_to(display, x, y) {
        return Err(X11Error::Input(format!(
            "drag from ({x},{y}) not started: the mouse could not be moved there"
        )));
    }
    toggle(display, "left", "down")?;
    let result = (|| -> Result<(), X11Error> {
        std::thread::sleep(Duration::from_millis(60));
        const STEPS: i32 = 14;
        for i in 1..=STEPS {
            let nx = x + (to_x - x) * i / STEPS;
            let ny = y + (to_y - y) * i / STEPS;
            let _ = warp_pointer(display, nx, ny);
            std::thread::sleep(Duration::from_millis(14));
        }
        std::thread::sleep(Duration::from_millis(60));
        if let Ok((cx, cy)) = pointer_position(display)
            && ((cx - to_x).abs() > 2 || (cy - to_y).abs() > 2)
        {
            return Err(X11Error::Input(format!(
                "drag did not reach ({to_x},{to_y}): the pointer is at ({cx},{cy})"
            )));
        }
        Ok(())
    })();
    let up = toggle(display, "left", "up");
    result?;
    up
}

/// Drag smoothly to (x, y) while holding a button down (robotgo's
/// `DragSmooth`): the button is released even if the move fails.
pub fn drag_smooth(display: &str, x: i32, y: i32) -> Result<(), X11Error> {
    toggle(display, "left", "down")?;
    std::thread::sleep(Duration::from_millis(50));
    let moved = move_smooth(display, x, y);
    std::thread::sleep(Duration::from_millis(50));
    let up = toggle(display, "left", "up");
    moved?;
    up
}

// ---- The input API ---------------------------------------------------------------

/// The input API the engine's actuator uses: the robotgo calls of
/// `engine.go`/`x11mouse.go` bound to one display.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Input {
    display: String,
}

impl Input {
    /// Bind the input API to a display ("" uses `$DISPLAY`).
    pub fn new(display: impl Into<String>) -> Input {
        Input { display: display.into() }
    }

    /// The display this input is bound to.
    pub fn display(&self) -> &str {
        &self.display
    }

    /// Move the mouse with an XTEST motion event (robotgo's `Move`).
    pub fn move_to(&self, x: i32, y: i32) -> Result<(), X11Error> {
        move_to(&self.display, x, y)
    }

    /// Smoothly move the mouse (robotgo's `MoveSmooth`).
    pub fn move_smooth(&self, x: i32, y: i32) -> Result<(), X11Error> {
        move_smooth(&self.display, x, y)
    }

    /// Smoothly move the mouse relative to its current position.
    pub fn move_smooth_relative(&self, dx: i32, dy: i32) -> Result<(), X11Error> {
        move_smooth_relative(&self.display, dx, dy)
    }

    /// Click a mouse button at the current pointer position.
    pub fn click(&self, button: &str) -> Result<(), X11Error> {
        click(&self.display, button)
    }

    /// Click a mouse button `count` times.
    pub fn multi_click(&self, button: &str, count: usize) -> Result<(), X11Error> {
        multi_click(&self.display, button, count)
    }

    /// Press or release a mouse button (`state`: `"down"` or `"up"`).
    pub fn toggle(&self, button: &str, state: &str) -> Result<(), X11Error> {
        toggle(&self.display, button, state)
    }

    /// Type text.
    pub fn type_str(&self, text: &str) -> Result<(), X11Error> {
        type_str(&self.display, text)
    }

    /// Tap a key with optional modifiers.
    pub fn key_tap(&self, key: &str, mods: &[&str]) -> Result<(), X11Error> {
        key_tap(&self.display, key, mods)
    }

    /// Scroll the wheel at the current pointer position.
    pub fn scroll(&self, x: i32, y: i32) -> Result<(), X11Error> {
        scroll(&self.display, x, y)
    }

    /// Scroll smoothly by `amount` notches.
    pub fn scroll_smooth(&self, amount: i32) -> Result<(), X11Error> {
        scroll_smooth(&self.display, amount)
    }

    /// Drag from (x, y) to (to_x, to_y).
    pub fn drag(&self, x: i32, y: i32, to_x: i32, to_y: i32) -> Result<(), X11Error> {
        drag(&self.display, x, y, to_x, to_y)
    }

    /// Move the cursor and confirm against the server (the actuator's
    /// `MoveTo`/`mouseTo`).
    pub fn move_to_verified(&self, x: i32, y: i32) -> Result<(), X11Error> {
        move_pointer(&self.display, x, y)
    }

    /// Move to (x, y) and click a button.
    pub fn click_at(&self, x: i32, y: i32, button: &str) -> Result<(), X11Error> {
        if !mouse_to(&self.display, x, y) {
            return Err(X11Error::Input(format!(
                "click at ({x},{y}) not sent: the mouse could not be moved there"
            )));
        }
        click(&self.display, button)
    }

    /// Move to (x, y) and double-click.
    pub fn double_click_at(&self, x: i32, y: i32) -> Result<(), X11Error> {
        if !mouse_to(&self.display, x, y) {
            return Err(X11Error::Input(format!(
                "double-click at ({x},{y}) not sent: the mouse could not be moved there"
            )));
        }
        multi_click(&self.display, "left", 2)
    }

    /// Move to (x, y) and right-click (the press and release go out back to
    /// back: Chromium's tab strip opens its context menu only on a click that
    /// is not held).
    pub fn right_click_at(&self, x: i32, y: i32) -> Result<(), X11Error> {
        if !mouse_to(&self.display, x, y) {
            return Err(X11Error::Input(format!(
                "right-click at ({x},{y}) not sent: the mouse could not be moved there"
            )));
        }
        if toggle(&self.display, "right", "down").is_err() {
            return click(&self.display, "right");
        }
        toggle(&self.display, "right", "up")
    }

    /// Move to (x, y) and turn the wheel; a negative amount scrolls down.
    pub fn scroll_at(&self, x: i32, y: i32, amount: i32) -> Result<(), X11Error> {
        if !mouse_to(&self.display, x, y) {
            return Err(X11Error::Input(format!(
                "scroll at ({x},{y}) not sent: the mouse could not be moved there"
            )));
        }
        scroll_smooth(&self.display, amount)
    }

    /// The cursor position as the server reports it.
    pub fn cursor_position(&self) -> Result<(i32, i32), X11Error> {
        pointer_position(&self.display)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_button_maps_robotgo_names() {
        assert_eq!(resolve_button("left"), 1);
        assert_eq!(resolve_button("middle"), 2);
        assert_eq!(resolve_button("center"), 2);
        assert_eq!(resolve_button("right"), 3);
        assert_eq!(resolve_button("wheelUp"), 4);
        assert_eq!(resolve_button("wheelDown"), 5);
        assert_eq!(resolve_button("wheelLeft"), 6);
        assert_eq!(resolve_button("wheelRight"), 7);
        assert_eq!(resolve_button("garbage"), 1);
    }

    #[test]
    fn key_keysym_maps_names_like_robotgo() {
        assert_eq!(key_keysym("a"), Some(u32::from(b'a')));
        assert_eq!(key_keysym("A"), Some(u32::from(b'A')));
        assert_eq!(key_keysym("enter"), Some(XK_RETURN));
        assert_eq!(key_keysym("escape"), Some(XK_ESCAPE));
        assert_eq!(key_keysym("esc"), Some(XK_ESCAPE));
        assert_eq!(key_keysym("alt"), Some(XK_ALT_L));
        assert_eq!(key_keysym("ctrl"), Some(XK_CONTROL_L));
        assert_eq!(key_keysym("f4"), Some(XK_F1 + 3));
        assert_eq!(key_keysym("F12"), Some(XK_F1 + 11));
        assert_eq!(key_keysym("f36"), None); // 36 is out of the f1..f35 range
        assert_eq!(key_keysym("nope"), None);
        assert_eq!(key_keysym(""), None);
    }

    #[test]
    fn rune_keysym_uses_unicode_range() {
        assert_eq!(rune_keysym('a'), 0x61);
        assert_eq!(rune_keysym('é'), 0xe9);
        assert_eq!(rune_keysym('世'), 0x0100_4e16);
    }
}
