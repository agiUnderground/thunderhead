//! Port of `backend/internal/execution-engine/concept-space/v1/menuentry.go`.
//!
//! Acting on an entry of an open menu. A menu entry is acted on the way a
//! person does it: the pointer is moved INTO the entry first (a pointer parked
//! outside the menu, or a click that lands outside it, closes the menu), then
//! the entry is clicked — or the pointer rests on it to hover it. The outcome
//! is verified on the screen: for a submenu/category the menu stays open and
//! its content (or a new submenu) appears; for a program entry its window
//! opens. A click that merely closed the menu is a failure — never success.

use crate::*;
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The context's error as an `anyhow::Error` (Go's `ctx.Err()`).
fn ctx_error(ctx: &Ctx) -> anyhow::Error {
    match ctx.err() {
        Some(th_core::CtxErr::DeadlineExceeded) => anyhow::anyhow!("context deadline exceeded"),
        _ => anyhow::anyhow!("context canceled"),
    }
}

impl Runner {
    /// Handles a click/open/hover on an entry inside an open menu. It reports
    /// `handled=false` when no menu is open or the named thing is not an entry
    /// of the open menu (the normal ways then run).
    ///
    /// Go: `menuEntryStep` (returns `(bool, error)`).
    pub fn menu_entry_step(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        act_on: &str,
    ) -> (bool, anyhow::Result<()>) {
        if self.deps.actuator.is_none() || ctx.is_done() {
            return (false, Ok(()));
        }
        let hover = res.action_id == "act.move"
            && (res.params.get("hover").and_then(|v| v.as_bool()) == Some(true)
                || contains_any_token(&res.tokens, &["hover", "hovering", "point"]));
        match res.action_id.as_str() {
            _ if hover => {}
            "act.click" | "act.open" => {}
            "act.close-tab" | "act.close" | "act.close-others" | "act.reopen-closed-tab" => {
                // "click on Close other tabs", "click on Reopen closed tab":
                // with the tab's own menu open these act on an entry of that
                // menu (the strip wording otherwise names the tabs themselves).
                if tab_menu_entry_kind(&res.tokens).is_empty() {
                    return (false, Ok(()));
                }
            }
            _ => return (false, Ok(())),
        }
        // A request about the menu itself ("open the applications menu", "close
        // the menu") is not an entry of the menu.
        {
            let g = self.s.graph();
            if res.concept_id == C_MENU
                || res.concept_id == "desktop.applications-menu"
                || g.is_a(&res.concept_id, C_MENU)
                || act_on == C_MENU
                || act_on == "desktop.applications-menu"
                || act_on == C_APPLICATIONS_BUTTON
                || g.is_a(act_on, C_MENU)
            {
                return (false, Ok(()));
            }
        }
        if res.action_id == "act.click"
            && (res.concept_id == "desktop.desktop" || res.concept_id == "display")
            && menu_entry_name_from_request(res).is_empty()
        {
            return (false, Ok(()));
        }
        // "open the python tab": a tab picked by its name or place on the strip
        // is the browser's own tab, not an entry of some open menu — a browser
        // bubble drawn inside the window (Chromium's "Restore pages?" notice
        // after an unclean shutdown) is no menu to click a tab in.
        if tab_search_is_not_a_menu_entry(self.s.graph(), res) {
            return (false, Ok(()));
        }
        // Only when a menu is part of what is on screen, or the request
        // explicitly asks for an entry/submenu or a hover: everything else
        // stays on its normal ways. The screen is looked at fresh: the last
        // frame of the task before (or a cheap verification poll) may be from
        // before the menu was opened — a menu left open on the desktop is
        // still there.
        self.set_phase(PHASE_OBSERVE);
        let Some(obs) = self.observe(ctx, true) else {
            // Go returns `ctx.Err()` here: an error when the context is done,
            // nothing otherwise.
            if ctx.is_done() {
                return (false, Err(ctx_error(ctx)));
            }
            return (false, Ok(()));
        };
        let menus = self.menu_rects_for(ctx, &obs, true);
        if menus.is_empty() {
            if !hover {
                return (false, Ok(()));
            }
            // A hover with no menu open: the pointer still rests on the thing
            // itself (never a window drag of it).
            let out = self.hover_target(ctx, res, act_on);
            return (true, out);
        }
        // "click on Close other tabs" (the tab's own menu open): the words
        // name an entry of that menu, and what it does is seen on the tab
        // strip.
        let (handled, err) = self.tab_menu_entry_step(ctx, res, &obs, &menus);
        if handled {
            return (true, err);
        }
        let mut inst = self.menu_entry_instance(ctx, &obs, res, act_on, &menus);
        if inst.is_none() {
            // No printed label was read inside the menu yet (a shell popup
            // whose text no prober ran over): read the menu's lines from the
            // pixels.
            let (found, lines) = self.menu_entry_by_reading(ctx, &obs, res, act_on, &menus);
            inst = found;
            if inst.is_none() && res.params.get("menuEntry").and_then(|v| v.as_bool()) != Some(true)
            {
                // What the reader saw of the open menu is kept on the episode:
                // a silent fall-back to the other ways hid a menu that was open
                // and whose entry was only misread.
                self.event(
                    "explore",
                    &res.concept_id,
                    "pixel.menu",
                    &format!(
                        "the open menu reads {:?}: no {} entry in it",
                        lines.join(" | "),
                        menu_entry_label(res)
                    ),
                );
            }
        }
        let Some(inst) = inst else {
            if res.params.get("menuEntry").and_then(|v| v.as_bool()) == Some(true) {
                // The request names an entry of the open menu ("settings
                // submenu") and the menu has no such entry: report it honestly,
                // leaving the menu open — never click something else in it.
                let label = menu_entry_label(res);
                let why = format!("the open menu has no {} entry", label);
                self.event("judge", &res.concept_id, "", &why);
                self.ep_mut().expectations = vec![Arc::new(ExpectationState {
                    concept_id: "desktop.menu-entry".into(),
                    concept_name: format!("{} entry in the open menu", label),
                    relation: "menu-entry-present".into(),
                    min_ms: 0,
                    max_ms: 0,
                    status: "missed".into(),
                    ..Default::default()
                })];
                let e = self.fail(ctx, &format!("{} did not succeed: {}", label, why));
                return (true, Err(e));
            }
            // A hover over a name the open menu does not list ("hover over
            // multimedia" on a menu that has no such entry, the request naming
            // no concept of its own): say so honestly instead of falling back
            // to the other ways and ending in a blank "no usable way".
            if hover
                && (res.concept_id.is_empty()
                    || res.concept_id == "display"
                    || res.concept_id == "desktop")
                && !menu_entry_name_from_request(res).is_empty()
            {
                let label = menu_entry_label(res);
                let why = format!("the open menu has no {} entry", label);
                self.event("judge", &res.concept_id, "", &why);
                self.ep_mut().expectations = vec![Arc::new(ExpectationState {
                    concept_id: "desktop.menu-entry".into(),
                    concept_name: format!("{} entry in the open menu", label),
                    relation: "menu-entry-present".into(),
                    min_ms: 0,
                    max_ms: 0,
                    status: "missed".into(),
                    ..Default::default()
                })];
                let e = self.fail(
                    ctx,
                    &format!("hover over {} did not succeed: {}", label, why),
                );
                return (true, Err(e));
            }
            // A hover over something that is not in the menu, or an "open" that
            // may not be about the menu entry: the normal ways run.
            return (false, Ok(()));
        };
        let entry = menu_entry_rect(&obs, inst.rect, &menus);
        let (mut px, mut py) = inst.rect.center();
        if !entry.is_empty() && !entry.contains_point(px, py) {
            let (ex, ey) = entry.center();
            px = ex;
            py = ey;
        }
        let pt = Point::new(px, py);
        if hover {
            let out = self.hover_menu_entry(ctx, res, &inst, entry, pt);
            return (true, out);
        }
        if let Err(err) = self.click_menu_entry(ctx, res, act_on, &inst, entry, pt) {
            // The request was not about an entry of the menu (it only happened
            // to be open when a program was asked for): a click that did not
            // open it is not the end of the task — the menu is put away and the
            // normal ways run.
            if res.params.get("menuEntry").and_then(|v| v.as_bool()) != Some(true) {
                self.close_open_menu(ctx);
                return (false, Ok(()));
            }
            return (true, Err(err));
        }
        (true, Ok(()))
    }
}

/// Reports whether a request picks a browser tab by its name or place on the
/// strip ("open the python tab", "click the second tab"): that is the strip's
/// own tab, never an entry of an open menu (a menu entry the request names is
/// a `menuEntry` parameter or a tab-menu entry like "Close other tabs").
///
/// Go: `tabSearchIsNotAMenuEntry`.
pub fn tab_search_is_not_a_menu_entry(g: &Graph, res: &Resolution) -> bool {
    if res.action_id != "act.click"
        && res.action_id != "act.open"
        && res.action_id != "act.enable"
        && res.action_id != "act.select"
    {
        return false; // only a click/open is ever judged a menu entry
    }
    if res.params.get("menuEntry").and_then(|v| v.as_bool()) == Some(true)
        || !tab_menu_entry_kind(&res.tokens).is_empty()
    {
        return false;
    }
    if res.concept_id != "browser.tab" && !g.is_a(&res.concept_id, "browser.tab") {
        return false;
    }
    res.params.contains_key("select") || res.params.contains_key("tabPos")
}

/// Lists the menu popups the X server's window tree has that the host's window
/// list omits: override-redirect popup windows (the desktop shell's launcher
/// menu, a right-click menu) drawn over the desktop. It is only consulted when
/// the frame has a real window list (a live runner), so a synthetic
/// observation never reaches out to an X server.
///
/// Go: `x11PopupMenus`.
pub fn x11_popup_menus(obs: &Observation) -> Vec<Rect> {
    if obs.windows().is_empty() || x11_windows_of(obs).is_empty() {
        return Vec::new();
    }
    let display = th_config::display();
    let Ok(snap) = x11_snapshot(&display) else {
        return Vec::new();
    };
    if snap.is_empty() {
        return Vec::new();
    }
    popup_menu_rects(&snap, obs.w, obs.h)
}

/// Lists the rectangles of the override-redirect menu popups in an X11 snapshot
/// JSON: the surfaces the window manager does not manage.
///
/// Go: `popupMenuRects`.
pub fn popup_menu_rects(snap: &str, w: i32, h: i32) -> Vec<Rect> {
    let o = Observation::new(0, None, None);
    o.set_windows(snap);
    let mut out: Vec<Rect> = Vec::new();
    for win in x11_windows_of(&o) {
        if !win.override_redirect || win.minimized || win.width < 60 || win.height < 40 {
            continue;
        }
        let t = win.type_.to_lowercase();
        if !t.contains("menu") && !t.contains("popup") && !t.contains("dropdown") {
            continue;
        }
        let r = win.rect().clamp(w, h);
        if !r.is_empty() {
            out.push(r);
        }
    }
    out
}

/// Lists the open menu surfaces of a frame: what the menu prober sees from the
/// pixels, plus the popup/menu layers the layer model knows (an X11 popup menu,
/// a desktop shell's launcher window).
///
/// Go: `menuRectsOf`.
pub fn menu_rects_of(obs: &Observation) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    let mut seen: HashSet<Rect> = HashSet::new();
    let mut add = |r: Rect, conf: f64| {
        if r.is_empty() || conf < 0.5 || seen.contains(&r) || r.w() < 40 || r.h() < 24 {
            return;
        }
        if r.area() as i64 * 10 >= obs.w as i64 * obs.h as i64 * 9 {
            return; // the whole screen is not a menu
        }
        seen.insert(r);
        out.push(r);
    };
    for e in obs.evidence(C_MENU) {
        add(e.rect, e.conf);
    }
    let lm = obs.layers();
    for l in &lm.layers {
        if l.kind == LAYER_MENU
            || l.kind == LAYER_CONTEXT_MENU
            || l.kind == LAYER_WINDOW_MENU
            || l.kind == LAYER_POPUP
        {
            add(l.rect, l.confidence);
        }
    }
    out
}

