//! Key hold/release and delayed typing for the X11 actuator.
//!
//! `th_x11`'s input layer covers taps, typing and the pointer; the Go action
//! executor additionally calls `robotgo.KeyDown`/`KeyUp` (holding a key) and
//! `robotgo.TypeStrDelay` (a pause after each typed character). Those are
//! built here on `th_x11`'s shared connection and public `key_keysym` map so
//! they use the same XTEST path and key naming as the rest of the backend.

use std::sync::Arc;
use std::time::Duration;

use th_x11::{X11Error, XConnection, key_keysym, shared_connection};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as XprotoExt, KEY_PRESS_EVENT, KEY_RELEASE_EVENT};
use x11rb::protocol::xtest::ConnectionExt as XtestExt;

/// `XK_Shift_L`.
const XK_SHIFT_L: u32 = 0xffe1;
/// `XK_ISO_Level3_Shift` / `XK_Mode_switch` (AltGr).
const XK_ISO_LEVEL3_SHIFT: u32 = 0xfe03;
const XK_MODE_SWITCH: u32 = 0xff7e;
/// robotgo's key press/release delay.
const KEY_DELAY: Duration = Duration::from_millis(5);
/// robotgo's `KeySleep` (the pause after a typed character when the caller
/// asks for no delay at all).
const KEY_SLEEP: Duration = Duration::from_millis(10);

const MOD_SHIFT: u8 = 1;
const MOD_LEVEL3: u8 = 2;

/// The subset of the X keyboard mapping needed to hold and release keys.
struct Keymap {
    min_keycode: u8,
    per_keycode: usize,
    keysyms: Vec<u32>,
}

