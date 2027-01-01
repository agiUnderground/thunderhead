//! Port of `backend/internal/execution-engine/concept-space/v1/x11mouse.go`.
//!
//! The pointer, as the X server has it: the cursor is moved with WarpPointer
//! and read back with QueryPointer — the server's own account, not a library's
//! memory of what it meant to do. A click is sent only when the pointer is
//! where the click is meant to land; otherwise the action fails loudly instead
//! of clicking wherever the pointer happens to be (which, to the user, looks
//! like clicks without the mouse moving).
//!
//! The low-level pointer calls live in the `th-x11` crate; this module keeps
//! the engine-side wrappers, grab recovery, the popup-menu guard and the
//! cursor parking (`Runner::park_cursor`) that keeps the pointer out of the
//! probers' way between actions.

use crate::*;

use std::sync::Mutex;
use std::time::Duration;

use th_core::Point;

/// The pointer's position on the root window, from the server.
pub fn pointer_position() -> anyhow::Result<(i32, i32)> {
    th_x11::pointer_position(&th_config::display()).map_err(|e| anyhow::anyhow!("query pointer: {e}"))
}

/// Moves the pointer on the root window with `WarpPointer`.
pub fn warp_pointer(x: i32, y: i32) -> anyhow::Result<()> {
    th_x11::warp_pointer(&th_config::display(), x, y).map_err(|e| anyhow::anyhow!("{e}"))
}

/// The cursor as the X server reports it (Go's `X11CursorPosition`).
pub fn x11_cursor_position() -> anyhow::Result<Point> {
    let (x, y) = pointer_position()?;
    Ok(Point::new(x, y))
}

/// Moves the cursor to (x, y) and confirms it against the server; a few
/// attempts, each verified — never a click on an unconfirmed position (Go's
/// `movePointer`).
pub fn move_pointer(x: i32, y: i32) -> anyhow::Result<()> {
    th_x11::move_pointer(&th_config::display(), x, y).map_err(|e| anyhow::anyhow!("{e}"))
}

/// Whether another client holds the pointer (an active grab): while one does,
/// every click goes to that client and nothing on screen reacts, though the
/// pointer still moves and keys still work — a window manager left mid-move
/// by an interrupted drag is the usual holder.
pub fn pointer_grabbed() -> bool {
    th_x11::pointer_grabbed(&th_config::display())
}

/// Tries what ends a stale grab: Escape and Alt (a window manager's move or
/// resize ends on Escape), then a button release. It reports whether the
/// pointer is free afterwards.
pub fn release_pointer_grab(ctx: &Ctx, act: Option<&dyn Actuator>) -> bool {
    let Some(act) = act else {
        return !pointer_grabbed();
    };
    let _ = act.tap_key(ctx, "escape", None);
    sleep_ctx(ctx, Duration::from_millis(250));
    if !pointer_grabbed() {
        return true;
    }
    let _ = act.tap_key(ctx, "alt", None);
    sleep_ctx(ctx, Duration::from_millis(150));
    !pointer_grabbed()
}

/// Replaces the window manager with a fresh instance of itself: a grab held
/// by a stuck one dies with its connection, and every window stays (the new
/// manager adopts them). Only where the desktop's manager is known.
pub fn restart_window_manager(de: &str) {
    let cmd = match de {
        "xfce" => "xfwm4 --replace",
        "kde" => "kwin_x11 --replace",
        // gnome/mate/cinnamon: their shells are the manager — replacing them
        // is not a recovery.
        _ => return,
    };
    let host = HostActuator;
    let _ = host.run(&Ctx::background(), cmd);
}

/// Whether an override-redirect popup menu is mapped in the X window tree
/// right now (the desktop shell's launcher menu, a context menu, an open
/// submenu). Tests replace it through [`set_host_popup_menu_open_fn`].
pub fn host_popup_menu_open() -> bool {
    let f = HOST_POPUP_MENU_OPEN_OVERRIDE.lock().ok().and_then(|g| *g);
    if let Some(f) = f {
        return f();
    }
    match x11_snapshot(&th_config::display()) {
        Ok(snap) if !snap.is_empty() => !popup_menu_rects(&snap, 1 << 16, 1 << 16).is_empty(),
        _ => false,
    }
}