/// Reports whether (x, y) lies in any of `rects`.
///
/// Go: `inAnyRect`.
pub fn in_any_rect(rects: &[Rect], x: i32, y: i32) -> bool {
    for r in rects {
        if r.contains_point(x, y) {
            return true;
        }
    }
    false
}

/// Reports whether something lies in an open menu: its center is in the menu
/// and most of it is too. A panel button the menu's bounding box merely touches
/// (the Applications button above the dropdown that hangs from it) is not an
/// entry of the menu.
///
/// Go: `insideMenu`.
pub fn inside_menu(rects: &[Rect], r: Rect) -> bool {
    if r.is_empty() {
        return false;
    }
    let (cx, cy) = r.center();
    for m in rects {
        if !m.contains_point(cx, cy) {
            continue;
        }
        if m.intersection(&r).area() as i64 * 10 >= r.area() as i64 * 6 {
            return true;
        }
    }
    false
}

/// Returns the menu-entry row the label sits in (the whole row is the clickable
/// menu item), else the label's own rect.
///
/// Go: `menuEntryRect`.
pub fn menu_entry_rect(obs: &Observation, label: Rect, menus: &[Rect]) -> Rect {
    let (cx, cy) = label.center();
    let mut best = Rect::default();
    for e in obs.evidence("desktop.menu-entry") {
        let (ex, ey) = e.rect.center();
        if !in_any_rect(menus, cx, cy) && !in_any_rect(menus, ex, ey) {
            continue;
        }
        if e.rect.contains_point(cx, cy) && (best.is_empty() || e.rect.area() < best.area()) {
            best = e.rect;
        }
    }
    if best.is_empty() {
        return label;
    }
    best
}

impl Runner {
    /// Reads the text lines of the open menu surfaces from the pixels and
    /// finds the line naming the target ("Falkon", "Settings"): a shell popup
    /// window (KDE's launcher) is not a window prober's scope, so its labels
    /// are read here directly.
    ///
    /// Go: `menuEntryByReading`.
    pub fn menu_entry_by_reading(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        res: &Resolution,
        act_on: &str,
        menus: &[Rect],
    ) -> (Option<Arc<Instance>>, Vec<String>) {
        if menus.is_empty() || ctx.is_done() {
            return (None, Vec::new());
        }
        let mut ids: Vec<String> = Vec::new();
        for id in [res.concept_id.as_str(), act_on, res.act_on.as_str()] {
            if id.is_empty() || id == "display" || id == "desktop" || contains_string(&ids, id) {
                continue;
            }
            let g = self.s.graph();
            match g.get(id) {
                Some(c) if c.kind != KIND_ACTION => {}
                _ => continue,
            }
            ids.push(id.to_string());
        }
        let lit = menu_entry_name_from_request(res);
        if ids.is_empty() && lit.is_empty() {
            return (None, Vec::new());
        }
        // The names the target is called by (name and aliases, lower case).
        let mut names: HashMap<String, Vec<String>> = HashMap::new();
        for id in &ids {
            let g = self.s.graph();
            let Some(c) = g.get(id) else { continue };
            let mut list: Vec<String> = Vec::new();
            for n in std::iter::once(c.name.clone()).chain(c.aliases.iter().cloned()) {
                let n = n.trim().to_lowercase();
                if n.chars().count() >= 4 {
                    list.push(n);
                }
            }
            names.insert(id.clone(), list);
        }
        // A request that names something which is not a concept ("open
        // multimedia", "hover over system") still names the entry of the open
        // menu: the words left after the action are read against the menu's
        // lines, so the entry is found by what it says rather than by a concept
        // the graph happens to have.
        if !lit.is_empty() && lit.chars().count() >= 3 && !contains_string(&ids, "literal") {
            ids.push("literal".to_string());
            names.insert("literal".to_string(), vec![lit.clone()]);
        }
        let px = Pixels::new(Arc::clone(obs), "pixel.menu-entry");
        let vocab = self.s.words();
        let mut seen: Vec<String> = Vec::new();
        let mut best_inst: Option<Arc<Instance>> = None;
        let mut best_score = 0i32;
        {
            // match grades which of the requested names a line of text says:
            // the literal name the request gave counts highest, then the
            // concept's own name, then its other names (aliases).
            let consider = |txt: &str,
                            rect: Rect,
                            best_inst: &mut Option<Arc<Instance>>,
                            best_score: &mut i32| {
                let mut score = 0i32;
                let mut best_id = String::new();
                for id in &ids {
                    let sc = if id == "literal" {
                        menu_entry_score(txt, &lit, &[])
                    } else {
                        let list = names.get(id).map(|v| v.as_slice()).unwrap_or(&[]);
                        menu_entry_score(txt, "", list)
                    };
                    if sc > score {
                        score = sc;
                        best_id = id.clone();
                    }
                }
                if score <= 0 || best_id.is_empty() {
                    return;
                }
                let cn = match self.s.graph().get(&best_id) {
                    Some(c) if !c.name.is_empty() => c.name.clone(),
                    _ => best_id.clone(),
                };
                let anchor = Evidence::new(&best_id, "pixel.letters", 0.8, rect);
                let inst = Instance {
                    id: format!("menu-read:{}", best_id),
                    concept_id: best_id,
                    concept_name: cn,
                    rect,
                    anchor: Some(Arc::new(anchor)),
                    posterior: 0.8,
                    identified: true,
                    evaluated_at: Utc::now(),
                    ..Default::default()
                };
                if score > *best_score {
                    *best_inst = Some(Arc::new(inst));
                    *best_score = score;
                }
            };
            // The labels the letter prober already read inside the menu come
            // first: the prober has run over this frame, so an entry's text is
            // there.
            for l in obs.evidence("desktop.label") {
                if l.rect.is_empty() {
                    continue;
                }
                let (cx, cy) = l.rect.center();
                if !in_any_rect(menus, cx, cy) {
                    continue;
                }
                let txt = l.detail_string("text").trim().to_lowercase();
                if txt.is_empty() {
                    continue;
                }
                seen.push(txt.clone());
                consider(&txt, l.rect, &mut best_inst, &mut best_score);
            }
            if best_inst.is_some() && best_score >= 10 {
                return (best_inst, seen); // a line that is the name outright: no need to read the rest
            }
            // Then the menu's lines read straight from the pixels: a shell
            // popup window whose text no prober ran over is not a window
            // prober's scope.
            for menu in menus {
                let (_, lines) = px.text_lines(*menu, 3);
                for ln in lines {
                    if ln.rect.w() < 20 || ln.rect.h() < 6 {
                        continue;
                    }
                    let rd = read_line(&px, ln.rect.pad(2), Some(vocab.as_ref()));
                    let txt = rd.text.trim().to_lowercase();
                    if txt.is_empty() {
                        continue;
                    }
                    seen.push(txt.clone());
                    consider(&txt, ln.rect, &mut best_inst, &mut best_score);
                }
            }
        }
        (best_inst, seen)
    }

    /// Finds the named thing as an entry of an open menu: its label read
    /// inside a menu rect (the letters prober names every concept the text
    /// mentions), else a recognized instance inside the menu.
    ///
    /// Go: `menuEntryInstance`.
    pub fn menu_entry_instance(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        res: &Resolution,
        act_on: &str,
        menus: &[Rect],
    ) -> Option<Arc<Instance>> {
        let mut ids: Vec<String> = Vec::new();
        for id in [res.concept_id.as_str(), act_on, res.act_on.as_str()] {
            if id.is_empty() || id == "display" || id == "desktop" || contains_string(&ids, id) {
                continue;
            }
            match self.s.graph().get(id) {
                Some(c) if c.kind != KIND_ACTION => {}
                _ => continue,
            }
            ids.push(id.to_string());
        }
        let lit = menu_entry_name_from_request(res);
        for id in &ids {
            let mut best: Option<Arc<Instance>> = None;
            let mut best_score = 0i32;
            let names: Vec<String> = match self.s.graph().get(id) {
                Some(c) => std::iter::once(c.name.clone())
                    .chain(c.aliases.iter().cloned())
                    .collect(),
                None => Vec::new(),
            };
            for e in obs.evidence(id) {
                if e.conf < 0.35 || e.rect.is_empty() {
                    continue;
                }
                if !inside_menu(menus, e.rect) {
                    continue;
                }
                let name = match self.s.graph().get(id) {
                    Some(c) => c.name.clone(),
                    None => id.clone(),
                };
                let inst = Arc::new(Instance {
                    id: format!("menu:{}", e.id),
                    concept_id: id.clone(),
                    concept_name: name,
                    rect: e.rect,
                    anchor: Some(e.clone()),
                    posterior: e.conf,
                    identified: true,
                    evaluated_at: Utc::now(),
                    ..Default::default()
                });
                // A label that is a name outright ("Settings") beats a more
                // confident line that only starts with it ("Settings Manager",
                // "Settings Editor"): the entry named is the first one.
                let sc = menu_entry_score(&e.detail_string("text"), &lit, &names);
                let better = match &best {
                    None => true,
                    Some(b) => sc > best_score || (sc == best_score && e.conf > b.posterior),
                };
                if better {
                    best = Some(inst);
                    best_score = sc;
                }
            }
            if best.is_some() {
                return best;
            }
        }
        for id in &ids {
            let ev = self.s.new_evaluator(obs);
            let found = ev
                .evaluate(ctx, id, 12)
                .into_iter()
                .find(|inst| inst.identified && inside_menu(menus, inst.rect));
            if let Some(inst) = found {
                return Some(inst);
            }
        }
        None
    }

    /// Moves the pointer into a rect and confirms the pointer is there when the
    /// X server can report it.
    ///
    /// Go: `movePointerInto`.
    pub fn move_pointer_into(&mut self, ctx: &Ctx, target: Rect, x: i32, y: i32) -> bool {
        let Some(act) = self.deps.actuator.clone() else {
            return false;
        };
        if let Err(err) = act.move_to(ctx, x, y) {
            self.event(
                "act",
                "desktop.cursor",
                "",
                &format!(
                    "the pointer could not be moved into {}: {}",
                    rect_text(target),
                    err
                ),
            );
            return false;
        }
        sleep_ctx(ctx, Duration::from_millis(120));
        if let Some(cur) = self.deps.cursor.as_ref().and_then(|f| f()) {
            if !target.pad(4).contains_point(cur.x, cur.y) {
                self.event(
                    "act",
                    "desktop.cursor",
                    "",
                    &format!(
                        "the pointer is at ({},{}), not inside the menu item {}",
                        cur.x,
                        cur.y,
                        rect_text(target)
                    ),
                );
                return false;
            }
        }
        true
    }

    /// Looks for a menu that the observation's own evidence does not carry: a
    /// frame the pixel probers did not run over again (unchanged pixels, or a
    /// fresh frame read before the menu surface was recognized).
    ///
    /// Go: `menuStillOpen`.
    pub fn menu_still_open(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        probed: bool,
    ) -> Vec<Rect> {
        self.menu_rects_for(ctx, obs, !probed)
    }

