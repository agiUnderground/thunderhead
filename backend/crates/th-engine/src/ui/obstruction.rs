//! Port of `backend/internal/execution-engine/concept-space/v1/obstruction.go`.
//!
//! Investigating a failed action: an obstruction on the screen. A
//! high-confidence way can fail for a reason that has nothing to do with the
//! window itself: something on the screen stands in the way. An open context
//! menu (or any popup menu) grabs the pointer and the keyboard, so a click on
//! the window's close button only dismisses the menu — the close button never
//! sees the click, and even Alt+F4 goes to the menu. A person who sees the
//! close button "not work" looks at the screen, notices the menu that is still
//! open, gets rid of it, and presses the button again:
//!
//! ```text
//! hypothesis (the action should have worked) -> investigate the screen for
//! an unusual thing (an open menu/popup/dialog over the window) -> act on it
//! (dismiss it, verify it is gone) -> try again on the clean screen.
//! ```
//!
//! The loop is kept here so any action path can reuse it: a close, a click, a
//! drag — anything that failed although its way is a confident one.

use crate::*;
use std::collections::HashSet;
use std::time::Duration;

/// Something on the screen that stands between an action and the window it
/// aims at: `kind` is `"menu"`, `"popup"` or `"dialog"`.
#[derive(Clone, Debug, Default)]
pub struct ScreenObstruction {
    pub kind: String,
    pub concept: String,
    pub rect: Rect,
    pub note: String,
}

impl Runner {
    /// Investigates a frame for things that would swallow an action aimed at a
    /// window at `target`: an open menu or popup anywhere on screen (a menu
    /// grabs pointer and keyboard, so it takes clicks meant for the window's
    /// buttons), the window manager's popup windows, and a dialog lying over
    /// the window. `exclude_id` is the window itself (0 when unknown).
    ///
    /// Go: `screenObstructions`.
    pub fn screen_obstructions(
        &self,
        obs: &Observation,
        target: Rect,
        exclude_id: u32,
    ) -> Vec<ScreenObstruction> {
        let mut out: Vec<ScreenObstruction> = Vec::new();
        let mut seen: HashSet<Rect> = HashSet::new();
        let mut add = |o: ScreenObstruction| {
            if o.rect.is_empty() || seen.contains(&o.rect) {
                return;
            }
            seen.insert(o.rect);
            out.push(o);
        };
        // The frame's own open menus and popups: the pixels' menu evidence and
        // the layer model (context menus, dropdowns, panel popups).
        for m in menu_rects_of(obs) {
            add(ScreenObstruction {
                kind: "menu".into(),
                concept: C_MENU.into(),
                rect: m,
                note: format!(
                    "an open menu at ({},{}) {}x{} grabs the pointer and the keyboard",
                    m.x0,
                    m.y0,
                    m.w(),
                    m.h()
                ),
            });
        }
        // A context menu or popup the layer model knows by its kind.
        let lm = obs.layers();
        for l in &lm.layers {
            if l.kind == LAYER_MENU
                || l.kind == LAYER_CONTEXT_MENU
                || l.kind == LAYER_WINDOW_MENU
                || l.kind == LAYER_POPUP
            {
                add(ScreenObstruction {
                    kind: "menu".into(),
                    concept: C_MENU.into(),
                    rect: l.rect,
                    note: format!(
                        "an open {} at ({},{}) {}x{} grabs the pointer and the keyboard",
                        l.kind,
                        l.rect.x0,
                        l.rect.y0,
                        l.rect.w(),
                        l.rect.h()
                    ),
                });
            }
        }
        // Popup windows the window manager lists (a panel's calendar, a
        // tooltip-like surface): a popup is override-redirect or typed popup,
        // utility, menu, combo — never an application window, a panel or the
        // desktop.
        for w in x11_windows_of(obs) {
            if w.id == exclude_id || w.minimized || w.app() || !popup_like_window(&w) {
                continue;
            }
            add(ScreenObstruction {
                kind: "popup".into(),
                concept: "desktop.popup".into(),
                rect: w.rect(),
                note: format!("a popup window {:?} at ({},{}) is open", w.title, w.x, w.y),
            });
        }
        // A dialog lying over the window (not the window's own
        // close-confirmation dialog: that one is answered by its positive
        // button, not dismissed).
        for w in x11_windows_of(obs) {
            if w.id == exclude_id || !w.app() || w.minimized || !confirm_dialog_window(&w) {
                continue;
            }
            let rct = w.rect();
            if rct.overlaps(&target) {
                add(ScreenObstruction {
                    kind: "dialog".into(),
                    concept: "desktop.dialog".into(),
                    rect: rct,
                    note: format!(
                        "a dialog {:?} lies over the window at ({},{})",
                        w.title, rct.x0, rct.y0
                    ),
                });
            }
        }
        out
    }
}