type PopupOpenFn = fn() -> bool;

static HOST_POPUP_MENU_OPEN_OVERRIDE: Mutex<Option<PopupOpenFn>> = Mutex::new(None);

/// Replace the popup-menu check (`host_popup_menu_open`) for tests; `None`
/// restores the real X snapshot lookup.
pub fn set_host_popup_menu_open_fn(f: Option<PopupOpenFn>) {
    let mut guard = HOST_POPUP_MENU_OPEN_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner());
    *guard = f;
}

/// The injected cursor lookup (Go's `RunnerDeps.Cursor`).
fn cursor_of(deps: &RunnerDeps) -> Option<Point> {
    deps.cursor.as_ref().and_then(|f| f())
}

impl Runner {
    /// Moves the pointer to a quiet spot of the desktop — bare, away from
    /// panels, windows and icons — where its pixels disturb no reading. The
    /// pointer goes to a thing only for the action on it, and back here
    /// after: over a workspace cell or a window button it changed what the
    /// probers saw.
    pub fn park_cursor(&mut self, ctx: &Ctx) {
        if self.deps.actuator.is_none() || ctx.is_done() {
            return;
        }
        // Only a real desktop has an X pointer to park: a fake actuator in
        // the tests has none (reading the X server then just fails to connect
        // and holds the action for nothing).
        if !self.host_actuator {
            return;
        }
        // A popup menu open in the X server must survive the pointer being
        // parked away: a shell's launcher menu (or a submenu opened by hover)
        // closes when the pointer leaves it. While one is open the pointer
        // stays where it is — the menu is what the screen is about.
        if host_popup_menu_open() {
            self.event(
                "act",
                "desktop.cursor",
                "x11.windows",
                "a popup menu is open: the pointer stays where it is (parking it away would close the menu)",
            );
            return;
        }
        // Near the thing that was acted on, when there is a quiet spot close
        // to it (a person's hand stays by what it works on); else the
        // quietest spot of the desktop.
        let (x, y) = if !self.last_acted.is_empty() {
            match self.quiet_spot_near(self.last_acted, 24, 24) {
                Some((px, py)) => (px, py),
                None => self.quiet_spot(24, 24),
            }
        } else {
            self.quiet_spot(24, 24)
        };
        if let Some(cur) = cursor_of(&self.deps)
            && (cur.x - x).abs() < 6
            && (cur.y - y).abs() < 6
        {
            return; // already parked
        }
        if !th_x11::mouse_to(&th_config::display(), x, y) {
            return;
        }
        self.parked_at = Point::new(x, y);
        let note = format!("pointer parked at ({x},{y}): a quiet spot, so it hides nothing");
        self.event("act", "desktop.cursor", "", &note);
    }

    /// Whether the pointer lies on something identified (a window, a panel
    /// item, an icon): then it is in the way of a reading.
    pub fn cursor_disturbs(&self) -> bool {
        let Some(cur) = cursor_of(&self.deps) else {
            return false;
        };
        let Some(ep) = self.ep.as_ref() else {
            return false;
        };
        if ep.on_screen.is_empty() {
            return false;
        }
        let Some(obs) = self.s.latest_frame() else {
            return false;
        };
        let pt = Rect::new(cur.x - 4, cur.y - 4, cur.x + 4, cur.y + 4);
        let limit = obs.w * obs.h / 4;
        ep.on_screen.iter().any(|inst| {
            inst.identified
                && inst.concept_id != "desktop.cursor"
                && inst.rect.area() < limit
                && inst.rect.overlaps(&pt)
        })
    }