    /// Returns the open menu surfaces of a frame, looking for them the way a
    /// person does: what the frame itself carries (its pixel evidence and its
    /// layers), then the frames before it showing the same pixels (an unchanged
    /// frame is not probed again, so a menu that stayed open has no fresh
    /// evidence of its own), then one probe of this frame for a menu surface
    /// (the pixels, or the window list), and finally the X server's own window
    /// tree — the window manager's client list names managed clients only, so
    /// an open applications menu or submenu (an override-redirect popup) is
    /// found there even when no pixel prober confirms it on this frame. A menu
    /// that is visibly open must not be read as closed because one frame
    /// carried no evidence for it.
    ///
    /// Go: `menuRectsFor`.
    pub fn menu_rects_for(&mut self, ctx: &Ctx, obs: &Arc<Observation>, probe: bool) -> Vec<Rect> {
        let ms = menu_rects_of(obs);
        if !ms.is_empty() {
            return ms;
        }
        if obs.same_pixels {
            for i in 1..=12i64 {
                let Some(prev) = self.s.frame(obs.id - i) else {
                    break; // the screen changed since: the menu it showed is gone
                };
                if !prev.has_same_pixels(obs) {
                    break;
                }
                let ms = menu_rects_of(&prev);
                if !ms.is_empty() {
                    return ms;
                }
            }
        }
        if probe {
            let _ = self.s.ensure_evidence(ctx, obs, C_MENU, 0);
            let ms = menu_rects_of(obs);
            if !ms.is_empty() {
                return ms;
            }
        }
        let ms = x11_popup_menus(obs);
        if !ms.is_empty() {
            self.event(
                "explore",
                C_MENU,
                "x11.windows",
                &format!(
                    "a popup menu is open at {} (the window tree's override-redirect menu)",
                    rect_text(ms[0])
                ),
            );
            return ms;
        }
        Vec::new()
    }

    /// Moves the pointer into the menu item, clicks it where it lies, and
    /// verifies that the click did something: the submenu/category opened (the
    /// menu stayed open and changed) or the entry's window opened. A menu that
    /// merely closed is a failure.
    ///
    /// Go: `clickMenuEntry`.
    pub fn click_menu_entry(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        _act_on: &str,
        inst: &Instance,
        entry: Rect,
        pt: Point,
    ) -> anyhow::Result<()> {
        let label = menu_entry_label(res);
        let latest = self.s.latest_frame();
        let menu_before: Vec<Rect> = latest.as_deref().map(menu_rects_of).unwrap_or_default();
        let texts_before: HashSet<String> = latest
            .as_deref()
            .map(|o| menu_texts(o, &menu_before))
            .unwrap_or_default();
        let mut wins_before: HashSet<u32> = HashSet::new();
        if let Some(f) = &latest {
            for w in x11_windows_of(f) {
                wins_before.insert(w.id);
            }
        }
        self.set_phase(PHASE_ACT);
        let (cx, cy) = (pt.x, pt.y);
        let mut entry = entry;
        if entry.is_empty() {
            entry = inst.rect;
        }
        if !self.move_pointer_into(ctx, entry, cx, cy) {
            let e = self.fail(
                ctx,
                &format!(
                    "the pointer could not be placed on the {} entry of the menu to click it",
                    label
                ),
            );
            return Err(e);
        }
        let Some(act) = self.deps.actuator.clone() else {
            return Ok(());
        };
        if let Err(err) = act.click(ctx, cx, cy) {
            let e = self.fail(
                ctx,
                &format!(
                    "click on the {} entry of the menu did not succeed: {}",
                    label, err
                ),
            );
            return Err(e);
        }
        self.event(
            "act",
            "desktop.menu-entry",
            "",
            &format!(
                "clicked the {} entry of the menu at ({},{}), the pointer inside the item {}",
                label,
                cx,
                cy,
                rect_text(entry)
            ),
        );
        self.s.memory().record_action(
            "desktop.menu-entry",
            "menu entry",
            &format!("clicked the {} entry at ({},{})", label, cx, cy),
        );
        self.ep_mut().attempts.push(Attempt {
            index: 1,
            rect: entry,
            action_id: C_ABSTRACT_ACT_CLICK.into(),
            at: Utc::now(),
            plan_edge: "human:menu-entry".into(),
            goal: res.action_id.clone(),
            concept_id: "desktop.menu-entry".into(),
            ..Default::default()
        });
        let mut exp = ExpectationState {
            concept_id: "desktop.menu-entry".into(),
            concept_name: format!("{} opened from the menu", label),
            relation: "menu-entry-open".into(),
            min_ms: 150,
            max_ms: 8000,
            status: "waiting".into(),
            ..Default::default()
        };
        self.ep_mut().expectations = vec![Arc::new(exp.clone())];
        self.event_nums(
            "expect",
            "desktop.menu-entry",
            "",
            &format!(
                "{} opened from the menu (its window, or a submenu with the menu still open) in 0.3–8.0s",
                label
            ),
            &[exp.min_ms, exp.max_ms, 0],
        );
        self.set_phase(PHASE_VERIFY);
        self.subtask(
            4,
            &format!(
                "Verify the {} entry opened (window or submenu; the menu is not merely closed)",
                label
            ),
            true,
            None,
        );
        let act_start = Instant::now();
        let deadline = act_start + scaled_dur(Duration::from_millis(exp.max_ms as u64));
        let mut menus_after = 0;
        let mut probed_menu = false;
        let mut new_win: Option<X11Window> = None;
        sleep_ctx(ctx, Duration::from_millis(250));
        while ctx.is_live() {
            let Some(obs) = self.observe(ctx, true) else {
                break;
            };
            // 1. A window the click opened (the program entry launched).
            for w in x11_windows_of(&obs) {
                if !w.app()
                    || w.minimized
                    || w.title.is_empty()
                    || wins_before.contains(&w.id)
                    || w.width < 120
                    || w.height < 80
                {
                    continue;
                }
                if self.looks_like_menu(&self.s.new_evaluator(&obs), w.rect()) {
                    continue;
                }
                new_win = Some(w);
                break;
            }
            if let Some(nw) = &new_win {
                exp.status = "met".into();
                exp.actual_ms = act_start.elapsed().as_millis() as i64;
                exp.posterior = 0.95;
                self.ep_mut().expectations = vec![Arc::new(exp.clone())];
                self.event_nums(
                    "met",
                    "desktop.menu-entry",
                    "x11.windows",
                    &format!(
                        "the {} entry opened its window: {:?} ({})",
                        label, nw.title, nw.class
                    ),
                    &[exp.min_ms, exp.max_ms, exp.actual_ms],
                );
                self.subtask(
                    4,
                    &format!("The {} entry opened {:?}", label, nw.title),
                    false,
                    None,
                );
                self.s.memory().record_event(
                    "goal-met",
                    &res.concept_id,
                    &label,
                    &format!("menu entry opened {:?}", nw.title),
                    exp.actual_ms,
                );
                let msg = format!(
                    "{}: clicked its entry in the menu; the window {:?} opened after {}ms",
                    label, nw.title, exp.actual_ms
                );
                return self.finish(STATUS_COMPLETED, &msg);
            }
            // 2. The menu is still open: a submenu/category opened (a new menu
            // rect, or the menu's contents changed).
            let menus_now = self.menu_rects_for(ctx, &obs, !probed_menu);
            probed_menu = true;
            menus_after = menus_now.len();
            if !menus_now.is_empty() {
                let mut sub = false;
                for m in &menus_now {
                    if !overlaps_any(*m, &menu_before) {
                        sub = true;
                        break;
                    }
                }
                if !sub {
                    let texts_now = menu_texts(&obs, &menus_now);
                    if submenu_texts_changed(&texts_before, &texts_now) {
                        sub = true;
                    }
                }
                if sub {
                    exp.status = "met".into();
                    exp.actual_ms = act_start.elapsed().as_millis() as i64;
                    exp.posterior = 0.9;
                    self.ep_mut().expectations = vec![Arc::new(exp.clone())];
                    self.event_nums(
                        "met",
                        "desktop.menu-entry",
                        "pixel.menu",
                        &format!(
                            "the menu stayed open and opened the {} submenu (menu changed / a new menu appeared)",
                            label
                        ),
                        &[exp.min_ms, exp.max_ms, exp.actual_ms],
                    );
                    self.subtask(
                        4,
                        &format!("The {} submenu opened; the menu stayed open", label),
                        false,
                        None,
                    );
                    self.s.memory().record_event(
                        "goal-met",
                        &res.concept_id,
                        &label,
                        "menu entry opened a submenu; the menu stayed open",
                        exp.actual_ms,
                    );
                    let mut msg = format!(
                        "{}: clicked its entry in the menu; the submenu opened and the menu stayed open after {}ms",
                        label, exp.actual_ms
                    );
                    // A program was asked for ("open settings") and its entry
                    // is a category whose submenu opened — the program's own
                    // window did not. The submenu is a category list, not the
                    // program on screen: the menu and submenu are put away when
                    // the task ends so the next task ("open a terminal", "open
                    // settings") starts from a clean screen and a 'already so'
                    // is never read from a leftover submenu. A category asked
                    // for as a category ("open system", "hover over settings")
                    // is the outcome itself: it stays open.
                    if res.params.get("menuEntry").and_then(|v| v.as_bool()) != Some(true)
                        && self.s.graph().is_a(&res.concept_id, "program")
                        && res.concept_id != "program"
                    {
                        self.close_open_menu(ctx);
                        msg = format!(
                            "{}: clicked its entry in the menu; the {} entry is a category, its submenu opened, and the menu is closed again so the next task starts from a clean screen after {}ms",
                            label, label, exp.actual_ms
                        );
                        self.event(
                            "act",
                            "desktop.menu-entry",
                            "",
                            &format!(
                                "the {} entry opened a category submenu, not the program: the menu is put away",
                                label
                            ),
                        );
                    }
                    return self.finish(STATUS_COMPLETED, &msg);
                }
            }
            if Instant::now() > deadline {
                break;
            }
            sleep_ctx(ctx, Duration::from_millis(250));
        }
        if ctx.is_done() {
            return Err(self.cancel(ctx));
        }
        exp.status = "missed".into();
        exp.actual_ms = act_start.elapsed().as_millis() as i64;
        let why = if menus_after == 0 {
            format!(
                "the menu closed without opening the {} entry (the click landed outside the menu item, or the menu was already dismissed)",
                label
            )
        } else {
            format!(
                "the {} entry did nothing: the menu is still open and unchanged",
                label
            )
        };
        self.ep_mut().expectations = vec![Arc::new(exp.clone())];
        self.event_nums(
            "missed",
            "desktop.menu-entry",
            "",
            &why,
            &[exp.min_ms, exp.max_ms, exp.actual_ms],
        );
        self.subtask(4, &why, false, None);
        let e = self.fail(ctx, &format!("{} did not succeed: {}", label, why));
        Err(e)
    }