/// A point to click to dismiss an open menu: a point inside the target window
/// (a person clicks back on the window the menu is over) that lies outside
/// the menu; the window's header first, where no control is normally hit. When
/// the window is covered by the menu, a point of the bare screen outside it is
/// used. `None` when no such point exists.
///
/// Go: `obstructionClickPoint`.
pub fn obstruction_click_point(obs: &Observation, menu: Rect, target: Rect) -> Option<Point> {
    let screen = Rect::new(0, 0, obs.w, obs.h);
    let try_in = |r: Rect| -> Option<Point> {
        let r = r.intersection(&screen);
        if r.w() < 8 || r.h() < 8 {
            return None;
        }
        // A handful of points of the target: the header's left part (away
        // from its buttons), then the middle, then corners.
        let (cx, cy) = r.center();
        let pts = [
            Point::new(
                r.x0 + (r.w() / 5).min(120),
                r.y0 + 14.min((r.h() / 10).max(4)),
            ),
            Point::new(r.x0 + r.w() / 2, r.y0 + 14.min((r.h() / 10).max(4))),
            Point::new(cx, cy),
            Point::new(r.x0 + 12, r.y0 + 12),
            Point::new(r.x1 - 12, r.y0 + 12),
            Point::new(r.x0 + 12, r.y1 - 12),
        ];
        for p in pts {
            if !menu.contains_point(p.x, p.y) {
                return Some(p);
            }
        }
        None
    };
    if let Some(p) = try_in(target) {
        return Some(p);
    }
    // The target is under the menu: a point of the desktop outside every
    // window and the menu.
    let ws = x11_windows_of(obs);
    let covered = |p: Point| -> bool {
        if menu.contains_point(p.x, p.y) || target.contains_point(p.x, p.y) {
            return true;
        }
        for w in &ws {
            if w.minimized || w.width <= 0 || w.height <= 0 {
                continue;
            }
            if w.rect().contains_point(p.x, p.y) {
                return true;
            }
        }
        false
    };
    let mut y = screen.y0 + 40;
    while y < screen.y1 - 20 {
        let mut x = screen.x0 + 40;
        while x < screen.x1 - 20 {
            let p = Point::new(x, y);
            if !covered(p) {
                return Some(p);
            }
            x += 40;
        }
        y += 40;
    }
    None
}

impl Runner {
    /// Gets rid of an obstruction the way a person does and verifies it is
    /// gone: an open menu/popup is clicked away (a click outside it — on the
    /// window it is over — dismisses it; the click is swallowed by the menu
    /// and does not reach the window's controls), Escape is tried when the
    /// click did not, and the frame is read again to confirm. A dialog is not
    /// dismissed here (its own close button would cancel what it asks): it is
    /// answered by the caller. It returns whether the obstruction is gone and
    /// a note for the report.
    ///
    /// Go: `dismissObstruction`.
    pub fn dismiss_obstruction(
        &mut self,
        ctx: &Ctx,
        ob: &ScreenObstruction,
        target: Rect,
    ) -> (bool, String) {
        let Some(act) = self.deps.actuator.clone() else {
            return (false, String::new());
        };
        if ctx.is_done() {
            return (false, String::new());
        }
        if ob.kind == "dialog" {
            return (
                false,
                format!("the {} is still open over the window", ob.kind),
            );
        }
        let obs = self.s.latest_frame();
        let pt = obs
            .as_ref()
            .and_then(|o| obstruction_click_point(o, ob.rect, target))
            .unwrap_or_else(|| Point::new((ob.rect.x0 - 30).max(4), (ob.rect.y0 - 30).max(4)));
        self.event(
            "act",
            &ob.concept,
            "",
            &format!(
                "dismiss the obstruction: click at ({},{}), outside the menu at ({},{}) {}x{}",
                pt.x,
                pt.y,
                ob.rect.x0,
                ob.rect.y0,
                ob.rect.w(),
                ob.rect.h()
            ),
        );
        let _ = act.click(ctx, pt.x, pt.y);
        sleep_ctx(ctx, Duration::from_millis(180));
        // Whether the menu is gone from a fresh frame.
        let gone = |r: &mut Runner| -> bool {
            let Some(o) = r.observe(ctx, true) else {
                return false;
            };
            for s in r.screen_obstructions(&o, target, 0) {
                if s.kind == "menu" && s.rect.iou(&ob.rect) >= 0.4 {
                    return false;
                }
            }
            true
        };
        if gone(self) {
            return (
                true,
                format!(
                    "an open menu at ({},{}) was blocking the window: dismissed it (click at ({},{})) and the screen is clean again",
                    ob.rect.x0, ob.rect.y0, pt.x, pt.y
                ),
            );
        }
        // The click did not dismiss it: the graph's own way of closing a menu
        // (Escape) is tried, then the frame is checked once more.
        self.event(
            "act",
            C_MENU,
            "",
            "the click did not dismiss the menu: Escape is pressed",
        );
        let _ = act.tap_key(ctx, "escape", None);
        sleep_ctx(ctx, Duration::from_millis(200));
        if gone(self) {
            return (
                true,
                format!(
                    "an open menu at ({},{}) was blocking the window: dismissed it (Escape) and the screen is clean again",
                    ob.rect.x0, ob.rect.y0
                ),
            );
        }
        (
            false,
            format!(
                "an open menu at ({},{}) could not be dismissed",
                ob.rect.x0, ob.rect.y0
            ),
        )
    }