    /// Finds a quiet spot (uniform pixels, nothing identified) for a box of
    /// w×h as near a thing as possible: rings around the thing's rect, the
    /// nearest first. Returns the centre of the spot (Go's `quietSpotNear`).
    pub fn quiet_spot_near(&self, t: Rect, w: i32, h: i32) -> Option<(i32, i32)> {
        let obs = self.s.latest_frame()?;
        let px = Pixels::new(obs.clone(), "cursor");
        let chrome = browser_chrome_areas(&obs, self.s.graph());
        let quiet = |x: i32, y: i32| -> bool {
            if x < 2 || y < 2 || x + w + 2 >= obs.w || y + h + 2 >= obs.h {
                return false;
            }
            // Never on the browser's own toolbar or tab strip: a toolbar icon
            // opens the browser's menus and notices on a hover alone (a
            // pointer resting on Chromium's Lens icon opens its image-search
            // notice over the page).
            let spot = Rect::new(x, y, x + w, y + h);
            for c in &chrome {
                if c.overlaps(&spot) {
                    return false;
                }
            }
            let c0 = px.at(x + w / 2, y + h / 2);
            // Every pixel, not every fourth: a glyph's stroke is one or two
            // pixels wide (the pointer parked on a key's 5 hid the 5).
            for yy in y..y + h {
                for xx in x..x + w {
                    if dist(px.at(xx, yy), c0) > 10 {
                        return false;
                    }
                }
            }
            // Nothing named lies there — a glyph, a key, a button, an icon —
            // whether or not the on-screen list was built for this runner.
            let box_ = Rect::new(x, y, x + w, y + h);
            let on_screen: &[std::sync::Arc<Instance>] = match &self.ep {
                Some(ep) => &ep.on_screen,
                None => &[],
            };
            for inst in on_screen {
                if inst.identified
                    && inst.rect.area() < obs.w * obs.h / 16
                    && inst.rect.overlaps(&box_)
                {
                    return false;
                }
            }
            for e in obs.all_evidence() {
                if e.conf >= 0.3
                    && !e.detail_bool("inferred")
                    && e.rect.w() < obs.w / 4
                    && e.rect.h() < obs.h / 4
                    && e.concept_id.starts_with("symbol.")
                    && e.rect.overlaps(&box_)
                {
                    return false;
                }
            }
            true
        };
        let (cx, cy) = t.center();
        let mut ring = 24;
        while ring <= 260 {
            for a in 0..16 {
                let angle = (a as f64) * std::f64::consts::PI / 8.0;
                let x = cx + ((ring + t.w() / 2) as f64 * angle.cos()) as i32 - w / 2;
                let y = cy + ((ring + t.h() / 2) as f64 * angle.sin()) as i32 - h / 2;
                if quiet(x, y) {
                    return Some((x + w / 2, y + h / 2));
                }
            }
            ring += 24;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_menu_open_seam_can_be_replaced() {
        fn yes() -> bool {
            true
        }
        fn no() -> bool {
            false
        }
        set_host_popup_menu_open_fn(Some(yes));
        assert!(host_popup_menu_open());
        set_host_popup_menu_open_fn(Some(no));
        assert!(!host_popup_menu_open());
        set_host_popup_menu_open_fn(None);
    }

    #[test]
    fn release_pointer_grab_without_actuator_reports_the_pointer_state() {
        let free = release_pointer_grab(&Ctx::background(), None);
        assert_eq!(free, !pointer_grabbed());
    }

    #[test]
    fn restart_window_manager_ignores_unknown_desktops() {
        // Known desktops only where a manager exists; the shell-based ones
        // and unknown names do nothing (no process is spawned).
        restart_window_manager("gnome");
        restart_window_manager("mate");
        restart_window_manager("cinnamon");
        restart_window_manager("");
        restart_window_manager("unknown");
    }

    /// Needs a live X server (`cargo test -- --ignored` on a desktop).
    #[test]
    #[ignore = "needs a live X server"]
    fn cursor_live_x11() {
        let p = x11_cursor_position().expect("cursor position");
        assert!(p.x >= 0 && p.y >= 0);
        let (x, y) = pointer_position().expect("pointer position");
        assert_eq!((p.x, p.y), (x, y));
    }
}