    /// Puts away a menu that is open on screen (the graph's own way of closing
    /// a menu, Escape) so the ways after it start from a clean screen.
    ///
    /// Go: `closeOpenMenu`.
    pub fn close_open_menu(&mut self, ctx: &Ctx) {
        if self.deps.actuator.is_none() || ctx.is_done() {
            return;
        }
        let Some(obs) = self.s.latest_frame() else {
            return;
        };
        if self.menu_rects_for(ctx, &obs, false).is_empty() {
            return;
        }
        // A submenu takes one Escape of its own before the menu it hangs off
        // closes: key until no menu surface is left (the X window tree names
        // the popups even when a frame carries no pixel evidence of them).
        for _ in 0..3 {
            self.event(
                "act",
                C_MENU,
                "",
                "close the open menu (Escape) before the normal ways",
            );
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.tap_key(ctx, "escape", None);
            }
            sleep_ctx(ctx, Duration::from_millis(200));
            let Some(f) = self.observe(ctx, false) else {
                break;
            };
            if self.menu_rects_for(ctx, &f, false).is_empty() {
                break;
            }
        }
    }

    /// Moves the pointer into a menu entry and rests it there (a hover): the
    /// menu stays open, the pointer is on the entry, and a submenu opens when
    /// the entry has one.
    ///
    /// Go: `hoverMenuEntry`.
    pub fn hover_menu_entry(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        inst: &Instance,
        entry: Rect,
        pt: Point,
    ) -> anyhow::Result<()> {
        let label = menu_entry_label(res);
        let mut entry = entry;
        if entry.is_empty() {
            entry = inst.rect;
        }
        let latest = self.s.latest_frame();
        let menu_before: Vec<Rect> = latest.as_deref().map(menu_rects_of).unwrap_or_default();
        self.set_phase(PHASE_ACT);
        let (cx, cy) = (pt.x, pt.y);
        if !self.move_pointer_into(ctx, entry, cx, cy) {
            let e = self.fail(
                ctx,
                &format!(
                    "the pointer could not be moved onto the {} entry of the menu",
                    label
                ),
            );
            return Err(e);
        }
        self.event(
            "act",
            "desktop.menu-entry",
            "",
            &format!(
                "moved the pointer into the {} entry of the menu at ({},{})",
                label, cx, cy
            ),
        );
        self.s.memory().record_action(
            "desktop.menu-entry",
            "menu entry",
            &format!("hovered the {} entry at ({},{})", label, cx, cy),
        );
        self.ep_mut().attempts.push(Attempt {
            index: 1,
            rect: entry,
            action_id: "act.move".into(),
            at: Utc::now(),
            plan_edge: "human:menu-hover".into(),
            goal: "act.move".into(),
            concept_id: "desktop.menu-entry".into(),
            ..Default::default()
        });
        let mut exp = ExpectationState {
            concept_id: "desktop.menu-entry".into(),
            concept_name: format!("pointer on the {} entry", label),
            relation: "menu-entry-hover".into(),
            min_ms: 100,
            max_ms: 8000,
            status: "waiting".into(),
            ..Default::default()
        };
        self.ep_mut().expectations = vec![Arc::new(exp.clone())];
        self.event_nums(
            "expect",
            "desktop.menu-entry",
            "",
            &format!(
                "the pointer rests on the {} entry with the menu still open in 0.1–8.0s",
                label
            ),
            &[exp.min_ms, exp.max_ms, 0],
        );
        self.set_phase(PHASE_VERIFY);
        let act_start = Instant::now();
        let deadline = act_start + scaled_dur(Duration::from_millis(exp.max_ms as u64));
        let mut probed_menu = false;
        while ctx.is_live() {
            sleep_ctx(ctx, Duration::from_millis(200));
            let Some(obs) = self.observe(ctx, true) else {
                break;
            };
            let menus_now = self.menu_rects_for(ctx, &obs, !probed_menu);
            probed_menu = true;
            if menus_now.is_empty() {
                // The frame may simply not have been read yet: the menu is
                // checked until the deadline before the pointer move is called
                // out as having closed it.
                if Instant::now() < deadline {
                    continue;
                }
                self.event_nums(
                    "missed",
                    "desktop.menu-entry",
                    "",
                    "the menu closed when the pointer moved into the entry",
                    &[
                        exp.min_ms,
                        exp.max_ms,
                        act_start.elapsed().as_millis() as i64,
                    ],
                );
                exp.status = "missed".into();
                self.ep_mut().expectations = vec![Arc::new(exp.clone())];
                let e = self.fail(
                    ctx,
                    &format!(
                        "hover over {} did not succeed: the menu closed when the pointer moved to the entry",
                        label
                    ),
                );
                return Err(e);
            }
            let mut sub = false;
            for m in &menus_now {
                if !overlaps_any(*m, &menu_before) {
                    sub = true;
                    break;
                }
            }
            let mut on_entry = true;
            if let Some(cur) = self.deps.cursor.as_ref().and_then(|f| f()) {
                on_entry = entry.pad(4).contains_point(cur.x, cur.y);
            }
            if on_entry {
                exp.status = "met".into();
                exp.actual_ms = act_start.elapsed().as_millis() as i64;
                exp.posterior = 0.9;
                self.ep_mut().expectations = vec![Arc::new(exp.clone())];
                let mut msg = format!(
                    "{}: moved the pointer onto its entry in the menu at ({},{}); the menu stayed open",
                    label, cx, cy
                );
                if sub {
                    msg = format!(
                        "{}: moved the pointer onto its entry in the menu at ({},{}); the submenu opened and the menu stayed open",
                        label, cx, cy
                    );
                }
                self.event_nums(
                    "met",
                    "desktop.menu-entry",
                    "",
                    &msg,
                    &[exp.min_ms, exp.max_ms, exp.actual_ms],
                );
                self.subtask(4, &msg, false, None);
                self.s.memory().record_event(
                    "goal-met",
                    &res.concept_id,
                    &label,
                    "pointer hovered over the menu entry; the menu stayed open",
                    exp.actual_ms,
                );
                return self.finish(STATUS_COMPLETED, &msg);
            }
            if Instant::now() > deadline {
                break;
            }
        }
        if ctx.is_done() {
            return Err(self.cancel(ctx));
        }
        exp.status = "missed".into();
        self.ep_mut().expectations = vec![Arc::new(exp.clone())];
        let e = self.fail(
            ctx,
            &format!(
                "hover over {} did not succeed: the pointer did not end on the entry (the menu closed or moved)",
                label
            ),
        );
        Err(e)
    }

    /// Hovers the named thing on screen when no menu is open: the pointer is
    /// moved onto it (a hover never drags the thing).
    ///
    /// Go: `hoverTarget`.
    pub fn hover_target(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        act_on: &str,
    ) -> anyhow::Result<()> {
        let mut inst = self.recognize(ctx, act_on);
        if inst.is_none() {
            inst = self.recognize(ctx, &res.concept_id);
        }
        let Some(inst) = inst else {
            let e = self.fail(
                ctx,
                &format!(
                    "hover over {} did not succeed: no {} is on screen",
                    res.concept_name, res.concept_name
                ),
            );
            return Err(e);
        };
        self.set_phase(PHASE_ACT);
        let (cx, cy) = inst.rect.center();
        if !self.move_pointer_into(ctx, inst.rect, cx, cy) {
            let e = self.fail(
                ctx,
                &format!(
                    "hover over {} did not succeed: the pointer could not be moved onto it",
                    res.concept_name
                ),
            );
            return Err(e);
        }
        self.event(
            "act",
            &inst.concept_id,
            "",
            &format!(
                "moved the pointer onto the {} at ({},{})",
                res.concept_name, cx, cy
            ),
        );
        self.subtask(
            4,
            &format!("Pointer moved onto the {}", res.concept_name),
            false,
            None,
        );
        let msg = format!(
            "hover over {}: the pointer rests on it at ({},{})",
            res.concept_name, cx, cy
        );
        self.finish(STATUS_COMPLETED, &msg)
    }
}

/// The words of a menu request that say nothing about which entry is meant: the
/// verb, the prepositions, and the generic menu words.
///
/// Go: `menuEntryWords`.
const MENU_ENTRY_WORDS: &[&str] = &[
    "open", "click", "press", "tap", "push", "hit", "hover", "hovering", "point", "rest", "move",
    "select", "over", "on", "at", "onto", "upon", "into", "to", "the", "a", "an", "of", "in",
    "for", "entry", "item", "menu", "submenu", "import", "mouse", "pointer", "cursor", "please",
    "now", "then",
];

fn is_menu_entry_word(w: &str) -> bool {
    MENU_ENTRY_WORDS.contains(&w)
}

/// Returns the name a request gives of an entry of an open menu when the target
/// is not a known concept: the unknown program name ("open multimedia"), or the
/// words left after the action and the prepositions ("hover over system" →
/// "system"). Empty when the request names nothing beyond the action ("open",
/// "click").
///
/// Go: `menuEntryNameFromRequest`.
pub fn menu_entry_name_from_request(res: &Resolution) -> String {
    if let Some(serde_json::Value::String(n)) = res.params.get("name") {
        let n = n.trim().to_lowercase();
        if !n.is_empty() {
            return n;
        }
    }
    let mut words: Vec<String> = Vec::new();
    for w in &res.tokens {
        let w = w.trim().to_lowercase();
        if w.is_empty() || is_menu_entry_word(&w) {
            continue;
        }
        words.push(w);
    }
    if words.is_empty() {
        return String::new();
    }
    words.join(" ")
}

/// Grades how well a line of menu text names a wanted entry: the line is the
/// name (3), it starts with the name (2), the name is one of its words (1). The
/// literal name the request itself gave is graded on the same scale and
/// outranks a concept's other names: "hover over settings" names the Settings
/// entry of the menu, not the "Settings Manager" or "Settings Editor" line of a
/// submenu that merely starts with the word.
///
/// Go: `menuNameScore`.
pub fn menu_name_score(txt: &str, name: &str) -> i32 {
    let txt = txt.trim().to_lowercase();
    let name = name.trim().to_lowercase();
    if txt.is_empty() || name.is_empty() {
        return 0;
    }
    if txt == name {
        return 3;
    }
    let tw: Vec<&str> = WORD_SPLIT.find_iter(&txt).map(|m| m.as_str()).collect();
    let nw: Vec<&str> = WORD_SPLIT.find_iter(&name).map(|m| m.as_str()).collect();
    if tw.is_empty() || nw.is_empty() {
        return 0;
    }
    if tw.len() == nw.len() {
        let mut ok = true;
        for i in 0..nw.len() {
            if !word_similar(tw[i], nw[i]) {
                ok = false;
                break;
            }
        }
        if ok {
            return 3;
        }
    }
    if tw.len() > nw.len() {
        let mut ok = true;
        for i in 0..nw.len() {
            if !word_similar(tw[i], nw[i]) {
                ok = false;
                break;
            }
        }
        if ok {
            return 2;
        }
    }
    if nw.len() == 1 {
        for w in &tw {
            if word_similar(w, nw[0]) {
                return 1;
            }
        }
    } else if contains_similar_phrase(&tw, &nw) {
        return 1;
    }
    0
}

/// Grades how well a read line names the entry wanted: a line that is the name
/// outright (10, +2 when it is the literal words of the request) outweighs one
/// that merely starts with it (4) or has it as a word (1). The literal words of
/// the request are given that bonus, so "hover over settings" picks the
/// "Settings" line over "Settings Manager" in a submenu while "open settings
/// manager" picks the "Settings Manager" line.
///
/// Go: `menuEntryScore`.
pub fn menu_entry_score(txt: &str, literal: &str, names: &[String]) -> i32 {
    let mut best = 0i32;
    let mut score = |name: &str, bonus: i32| {
        let sc = menu_name_score(txt, name);
        if sc == 0 {
            return;
        }
        let w = match sc {
            3 => 10 + bonus,
            2 => 4 + bonus,
            1 => 1 + bonus,
            _ => sc,
        };
        if w > best {
            best = w;
        }
    };
    if !literal.is_empty() {
        score(literal, 2);
    }
    for n in names {
        score(n, 0);
    }
    best
}

/// Reports whether a word read off the screen is the word wanted: the same
/// letters, or one or two letters off as the letter reader misreads them
/// ("Terrninal" for "Terminal": the rn/m lookalike, a doubled letter).
///
/// Go: `wordSimilar`.
pub fn word_similar(read: &str, want: &str) -> bool {
    let a = compact_for_match(read);
    let b = compact_for_match(want);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let n = a.len().min(b.len()) as i32;
    if n < 4 {
        return false;
    }
    let max_dist: i32 = if n >= 8 {
        3 // the reader drops and swaps letters in a long word ("tbrrninal")
    } else if n >= 6 {
        2
    } else {
        1
    };
    if abs64(a.len() as i32 - b.len() as i32) > max_dist {
        return false;
    }
    edit_distance(&a, &b) <= max_dist
}

/// Reports whether a phrase's words appear in order in the words read, each
/// the same word or one the reader misread a letter in.
///
/// Go: `containsSimilarPhrase`.
pub fn contains_similar_phrase(words: &[&str], phrase: &[&str]) -> bool {
    if phrase.is_empty() || phrase.len() > words.len() {
        return false;
    }
    for i in 0..=words.len() - phrase.len() {
        let mut ok = true;
        for j in 0..phrase.len() {
            if !word_similar(words[i + j], phrase[j]) {
                ok = false;
                break;
            }
        }
        if ok {
            return true;
        }
    }
    false
}

/// The name of the entry a request acts on: the concept's name, or the words
/// the request itself used when the concept is only the screen placeholder
/// ("hover over system" → "system", never "display").
///
/// Go: `menuEntryLabel`.
pub fn menu_entry_label(res: &Resolution) -> String {
    let lit = menu_entry_name_from_request(res);
    if !lit.is_empty()
        && (res.concept_id.is_empty()
            || res.concept_id == "display"
            || res.concept_id == "desktop.desktop")
    {
        return lit;
    }
    res.concept_name.clone()
}