    /// The reusable hypothesis -> investigate -> act -> retry step of a failed
    /// action on a window: the action did not take although its way is a
    /// confident one, so the screen is investigated for something unusual
    /// standing in the way (an open menu or popup grabbing the input, a dialog
    /// over the window). What can be dismissed is dismissed and verified gone;
    /// the caller then tries the action again on the clean frame.
    ///
    /// It returns true when something was found and cleared (the caller
    /// should retry), with the notes for the report. When nothing stood in the
    /// way (or it could not be cleared) it returns false.
    ///
    /// Go: `clearWindowObstructions`.
    pub fn clear_window_obstructions(
        &mut self,
        ctx: &Ctx,
        target: Rect,
        exclude_id: u32,
        why: &str,
    ) -> (bool, String) {
        if self.deps.actuator.is_none() || ctx.is_done() {
            return (false, String::new());
        }
        let Some(obs) = self.observe(ctx, true) else {
            return (false, String::new());
        };
        let obs_list = self.screen_obstructions(&obs, target, exclude_id);
        if obs_list.is_empty() {
            return (false, String::new());
        }
        // Hypothesis: the failure is not the way (a high-confidence one) but
        // something on the screen. Investigate it and say what was found.
        self.event(
            "judge",
            C_WINDOW,
            "",
            &format!(
                "{} although the way is a confident one: investigating the screen — {}; hypothesis: it swallows the action, so it is dismissed and the action is tried again",
                why, obs_list[0].note
            ),
        );
        let mut cleared = 0;
        let mut notes: Vec<String> = Vec::new();
        for ob in &obs_list {
            if ob.kind == "dialog" {
                notes.push(ob.note.clone());
                continue;
            }
            let (ok, note) = self.dismiss_obstruction(ctx, ob, target);
            if !note.is_empty() {
                notes.push(note);
            }
            if ok {
                cleared += 1;
            }
        }
        if cleared == 0 {
            return (false, notes.join("; "));
        }
        self.event(
            "recover",
            C_WINDOW,
            "",
            "the obstruction is gone: the action is tried again on the clean screen",
        );
        (true, notes.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A point to click to dismiss an open menu is inside the target window
    /// and outside the menu; when the whole target is under the menu a point of
    /// the bare desktop is used.
    ///
    /// Go: `obstructionClickPoint` (obstruction.go).
    #[test]
    fn obstruction_click_point_lands_on_the_window_outside_the_menu() {
        let obs = Observation::new_with_pix(0, None, None, Vec::new(), 1920, 1080, false);
        let target = Rect::new(200, 100, 800, 700);
        let menu = Rect::new(100, 80, 500, 500);
        let p = obstruction_click_point(&obs, menu, target).expect("a click point");
        assert!(
            target.contains_point(p.x, p.y),
            "the click point {p:?} is not on the window"
        );
        assert!(
            !menu.contains_point(p.x, p.y),
            "the click point {p:?} lies in the menu"
        );

        // The whole target under the menu: a point of the screen outside both.
        let full_menu = Rect::new(0, 0, 1920, 1080);
        assert!(
            obstruction_click_point(&obs, full_menu, target).is_none() || {
                let p = obstruction_click_point(&obs, full_menu, target).unwrap();
                !full_menu.contains_point(p.x, p.y)
            }
        );
        let big_menu = Rect::new(100, 80, 900, 800);
        let p = obstruction_click_point(&obs, big_menu, target).expect("a desktop point");
        assert!(
            !big_menu.contains_point(p.x, p.y) && !target.contains_point(p.x, p.y),
            "the desktop point {p:?} is covered"
        );
    }

    /// The obstruction kinds and notes of a frame: an open menu surface and a
    /// dialog over the window are reported; the window itself is not.
    ///
    /// Go: `screenObstructions` (obstruction.go).
    #[test]
    fn screen_obstructions_reports_menus_and_dialogs() {
        let obs = Observation::new_with_pix(0, None, None, Vec::new(), 1920, 1080, false);
        let mut m = Evidence::new(C_MENU, "pixel.menu", 0.8, Rect::new(300, 200, 500, 400));
        m.set_detail("static", true);
        obs.add(m);
        let s = Runner::new(RunnerDeps {
            space: Some(Space::new_space(None, "", Config::default()).expect("seeded space")),
            ..Default::default()
        });
        let obss = s.screen_obstructions(&obs, Rect::new(200, 100, 800, 700), 0);
        assert_eq!(obss.len(), 1, "one obstruction, got {obss:?}");
        assert_eq!(obss[0].kind, "menu");
        assert_eq!(obss[0].concept, C_MENU);
        // The whole screen is not a menu (Go's `menuRectsOf` guard). (The
        // layer model still builds a menu layer from the evidence, as Go's
        // does, so `screenObstructions` itself reports it.)
        let obs2 = Observation::new_with_pix(0, None, None, Vec::new(), 1920, 1080, false);
        obs2.add(Evidence::new(
            C_MENU,
            "pixel.menu",
            0.8,
            Rect::new(0, 0, 1920, 1080),
        ));
        assert!(
            menu_rects_of(&obs2).is_empty(),
            "the whole screen is not a menu"
        );
        // A frame with no menu evidence and no windows has nothing obstructing.
        let obs3 = Observation::new_with_pix(0, None, None, Vec::new(), 1920, 1080, false);
        assert!(
            s.screen_obstructions(&obs3, Rect::new(200, 100, 800, 700), 0)
                .is_empty()
        );
    }
}

/// Go: `r4c_fixes_test.go` — a failed close investigates an obstruction and
/// retries; `screenObstructions`/`dismissObstruction` on a frame with an open
/// menu.
#[cfg(test)]
mod menu_obstruction_tests {
    use super::*;
    use crate::test_support::{
        CloseWin, DesktopActuator, FakeDesktop, FakeReporter, new_test_space,
    };
    use serde_json::{Value, json};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    /// A desktop with a context menu open over a calculator: while the menu is
    /// open a click only dismisses it (the menu grabs the pointer), so the
    /// close button never sees the click. Once the menu is dismissed the close
    /// works (Go: `menuDesktop`).
    struct MenuDesktop {
        d: Arc<FakeDesktop>,
        menu: Rect,
        open: Arc<AtomicBool>,
    }

    impl MenuDesktop {
        fn new(d: Arc<FakeDesktop>, menu: Rect) -> Arc<MenuDesktop> {
            Arc::new(MenuDesktop {
                d,
                menu,
                open: Arc::new(AtomicBool::new(true)),
            })
        }
        fn is_open(&self) -> bool {
            self.open.load(Ordering::SeqCst)
        }
        fn screen(&self) -> Frame {
            let mut img = (*self.d.screen()).clone();
            if self.is_open() {
                for y in self.menu.y0..self.menu.y1 {
                    for x in self.menu.x0..self.menu.x1 {
                        img.set(x, y, [250, 250, 250, 255]);
                    }
                }
            }
            img
        }
        fn windows_json(&self) -> String {
            let raw = self.d.windows_json();
            if !self.is_open() {
                return raw;
            }
            let mut doc: Value =
                serde_json::from_str(&raw).unwrap_or_else(|_| json!({"windows": []}));
            if let Some(wins) = doc.get_mut("windows").and_then(|w| w.as_array_mut()) {
                wins.push(json!({
                    "id": 99, "title": "Show menu bar", "class": "", "instance": "", "visible": true,
                    "state": [], "windowType": "POPUP", "overrideRedirect": true,
                    "position": {"x": self.menu.x0, "y": self.menu.y0},
                    "size": {"width": self.menu.w(), "height": self.menu.h()},
                }));
            }
            doc.to_string()
        }
    }

    struct MenuActuator {
        inner: Arc<DesktopActuator>,
        m: Arc<MenuDesktop>,
    }

    impl Actuator for MenuActuator {
        fn click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
            if self.m.is_open() {
                // The open menu grabs the pointer: the click dismisses the
                // menu and never reaches the window's controls.
                self.m.open.store(false, Ordering::SeqCst);
                return Ok(());
            }
            self.inner.click(ctx, x, y)
        }
        fn double_click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
            self.inner.double_click(ctx, x, y)
        }
        fn right_click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
            self.inner.right_click(ctx, x, y)
        }
        fn move_to(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
            self.inner.move_to(ctx, x, y)
        }
        fn type_text(&self, ctx: &Ctx, text: &str) -> anyhow::Result<()> {
            self.inner.type_text(ctx, text)
        }
        fn tap_key(&self, ctx: &Ctx, key: &str, mods: Option<&[String]>) -> anyhow::Result<()> {
            self.inner.tap_key(ctx, key, mods)
        }
        fn scroll(&self, ctx: &Ctx, x: i32, y: i32, amount: i32) -> anyhow::Result<()> {
            self.inner.scroll(ctx, x, y, amount)
        }
        fn drag_to(&self, ctx: &Ctx, x: i32, y: i32, to_x: i32, to_y: i32) -> anyhow::Result<()> {
            self.inner.drag_to(ctx, x, y, to_x, to_y)
        }
        fn run(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
            self.inner.run(ctx, command)
        }
        fn run_sync(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
            self.inner.run_sync(ctx, command)
        }
    }

    fn calc_desktop(calc: Rect) -> Arc<FakeDesktop> {
        FakeDesktop::new(vec![CloseWin {
            id: 1,
            title: "galculator".into(),
            class: "Galculator".into(),
            instance: "galculator".into(),
            rect: calc,
            ..Default::default()
        }])
    }

    /// Go: `TestCloseWindowDismissesOpenContextMenuAndRetries`.
    #[test]
    fn close_window_dismisses_open_context_menu_and_retries() {
        let calc = Rect::new(700, 300, 1100, 700);
        let d = calc_desktop(calc);
        let m = MenuDesktop::new(d.clone(), Rect::new(850, 480, 1050, 520));
        let act = Arc::new(MenuActuator {
            inner: DesktopActuator::new(d.clone()),
            m: m.clone(),
        });
        let s = new_test_space();
        let rep = FakeReporter::new();
        let m_cap = m.clone();
        let m_win = m.clone();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "close-menu".into(),
            request: "close the calculator".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(Arc::new(move |_ctx: &Ctx| Ok(Arc::new(m_cap.screen())))),
            windows: Some(Arc::new(move |_ctx: &Ctx| Ok(m_win.windows_json()))),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(60),
            ..Default::default()
        });
        let _ = r.run(&Ctx::background());
        assert!(
            !m.is_open(),
            "the context menu was never dismissed (clicks {})",
            act.inner.clicks().len()
        );
        assert!(
            !d.has(1),
            "the calculator was not closed after the menu was dismissed (detail {:?})",
            rep.detail()
        );
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?}), want completed",
            rep.status(),
            rep.detail()
        );
        let saw_judge = r
            .episode()
            .timeline
            .iter()
            .any(|ev| ev.note.contains("investigating the screen"));
        assert!(
            saw_judge,
            "the engine did not say it investigated the obstruction: {:?}",
            r.episode().timeline
        );
    }

    /// Go: `TestDismissObstructionClicksOutsideTheMenu`.
    #[test]
    fn dismiss_obstruction_clicks_outside_the_menu() {
        let calc = Rect::new(700, 300, 1100, 700);
        let d = calc_desktop(calc);
        let m = MenuDesktop::new(d.clone(), Rect::new(850, 480, 1050, 520));
        let act = Arc::new(MenuActuator {
            inner: DesktopActuator::new(d.clone()),
            m: m.clone(),
        });
        let s = new_test_space();
        let m_cap = m.clone();
        let m_win = m.clone();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "obs".into(),
            request: "close the calculator".into(),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(Arc::new(move |_ctx: &Ctx| Ok(Arc::new(m_cap.screen())))),
            windows: Some(Arc::new(move |_ctx: &Ctx| Ok(m_win.windows_json()))),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            ..Default::default()
        });
        let ctx = Ctx::background();
        let obs = r.observe(&ctx, true).expect("observation");
        let obstructions = r.screen_obstructions(&obs, calc, 1);
        assert!(
            !obstructions.is_empty(),
            "the open context menu was not found as an obstruction"
        );
        let (cleared, note) = r.dismiss_obstruction(&ctx, &obstructions[0], calc);
        assert!(
            cleared && note.contains("dismissed"),
            "dismiss_obstruction = {cleared}, {note:?}; want it dismissed"
        );
        assert!(
            !m.is_open(),
            "the menu is still open after dismiss_obstruction"
        );
        assert!(d.has(1), "dismissing the menu closed the window");
        let _ = Mutex::new(());
    }
}