impl Keymap {
    /// The keycode producing `ks` and the modifier bits needed to reach it.
    /// In the XKB core-compatibility map a single-group key is laid out as
    /// `[L1 L2 L1 L2 L3 L4 L3 ...]`: columns 0/1 are the plain and Shift
    /// levels, 4/5 the AltGr and AltGr+Shift levels.
    fn keycode_for(&self, ks: u32) -> Option<(u8, u8)> {
        let per = self.per_keycode;
        if per == 0 {
            return None;
        }
        for (col, mods) in [
            (0usize, 0u8),
            (1, MOD_SHIFT),
            (4, MOD_LEVEL3),
            (5, MOD_LEVEL3 | MOD_SHIFT),
        ] {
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

    fn shift_keycode(&self) -> Option<u8> {
        self.keycode_for(XK_SHIFT_L).map(|(kc, _)| kc)
    }

    fn level3_keycode(&self) -> Option<u8> {
        self.keycode_for(XK_ISO_LEVEL3_SHIFT)
            .or_else(|| self.keycode_for(XK_MODE_SWITCH))
            .map(|(kc, _)| kc)
    }

    /// The modifier keycodes the requested modifiers need, in press order.
    fn mod_keycodes_for(&self, mods: u8) -> Vec<u8> {
        let mut out = Vec::new();
        if mods & MOD_LEVEL3 != 0
            && let Some(kc) = self.level3_keycode()
        {
            out.push(kc);
        }
        if mods & MOD_SHIFT != 0
            && let Some(kc) = self.shift_keycode()
        {
            out.push(kc);
        }
        out
    }

    fn can_reach(&self, mods: u8) -> bool {
        mods & MOD_LEVEL3 == 0 || self.level3_keycode().is_some()
    }
}

fn load_keymap(display: &str) -> Result<(Arc<XConnection>, Keymap), X11Error> {
    let cx = shared_connection(display)?;
    let min = cx.min_keycode();
    let count = cx.max_keycode().wrapping_sub(min).wrapping_add(1);
    let reply = cx
        .conn()
        .get_keyboard_mapping(min, count)
        .map_err(|e| X11Error::Input(e.to_string()))?
        .reply()
        .map_err(|e| X11Error::Input(e.to_string()))?;
    let km = Keymap {
        min_keycode: min,
        per_keycode: usize::from(reply.keysyms_per_keycode),
        keysyms: reply.keysyms,
    };
    Ok((cx, km))
}

fn fake_key(cx: &XConnection, keycode: u8, press: bool) -> Result<(), X11Error> {
    let event = if press { KEY_PRESS_EVENT } else { KEY_RELEASE_EVENT };
    cx.conn()
        .xtest_fake_input(event, keycode, 0, cx.root(), 0, 0, 0)
        .map_err(|e| X11Error::Input(e.to_string()))?
        .check()
        .map_err(|e| X11Error::Input(e.to_string()))
}

/// The keycodes [`x11_key_down`]/[`x11_key_up`] press and release for `ks`:
/// the modifier keycodes its level on the layout needs, then its own keycode.
fn hold_keycodes(km: &Keymap, ks: u32) -> Result<Vec<u8>, X11Error> {
    let Some((kc, mods)) = km.keycode_for(ks) else {
        return Err(X11Error::Input(format!(
            "robotgo: key {ks:#x} is not on the keyboard layout"
        )));
    };
    if !km.can_reach(mods) {
        return Err(X11Error::Input("robotgo: operation not supported".to_string()));
    }
    let mut keys = km.mod_keycodes_for(mods);
    keys.push(kc);
    Ok(keys)
}

fn resolve_key(key: &str) -> Result<u32, X11Error> {
    key_keysym(key).ok_or_else(|| X11Error::Input(format!("robotgo: unknown key {key:?}")))
}

/// Holds a key down without releasing it (robotgo's `KeyDown`): the modifiers
/// of the key's layout level are held too. Release it with [`x11_key_up`].
pub(crate) fn x11_key_down(display: &str, key: &str) -> Result<(), X11Error> {
    let ks = resolve_key(key)?;
    let (cx, km) = load_keymap(display)?;
    let keys = hold_keycodes(&km, ks)?;
    for (i, kc) in keys.iter().enumerate() {
        if let Err(e) = fake_key(&cx, *kc, true) {
            // Release whatever was already held so no modifier stays stuck.
            for prev in keys[..i].iter().rev() {
                let _ = fake_key(&cx, *prev, false);
            }
            return Err(e);
        }
    }
    std::thread::sleep(KEY_DELAY);
    Ok(())
}

/// Releases a key held with [`x11_key_down`] (robotgo's `KeyUp`).
pub(crate) fn x11_key_up(display: &str, key: &str) -> Result<(), X11Error> {
    let ks = resolve_key(key)?;
    let (cx, km) = load_keymap(display)?;
    let keys = hold_keycodes(&km, ks)?;
    let mut first_err: Option<X11Error> = None;
    for kc in keys.iter().rev() {
        if let Err(e) = fake_key(&cx, *kc, false)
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

/// Types `text` one character at a time, pausing `delay_ms` after each one
/// (robotgo's `TypeStrDelay(text, delayMs)`). With no delay the whole string
/// is typed through `th_x11::type_str` (which pauses 10 ms per character).
pub(crate) fn x11_type_str_delay(display: &str, text: &str, delay_ms: u64) -> Result<(), X11Error> {
    if delay_ms == 0 {
        return th_x11::type_str(display, text);
    }
    let pause = Duration::from_millis(delay_ms.max(KEY_SLEEP.as_millis() as u64));
    for ch in text.chars() {
        let mut buf = [0u8; 4];
        th_x11::type_str(display, ch.encode_utf8(&mut buf))?;
        std::thread::sleep(pause);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synthetic 2-column map: keycode 10 = 'a'/'A', 11 = shift, 12 = altgr
    /// (+ col 4 'é'), 13 = 'b'/'B'.
    fn test_keymap() -> Keymap {
        let per = 4usize;
        let mut keysyms = vec![0u32; per * 6];
        let mut set = |keycode_index: usize, col: usize, ks: u32| {
            keysyms[keycode_index * per + col] = ks;
        };
        set(0, 0, u32::from('a'));
        set(0, 1, u32::from('A'));
        set(1, 0, XK_SHIFT_L);
        set(2, 0, XK_ISO_LEVEL3_SHIFT);
        set(2, 4, 0xe9); // é at AltGr level
        set(3, 0, u32::from('b'));
        set(3, 1, u32::from('B'));
        Keymap { min_keycode: 10, per_keycode: per, keysyms }
    }

    #[test]
    fn keycode_for_finds_plain_shift_and_level3() {
        let km = test_keymap();
        assert_eq!(km.keycode_for(u32::from('a')), Some((10, 0)));
        assert_eq!(km.keycode_for(u32::from('A')), Some((10, MOD_SHIFT)));
        assert_eq!(km.keycode_for(u32::from('b')), Some((13, 0)));
        assert_eq!(km.keycode_for(0xe9), Some((12, MOD_LEVEL3)));
        assert_eq!(km.keycode_for(0x1234), None);
    }

    #[test]
    fn hold_keycodes_include_modifiers() {
        let km = test_keymap();
        // Plain key: just its keycode.
        assert_eq!(hold_keycodes(&km, u32::from('a')).unwrap(), vec![10]);
        // Upper case: shift keycode (11) then the key.
        assert_eq!(hold_keycodes(&km, u32::from('A')).unwrap(), vec![11, 10]);
        // AltGr level: level3 keycode (12) then the key.
        assert_eq!(hold_keycodes(&km, 0xe9).unwrap(), vec![12, 12]);
        // Unknown key is a typed error.
        let err = hold_keycodes(&km, 0x9999).unwrap_err();
        assert!(matches!(err, X11Error::Input(_)));
    }

    #[test]
    fn resolve_key_uses_the_robotgo_names() {
        assert_eq!(resolve_key("enter").unwrap(), th_x11::key_keysym("enter").unwrap());
        assert!(resolve_key("definitely-not-a-key").is_err());
    }
}