/// Collects the text read inside the menu rects of a frame.
///
/// Go: `menuTexts`.
pub fn menu_texts(obs: &Observation, menus: &[Rect]) -> HashSet<String> {
    let mut out: HashSet<String> = HashSet::new();
    for l in obs.evidence("desktop.label") {
        let (cx, cy) = l.rect.center();
        if !in_any_rect(menus, cx, cy) {
            continue;
        }
        let t = l.detail_string("text").trim().to_lowercase();
        if !t.is_empty() {
            out.insert(t);
        }
    }
    out
}

/// Reports whether a menu's read text changed (a category or submenu replaced
/// what the menu lists).
///
/// Go: `textsChanged`.
pub fn texts_changed(before: &HashSet<String>, after: &HashSet<String>) -> bool {
    if before.is_empty() && after.is_empty() {
        return false;
    }
    for t in after {
        if !before.contains(t) {
            return true;
        }
    }
    for t in before {
        if !after.contains(t) {
            return true;
        }
    }
    false
}

/// Reports whether a menu's contents were replaced by another list (a category
/// opened its submenu): most of what was listed is gone and other entries are
/// there. A single line read differently between two frames is the letter
/// reader's noise — the menu did not change.
///
/// Go: `submenuTextsChanged`.
pub fn submenu_texts_changed(before: &HashSet<String>, after: &HashSet<String>) -> bool {
    let mut union: HashSet<&String> = HashSet::new();
    for t in before {
        union.insert(t);
    }
    for t in after {
        union.insert(t);
    }
    if union.len() < 2 {
        return false;
    }
    let mut changed = 0;
    for t in &union {
        if before.contains(*t) != after.contains(*t) {
            changed += 1;
        }
    }
    changed >= 2 && changed * 2 >= union.len() as i32
}

/// A rect as Go's `%v` prints it (`{x0 y0 x1 y1}`).
fn rect_text(r: Rect) -> String {
    format!("{{{} {} {} {}}}", r.x0, r.y0, r.x1, r.y1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// A line that is the entry's name outright outranks one that only starts
    /// with it (or merely holds the word), and the literal words of the request
    /// count highest.
    ///
    /// Go: `TestR5bMenuEntryScorePrefersExactLabel` (r5b_menu_fixes_test.go).
    #[test]
    fn r5b_menu_entry_score_prefers_exact_label() {
        let got = menu_entry_score("Settings", "settings", &[]);
        let want = menu_entry_score("Settings Manager", "settings", &[]);
        assert!(
            got > want,
            "literal score: Settings {got} vs Settings Manager {want}"
        );

        let got = menu_entry_score("Settings Manager", "settings manager", &[]);
        let want = menu_entry_score("Settings", "settings manager", &[]);
        assert!(
            got > want,
            "literal score for 'settings manager': {got} vs {want}"
        );

        let names = vec!["settings".to_string(), "settings manager".to_string()];
        let got = menu_entry_score("Settings Editor", "settings", &names);
        let want = menu_entry_score("Settings Manager", "settings", &names);
        assert!(
            got < want,
            "with a submenu open: Settings Editor {got} vs Settings Manager {want}"
        );
    }

    /// The menu entry's name is the words the request used — the reply must not
    /// call the entry "display".
    ///
    /// Go: `TestR4iMenuEntryLabelUsesTheRequestNameNotTheDisplayPlaceholder`
    /// (r4i_verify_fix_test.go).
    #[test]
    fn r4i_menu_entry_label_uses_the_request_name_not_the_display_placeholder() {
        let res = Resolution {
            concept_id: "display".into(),
            concept_name: "display".into(),
            action_id: "act.move".into(),
            tokens: vec!["hover".into(), "over".into(), "system".into()],
            ..Default::default()
        };
        assert_eq!(menu_entry_label(&res), "system");
        let res = Resolution {
            concept_id: "display".into(),
            concept_name: "display".into(),
            action_id: "act.open".into(),
            tokens: vec!["open".into(), "multimedia".into()],
            ..Default::default()
        };
        assert_eq!(menu_entry_label(&res), "multimedia");
        // A real concept keeps its own name.
        let res = Resolution {
            concept_id: "desktop.settings-manager".into(),
            concept_name: "Settings".into(),
            action_id: "act.open".into(),
            tokens: vec!["open".into(), "settings".into()],
            ..Default::default()
        };
        assert_eq!(menu_entry_label(&res), "Settings");
    }

    /// The letter reader's misreads of a menu entry ("Terrninal Emulator") still
    /// name the program; a different word does not.
    ///
    /// Go: `TestWordSimilarForMenuEntries` (r3n_fixes_test.go).
    #[test]
    fn r3n_word_similar_for_menu_entries() {
        for (read, want, ok) in [
            ("Terrninal", "terminal", true),
            ("tbrrninal", "terminal", true),
            ("terminal", "terminal", true),
            ("Fi1e", "file", true),
            ("Manager", "manager", true),
            ("help", "terminal", false),
            ("log", "terminal", false),
        ] {
            assert_eq!(
                word_similar(read, want),
                ok,
                "wordSimilar({read:?}, {want:?})"
            );
        }
        assert!(contains_similar_phrase(
            &["run", "Terrninal", "Emulator"],
            &["terminal"]
        ));
        assert!(!contains_similar_phrase(&["log", "out"], &["terminal"]));
    }

    /// The menu's read texts drifting by a line between two frames is the letter
    /// reader's noise, not a submenu: only a replaced list counts as one.
    ///
    /// Go: `TestSubmenuTextsChanged` (r3n_fixes_test.go).
    #[test]
    fn r3n_submenu_texts_changed() {
        let set = |v: &[&str]| -> HashSet<String> { v.iter().map(|s| s.to_string()).collect() };
        let before = set(&[
            "run program",
            "terminal emulator",
            "file manager",
            "settings",
        ]);
        let noise = set(&[
            "run program",
            "terrninal emulator",
            "file manager",
            "settings",
        ]);
        assert!(
            !super::submenu_texts_changed(&before, &noise),
            "one line read differently is not a submenu"
        );
        let sub = set(&["general", "privacy", "about"]);
        assert!(
            super::submenu_texts_changed(&before, &sub),
            "a replaced list is a submenu"
        );
        assert!(
            !super::submenu_texts_changed(&before, &before),
            "an unchanged menu is not a submenu"
        );
    }

    /// A request picking a browser tab by its name or place on the strip is the
    /// strip's own tab, never an entry of an open menu.
    ///
    /// Go: `TestR4gTabRequestIsNeverAMenuEntry` (r4g_fixes_test.go).
    #[test]
    fn r4g_tab_request_is_never_a_menu_entry() {
        let g = seed_graph();
        let tab = Resolution {
            concept_id: "browser.tab".into(),
            act_on: "browser.tab".into(),
            action_id: "act.click".into(),
            tokens: vec!["open".into(), "python".into(), "tab".into()],
            params: HashMap::from([("select".to_string(), Value::String("python".into()))]),
            ..Default::default()
        };
        assert!(
            tab_search_is_not_a_menu_entry(&g, &tab),
            "click on the python tab was taken for a menu entry"
        );
        let next = Resolution {
            concept_id: "browser.tab".into(),
            act_on: "browser.tab".into(),
            action_id: "act.click".into(),
            tokens: vec!["go".into(), "next".into(), "tab".into()],
            params: HashMap::from([("tabPos".to_string(), Value::String("next".into()))]),
            ..Default::default()
        };
        assert!(
            tab_search_is_not_a_menu_entry(&g, &next),
            "go to the next tab was taken for a menu entry"
        );
        // A tab-menu entry ("click on Close other tabs") is still a menu entry.
        let close_others = Resolution {
            concept_id: "browser.tab".into(),
            act_on: "browser.tab".into(),
            action_id: "act.close-tab".into(),
            tokens: vec![
                "click".into(),
                "close".into(),
                "other".into(),
                "tabs".into(),
            ],
            params: HashMap::from([("others".to_string(), Value::Bool(true))]),
            ..Default::default()
        };
        assert!(
            !tab_search_is_not_a_menu_entry(&g, &close_others),
            "Click other tabs was refused as a menu entry"
        );
        // An entry of the open menu ("settings submenu") is unaffected.
        let entry = Resolution {
            concept_id: "desktop.menu-entry".into(),
            concept_name: "menu entry".into(),
            action_id: "act.click".into(),
            tokens: vec!["settings".into()],
            params: HashMap::from([("menuEntry".to_string(), Value::Bool(true))]),
            ..Default::default()
        };
        assert!(
            !tab_search_is_not_a_menu_entry(&g, &entry),
            "a named menu entry was refused as a menu entry"
        );
    }

    /// A KDE launcher popup in the window manager's list (an applet popup
    /// transient for the panel) is an open menu surface: its layer is a menu
    /// layer and `menu_rects_of` reports its rectangle.
    ///
    /// Go: `TestKDEPopupLauncherIsAMenuSurface` (kde_panel_test.go).
    #[test]
    fn kde_popup_launcher_is_a_menu_surface() {
        let obs = Observation::new_with_pix(
            1,
            None,
            None,
            vec![Rgb::new(0, 0, 0); 1920 * 1080],
            1920,
            1080,
            false,
        );
        obs.set_windows(
            r#"{"windows":[
                {"id":1,"title":"plasmashell","class":"plasmashell","instance":"plasmashell","type":"desktop","x":0,"y":0,"width":1920,"height":1080,"stackRank":1},
                {"id":2,"title":"plasmashell","class":"plasmashell","instance":"plasmashell","type":"dock","x":0,"y":1024,"width":1920,"height":56,"stackRank":4,"state":["_NET_WM_STATE_ABOVE"]},
                {"id":3,"title":"plasmashell","class":"plasmashell","instance":"plasmashell","type":"_kde_net_wm_window_type_applet_popup","x":8,"y":523,"width":649,"height":501,"stackRank":5,"transientFor":2,"state":["_NET_WM_STATE_ABOVE"]}
            ]}"#,
        );
        obs.set_cursor(960, 540, true);
        let rects = menu_rects_of(&obs);
        let want = Rect::new(8, 523, 657, 1024);
        assert!(
            rects.iter().any(|r| r.iou(&want) >= 0.8),
            "menuRectsOf = {rects:?}, want the launcher popup {want:?}"
        );
    }

    /// The menu entry name comes from the request's own words when the params
    /// name nothing ("open multimedia" → "multimedia").
    ///
    /// Go: `menuEntryNameFromRequest` (r5b_menu_fixes_test.go menu follow-ups).
    #[test]
    fn menu_entry_name_from_request_words() {
        let res = Resolution {
            concept_id: "display".into(),
            action_id: "act.open".into(),
            tokens: vec!["hover".into(), "over".into(), "system".into()],
            ..Default::default()
        };
        assert_eq!(menu_entry_name_from_request(&res), "system");
        let none = Resolution {
            action_id: "act.open".into(),
            tokens: vec!["open".into(), "the".into(), "menu".into()],
            ..Default::default()
        };
        assert_eq!(menu_entry_name_from_request(&none), "");
    }
}

#[cfg(test)]
mod menuentry_suite_tests {
    use super::*;
    use crate::test_support::*;

    /// Paints the applications menu open under the panel's button, with
    /// real-text entries the letter reader reads (a "Settings" entry names
    /// the settings program). Go: `paintMenuScreen`.
    fn paint_menu_screen(raw: &[u8], entries: &[&str]) -> (Frame, HashMap<String, Rect>) {
        let mut sc = new_synth_screen(1920, 1080)
            .with_panel()
            .with_applications_button();
        let menu = Rect::new(0, 27, 320, 27 + 70 + entries.len() as i32 * 36);
        fill(&mut sc.img, menu, [0xf7, 0xf7, 0xf7, 255]);
        let mut rects = HashMap::new();
        for (i, name) in entries.iter().enumerate() {
            let r = draw_test_line(
                &mut sc.img,
                raw,
                18,
                name,
                menu.x0 + 40,
                menu.y0 + 30 + i as i32 * 36,
            );
            rects.insert((*name).to_string(), r);
        }
        (sc.img, rects)
    }

    /// Whether a point lies on the menu row of a drawn entry (the menu items
    /// span the whole menu width, at the label's height). Go: `inMenuRow`.
    fn in_menu_row(label: Rect, x: i32, y: i32) -> bool {
        y >= label.y0 - 6 && y <= label.y1 + 6 && (0..=320).contains(&x)
    }

    /// "settings submenu" (the clause after "open applications menu") is
    /// opening the Settings entry of the open menu — never closing the menu.
    ///
    /// Go: `TestSettingsSubmenuClauseResolution` (menuentry_test.go).
    #[test]
    fn test_settings_submenu_clause_resolution() {
        let g = seed_graph();
        let whole = "open applications menu and then settings submenu";
        let clauses = clauses(whole);
        assert_eq!(clauses.len(), 2, "clauses = {clauses:?}");
        let ctx = ResolveContext {
            whole: whole.to_string(),
            ..Default::default()
        };
        let Some(res) = resolve_local_ctx(&g, &clauses[1], &ctx) else {
            panic!("{:?} -> nil", clauses[1]);
        };
        assert!(
            res.action_id != "act.close",
            "{:?} resolved to {} ({}): the submenu is opened, not closed",
            clauses[1],
            res.concept_id,
            res.action_id
        );
        assert_eq!(
            res.action_id, "act.open",
            "{:?} resolved to action {}, want act.open",
            clauses[1], res.action_id
        );
        assert!(
            res.concept_id == "desktop.settings" || res.concept_id == "app.settings",
            "{:?} resolved to {}, want the Settings entry",
            clauses[1],
            res.concept_id
        );
        assert_eq!(
            res.params.get("menuEntry").and_then(|v| v.as_bool()),
            Some(true),
            "params = {:?}, want menuEntry (an entry of the open menu)",
            res.params
        );
        // "open the settings submenu" is the same reading.
        match resolve_local_ctx(&g, "open the settings submenu", &ResolveContext::default()) {
            Some(res)
                if res.action_id == "act.open"
                    && res.params.get("menuEntry").and_then(|v| v.as_bool()) == Some(true) => {}
            other => panic!("open the settings submenu = {other:?}"),
        }
        // "close the settings submenu" still closes it.
        match resolve_local_ctx(&g, "close the settings submenu", &ResolveContext::default()) {
            Some(res) if res.action_id == "act.close" => {}
            other => panic!("close the settings submenu = {other:?}"),
        }
        // "close the menu" is closing the menu.
        match resolve_local_ctx(&g, "close the menu", &ResolveContext::default()) {
            Some(res) if res.concept_id == C_MENU && res.action_id == "act.close" => {}
            other => panic!("close the menu = {other:?}"),
        }
        // "hover over settings" moves the pointer (a hover), not a window drag.
        match resolve_local_ctx(&g, "hover over settings", &ResolveContext::default()) {
            Some(res)
                if res.action_id == "act.move"
                    && res.params.get("hover").and_then(|v| v.as_bool()) == Some(true) => {}
            other => panic!("hover over settings = {other:?}"),
        }
    }

    /// Clicking "Settings" inside the open applications menu: the pointer is
    /// moved into the item first, the click opens the settings window, and
    /// the task is confirmed by that window — not by the menu closing.
    ///
    /// Go: `TestMenuEntryClickOpensSettingsWindow` (menuentry_test.go).
    #[test]
    fn test_menu_entry_click_opens_settings_window() {
        let Some(raw) = crash_page_test_font() else {
            eprintln!("skipping: no sans font installed to render the menu");
            return;
        };
        let (img, rects) = paint_menu_screen(&raw, &["Falkon", "Settings", "Help"]);
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img.clone()), Arc::new(img)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> = {
            let src = src.clone();
            Arc::new(move |_ctx: &Ctx| {
                if src.acted_count() == 0 {
                    return Ok(r#"{"windows":[]}"#.to_string());
                }
                Ok(r#"{"windows":[{"id":42,"title":"Settings Manager","class":"xfce4-settings-manager","instance":"xfce4-settings-manager","type":"normal","x":300,"y":200,"width":900,"height":600,"active":true}]}"#.to_string())
            })
        };
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "menu1".to_string(),
            request: "settings submenu".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(wins),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("settings submenu");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({}), want completed",
            rep.status(),
            rep.message()
        );
        let moves = act.moves();
        let clicks = act.clicks();
        assert!(
            !moves.is_empty() && !clicks.is_empty(),
            "moves = {moves:?} clicks = {clicks:?}, want the pointer moved into the item then clicked"
        );
        let (mx, my) = moves[0];
        let (cx, cy) = clicks[0];
        let settings = rects["Settings"];
        assert!(
            in_menu_row(settings, mx, my) && in_menu_row(settings, cx, cy),
            "move ({mx},{my}) / click ({cx},{cy}) are not inside the Settings menu item row {settings:?}"
        );
        assert!(
            mx == cx && my == cy,
            "the click ({cx},{cy}) is not where the pointer was moved ({mx},{my})"
        );
        assert!(
            rep.detail().contains("Settings Manager"),
            "detail = {:?}, want the opened window named",
            rep.detail()
        );
    }

    /// A click on a category/submenu entry that keeps the menu open and
    /// changes its contents is success too ("the submenu opened").
    ///
    /// Go: `TestMenuEntryClickOpensSubmenuKeepingMenuOpen` (menuentry_test.go).
    #[test]
    fn test_menu_entry_click_opens_submenu_keeping_menu_open() {
        let Some(raw) = crash_page_test_font() else {
            eprintln!("skipping: no sans font installed to render the menu");
            return;
        };
        let (img1, rects) = paint_menu_screen(&raw, &["Falkon", "Settings", "Help"]);
        let (img2, _) = paint_menu_screen(&raw, &["General", "Privacy", "About"]);
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img1), Arc::new(img2)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> =
            Arc::new(move |_ctx: &Ctx| Ok(r#"{"windows":[]}"#.to_string()));
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "menu2".to_string(),
            request: "settings submenu".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(wins),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("settings submenu");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({}), want completed",
            rep.status(),
            rep.message()
        );
        assert!(
            rep.detail().contains("submenu opened") && rep.detail().contains("menu stayed open"),
            "detail = {:?}, want the submenu + menu-stayed-open confirmation",
            rep.detail()
        );
        let clicks = act.clicks();
        assert!(
            !clicks.is_empty() && in_menu_row(rects["Settings"], clicks[0].0, clicks[0].1),
            "clicks = {clicks:?}, want a click inside the Settings menu item row {:?}",
            rects["Settings"]
        );
    }

    /// The bug: the click closed the menu (the pointer was outside the item)
    /// and the engine still reported success. A menu that merely closed is a
    /// failure.
    ///
    /// Go: `TestMenuEntryClickClosingTheMenuFails` (menuentry_test.go).
    #[test]
    fn test_menu_entry_click_closing_the_menu_fails() {
        let Some(raw) = crash_page_test_font() else {
            eprintln!("skipping: no sans font installed to render the menu");
            return;
        };
        let (img1, _) = paint_menu_screen(&raw, &["Falkon", "Settings", "Help"]);
        let closed = new_synth_screen(1920, 1080)
            .with_panel()
            .with_applications_button()
            .img;
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img1), Arc::new(closed)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> =
            Arc::new(move |_ctx: &Ctx| Ok(r#"{"windows":[]}"#.to_string()));
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "menu3".to_string(),
            request: "settings submenu".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(wins),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("settings submenu");
        assert!(
            rep.status() != STATUS_COMPLETED,
            "the menu closed without opening anything, yet the task reported {}: {}",
            rep.status(),
            rep.message()
        );
        assert_eq!(
            rep.status(),
            STATUS_BROKEN,
            "status = {}, want broken",
            rep.status()
        );
        assert!(
            rep.detail().contains("closed without opening"),
            "detail = {:?}, want it to say the menu closed without opening the entry",
            rep.detail()
        );
    }

    /// A menu open without the named entry: "settings submenu" fails honestly
    /// (saying the menu has no Settings entry, leaving the menu open and
    /// clicking nothing else in it).
    ///
    /// Go: `TestMenuEntryMissingFromMenuFailsHonestly` (menuentry_test.go).
    #[test]
    fn test_menu_entry_missing_from_menu_fails_honestly() {
        let Some(raw) = crash_page_test_font() else {
            eprintln!("skipping: no sans font installed to render the menu");
            return;
        };
        let (img, _) = paint_menu_screen(&raw, &["Falkon", "Help", "Terminal"]);
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> =
            Arc::new(move |_ctx: &Ctx| Ok(r#"{"windows":[]}"#.to_string()));
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "menu6".to_string(),
            request: "settings submenu".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(wins),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(6),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("settings submenu");
        assert_eq!(
            rep.status(),
            STATUS_BROKEN,
            "status = {} ({}), want broken",
            rep.status(),
            rep.message()
        );
        assert!(
            rep.detail().to_lowercase().contains("no settings entry"),
            "detail = {:?}, want the missing entry named",
            rep.detail()
        );
        assert!(
            act.clicks().is_empty() && act.keys().is_empty(),
            "clicked/typed something in a menu without the entry: clicks={:?} keys={:?}",
            act.clicks(),
            act.keys()
        );
    }

    /// "hover over settings" with the applications menu open: the pointer is
    /// moved into the Settings entry and rests there; the menu stays open.
    ///
    /// Go: `TestHoverMenuEntryKeepsTheMenuOpen` (menuentry_test.go).
    #[test]
    fn test_hover_menu_entry_keeps_the_menu_open() {
        let Some(raw) = crash_page_test_font() else {
            eprintln!("skipping: no sans font installed to render the menu");
            return;
        };
        let (img, rects) = paint_menu_screen(&raw, &["Falkon", "Settings", "Help"]);
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> =
            Arc::new(move |_ctx: &Ctx| Ok(r#"{"windows":[]}"#.to_string()));
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "menu4".to_string(),
            request: "hover over settings".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(wins),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("hover over settings");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({}), want completed",
            rep.status(),
            rep.message()
        );
        assert!(
            act.clicks().is_empty(),
            "a hover must not click: clicks = {:?}",
            act.clicks()
        );
        let moves = act.moves();
        assert!(
            !moves.is_empty() && in_menu_row(rects["Settings"], moves[0].0, moves[0].1),
            "moves = {moves:?}, want the pointer moved into the Settings menu item row {:?}",
            rects["Settings"]
        );
    }

    /// Go: `TestHoverMenuEntryFailsIfMenuCloses` (menuentry_test.go).
    #[test]
    fn test_hover_menu_entry_fails_if_menu_closes() {
        let Some(raw) = crash_page_test_font() else {
            eprintln!("skipping: no sans font installed to render the menu");
            return;
        };
        let (img1, _) = paint_menu_screen(&raw, &["Falkon", "Settings", "Help"]);
        let closed = new_synth_screen(1920, 1080)
            .with_panel()
            .with_applications_button()
            .img;
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img1), Arc::new(closed)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> =
            Arc::new(move |_ctx: &Ctx| Ok(r#"{"windows":[]}"#.to_string()));
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "menu5".to_string(),
            request: "hover over settings".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(wins),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(6),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("hover over settings");
        assert!(
            rep.status() != STATUS_COMPLETED,
            "the menu closed, yet the hover reported {}: {}",
            rep.status(),
            rep.message()
        );
        assert!(
            rep.detail().contains("menu closed"),
            "detail = {:?}",
            rep.detail()
        );
    }

    /// The applications button's menu and the Application Finder are
    /// alternative outcomes: the menu opening satisfies the open even when
    /// the finder (which this desktop does not have) never appears.
    ///
    /// Go: `TestApplicationsMenuExpectationsAreAlternatives` (menuentry_test.go).
    #[test]
    fn test_applications_menu_expectations_are_alternatives() {
        let mut exps: Vec<Arc<ExpectationState>> = vec![
            Arc::new(ExpectationState {
                concept_id: "desktop.applications-menu".to_string(),
                group: "applications-button-opens".to_string(),
                status: "met".to_string(),
                ..Default::default()
            }),
            Arc::new(ExpectationState {
                concept_id: "de.appfinder".to_string(),
                group: "applications-button-opens".to_string(),
                status: "waiting".to_string(),
                ..Default::default()
            }),
        ];
        meet_alternatives(&mut exps);
        assert_eq!(
            exps[1].status, "met",
            "the alternative expectation stayed {}",
            exps[1].status
        );
        // Different groups are not alternatives.
        let mut other: Vec<Arc<ExpectationState>> = vec![
            Arc::new(ExpectationState {
                concept_id: "desktop.applications-menu".to_string(),
                status: "met".to_string(),
                ..Default::default()
            }),
            Arc::new(ExpectationState {
                concept_id: "de.appfinder".to_string(),
                status: "waiting".to_string(),
                ..Default::default()
            }),
        ];
        meet_alternatives(&mut other);
        assert_eq!(
            other[1].status, "waiting",
            "an unrelated expectation was marked met"
        );
    }
}

#[cfg(test)]
mod menuentry_fix_tests {
    use super::*;
    use std::collections::HashSet;

    /// Go `TestWordSimilarForMenuEntries`: the letter reader's misreads of a
    /// menu entry ("Terrninal Emulator") still name the program; a different
    /// word does not.
    #[test]
    fn word_similar_for_menu_entries() {
        let cases: &[(&str, &str, bool)] = &[
            ("Terrninal", "terminal", true),
            ("tbrrninal", "terminal", true),
            ("terminal", "terminal", true),
            ("Fi1e", "file", true),
            ("Manager", "manager", true),
            ("help", "terminal", false),
            ("log", "terminal", false),
        ];
        for (read, want, ok) in cases {
            assert_eq!(
                word_similar(read, want),
                *ok,
                "wordSimilar({read:?}, {want:?})"
            );
        }
        assert!(
            contains_similar_phrase(&["run", "Terrninal", "Emulator"], &["terminal"]),
            "a misread two-word entry should still name the terminal"
        );
        assert!(
            !contains_similar_phrase(&["log", "out"], &["terminal"]),
            "an unrelated entry must not name the terminal"
        );
    }

    /// Go `TestSubmenuTextsChanged`: the menu's read texts drifting by a line
    /// between two frames is the letter reader's noise, not a submenu: only a
    /// replaced list counts as one.
    #[test]
    fn submenu_texts_changed() {
        let set =
            |names: &[&str]| -> HashSet<String> { names.iter().map(|s| s.to_string()).collect() };
        let before = set(&[
            "run program",
            "terminal emulator",
            "file manager",
            "settings",
        ]);
        let noise = set(&[
            "run program",
            "terrninal emulator",
            "file manager",
            "settings",
        ]);
        assert!(
            !super::submenu_texts_changed(&before, &noise),
            "one line read differently is not a submenu"
        );
        let sub = set(&["general", "privacy", "about"]);
        assert!(
            super::submenu_texts_changed(&before, &sub),
            "a replaced list is a submenu"
        );
        assert!(
            !super::submenu_texts_changed(&before, &before),
            "an unchanged menu is not a submenu"
        );
    }

    /// Go `TestR4iMenuEntryLabelUsesTheRequestNameNotTheDisplayPlaceholder`.
    #[test]
    fn r4i_menu_entry_label_uses_the_request_name_not_the_display_placeholder() {
        let res = Resolution {
            concept_id: "display".to_string(),
            concept_name: "display".to_string(),
            action_id: "act.move".to_string(),
            tokens: vec!["hover".into(), "over".into(), "system".into()],
            ..Default::default()
        };
        assert_eq!(
            menu_entry_label(&res),
            "system",
            "want the entry named by the request (system)"
        );
        let res = Resolution {
            concept_id: "display".to_string(),
            concept_name: "display".to_string(),
            action_id: "act.open".to_string(),
            tokens: vec!["open".into(), "multimedia".into()],
            ..Default::default()
        };
        assert_eq!(menu_entry_label(&res), "multimedia", "want multimedia");
        // A real concept keeps its own name.
        let res = Resolution {
            concept_id: "desktop.settings-manager".to_string(),
            concept_name: "Settings".to_string(),
            action_id: "act.open".to_string(),
            tokens: vec!["open".into(), "settings".into()],
            ..Default::default()
        };
        assert_eq!(menu_entry_label(&res), "Settings");
        assert_eq!(menu_entry_label(&Resolution::default()), "");
    }

    /// Go `TestR4iHoverFailureMessageUsesTheNamedEntry`.
    #[test]
    fn r4i_hover_failure_message_uses_the_named_entry() {
        let res = Resolution {
            concept_id: "display".to_string(),
            concept_name: "display".to_string(),
            action_id: "act.move".to_string(),
            tokens: vec!["hover".into(), "over".into(), "system".into()],
            ..Default::default()
        };
        assert!(
            menu_entry_label(&res).contains("system"),
            "hover over system must name system: {:?}",
            menu_entry_label(&res)
        );
    }
}

#[cfg(test)]
mod r5b_menuentry_tests {
    use super::*;

    /// Go `TestR5bMenuEntryScorePrefersExactLabel`: the entry named is the
    /// line that IS the name ("Settings"), not a longer label that only
    /// starts with it ("Settings Manager"/"Settings Editor").
    #[test]
    fn r5b_menu_entry_score_prefers_exact_label() {
        let got = menu_entry_score("Settings", "settings", &[]);
        let want = menu_entry_score("Settings Manager", "settings", &[]);
        assert!(
            got > want,
            "literal score: Settings {got} vs Settings Manager {want}, want the exact line higher"
        );
        let got = menu_entry_score("Settings Manager", "settings manager", &[]);
        let want = menu_entry_score("Settings", "settings manager", &[]);
        assert!(
            got > want,
            "literal score for 'settings manager': {got} vs {want}, want the exact line higher"
        );
        let names = vec!["settings".to_string(), "settings manager".to_string()];
        let got = menu_entry_score("Settings Editor", "settings", &names);
        let want = menu_entry_score("Settings Manager", "settings", &names);
        assert!(
            got < want,
            "with a submenu open: Settings Editor {got} vs Settings Manager {want}, want the exact alias higher"
        );
    }
}

#[cfg(test)]
mod menu_entry_bounds_tests {
    use super::*;
    use crate::test_support::*;

    /// An open menu hanging from the panel's Applications button covers the
    /// button in its bounding box; a menu entry lies inside the menu, the
    /// panel button above it does not.
    ///
    /// Go: `TestInsideMenuIgnoresPanelButtonAboveTheMenu` (menu_entry_bounds_test.go).
    #[test]
    fn test_inside_menu_ignores_panel_button_above_the_menu() {
        let menu = Rect::new(12, 12, 805, 541);
        let button = Rect::new(19, 4, 112, 22); // on the 27px panel, above the menu
        assert!(
            !inside_menu(&[menu], button),
            "the applications panel button was taken for an entry of the menu below it"
        );
        let entry = Rect::new(40, 80, 300, 104);
        assert!(
            inside_menu(&[menu], entry),
            "a menu entry inside the menu was not recognized as one"
        );
        assert!(
            inside_menu(&[menu], Rect::new(13, 13, 200, 40)),
            "an entry at the menu's edge was not recognized as one"
        );
    }
}

/// Go: r3n_fixes_test.go — the terminal opened from the open applications menu
/// and a menu click that only read differently.
#[cfg(test)]
mod r3n_menu_tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;
    use std::time::Duration;

    /// Paints the applications menu open under the panel's button, with
    /// real-text entries (Go: `paintMenuScreen`).
    fn paint_menu_screen(raw: &[u8], entries: &[&str]) -> (Frame, HashMap<String, Rect>) {
        let mut sc = new_synth_screen(1920, 1080)
            .with_panel()
            .with_applications_button();
        let menu = Rect::new(0, 27, 320, 27 + 70 + entries.len() as i32 * 36);
        fill(&mut sc.img, menu, [0xf7, 0xf7, 0xf7, 255]);
        let mut rects = HashMap::new();
        for (i, name) in entries.iter().enumerate() {
            let r = draw_test_line(
                &mut sc.img,
                raw,
                18,
                name,
                menu.x0 + 40,
                menu.y0 + 30 + i as i32 * 36,
            );
            rects.insert((*name).to_string(), r);
        }
        (sc.img, rects)
    }

    /// Whether a point lies on the menu row of a drawn entry (Go: `inMenuRow`).
    fn in_menu_row(label: Rect, x: i32, y: i32) -> bool {
        y >= label.y0 - 6 && y <= label.y1 + 6 && (0..=320).contains(&x)
    }

    /// "open a terminal" while the applications menu is open: the terminal's
    /// own entry in the menu is clicked (the pointer moved into the item
    /// first) and the window the click opened is the confirmation
    /// (Go: TestOpenTerminalFromOpenApplicationsMenu).
    #[test]
    fn open_terminal_from_open_applications_menu() {
        let Some(raw) = crash_page_test_font() else {
            return;
        };
        let (img, rects) = paint_menu_screen(
            &raw,
            &["Run Program...", "Terminal Emulator", "File Manager"],
        );
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![
            Arc::new(img.clone()),
            Arc::new(img.clone()),
            Arc::new(img),
        ]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let src_w = src.clone();
        let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> = Arc::new(
            move |_ctx: &Ctx| {
                if src_w.acted_count() == 0 {
                    return Ok(r#"{"windows":[]}"#.to_string());
                }
                Ok(r#"{"windows":[{"id":42,"title":"Terminal - root@host: /app","class":"Xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":27,"width":900,"height":600,"active":true}]}"#.to_string())
            },
        );
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "r3n-menu-term".into(),
            request: "open a terminal".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(wins),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        });
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("open a terminal: {e}");
        }
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.message()
        );
        let clicks = act.clicks();
        let row = rects
            .get("Terminal Emulator")
            .copied()
            .expect("Terminal Emulator row");
        assert!(
            !clicks.is_empty() && in_menu_row(row, clicks[0].0, clicks[0].1),
            "clicks = {clicks:?}, detail={:?}, want a click inside the Terminal Emulator menu row {row:?}",
            rep.detail()
        );
        let moves = act.moves();
        assert!(
            !moves.is_empty() && moves[0] == clicks[0],
            "moves = {moves:?} clicks = {clicks:?}, want the pointer moved into the entry then clicked"
        );
        assert!(
            rep.detail().contains("Terminal"),
            "detail = {:?}, want the opened window named",
            rep.detail()
        );
    }

    /// A click on a menu entry that opens nothing (the menu stayed open, its
    /// text only read differently) is not a success
    /// (Go: TestMenuEntryClickNoiseIsNotSuccess).
    #[test]
    fn menu_entry_click_noise_is_not_success() {
        let Some(raw) = crash_page_test_font() else {
            return;
        };
        let (img1, _) = paint_menu_screen(&raw, &["Run Program...", "Terminal` Emulator", "Help"]);
        let (img2, _) = paint_menu_screen(&raw, &["Run Program...", "Terminal Emulator", "Help"]);
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img1), Arc::new(img2)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> =
            Arc::new(|_ctx: &Ctx| Ok(r#"{"windows":[]}"#.to_string()));
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "r3n-menu-noise".into(),
            request: "settings submenu".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(wins),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(3),
            ..Default::default()
        });
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("settings submenu: {e}");
        }
        assert!(
            !(rep.status() == STATUS_COMPLETED && rep.message().contains("submenu opened")),
            "one line read differently was reported as a submenu: {}",
            rep.message()
        );
    }

    /// A follow-up that names an entry of the menu the previous request opened
    /// ("open multimedia" after "open the applications menu") is about that
    /// entry: the previous subject must not be appended. A bare action
    /// ("open") and a pronoun ("close it") still take the subject.
    ///
    /// Go: `TestR4eMenuEntryFollowupKeepsEntryAsEntry` (r4e_menu_test.go).
    #[test]
    fn test_r4e_menu_entry_followup_keeps_entry_as_entry() {
        let g = seed_graph();
        let prev = "open the applications menu";
        for req in ["open multimedia", "open system", "hover over system", "click multimedia"] {
            if let Some(eff) = complete_followup(&g, req, prev) {
                panic!("follow-up {req:?} read as {eff:?}: an entry of the open menu is not the menu itself");
            }
        }
        match complete_followup(&g, "open", prev) {
            Some(eff) if eff == "open applications menu" => {}
            other => panic!("bare action \"open\" → {other:?}, want the previous menu"),
        }
        match complete_followup(&g, "close it", prev) {
            Some(eff) if eff.contains("applications menu") => {}
            other => panic!("pronoun \"close it\" → {other:?}, want the previous menu"),
        }
        // "hover over X" names X, not the calculator's divide button ("over"
        // is one of its aliases).
        let res = resolve_local(&g, "hover over system").expect("hover over system");
        assert_eq!(res.action_id, "act.move", "hover over system = {res:?}, want a hover");
        assert_eq!(
            res.params.get("hover").and_then(|v| v.as_bool()),
            Some(true),
            "hover over system = {res:?}, want hover=true"
        );
        assert!(
            res.concept_id != "desktop.button-op-divide" && res.act_on != "desktop.button-op-divide",
            "hover over system resolved to the divide button: {res:?}"
        );
    }

    /// "open multimedia" with the applications menu open (the entry is not a
    /// concept of the graph): the entry is read from the menu's lines, the
    /// pointer is moved onto it and it is clicked — the submenu opens.
    ///
    /// Go: `TestR4eMenuEntryByNameOpensSubmenu` (r4e_menu_test.go).
    #[test]
    fn test_r4e_menu_entry_by_name_opens_submenu() {
        let Some(raw) = crash_page_test_font() else {
            eprintln!("skipping: no sans font installed to render the menu");
            return;
        };
        let (img1, rects) = paint_menu_screen(&raw, &["Multimedia", "Settings", "Help"]);
        let (img2, _) = paint_menu_screen(&raw, &["Video", "Audio", "Subtitles"]);
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img1), Arc::new(img2)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> =
            Arc::new(move |_ctx: &Ctx| Ok(r#"{"windows":[]}"#.to_string()));
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "r4e-multimedia".to_string(),
            request: "open multimedia".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(wins),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("open multimedia");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({}), want completed",
            rep.status(),
            rep.message()
        );
        let moves = act.moves();
        let clicks = act.clicks();
        assert!(
            !moves.is_empty() && !clicks.is_empty(),
            "moves = {moves:?} clicks = {clicks:?}, want the pointer moved into the entry then clicked"
        );
        let (mx, my) = moves[0];
        let (cx, cy) = clicks[0];
        let row = rects["Multimedia"];
        assert!(
            in_menu_row(row, mx, my) && in_menu_row(row, cx, cy),
            "move ({mx},{my}) / click ({cx},{cy}) are not on the Multimedia menu row {row:?}"
        );
    }

    /// "hover over system" with the menu open: the pointer is moved onto the
    /// System entry (by the name read in the menu) and rests there; the menu
    /// stays open and nothing is clicked.
    ///
    /// Go: `TestR4eMenuEntryByNameHoverKeepsPointerOnEntry` (r4e_menu_test.go).
    #[test]
    fn test_r4e_menu_entry_by_name_hover_keeps_pointer_on_entry() {
        let Some(raw) = crash_page_test_font() else {
            eprintln!("skipping: no sans font installed to render the menu");
            return;
        };
        let (img, rects) = paint_menu_screen(&raw, &["Multimedia", "System", "Help"]);
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> =
            Arc::new(move |_ctx: &Ctx| Ok(r#"{"windows":[]}"#.to_string()));
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "r4e-hover-system".to_string(),
            request: "hover over system".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(wins),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("hover over system");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({}), want completed",
            rep.status(),
            rep.message()
        );
        assert!(act.clicks().is_empty(), "a hover must not click: clicks = {:?}", act.clicks());
        let moves = act.moves();
        assert!(
            !moves.is_empty() && in_menu_row(rects["System"], moves[0].0, moves[0].1),
            "moves = {moves:?}, want the pointer moved onto the System menu row {:?}",
            rects["System"]
        );
    }

    /// Parking the pointer away while a popup menu is open in the X server
    /// would close the menu on a shell that follows the pointer: the pointer
    /// stays put.
    ///
    /// Go: `TestR4eParkCursorSkipsWhilePopupMenuOpen` (r4e_menu_test.go).
    #[test]
    fn test_r4e_park_cursor_skips_while_popup_menu_open() {
        fn popup_open() -> bool {
            true
        }
        set_host_popup_menu_open_fn(Some(popup_open));
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "r4e-park".to_string(),
            no_sentinel: true,
            actuator: Some(FakeActuator::new()),
            cursor: Some(Arc::new(|| Some(Point::new(100, 100)))),
            ..Default::default()
        });
        r.host_actuator = true;
        r.park_cursor(&Ctx::background());
        set_host_popup_menu_open_fn(None);
        assert_eq!(
            r.parked_at,
            Point::default(),
            "the pointer was parked at {:?} while a popup menu was open",
            r.parked_at
        );
        let ep = r.episode();
        let last = ep.timeline.last().expect("a timeline event noting the skip");
        assert!(
            last.note.contains("popup menu is open"),
            "timeline = {:?}, want the skip noted",
            ep.timeline
        );
    }

    /// With the Settings submenu already open beside the applications menu,
    /// "hover over settings" moves the pointer onto the Settings row of the
    /// main menu (not the "Settings Manager" line of the submenu) and the
    /// submenu stays open.
    ///
    /// Go: `TestR5bHoverSettingsPrefersMenuEntryOverOpenSubmenu`
    /// (r5b_menu_fixes_test.go).
    #[test]
    fn test_r5b_hover_settings_prefers_menu_entry_over_open_submenu() {
        let Some(raw) = crash_page_test_font() else {
            eprintln!("skipping: no sans font installed to render the menu");
            return;
        };
        let mut sc = new_synth_screen(1920, 1080).with_panel().with_applications_button();
        let main = Rect::new(0, 27, 320, 27 + 70 + 3 * 36);
        fill(&mut sc.img, main, [0xf7, 0xf7, 0xf7, 255]);
        let mut rects: HashMap<String, Rect> = HashMap::new();
        for (i, name) in ["System", "Settings", "Help"].iter().enumerate() {
            let r = draw_test_line(&mut sc.img, &raw, 18, name, main.x0 + 40, main.y0 + 30 + i as i32 * 36);
            rects.insert((*name).to_string(), r);
        }
        let sub = Rect::new(330, 27, 650, 27 + 70 + 2 * 36);
        fill(&mut sc.img, sub, [0xf7, 0xf7, 0xf7, 255]);
        for (i, name) in ["Settings Manager", "Appearance"].iter().enumerate() {
            let r = draw_test_line(&mut sc.img, &raw, 18, name, sub.x0 + 40, sub.y0 + 30 + i as i32 * 36);
            rects.insert((*name).to_string(), r);
        }
        let img = sc.img;
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> =
            Arc::new(move |_ctx: &Ctx| Ok(r#"{"windows":[]}"#.to_string()));
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "r5b-hover-settings-submenu".to_string(),
            request: "hover over settings".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(wins),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(10),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("hover over settings");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({}), want completed",
            rep.status(),
            rep.message()
        );
        assert!(act.clicks().is_empty(), "a hover must not click: clicks = {:?}", act.clicks());
        let moves = act.moves();
        assert!(
            !moves.is_empty(),
            "moves = {moves:?}, want the pointer moved onto the Settings row of the main menu {:?} (not the submenu's Settings Manager {:?})",
            rects["Settings"],
            rects["Settings Manager"]
        );
        let (mx, my) = moves[0];
        let lab = rects["Settings"];
        assert!(
            my >= lab.y0 - 8 && my <= lab.y1 + 8 && mx >= main.x0 && mx <= main.x1,
            "move ({mx},{my}) is not on the Settings row of the main menu (label {lab:?}, menu {main:?}); the submenu's Settings Manager is {:?}",
            rects["Settings Manager"]
        );
    }

    /// A program asked for ("open settings") whose menu entry is a category
    /// (its submenu opens, no window) does not leak the half-open submenu into
    /// the next task: the menu is closed again when the task ends.
    ///
    /// Go: `TestR5bOpenSettingsCategoryClosesMenuAfterSubmenu`
    /// (r5b_menu_fixes_test.go).
    #[test]
    fn test_r5b_open_settings_category_closes_menu_after_submenu() {
        let Some(raw) = crash_page_test_font() else {
            eprintln!("skipping: no sans font installed to render the menu");
            return;
        };
        let (img1, rects) = paint_menu_screen(&raw, &["Falken", "Settings", "Help"]);
        let (img2, _) = paint_menu_screen(&raw, &["Accessibility", "Appearance", "Settings Manager"]);
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img1), Arc::new(img2)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> =
            Arc::new(move |_ctx: &Ctx| Ok(r#"{"windows":[]}"#.to_string()));
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "r5b-open-settings-category".to_string(),
            request: "open settings".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(wins),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(10),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("open settings");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({}), want completed",
            rep.status(),
            rep.message()
        );
        let moves = act.moves();
        let clicks = act.clicks();
        assert!(
            !moves.is_empty() && !clicks.is_empty(),
            "moves = {moves:?} clicks = {clicks:?}, want the pointer moved into the entry then clicked"
        );
        assert!(
            in_menu_row(rects["Settings"], moves[0].0, moves[0].1),
            "move ({},{}) is not on the Settings menu row {:?}",
            moves[0].0,
            moves[0].1,
            rects["Settings"]
        );
        // The submenu opened (the category), and the menu is put away again
        // (Escape) so nothing is left open for the next task.
        let esc = act
            .keys()
            .iter()
            .any(|k| k.eq_ignore_ascii_case("escape") || k.eq_ignore_ascii_case("esc"));
        assert!(
            esc,
            "keys = {:?}, want Escape to close the menu after the category submenu opened",
            act.keys()
        );
        assert!(
            rep.detail().to_lowercase().contains("submenu opened"),
            "detail = {:?}, want the submenu opening reported",
            rep.detail()
        );
    }

    /// "hover over multimedia" on an open menu that lists no such entry says
    /// so honestly (no blank "no usable way" after the other ways fail).
    ///
    /// Go: `TestR5bHoverMissingEntrySaysMenuHasNoSuchEntry`
    /// (r5b_menu_fixes_test.go).
    #[test]
    fn test_r5b_hover_missing_entry_says_menu_has_no_such_entry() {
        let Some(raw) = crash_page_test_font() else {
            eprintln!("skipping: no sans font installed to render the menu");
            return;
        };
        let (img, _) = paint_menu_screen(&raw, &["Settings", "System", "Help"]);
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> =
            Arc::new(move |_ctx: &Ctx| Ok(r#"{"windows":[]}"#.to_string()));
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "r5b-hover-multimedia".to_string(),
            request: "hover over multimedia".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(wins),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("hover over multimedia");
        assert_eq!(
            rep.status(),
            STATUS_BROKEN,
            "status = {} ({}), want broken",
            rep.status(),
            rep.message()
        );
        assert!(
            rep.detail().to_lowercase().contains("the open menu has no multimedia entry"),
            "detail = {:?}, want the open menu named as lacking the entry",
            rep.detail()
        );
        assert!(
            act.moves().is_empty(),
            "moves = {:?}, want no pointer move for an entry the menu does not list",
            act.moves()
        );
    }
}
