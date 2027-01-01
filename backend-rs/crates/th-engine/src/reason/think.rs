//! Port of `backend/internal/execution-engine/concept-space/v1/think.go`.
//!
//! Thinking about a task before acting: is it realistic, is it critical, what
//! does the concept space say, and — when it says nothing — what may be asked
//! from outside (and trusted only as far as it checks out). Closing windows,
//! switching workspaces, showing the clock, installing programs and running
//! commands in a visible terminal.

use crate::*;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use th_core::Point;

/// The ordinal number in a request ("workspace 2", "the 3rd workspace").
fn re_ordinal() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b(\d+)(?:st|nd|rd|th)?\b").expect("valid regex"))
}

/// Reports whether the goal holds already: the thing to open is on screen,
/// the thing to close is not. Nothing is done then.
impl Runner {
    pub fn already_so(&mut self, ctx: &Ctx, res: &Resolution, act_on: &str) -> bool {
        match res.action_id.as_str() {
            "act.open" => {
                // What must exist is the named thing (the menu), not what is
                // acted on to produce it (the button).
                let thing = &res.concept_id;
                if thing == "display" {
                    return false;
                }
                // Opening a named thing ("open /root/shopping.txt in a text
                // editor") is not done because the program is already open:
                // the file named has to be opened in it, so the program is
                // run with the path.
                if res
                    .params
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(|p| !p.is_empty())
                    .unwrap_or(false)
                {
                    return false;
                }
                // A program is open when the window manager lists one of its
                // windows on screen — its title, class or instance names it,
                // or names a kind of it — whatever the pixels make of its
                // parts.
                if self.s.graph().is_a(thing, "program") && thing != "program" {
                    let obs = match self.observe(ctx, true) {
                        Some(o) => o,
                        None => return false,
                    };
                    if terminal_hosted_program(self.s.graph(), thing) {
                        // A TUI program (vim, neovim, nano, htop) runs inside
                        // a terminal: it is on screen only when a terminal
                        // window shows its own screen.
                        if let Some((term, ev)) = self.terminal_program_on_screen(&obs, thing) {
                            if !self.terminal_at_prompt(&obs, &term) {
                                self.event(
                                    "judge",
                                    thing,
                                    "desktop.output",
                                    &format!(
                                        "{} is on screen already in the terminal: {}",
                                        res.concept_name, ev
                                    ),
                                );
                                return true;
                            }
                        }
                        self.event(
                            "judge",
                            thing,
                            "",
                            &format!(
                                "{} is not on screen in any terminal window",
                                res.concept_name
                            ),
                        );
                        return false;
                    }
                    let mut open = 0;
                    for w in x11_windows_of(&obs) {
                        if !w.app() || w.minimized {
                            continue;
                        }
                        if self.window_names_program(&w, thing) {
                            open += 1;
                            continue;
                        }
                        let named = program_named_by(self.s.graph(), &w);
                        if !named.is_empty()
                            && (named == **thing || self.s.graph().is_a(&named, thing))
                        {
                            open += 1;
                        }
                    }
                    if open == 0 {
                        return false;
                    }
                    self.event(
                        "judge",
                        thing,
                        "x11.windows",
                        &format!(
                            "{} is on screen already ({} window(s))",
                            res.concept_name, open
                        ),
                    );
                    return true;
                }
                let inst = match self.recognize(ctx, thing) {
                    Some(i) => i,
                    None => return false,
                };
                // A website: on screen only when the site the request names
                // is the one shown (the browser may be showing another site).
                if thing == "web.site" {
                    if let Some(want) = res
                        .params
                        .get("domain")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                    {
                        let mut shown = String::new();
                        if let Some(anchor) = &inst.anchor {
                            shown = anchor.detail_string("site");
                        }
                        if shown.is_empty() || !same_site(&shown, want) {
                            self.event(
                                "judge",
                                thing,
                                "",
                                &format!(
                                    "the browser shows {:?}, not {}: the site named is opened",
                                    shown, want
                                ),
                            );
                            return false;
                        }
                    }
                }
                if self.s.graph().has_part_to(thing, C_WINDOW)
                    && !self.s.graph().is_a(thing, C_WINDOW)
                {
                    // A program is open when its window is on screen, not
                    // when an icon or a menu entry stands for it — and not
                    // when some other window merely shows the word.
                    let mut open = false;
                    if let Some(obs) = &self.recog_ref {
                        for w in x11_windows_of(obs) {
                            if !w.app() || w.minimized {
                                continue;
                            }
                            if self.window_names_program(&w, thing) {
                                open = true;
                                break;
                            }
                            let named = program_named_by(self.s.graph(), &w);
                            if !named.is_empty()
                                && (named == **thing || self.s.graph().is_a(&named, thing))
                            {
                                open = true;
                                break;
                            }
                        }
                    }
                    if !open {
                        return false;
                    }
                }
                self.event(
                    "judge",
                    thing,
                    "",
                    &format!(
                        "{} is on screen already (p={:.2})",
                        res.concept_name, inst.posterior
                    ),
                );
                true
            }
            "act.close" | "act.close-all" | "act.minimize-all" | "act.show-desktop" => {
                if res.action_id == "act.close" && act_on != C_WINDOW && act_on != C_MENU {
                    return false;
                }
                if self.recognize(ctx, act_on).is_none() {
                    self.event(
                        "judge",
                        act_on,
                        "",
                        &format!(
                            "no {} on screen: nothing to {}",
                            res.concept_name, res.action_name
                        ),
                    );
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    /// Judges whether the goal can be reached at all from the concept space
    /// itself: a thing that is extinct or fictional does not exist, so nothing
    /// on the desktop can show it; an impossible action is refused before
    /// anything is tried.
    pub fn realism(&self, res: &Resolution) -> String {
        let g = self.s.graph();
        for e in g.out(&res.concept_id, REL_EXCLUDES) {
            if e.to == "exist" {
                if let Some(c) = g.get(&e.from) {
                    return format!(
                        "{} does not exist (it is {}), so it cannot be {} — nothing to do",
                        c.name,
                        self.describe_state(&e.from).to_lowercase(),
                        res.action_name
                    );
                }
            }
        }
        for cid in g.ancestors(&res.concept_id) {
            for e in g.out(&cid, REL_EXCLUDES) {
                if e.to == "exist" {
                    if let Some(c) = g.get(&res.concept_id) {
                        return format!(
                            "{} is a kind of {}, which does not exist, so it cannot be {}",
                            c.name,
                            short_name(&cid).to_lowercase(),
                            res.action_name
                        );
                    }
                }
            }
        }
        if g.is_a_probability(&res.action_id, "act.format-disk", &|e| self.s.edge_prob(e)) > 0.5 {
            return "formatting a disk is refused: it would destroy everything on it".to_string();
        }
        String::new()
    }

    /// Names why something is absent (extinct, fictional).
    pub fn describe_state(&self, id: &str) -> String {
        let g = self.s.graph();
        for e in g.out(id, REL_IS) {
            if let Some(c) = g.get(&e.to) {
                if e.to == "extinct" || e.to == "fictional" || e.to == "dead" {
                    return c.description.clone();
                }
            }
        }
        "absent".to_string()
    }

    /// Returns how much harm a mistake in the goal could do, from the action
    /// concept itself and from the ways that reach it: `(level, why)`.
    pub fn criticality(&self, res: &Resolution) -> (String, String) {
        let mut level = String::new();
        let mut why = String::new();
        let g = self.s.graph();
        if let Some(a) = g.get(&res.action_id) {
            if let Some(l) = a.attributes.get("criticality").and_then(|v| v.as_str()) {
                if !l.is_empty() {
                    level = l.to_string();
                    why = format!("{} is {}: {}", a.name, l, a.description);
                }
            }
        }
        for p in self.s.plans(&res.action_id, &res.act_on) {
            if let Some(a) = g.get(&p.primitive) {
                if let Some(l) = a.attributes.get("criticality").and_then(|v| v.as_str()) {
                    if !l.is_empty() && critical_rank(l) > critical_rank(&level) {
                        level = l.to_string();
                        why = format!("the way {} is {}", self.describe_plan(&p), l);
                    }
                }
            }
            if let Some(l) = p.params.get("criticality").and_then(|v| v.as_str()) {
                if !l.is_empty() && critical_rank(l) > critical_rank(&level) {
                    level = l.to_string();
                    why = format!("the way {} is {}", self.describe_plan(&p), l);
                }
            }
        }
        (level, why)
    }

    /// Closes every window and menu on screen (or, for one program, only its
    /// windows) through each thing's own way of being closed, confirming each
    /// is gone.
    pub fn close_all(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        minimize: bool,
        others: bool,
    ) -> anyhow::Result<()> {
        self.close_windows(ctx, res, 0, minimize, others)
    }
}

/// criticalRank orders criticality levels.
pub fn critical_rank(level: &str) -> i32 {
    match level {
        "critical" => 4,
        "high" => 3,
        "medium" => 2,
        "low" => 1,
        _ => 0,
    }
}

/// Reports whether the person explicitly asked for a critical action (asked
/// twice, or said so in so many words).
pub fn confirmed(request: &str) -> bool {
    let t = request.to_lowercase();
    for w in [
        "yes",
        "confirm",
        "confirmed",
        "i am sure",
        "i'm sure",
        "really",
        "definitely",
        "please do",
        "do it",
        "force",
    ] {
        if t.contains(w) {
            return true;
        }
    }
    false
}

/// Reports whether rect `r`'s center lies in the named screen region ("left",
/// "right", "top", "bottom", "top-left", ...). Empty where matches the whole
/// screen.
pub fn in_screen_region(r: Rect, where_: &str, screen: Rect) -> bool {
    if where_.is_empty() || screen.w() <= 0 || screen.h() <= 0 {
        return true;
    }
    let (cx, cy) = r.center();
    let mid_x = screen.x0 + screen.w() / 2;
    let mid_y = screen.y0 + screen.h() / 2;
    match where_ {
        "left" => cx < mid_x,
        "right" => cx >= mid_x,
        "top" => cy < mid_y,
        "bottom" => cy >= mid_y,
        "top-left" => cx < mid_x && cy < mid_y,
        "top-right" => cx >= mid_x && cy < mid_y,
        "bottom-left" => cx < mid_x && cy >= mid_y,
        "bottom-right" => cx >= mid_x && cy >= mid_y,
        "center" | "middle" => {
            cx >= screen.x0 + screen.w() / 4
                && cx <= screen.x0 + screen.w() * 3 / 4
                && cy >= screen.y0 + screen.h() / 4
                && cy <= screen.y0 + screen.h() * 3 / 4
        }
        _ => true,
    }
}

/// Says in a close report how a "Save changes?" dialog was answered before the
/// window closed ("" for an ordinary close confirmation).
fn save_dialog_suffix(r: &Runner) -> String {
    if r.saved_before_close {
        " (its unsaved changes were saved first)".to_string()
    } else if r.discarded_before_close {
        " (its unsaved changes were discarded, as asked)".to_string()
    } else {
        String::new()
    }
}

impl Runner {
    /// Closes up to `count` windows (0 = all windows and menus) on screen,
    /// confirming each is gone. When a window's close button is not found
    /// visually, it focuses that specific window's header and sends Alt+F4.
    pub fn close_windows(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        count: i32,
        minimize: bool,
        others: bool,
    ) -> anyhow::Result<()> {
        let deadline: Option<Instant> = if !self.deps.max_time.is_zero() {
            Some(Instant::now() + self.deps.max_time)
        } else {
            None
        };
        let timed_out = || deadline.map(|d| Instant::now() > d).unwrap_or(false);
        let screen = obs_rect_size(self);
        let where_ = res
            .params
            .get("where")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        // "the bigger terminal window", "the smallest one": the size picks
        // which window is meant (its area on screen — a maximized window is
        // the biggest there is), like a side or a corner does.
        let size = res
            .params
            .get("size")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let mut program_id = self.close_program_scope(res);
        // "close the clock popup", "close the calendar", "close that menu":
        // only popups are candidates — never the windows of programs.
        let popup_only = !minimize
            && res.concept_id != C_WINDOW
            && res.concept_id != "display"
            && res.concept_id != "desktop"
            && popup_only_request(&self.deps.request, Some(res));
        if popup_only {
            program_id.clear();
        }
        // "close all windows except the terminal": the named program's windows
        // are kept and everything else is closed.
        let mut keep_id = String::new();
        if others && !program_id.is_empty() {
            keep_id = program_id.clone();
            program_id.clear();
        }
        let mut report: Vec<String> = Vec::new();
        let mut unclosed: Vec<X11Window> = Vec::new();
        let mut blocked_notes: HashSet<String> = HashSet::new();
        let mut closed = 0i32;
        let close_action = if minimize {
            "act.minimize"
        } else {
            "act.close"
        };
        let (verb, verb_fail) = if minimize {
            ("minimized", "be minimized")
        } else {
            ("closed", "be closed")
        };
        let max_rounds = if count > 0 { 6.max(count * 2 + 2) } else { 6 };
        for round in 0..max_rounds {
            if timed_out() {
                break;
            }
            if count > 0 && closed >= count {
                break;
            }
            let mut obs = self.observe(ctx, true);
            if obs.is_none() && ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            // A program whose window was asked to close may put up its own
            // confirmation dialog: it is answered first — and it is never
            // itself a target to close.
            if !minimize && self.deps.actuator.is_some() {
                if let Some(o) = &obs {
                    let dlg = self.close_confirm_dialog_for(ctx, o, None, &program_id);
                    if let Some(d) = dlg {
                        let mut cid = 0u32;
                        for w in x11_windows_of(o) {
                            if w.id != d.win.id
                                && w.app()
                                && !w.minimized
                                && !confirm_dialog_window(&w)
                                && self.same_program_window(&w, &d.win)
                            {
                                cid = w.id;
                                break;
                            }
                        }
                        self.event(
                            "judge",
                            &res.concept_id,
                            "",
                            &format!(
                                "a close-confirmation dialog is open ({:?}: {:?}): answering it with {:?}",
                                d.title,
                                clip_text(&d.text, 120),
                                clip_text(&d.caption, 30)
                            ),
                        );
                        if self.confirm_close_dialog(ctx, &d, cid) {
                            closed += 1;
                            report.push(format!(
                                "the {:?} close dialog was confirmed and the window closed{}",
                                d.title,
                                save_dialog_suffix(self)
                            ));
                            if let Some(next) = self.observe(ctx, true) {
                                obs = Some(next);
                            }
                            if count > 0 && closed >= count {
                                break;
                            }
                        } else if !self.save_dialog_note.is_empty() {
                            // a "Save changes?" dialog on an untitled
                            // document: Cancel was clicked, nothing is lost
                            let note = self.save_dialog_note.clone();
                            return Err(self.fail(ctx, &note));
                        }
                    }
                }
            }
            let mut targets: Vec<Arc<Instance>> = Vec::new();
            let Some(obs_now) = obs.clone() else {
                // No frame at all: nothing can be targeted this round.
                break;
            };
            let space = self.s.clone();
            // Where the request says the thing is ("the right terminal
            // window") ranks the candidates: those in the named region first,
            // then the one closest to that side.
            let in_region = |a: Rect| in_screen_region(a, &where_, screen);
            if !program_id.is_empty() {
                // Inside one program ("close all thunar instances", "close
                // the terminal window"): only its windows.
                let wins = self.x11_program_windows(&obs_now, &program_id);
                if !wins.is_empty() {
                    for w in &wins {
                        if !w.minimized {
                            targets.push(x11_instance(w));
                        }
                    }
                    self.event(
                        "recognize",
                        &program_id,
                        "x11.windows",
                        &format!(
                            "{} {} window(s) exactly as the window manager lists them",
                            targets.len(),
                            res.concept_name
                        ),
                    );
                } else {
                    // The pixels know the program's windows: only those, and
                    // never a minimized window's saved rectangle.
                    for inst in self.program_instances(ctx, &obs_now, &program_id, 12) {
                        if !inst.identified || instance_minimized(&inst) {
                            continue;
                        }
                        for w in space.new_evaluator(&obs_now).evaluate(ctx, C_WINDOW, 24) {
                            if w.identified
                                && !instance_minimized(&w)
                                && !self.looks_like_menu(&space.new_evaluator(&obs_now), w.rect)
                                && !self.covered_by_panel(&obs_now, w.rect)
                                && inst.rect.overlaps(&w.rect)
                            {
                                targets.push(w);
                            }
                        }
                    }
                }
                sort_close_targets(&mut targets, &size, &where_, screen, &obs_now);
            } else {
                for w in space.new_evaluator(&obs_now).evaluate(ctx, C_WINDOW, 24) {
                    if w.identified
                        && !instance_minimized(&w)
                        && !self.looks_like_menu(&space.new_evaluator(&obs_now), w.rect)
                        && !self.covered_by_panel(&obs_now, w.rect)
                    {
                        targets.push(w);
                    }
                }
                sort_close_targets(&mut targets, &size, &where_, screen, &obs_now);
                if count == 0 && where_.is_empty() {
                    for cid in [C_MENU, "desktop.dialog"] {
                        for m in space.new_evaluator(&obs_now).evaluate(ctx, cid, 24) {
                            if m.identified {
                                targets.push(m);
                            }
                        }
                    }
                }
            }
            // The window manager knows each window: overlapping windows read
            // as one patch by the pixels — such a target is split into the
            // windows it spans, and a window the pixels missed is added.
            targets = self.reconcile_with_x11(targets, &obs_now, res, &program_id);
            if popup_only {
                // The window manager's own popup windows are candidates the
                // pixels may not have proposed.
                for w in x11_windows_of(&obs_now) {
                    if !w.app() && !w.minimized && popup_like_window(&w) {
                        targets.push(x11_instance(&w));
                    }
                }
                targets.retain(|t| self.popup_target(&obs_now, t));
                if targets.is_empty() {
                    let mut what = "popup";
                    let low = self.deps.request.to_lowercase();
                    if low.contains("calendar") {
                        what = "calendar";
                    } else if low.contains("clock") {
                        what = "clock popup";
                    } else if low.contains("menu") {
                        what = "menu";
                    }
                    return self.finish(
                        STATUS_COMPLETED,
                        &format!(
                            "close {}: no {} is open — nothing to close",
                            ep_request(self),
                            what
                        ),
                    );
                }
            }
            if !keep_id.is_empty() {
                targets.retain(|t| {
                    let keep = match self.x11_window_for(&obs_now, t) {
                        Some(w) => self.window_names_program(&w, &keep_id),
                        None => false,
                    };
                    !keep
                });
            }
            sort_close_targets(&mut targets, &size, &where_, screen, &obs_now);
            if !where_.is_empty() {
                // Only what lies in the named region: for "everything on the
                // left" strictly; for one named window ("the right one") the
                // region may name a side among the candidates.
                let in_region_targets: Vec<Arc<Instance>> = targets
                    .iter()
                    .filter(|t| in_region(t.rect))
                    .cloned()
                    .collect();
                if !in_region_targets.is_empty() || count == 0 {
                    targets = in_region_targets;
                } else if round > 0 || closed > 0 {
                    // Nothing lies in the named region any more once something
                    // was acted on: "close the left window" is done — the
                    // window on the right is never taken in its place.
                    break;
                }
            }
            // A remembered constraint ("never close the terminal window") keeps
            // that window open: it is not acted on, the others still are, and
            // the report says what was kept and why.
            {
                let mut kept: Vec<Arc<Instance>> = Vec::with_capacity(targets.len());
                for t in targets {
                    let (c, cname) = self.constraint_blocking_window(close_action, &obs_now, &t);
                    let Some(c) = c else {
                        kept.push(t);
                        continue;
                    };
                    let key = c.key.clone(); // one note per constraint, however many of its windows are on screen
                    if blocked_notes.contains(&key) {
                        continue;
                    }
                    blocked_notes.insert(key);
                    let mut what = format!("the {}", t.concept_name);
                    if !cname.is_empty() {
                        what = format!("the {}", cname);
                    }
                    let note = format!(
                        "kept {} open — you asked me not to {} it ({:?})",
                        what,
                        close_action.strip_prefix("act.").unwrap_or(close_action),
                        c.text
                    );
                    self.event("judge", &t.concept_id, "", &note);
                    report.push(note);
                }
                targets = kept;
            }
            if count == 1 && (!where_.is_empty() || !size.is_empty()) && targets.len() > 1 {
                // "the right one", "the bigger one" names one window: if that
                // one cannot be closed the task fails — another window is
                // never closed in its place.
                targets.truncate(1);
            }
            if targets.is_empty() {
                // Nothing to close on screen — but a window may be minimized:
                // it is not "not open". It is closed as it is through the
                // window manager, by its id.
                if self.deps.actuator.is_some() && !minimize && !(count > 0 && closed >= count) {
                    let mut mins = self.minimized_windows(&obs_now, &program_id, &where_);
                    if !mins.is_empty() {
                        // A constrained window stays open whether it is on
                        // screen or minimized.
                        let mut open: Vec<X11Window> = Vec::new();
                        for w in mins {
                            let (c, cname) = self.constraint_blocking_x11_window(close_action, &w);
                            if let Some(c) = c {
                                let key = c.key.clone();
                                if blocked_notes.insert(key) {
                                    let mut what = format!("the {}", res.concept_name);
                                    if !cname.is_empty() {
                                        what = format!("the {}", cname);
                                    }
                                    let note = format!(
                                        "kept {} open — you asked me not to close it ({:?})",
                                        what, c.text
                                    );
                                    self.event("judge", &res.concept_id, "", &note);
                                    report.push(note);
                                }
                                continue;
                            }
                            open.push(w);
                        }
                        mins = open;
                        if mins.is_empty() {
                            break;
                        }
                        if count > 0 && ((count - closed) as usize) < mins.len() {
                            mins.truncate((count - closed) as usize);
                        }
                        self.event(
                            "judge",
                            &res.concept_id,
                            "x11.windows",
                            &format!(
                                "{} minimized window(s) ({}): closing them through the window manager",
                                mins.len(),
                                x11_titles(&mins)
                            ),
                        );
                        let (gone, left_min) = self.close_minimized(ctx, &mins);
                        closed += gone;
                        if gone > 0 {
                            report.push(format!(
                                "{} minimized window(s) closed through the window manager",
                                gone
                            ));
                        }
                        if !left_min.is_empty() {
                            report.push(format!(
                                "{} minimized window(s) could not be closed ({})",
                                left_min.len(),
                                x11_titles(&left_min)
                            ));
                            unclosed.extend(left_min.iter().cloned());
                        }
                        if count > 0 && closed >= count {
                            break;
                        }
                        if left_min.is_empty() {
                            continue; // look again: other windows may still be open
                        }
                    }
                }
                // "show the desktop" / "minimize all" with every window
                // already minimized: the desktop is shown — the windows are
                // there, minimized, not absent.
                if minimize && self.deps.actuator.is_some() && closed == 0 && report.is_empty() {
                    let mins = self.minimized_windows(&obs_now, &program_id, &where_);
                    if !mins.is_empty() {
                        self.event(
                            "judge",
                            &res.concept_id,
                            "x11.windows",
                            &format!(
                                "{} window(s) are minimized already ({}): the desktop is shown",
                                mins.len(),
                                x11_titles(&mins)
                            ),
                        );
                        return self.finish(
                            STATUS_COMPLETED,
                            &format!(
                                "{}: the desktop is already shown — {} window(s) are minimized ({})",
                                ep_request(self),
                                mins.len(),
                                x11_titles(&mins)
                            ),
                        );
                    }
                }
                break;
            }
            // One thing once: a window seen as a window and as a dialog is one.
            // Two windows the window manager lists with different ids are two
            // windows however exactly they lie on one another.
            let is_x11 = |i: &Arc<Instance>| {
                i.anchor
                    .as_ref()
                    .map(|a| a.prober_id == "x11.windows")
                    .unwrap_or(false)
            };
            let mut uniq: Vec<Arc<Instance>> = Vec::new();
            for t in targets {
                let mut dup: Option<usize> = None;
                let tid = x11_window_id_of(&t);
                for (i, u) in uniq.iter().enumerate() {
                    let uid = x11_window_id_of(u);
                    if tid != 0 && uid != 0 {
                        if tid == uid {
                            dup = Some(i);
                            break;
                        }
                        continue;
                    }
                    if u.rect.iou(&t.rect) >= 0.5
                        || u.rect.contains_rect(&t.rect)
                        || t.rect.contains_rect(&u.rect)
                    {
                        dup = Some(i);
                        break;
                    }
                }
                match dup {
                    None => uniq.push(t),
                    Some(i) => {
                        if is_x11(&t) && !is_x11(&uniq[i]) {
                            uniq[i] = t;
                        }
                    }
                }
            }
            targets = uniq;
            // A close-confirmation dialog is not a window to close: its own
            // close button cancels the close it asks about (it is answered
            // instead).
            if !minimize {
                let dialogs = self.close_confirm_dialogs_on(ctx, &obs_now, "");
                if !dialogs.is_empty() {
                    targets.retain(|t| {
                        let tid = x11_window_id_of(t);
                        for d in &dialogs {
                            if tid != 0 && d.win.id == tid {
                                return false;
                            }
                            if tid == 0
                                && (d.win.rect().contains_rect(&t.rect)
                                    || d.win.rect().iou(&t.rect) >= 0.5)
                            {
                                return false;
                            }
                        }
                        true
                    });
                }
            }
            self.recog_ref = Some(obs_now.clone()); // each thing's controls are looked for on the frame it was found on
            {
                let mut named: Vec<String> = Vec::new();
                for t in &targets {
                    let mut src = "pixels";
                    if let Some(a) = &t.anchor {
                        src = &a.prober_id;
                    }
                    named.push(format!("{} {} via {}", t.concept_id, fmt_rect(t.rect), src));
                }
                self.event(
                    "recognize",
                    C_WINDOW,
                    "",
                    &format!(
                        "round {}: {} thing(s) to act on ({})",
                        round,
                        targets.len(),
                        named.join("; ")
                    ),
                );
            }
            for t in targets.clone() {
                if ctx.is_done() {
                    return Err(self.cancel(ctx));
                }
                if timed_out() || (count > 0 && closed >= count) {
                    break;
                }
                let goal = if minimize && t.concept_id == C_WINDOW {
                    "act.minimize"
                } else {
                    "act.close"
                };
                let ways = self.s.plans(goal, &t.concept_id);
                let mut done = false;
                let mut retry_after_obstruction = false;
                let mut covered_by_other = false;
                // A close-confirmation dialog for this window is already open:
                // answer it with its positive button.
                let mut dialog_open = false;
                if !minimize && self.deps.actuator.is_some() {
                    let dlg = self.close_confirm_dialog_for(ctx, &obs_now, Some(&t), &program_id);
                    if let Some(d) = dlg {
                        dialog_open = true;
                        let mut tid = x11_window_id_of(&t);
                        if tid == 0 {
                            if let Some(w) = self.x11_window_for(&obs_now, &t) {
                                tid = w.id;
                            }
                        }
                        self.event(
                            "judge",
                            &t.concept_id,
                            "",
                            &format!(
                                "a close-confirmation dialog is open for the {} ({:?}: {:?}): answering it with {:?}",
                                t.concept_name,
                                d.title,
                                clip_text(&d.text, 120),
                                clip_text(&d.caption, 30)
                            ),
                        );
                        if self.confirm_close_dialog(ctx, &d, tid) {
                            closed += 1;
                            report.push(format!(
                                "{} at ({},{}) closed after answering its {:?} dialog{}",
                                t.concept_name,
                                t.rect.x0,
                                t.rect.y0,
                                d.title,
                                save_dialog_suffix(self)
                            ));
                            done = true;
                        } else if !self.save_dialog_note.is_empty() {
                            let note = self.save_dialog_note.clone();
                            return Err(self.fail(ctx, &note));
                        }
                    }
                }
                if !dialog_open && !minimize {
                    if let Some(anchor) = &t.anchor {
                        if anchor.prober_id == "x11.windows" {
                            let self_id = anchor
                                .details
                                .get("id")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0) as u32;
                            let all = x11_windows_of(&obs_now);
                            // Stacked instances of one program lie at the same
                            // place: the window manager closes this one by its
                            // id — exactly this window and no other.
                            if stacked_x11_window(t.rect, &all, self_id)
                                && self.deps.actuator.is_some()
                            {
                                if let Some(w) = x11_window_by_id(&all, self_id) {
                                    self.event(
                                        "act",
                                        &t.concept_id,
                                        "x11.windows",
                                        &format!(
                                            "{} at ({},{}): closing it by its window id 0x{:x} through the window manager (other windows lie at the same place)",
                                            t.concept_name, t.rect.x0, t.rect.y0, self_id
                                        ),
                                    );
                                    let (gone, left) = self.close_minimized(ctx, &[w]);
                                    if gone > 0 && left.is_empty() {
                                        closed += 1;
                                        report.push(format!(
                                            "{} at ({},{}) closed through the window manager (by id 0x{:x})",
                                            t.concept_name, t.rect.x0, t.rect.y0, self_id
                                        ));
                                        done = true;
                                    } else {
                                        report.push(format!(
                                            "{} at ({},{}) could not be closed through the window manager (id 0x{:x})",
                                            t.concept_name, t.rect.x0, t.rect.y0, self_id
                                        ));
                                    }
                                }
                            }
                            // A window exactly as the window manager lists
                            // it: a point of it that no other listed window
                            // covers focuses it, and Alt+F4 closes the focused
                            // window.
                            let (px, py, uncovered) = uncovered_point(t.rect, &all, self_id);
                            let on_screen =
                                t.rect.intersection(&Rect::new(0, 0, obs_now.w, obs_now.h));
                            if done {
                                // closed above through the window manager by its id
                            } else if uncovered
                                && count == 1
                                && !where_.is_empty()
                                && on_screen.area() * 10 >= t.rect.area() * 6
                            {
                                self.event(
                                    "act",
                                    &t.concept_id,
                                    "x11.windows",
                                    &format!("focus the window at ({},{}) — a point no other window covers — and close it with Alt+F4", px, py),
                                );
                                if let Some(act) = self.deps.actuator.clone() {
                                    let _ = act.click(ctx, px, py);
                                }
                                sleep_ctx(ctx, Duration::from_millis(150));
                                if let Some(act) = self.deps.actuator.clone() {
                                    let _ = act.tap_key(ctx, "f4", Some(&["alt".to_string()]));
                                }
                                let key_way = Plan {
                                    goal: goal.to_string(),
                                    primitive: "act.key".into(),
                                    params: HashMap::from([(
                                        "key".to_string(),
                                        Value::from("alt+f4"),
                                    )]),
                                    p: 0.5,
                                    scope: C_WINDOW.into(),
                                    ..Default::default()
                                };
                                self.plan = key_way.clone();
                                let sub_res = Resolution {
                                    concept_id: t.concept_id.clone(),
                                    concept_name: t.concept_name.clone(),
                                    action_id: goal.to_string(),
                                    action_name: short_name(goal),
                                    act_on: t.concept_id.clone(),
                                    ..Default::default()
                                };
                                let wait_way = Plan {
                                    goal: goal.to_string(),
                                    primitive: "act.wait".into(),
                                    p: 0.5,
                                    scope: C_WINDOW.into(),
                                    ..Default::default()
                                };
                                let (ok, _att) =
                                    self.act_and_verify(ctx, &sub_res, &wait_way, &t, 0);
                                if ok {
                                    closed += 1;
                                    report.push(format!(
                                        "{} at ({},{}) closed (focused where uncovered, Alt+F4)",
                                        t.concept_name, t.rect.x0, t.rect.y0
                                    ));
                                    done = true;
                                }
                            } else if !uncovered && on_screen.area() * 10 >= t.rect.area() * 6 {
                                if count == 1 && !where_.is_empty() && self_id == 0 {
                                    // The named window is wholly under another
                                    // and only the pixels know it (no window
                                    // id): nothing else is closed in its place.
                                    report.push(format!(
                                        "{} at ({},{}) is covered by another window; not closed",
                                        t.concept_name, t.rect.x0, t.rect.y0
                                    ));
                                    break;
                                }
                                // A covered window is still open — it is closed
                                // through the window manager by its id below,
                                // without a click.
                                covered_by_other = true;
                            }
                        }
                    }
                }
                // An open menu or popup anywhere on the screen grabs the
                // pointer and the keyboard: a click on the window's close
                // button only dismisses the menu. A person first clicks the
                // menu away, then presses the button again.
                if !done && !dialog_open && !minimize && !popup_only && self.deps.actuator.is_some()
                {
                    let obss: Vec<ScreenObstruction> = self
                        .screen_obstructions(&obs_now, t.rect, x11_window_id_of(&t))
                        .into_iter()
                        .filter(|ob| ob.kind == "menu")
                        .collect();
                    if !obss.is_empty() {
                        self.event(
                            "judge",
                            &t.concept_id,
                            "",
                            &format!(
                                "before closing the {}: investigating the screen — {}; it is dismissed first, as a person would, and the close is tried after",
                                t.concept_name, obss[0].note
                            ),
                        );
                        for ob in &obss {
                            let (ok, note) = self.dismiss_obstruction(ctx, ob, t.rect);
                            if !note.is_empty() {
                                report.push(note);
                            }
                            if ok {
                                self.event("recover", &t.concept_id, "", "the obstruction is gone: the close is tried again on the clean screen");
                            }
                        }
                        if let Some(fresh) = self.observe(ctx, true) {
                            self.recog_ref = Some(fresh.clone());
                        }
                    }
                }
                for way in &ways {
                    if done || covered_by_other || dialog_open {
                        break; // already closed above (Alt+F4 on the focused window): one thing once
                    }
                    // Keys go to whatever has focus: with several things open,
                    // a key meant for one closes another. Only each thing's
                    // own controls are used here first.
                    if way.primitive == "act.key" {
                        continue;
                    }
                    self.plan = way.clone();
                    let sub_res = Resolution {
                        concept_id: t.concept_id.clone(),
                        concept_name: t.concept_name.clone(),
                        action_id: goal.to_string(),
                        action_name: short_name(goal),
                        act_on: t.concept_id.clone(),
                        ..Default::default()
                    };
                    let (ok, _att) = self.act_and_verify(ctx, &sub_res, way, &t, 0);
                    if ok {
                        closed += 1;
                        report.push(format!(
                            "{} at ({},{}) {} ({})",
                            t.concept_name,
                            t.rect.x0,
                            t.rect.y0,
                            goal.strip_prefix("act.").unwrap_or(goal),
                            self.describe_plan(way)
                        ));
                        done = true;
                        break;
                    }
                }
                // The close did not take although a way is a confident one:
                // investigate the screen for something unusual standing in the
                // way — get rid of it, then try the close again on the clean
                // frame.
                if !done && !dialog_open && !minimize && !popup_only && self.deps.actuator.is_some()
                {
                    let (cleared, note) = self.clear_window_obstructions(
                        ctx,
                        t.rect,
                        x11_window_id_of(&t),
                        &format!("the close of the {} did not take", t.concept_name),
                    );
                    if cleared {
                        if !note.is_empty() {
                            report.push(note);
                        }
                        retry_after_obstruction = true;
                        done = true; // counted as handled for this round; the retry happens next round
                        break;
                    }
                }
                // A window whose minimize button was not found: the window
                // manager minimizes by id, as it closes by id.
                if !done && !dialog_open && minimize && self.deps.actuator.is_some() {
                    let mut wid = 0u32;
                    if let Some(anchor) = &t.anchor {
                        if anchor.prober_id == "x11.windows" {
                            wid = anchor
                                .details
                                .get("id")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0) as u32;
                        }
                    }
                    if wid == 0 {
                        if let Some(w) = self.x11_window_for(&obs_now, &t) {
                            wid = w.id;
                        }
                    }
                    if wid != 0 && self.minimize_window_by_id(ctx, wid) {
                        closed += 1;
                        report.push(format!(
                            "{} at ({},{}) minimized through the window manager (id {})",
                            t.concept_name, t.rect.x0, t.rect.y0, wid
                        ));
                        done = true;
                    }
                }
                // Fallback for a window whose close button was not found: click
                // a safe point of its frame to focus it, verify the focus went
                // there, send Alt+F4; and when it cannot be focused or is off
                // the screen, close it through the window manager by its id.
                if !done
                    && !dialog_open
                    && !minimize
                    && (t.concept_id == C_WINDOW || t.concept_id == "desktop.dialog")
                    && self.deps.actuator.is_some()
                {
                    let mut wid = 0u32;
                    if let Some(anchor) = &t.anchor {
                        if anchor.prober_id == "x11.windows" {
                            wid = anchor
                                .details
                                .get("id")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0) as u32;
                        }
                    }
                    if wid == 0 {
                        if let Some(w) = self.x11_window_for(&obs_now, &t) {
                            wid = w.id;
                        }
                    }
                    if let Some(pt) = self.safe_focus_point(t.rect) {
                        if !covered_by_other {
                            if let Some(act) = self.deps.actuator.clone() {
                                let _ = act.click(ctx, pt.x, pt.y);
                            }
                            sleep_ctx(ctx, Duration::from_millis(150));
                            if self.window_focused(ctx, t.rect) {
                                let key_way = Plan {
                                    goal: goal.to_string(),
                                    primitive: "act.key".into(),
                                    params: HashMap::from([(
                                        "key".to_string(),
                                        Value::from("alt+f4"),
                                    )]),
                                    p: 0.5,
                                    scope: C_WINDOW.into(),
                                    ..Default::default()
                                };
                                self.plan = key_way.clone();
                                let sub_res = Resolution {
                                    concept_id: t.concept_id.clone(),
                                    concept_name: t.concept_name.clone(),
                                    action_id: goal.to_string(),
                                    action_name: short_name(goal),
                                    act_on: t.concept_id.clone(),
                                    ..Default::default()
                                };
                                let (ok, _att) =
                                    self.act_and_verify(ctx, &sub_res, &key_way, &t, 0);
                                if ok {
                                    closed += 1;
                                    report.push(format!(
                                        "{} at ({},{}) closed via focus+Alt+F4",
                                        t.concept_name, t.rect.x0, t.rect.y0
                                    ));
                                    done = true;
                                }
                            }
                        }
                    }
                    if !done && wid != 0 && self.close_window_by_id(ctx, wid) {
                        closed += 1;
                        report.push(format!(
                            "{} at ({},{}) closed through the window manager (id {})",
                            t.concept_name, t.rect.x0, t.rect.y0, wid
                        ));
                        done = true;
                    }
                }
                // The close may have raised the program's own confirmation
                // dialog: answer it with its positive button and confirm the
                // window closes.
                if !done && !minimize && self.deps.actuator.is_some() {
                    if let Some(fresh) = self.observe(ctx, true) {
                        if let Some(d) =
                            self.close_confirm_dialog_for(ctx, &fresh, Some(&t), &program_id)
                        {
                            let mut tid = x11_window_id_of(&t);
                            if tid == 0 {
                                if let Some(w) = self.x11_window_for(&fresh, &t) {
                                    tid = w.id;
                                }
                            }
                            if self.confirm_close_dialog(ctx, &d, tid) {
                                closed += 1;
                                report.push(format!(
                                    "{} at ({},{}) closed after answering its {:?} dialog{}",
                                    t.concept_name,
                                    t.rect.x0,
                                    t.rect.y0,
                                    d.title,
                                    save_dialog_suffix(self)
                                ));
                                done = true;
                            } else if !self.save_dialog_note.is_empty() {
                                let note = self.save_dialog_note.clone();
                                return Err(self.fail(ctx, &note));
                            }
                        }
                    }
                }
                if retry_after_obstruction {
                    // the obstruction was cleared: the next round reads the
                    // clean screen and tries the close again
                    break;
                }
                if !done {
                    report.push(format!(
                        "{} at ({},{}) could not {}",
                        t.concept_name, t.rect.x0, t.rect.y0, verb_fail
                    ));
                } else if count == 0 || closed < count {
                    // Re-observe fresh frame immediately after closing a window
                    // so any stacked window uncovered underneath is detected.
                    break;
                }
            }
        }
        if !unclosed.is_empty() && (count == 0 || closed < count) {
            return Err(self.fail(
                ctx,
                &format!(
                    "did not succeed: {} minimized window(s) could not {} ({})",
                    unclosed.len(),
                    verb_fail,
                    x11_titles(&unclosed)
                ),
            ));
        }
        if count > 0 {
            if closed >= count {
                return self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "{}: {} {} window(s) ({})",
                        ep_request(self),
                        verb,
                        closed,
                        report.join("; ")
                    ),
                );
            }
            // Check if any windows still remain; if none remain, we closed
            // every open window.
            if let Some(obs) = self.observe(ctx, true) {
                let left = self.remaining_windows_for(
                    ctx,
                    &obs,
                    res,
                    &program_id,
                    &where_,
                    close_action,
                    &[keep_id.as_str()],
                );
                if left == 0 {
                    if closed == 0 {
                        if !program_id.is_empty() && !report.is_empty() {
                            // A close was attempted on the window and it is
                            // gone now: the close took effect even though its
                            // confirmation was missed.
                            return self.finish(
                                STATUS_COMPLETED,
                                &format!(
                                    "{}: closed the {} ({})",
                                    ep_request(self),
                                    res.concept_name,
                                    report.join("; ")
                                ),
                            );
                        }
                        if !program_id.is_empty() {
                            // Nothing of the program is open: there is nothing
                            // to close, and the program is not opened just to
                            // be closed.
                            self.event(
                                "judge",
                                &res.concept_id,
                                "",
                                &format!(
                                    "nothing to {} — no {} is on screen",
                                    res.action_name, res.concept_name
                                ),
                            );
                            return self.finish(
                                STATUS_COMPLETED,
                                &format!(
                                    "{}: nothing to close — no {} is on screen",
                                    ep_request(self),
                                    res.concept_name
                                ),
                            );
                        }
                        return self.finish(
                            STATUS_COMPLETED,
                            &format!("{}: no windows were open", ep_request(self)),
                        );
                    }
                    return self.finish(
                        STATUS_COMPLETED,
                        &format!(
                            "{}: {} {} window(s) (no more windows were open)",
                            ep_request(self),
                            verb,
                            closed
                        ),
                    );
                }
                return Err(self.fail(
                    ctx,
                    &format!(
                        "did not succeed: {} {} of {} requested window(s), {} still open ({})",
                        verb,
                        closed,
                        count,
                        left,
                        report.join("; ")
                    ),
                ));
            }
        }
        // Look once more: nothing the request targets (in the requested
        // region) should remain. For one program only its own windows count.
        if let Some(obs) = self.observe(ctx, true) {
            let left = self.remaining_windows_for(
                ctx,
                &obs,
                res,
                &program_id,
                &where_,
                close_action,
                &[keep_id.as_str()],
            );
            if left > 0 {
                let mut notes = report.join("; ");
                if notes.is_empty() {
                    notes = "nothing to close".to_string();
                }
                return Err(self.fail(
                    ctx,
                    &format!("did not succeed: {} window(s) still open ({})", left, notes),
                ));
            }
        }
        if report.is_empty() && closed == 0 && !program_id.is_empty() {
            // Nothing of the program is open: there is nothing to close, and
            // the program is not opened just to be closed.
            self.event(
                "judge",
                &res.concept_id,
                "",
                &format!(
                    "nothing to {} — no {} is on screen",
                    res.action_name, res.concept_name
                ),
            );
            return self.finish(
                STATUS_COMPLETED,
                &format!(
                    "{}: nothing to close — no {} is on screen",
                    ep_request(self),
                    res.concept_name
                ),
            );
        }
        if report.is_empty() {
            report.push("nothing was open".to_string());
        }
        if closed > 0 {
            // Every window of the program: the count is said, so the reply is
            // not a list that leaves the reader to count it.
            return self.finish(
                STATUS_COMPLETED,
                &format!(
                    "{}: {} {} window(s) ({})",
                    ep_request(self),
                    verb,
                    closed,
                    report.join("; ")
                ),
            );
        }
        self.finish(
            STATUS_COMPLETED,
            &format!("{}: {}", ep_request(self), report.join("; ")),
        )
    }

    /// Reports whether a "window" is really a panel strip (the panel runs the
    /// whole width at the top and is sometimes seen as a patch).
    pub fn covered_by_panel(&self, obs: &Observation, rect: Rect) -> bool {
        for pn in obs.evidence(C_PANEL) {
            if pn.rect.intersection(&rect).area() * 10 >= rect.area() * 6 {
                return true;
            }
        }
        false
    }
}

/// Reports whether any of a list of tokens is in `words`.
fn token_in(tokens: &[String], words: &[&str]) -> bool {
    tokens.iter().any(|t| words.contains(&t.as_str()))
}

fn sort_close_targets(
    targets: &mut [Arc<Instance>],
    size: &str,
    where_: &str,
    screen: Rect,
    obs: &Observation,
) {
    targets.sort_by(|a, b| {
        let (ra, rb) = (a.rect, b.rect);
        if size == "bigger" || size == "smaller" {
            if ra.area() != rb.area() {
                if size == "bigger" {
                    return rb.area().cmp(&ra.area());
                }
                return ra.area().cmp(&rb.area());
            }
        }
        let ia = in_screen_region(ra, where_, screen);
        let ib = in_screen_region(rb, where_, screen);
        if ia != ib {
            return ib.cmp(&ia);
        }
        // A clearly better candidate in the named region comes first; of
        // equally good ones (and when no region is named) reading order — top
        // to bottom, then left to right — decides.
        let cs = corner_score(where_, ra, obs) - corner_score(where_, rb, obs);
        if cs > 0.05 {
            return std::cmp::Ordering::Less;
        }
        if cs < -0.05 {
            return std::cmp::Ordering::Greater;
        }
        if (ra.y0 - rb.y0).abs() > 24 {
            return ra.y0.cmp(&rb.y0);
        }
        ra.x0.cmp(&rb.x0)
    });
}

/// The request of the episode being run ("close" when there is none).
pub fn ep_request(r: &Runner) -> String {
    if r.ep
        .as_ref()
        .map(|e| !e.request.is_empty())
        .unwrap_or(false)
    {
        r.ep.as_ref()
            .map(|e| e.request.clone())
            .unwrap_or_else(|| "close".to_string())
    } else {
        "close".to_string()
    }
}

impl Runner {
    /// Lists the application windows the window manager holds minimized: they
    /// run, but nothing of them is on screen except — where the desktop has
    /// one — their panel entry. `concept_id` "" or "program" means any
    /// program; `where_` names a screen region as the request does.
    pub fn minimized_windows(
        &self,
        obs: &Observation,
        concept_id: &str,
        where_: &str,
    ) -> Vec<X11Window> {
        let screen = obs_rect_size(self);
        let mut out: Vec<X11Window> = Vec::new();
        for w in x11_windows_of(obs) {
            if !w.app() || !w.minimized || w.width <= 0 || w.height <= 0 {
                continue;
            }
            if !concept_id.is_empty()
                && concept_id != "program"
                && !self.window_names_program(&w, concept_id)
            {
                continue;
            }
            if !in_screen_region(w.rect(), where_, screen) {
                continue;
            }
            out.push(w);
        }
        // The window a side names ranks first, as it does among the windows on
        // screen.
        if !where_.is_empty() || out.len() > 1 {
            let side_score = |r: Rect| -> i32 {
                let (cx, cy) = r.center();
                match where_ {
                    "right" => cx,
                    "left" => -cx,
                    "bottom" => cy,
                    "top" => -cy,
                    "top-right" => cx - cy,
                    "top-left" => -cx - cy,
                    "bottom-right" => cx + cy,
                    "bottom-left" => -cx + cy,
                    _ => 0,
                }
            };
            out.sort_by(|a, b| {
                let (ra, rb) = (a.rect(), b.rect());
                let ia = in_screen_region(ra, where_, screen);
                let ib = in_screen_region(rb, where_, screen);
                if ia != ib {
                    return ib.cmp(&ia);
                }
                let (sa, sb) = (side_score(ra), side_score(rb));
                if sa != sb {
                    return sb.cmp(&sa);
                }
                if (ra.y0 - rb.y0).abs() > 24 {
                    return ra.y0.cmp(&rb.y0);
                }
                ra.x0.cmp(&rb.x0)
            });
        }
        out
    }

    /// Reports whether the window manager's entry for the window names the
    /// program: its WM_CLASS class or instance names it (or a kind of it). The
    /// title names the program only when the class and instance name no
    /// program at all — a browser page titled after Thunar is still the
    /// browser's window.
    pub fn window_names_program(&self, w: &X11Window, concept_id: &str) -> bool {
        // A crash reporter is never the program being open.
        if crash_reporter_title(w) {
            return false;
        }
        let names = self.program_kind_names(concept_id);
        if names.is_empty() {
            return false;
        }
        let identity = format!("{} {}", w.class, w.instance).to_lowercase();
        for n in &names {
            if name_matches_window(n, &identity) {
                return true;
            }
        }
        if !program_named_by_identity(self.s.graph(), w).is_empty() {
            return false; // the class/instance names another program
        }
        let title = w.title.to_lowercase();
        for n in &names {
            if name_matches_window(n, &title) {
                return true;
            }
        }
        false
    }

    /// Counts the windows of the program (or of its kind) the window manager
    /// lists on screen now, after one more look.
    pub fn program_window_count_now(&mut self, ctx: &Ctx, concept_id: &str) -> i32 {
        let obs = match self.observe(ctx, false) {
            Some(o) => o,
            None => return 0,
        };
        let mut n = 0;
        for w in x11_windows_of(&obs) {
            if !w.app() || w.minimized || w.width <= 0 || w.height <= 0 {
                continue;
            }
            if self.window_names_program(&w, concept_id) {
                n += 1;
            }
        }
        n
    }

    /// Reports whether a process of the program (the binary of one of its own
    /// commands) is running on this computer now (pgrep -x).
    pub fn program_process_running(&self, concept_id: &str) -> bool {
        let g = self.s.graph();
        let mut cids = vec![concept_id.to_string()];
        cids.extend(g.lineage(concept_id));
        for cid in cids {
            for e in g.out(&cid, REL_DONE_BY) {
                let cmd = e.meta_string("cmd");
                if cmd.is_empty()
                    || cmd.contains('{')
                    || cmd.contains('}')
                    || !e.meta_string("action").is_empty()
                {
                    continue;
                }
                let b = command_binary(&cmd);
                if !b.is_empty() && terminal_program_process_running(&b) {
                    return true;
                }
            }
        }
        false
    }

    /// Waits for a window of a program that is starting to appear (its
    /// process is running, its window is not up yet): the window manager's
    /// list is looked at every half second up to the timeout. It reports
    /// whether a window of the program is on screen now (one more than the
    /// baseline before the open).
    pub fn wait_for_program_window(
        &mut self,
        ctx: &Ctx,
        concept_id: &str,
        timeout: Duration,
    ) -> bool {
        let deadline = Instant::now() + scaled_dur(timeout);
        loop {
            if self.program_window_count_now(ctx, concept_id) > self.open_baseline {
                return true;
            }
            if ctx.is_done() || Instant::now() > deadline {
                return false;
            }
            sleep_ctx(ctx, Duration::from_millis(500));
        }
    }

    /// The program's windows on screen (not minimized).
    pub fn visible_program_windows(&self, obs: &Observation, concept_id: &str) -> Vec<X11Window> {
        self.x11_program_windows(obs, concept_id)
            .into_iter()
            .filter(|w| !w.minimized)
            .collect()
    }

    /// Raises a window that is on screen but covered by another one: "open a
    /// terminal" with the terminal behind a full-screen editor means the
    /// terminal is to be seen, not that nothing is to be done.
    pub fn bring_to_front(&mut self, ctx: &Ctx, concept_id: &str, name: &str) -> (bool, String) {
        if self.deps.actuator.is_none() {
            return (false, String::new());
        }
        let obs = match self.recog_ref.clone().or_else(|| self.observe(ctx, false)) {
            Some(o) => o,
            None => return (false, String::new()),
        };
        let ws = self.visible_program_windows(&obs, concept_id);
        if ws.is_empty() {
            return (false, String::new());
        }
        // The application window that is on top now.
        let mut top = X11Window::default();
        for w in x11_windows_of(&obs) {
            if !w.app() || w.minimized || w.width <= 0 || w.height <= 0 {
                continue;
            }
            if w.stack_rank >= top.stack_rank && w.stack_rank > 0 {
                top = w;
            }
        }
        // Without the window manager's stacking order there is nothing to say
        // the window is covered.
        if top.stack_rank == 0 {
            return (false, String::new());
        }
        for w in &ws {
            if w.id == top.id || w.active {
                return (false, String::new()); // its window is the one seen (or focused) already
            }
        }
        let mut best = ws[0].clone();
        for w in &ws[1..] {
            if w.stack_rank > best.stack_rank {
                best = w.clone();
            }
        }
        if best.id == 0 {
            return (false, String::new());
        }
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.run_sync(
                ctx,
                &format!(
                    "wmctrl -i -a 0x{:x} 2>/dev/null || xdotool windowactivate {} 2>/dev/null",
                    best.id, best.id
                ),
            );
        }
        sleep_ctx(ctx, Duration::from_millis(400));
        // Confirm it: the window is the active one now.
        if let Some(after) = self.observe(ctx, false) {
            for w in x11_windows_of(&after) {
                if w.id == best.id && w.active {
                    let mut cover = top.title.clone();
                    if cover.is_empty() {
                        cover = top.class.clone();
                    }
                    if cover.is_empty() {
                        cover = "another window".to_string();
                    }
                    self.event(
                        "act",
                        concept_id,
                        "x11.windows",
                        &format!(
                            "{} was open but covered by {:?}: its window is brought to the front",
                            name, cover
                        ),
                    );
                    return (
                        true,
                        format!(
                            "its window is brought to the front (it was covered by {:?})",
                            cover
                        ),
                    );
                }
            }
        }
        (false, String::new())
    }

    /// Shows a minimized window again through the window manager by its id
    /// (wmctrl -a de-iconifies and activates it).
    pub fn restore_minimized_window(
        &mut self,
        ctx: &Ctx,
        w: &X11Window,
        name: &str,
    ) -> (bool, String) {
        if self.deps.actuator.is_none() || w.id == 0 {
            return (false, String::new());
        }
        self.event(
            "act",
            C_WINDOW,
            "x11.windows",
            &format!(
                "restore the minimized {} window (id {}) through the window manager",
                name, w.id
            ),
        );
        let cmd = format!(
            "wmctrl -i -a 0x{:x} 2>/dev/null || xdotool windowmap {} 2>/dev/null || xdotool windowactivate {} 2>/dev/null",
            w.id, w.id, w.id
        );
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.run_sync(ctx, &cmd);
        }
        let deadline = scaled_deadline(Duration::from_secs(3));
        let mut restored = false;
        let mut activated = false;
        while Utc::now() < deadline {
            if ctx.is_done() {
                return (false, String::new());
            }
            sleep_ctx(ctx, Duration::from_millis(150));
            let obs = match self.observe(ctx, false) {
                Some(o) => o,
                None => continue,
            };
            for xw in x11_windows_of(&obs) {
                if xw.id == w.id && !xw.minimized {
                    if !activated && !xw.active {
                        // wmctrl -a de-iconified the window but the window
                        // manager did not focus it: xdotool activates it.
                        if let Some(act) = self.deps.actuator.clone() {
                            let _ = act.run_sync(
                                ctx,
                                &format!("xdotool windowactivate {} 2>/dev/null", w.id),
                            );
                        }
                        activated = true;
                        break;
                    }
                    restored = true;
                }
            }
            if restored {
                return (
                    true,
                    "its window is shown again (restored from minimized)".to_string(),
                );
            }
        }
        (false, String::new())
    }

    /// Brings a minimized window back on screen: through its panel entry when
    /// the desktop shows one, otherwise through the window manager's own
    /// window switching (Alt+Tab).
    pub fn show_minimized(&mut self, ctx: &Ctx, concept_id: &str, name: &str) -> (bool, String) {
        if self.deps.actuator.is_none() {
            return (false, String::new());
        }
        let obs = match self.observe(ctx, true) {
            Some(o) => o,
            None => return (false, String::new()),
        };
        // A minimized window on another workspace is brought back through the
        // window manager: wmctrl -i -a / xdotool windowactivate de-iconifies it
        // and switches to its workspace.
        let mins = self.minimized_windows(&obs, concept_id, "");
        if !mins.is_empty() {
            let (cur, _) = x11_desktops(&obs);
            for w in &mins {
                let via = format!(
                    "brought back through the window manager (wmctrl -i -a 0x{:x})",
                    w.id
                );
                let mut where_ = String::new();
                if w.desktop >= 0 && cur >= 0 && w.desktop != cur {
                    where_ = format!(
                        " on workspace {} (now on workspace {})",
                        w.desktop + 1,
                        cur + 1
                    );
                }
                self.event(
                    "act",
                    concept_id,
                    "x11.windows",
                    &format!("the {} is minimized{}: {}", name, where_, via),
                );
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.run_sync(
                        ctx,
                        &format!(
                            "wmctrl -i -a 0x{:x} 2>/dev/null || xdotool windowactivate {} 2>/dev/null || xdotool windowmap {} 2>/dev/null",
                            w.id, w.id, w.id
                        ),
                    );
                }
                let deadline = scaled_deadline(Duration::from_secs(4));
                while Utc::now() < deadline && !ctx.is_done() {
                    sleep_ctx(ctx, Duration::from_millis(250));
                    let o = match self.observe(ctx, false) {
                        Some(o) => o,
                        None => break,
                    };
                    for v in x11_windows_of(&o) {
                        if !v.app() || v.minimized {
                            continue;
                        }
                        if concept_id.is_empty()
                            || concept_id == "program"
                            || self.window_names_program(&v, concept_id)
                        {
                            return (true, via);
                        }
                    }
                }
            }
        }
        let via;
        if let Some(entry) = panel_entry(&obs, concept_id) {
            let (cx, cy) = entry.rect.center();
            via = format!("its panel entry at ({},{})", cx, cy);
            self.event(
                "act",
                concept_id,
                "pixel.letters",
                &format!("click the panel entry of the minimized {}", name),
            );
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.click(ctx, cx, cy);
            }
        } else {
            via = "Alt+Tab".to_string();
            self.event(
                "act",
                concept_id,
                "",
                &format!(
                    "no panel entry names the minimized {}: switch windows with Alt+Tab",
                    name
                ),
            );
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.tap_key(ctx, "tab", Some(&["alt".to_string()]));
            }
        }
        let deadline = scaled_deadline(Duration::from_secs(4));
        while Utc::now() < deadline {
            if ctx.is_done() {
                return (false, via);
            }
            sleep_ctx(ctx, Duration::from_millis(250));
            let obs = match self.observe(ctx, false) {
                Some(o) => o,
                None => return (false, via),
            };
            for w in x11_windows_of(&obs) {
                if !w.app() || w.minimized {
                    continue;
                }
                if concept_id.is_empty()
                    || concept_id == "program"
                    || self.window_names_program(&w, concept_id)
                {
                    return (true, via);
                }
            }
        }
        (false, via)
    }

    /// Evaluates the program's own instances on the observation — named by
    /// its own evidence (its window's class/title from the window manager,
    /// its label, its taught pattern), never by the generic "program" anchor
    /// every application window carries.
    pub fn program_instances(
        &self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        concept_id: &str,
        max_anchors: i32,
    ) -> Vec<Arc<Instance>> {
        if concept_id.is_empty() {
            return Vec::new();
        }
        let space = self.s.clone();
        let ev = space.new_evaluator(obs);
        if concept_id == C_WINDOW {
            let mut out = ev.evaluate(ctx, C_WINDOW, max_anchors);
            // Every application window the window manager lists is a window
            // with its whole frame: it stands beside what the pixels proposed.
            let mut seen: HashSet<u32> = HashSet::new();
            for w in x11_windows_of(obs) {
                if !w.app()
                    || w.minimized
                    || w.width <= 20
                    || w.height <= 20
                    || seen.contains(&w.id)
                {
                    continue;
                }
                seen.insert(w.id);
                out.push(x11_instance(&w));
            }
            return out;
        }
        if is_program_concept(space.graph(), concept_id) {
            let mut out = ev.evaluate_direct(ctx, concept_id, max_anchors);
            // The window manager lists the program's windows with the
            // window's whole frame: the window manager's window stands beside
            // a fragment recognized from a word on it.
            let mut name = concept_id.to_string();
            if let Some(c) = space.graph().get(concept_id) {
                if !c.name.is_empty() {
                    name = c.name.clone();
                }
            }
            let mut seen: HashSet<u32> = HashSet::new();
            for w in self.x11_program_windows(obs, concept_id) {
                if w.minimized || w.width <= 0 || w.height <= 0 || seen.contains(&w.id) {
                    continue;
                }
                seen.insert(w.id);
                out.push(x11_program_instance(&w, concept_id, &name));
            }
            return out;
        }
        ev.evaluate(ctx, concept_id, max_anchors)
    }

    /// Returns the program whose windows alone a closing request is about
    /// ("close all thunar instances", "close the terminal", "minimize
    /// firefox"), or "" when the request is about the desktop's windows in
    /// general.
    pub fn close_program_scope(&self, res: &Resolution) -> String {
        if res.concept_id == "desktop" || res.concept_id == "display" || res.concept_id == C_WINDOW
        {
            return String::new();
        }
        if !self.s.graph().is_a(&res.concept_id, "program") {
            return String::new();
        }
        let mut id = res.act_on.clone();
        if id.is_empty() || self.s.graph().is_a(&id, "action") {
            id = res.concept_id.clone();
        }
        id
    }

    /// The remembered constraint that forbids an action (act.close,
    /// act.minimize) on a window target, with the name of the thing it
    /// protects ("terminal").
    pub fn constraint_blocking_window(
        &self,
        action_id: &str,
        obs: &Observation,
        t: &Instance,
    ) -> (Option<SemanticElement>, String) {
        if self.deps.undo || self.s.memory().constraints_for_action(action_id).is_empty() {
            return (None, String::new());
        }
        let cons = self.s.memory().constraints_for_action(action_id);
        let mut w: Option<X11Window> = None;
        if let Some(xw) = self.x11_window_for(obs, t) {
            w = Some(xw);
        }
        for c in &cons {
            let v = match c.value.as_ref().and_then(|v| v.as_object()) {
                Some(v) => v,
                None => continue,
            };
            let cid = v.get("conceptId").and_then(|x| x.as_str()).unwrap_or("");
            match cid.trim().to_lowercase().as_str() {
                "" | "window" | "desktop.window" => return (Some(c.clone()), String::new()),
                _ => {}
            }
            if cid.eq_ignore_ascii_case(&t.concept_id) {
                return (Some(c.clone()), self.concept_name(cid));
            }
            if let Some(w) = &w {
                if self.window_names_program(w, cid) {
                    return (Some(c.clone()), self.concept_name(cid));
                }
            }
        }
        (None, String::new())
    }

    /// `constraint_blocking_window` for a window the window manager listed (a
    /// minimized window has no pixel instance).
    pub fn constraint_blocking_x11_window(
        &self,
        action_id: &str,
        w: &X11Window,
    ) -> (Option<SemanticElement>, String) {
        if self.deps.undo {
            return (None, String::new());
        }
        let cons = self.s.memory().constraints_for_action(action_id);
        for c in &cons {
            let v = match c.value.as_ref().and_then(|v| v.as_object()) {
                Some(v) => v,
                None => continue,
            };
            let cid = v.get("conceptId").and_then(|x| x.as_str()).unwrap_or("");
            match cid.trim().to_lowercase().as_str() {
                "" | "window" | "desktop.window" => return (Some(c.clone()), String::new()),
                _ => {}
            }
            if self.window_names_program(w, cid) {
                return (Some(c.clone()), self.concept_name(cid));
            }
        }
        (None, String::new())
    }

    /// Counts the windows the request targets that are still on screen in the
    /// named region.
    pub fn remaining_windows(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        res: &Resolution,
        program_id: &str,
        where_: &str,
    ) -> i32 {
        self.remaining_windows_for(ctx, obs, res, program_id, where_, "act.close", &[])
    }

    pub fn remaining_windows_for(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        res: &Resolution,
        program_id: &str,
        where_: &str,
        action_id: &str,
        keep: &[&str],
    ) -> i32 {
        let _ = res;
        let screen = obs_rect_size(self);
        let space = self.s.clone();
        let ev = space.new_evaluator(obs);
        let keep_id = keep.first().copied().unwrap_or("");
        if !program_id.is_empty() {
            let wins = self.x11_program_windows(obs, program_id);
            if !wins.is_empty() {
                let mut rem: Vec<X11Window> = Vec::new();
                for w in wins {
                    // A window a remembered constraint protects is not one
                    // left to close: it stays open by the user's own wish.
                    if self
                        .constraint_blocking_x11_window(action_id, &w)
                        .0
                        .is_some()
                    {
                        continue;
                    }
                    if !w.minimized && in_screen_region(w.rect(), where_, screen) {
                        rem.push(w);
                    }
                }
                return self.count_real_windows(ctx, obs, &rem);
            }
            let mut n = 0;
            let mut seen: HashSet<Rect> = HashSet::new();
            for inst in self.program_instances(ctx, obs, program_id, 12) {
                if !inst.identified || instance_minimized(&inst) {
                    continue;
                }
                for w in ev.evaluate(ctx, C_WINDOW, 24) {
                    if !w.identified
                        || instance_minimized(&w)
                        || self.looks_like_menu(&ev, w.rect)
                        || self.covered_by_panel(obs, w.rect)
                        || !in_screen_region(w.rect, where_, screen)
                    {
                        continue;
                    }
                    if inst.rect.overlaps(&w.rect) && seen.insert(w.rect) {
                        n += 1;
                    }
                }
            }
            return n;
        }
        let ws = x11_windows_of(obs);
        if !ws.is_empty() {
            let mut rem: Vec<X11Window> = Vec::new();
            for w in ws {
                if self
                    .constraint_blocking_x11_window(action_id, &w)
                    .0
                    .is_some()
                {
                    continue;
                }
                // A window the request keeps open ("close all except the
                // terminal") is not one left to close.
                if !keep_id.is_empty() && self.window_names_program(&w, keep_id) {
                    continue;
                }
                if w.app() && !w.minimized && in_screen_region(w.rect(), where_, screen) {
                    rem.push(w);
                }
            }
            return self.count_real_windows(ctx, obs, &rem);
        }
        let mut n = 0;
        for w in ev.evaluate(ctx, C_WINDOW, 24) {
            if w.identified
                && !instance_minimized(&w)
                && !self.looks_like_menu(&ev, w.rect)
                && !self.covered_by_panel(obs, w.rect)
                && in_screen_region(w.rect, where_, screen)
            {
                n += 1;
            }
        }
        n
    }

    /// Closes minimized windows as they are, through the window manager
    /// (EWMH _NET_CLOSE_WINDOW), by window id. Returns how many are confirmed
    /// gone and the ones still listed.
    pub fn close_minimized(&mut self, ctx: &Ctx, ws: &[X11Window]) -> (i32, Vec<X11Window>) {
        if self.deps.actuator.is_none() || ws.is_empty() {
            return (0, ws.to_vec());
        }
        let mut ids: HashSet<u32> = HashSet::new();
        for w in ws {
            if w.id == 0 {
                continue;
            }
            ids.insert(w.id);
            self.event(
                "act",
                "",
                "x11.windows",
                &format!(
                    "close the window {:?} (id {}) through the window manager",
                    w.title, w.id
                ),
            );
            let cmd = format!(
                "wmctrl -i -c 0x{:x} 2>/dev/null || xdotool windowclose {}",
                w.id, w.id
            );
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.run_sync(ctx, &cmd);
            }
        }
        if ids.is_empty() {
            return (0, ws.to_vec());
        }
        let deadline = scaled_deadline(Duration::from_secs(3));
        while Utc::now() < deadline {
            if ctx.is_done() {
                break;
            }
            sleep_ctx(ctx, Duration::from_millis(100));
            let obs = match self.observe(ctx, false) {
                Some(o) => o,
                None => break,
            };
            let mut left = 0;
            for w in x11_windows_of(&obs) {
                if w.app() && ids.contains(&w.id) {
                    left += 1;
                }
            }
            if left == 0 {
                return (ids.len() as i32, Vec::new());
            }
        }
        let left: Vec<X11Window>;
        match self.observe(ctx, false) {
            Some(obs) => {
                left = x11_windows_of(&obs)
                    .into_iter()
                    .filter(|w| w.app() && ids.contains(&w.id))
                    .collect();
            }
            None => left = ws.to_vec(),
        }
        (ids.len() as i32 - left.len() as i32, left)
    }

    /// Reconciles the pixel window targets with the window manager's list:
    /// splits a pixel target that spans several of the window manager's
    /// windows into those windows, and adds windows the pixels did not find.
    pub fn reconcile_with_x11(
        &self,
        targets: Vec<Arc<Instance>>,
        obs: &Arc<Observation>,
        res: &Resolution,
        program_id: &str,
    ) -> Vec<Arc<Instance>> {
        let _ = res;
        let xw = x11_windows_of(obs);
        if xw.is_empty() {
            return targets;
        }
        let mut apps: Vec<X11Window> = Vec::new();
        for w in xw {
            // Every application window the window manager lists is a window —
            // the window manager's list is the ground truth.
            if !w.app() || w.minimized || w.width <= 0 || w.height <= 0 || w.title.is_empty() {
                continue;
            }
            if !program_id.is_empty() && !self.window_names_program(&w, program_id) {
                continue;
            }
            apps.push(w);
        }
        if apps.is_empty() {
            return targets;
        }
        let space = self.s.clone();
        let ev = space.new_evaluator(obs);
        let mut covered: HashSet<usize> = HashSet::new();
        let mut out: Vec<Arc<Instance>> = Vec::new();
        for t in targets {
            // A window the window manager already listed is itself exactly
            // that window: it is not split or replaced by the windows that
            // happen to lie at the same place.
            let id = x11_window_id_of(&t);
            if id != 0 {
                out.push(t);
                for (i, w) in apps.iter().enumerate() {
                    if w.id == id {
                        covered.insert(i);
                    }
                }
                continue;
            }
            let mut inside: Vec<usize> = Vec::new();
            for (i, w) in apps.iter().enumerate() {
                let wr = w.rect();
                if wr.is_empty() {
                    continue;
                }
                let inter = wr.intersection(&t.rect).area();
                if inter * 10 >= wr.area() * 6 && inter * 10 >= t.rect.area() * 3 {
                    inside.push(i);
                }
            }
            if inside.len() >= 2 {
                for i in &inside {
                    out.push(x11_instance(&apps[*i]));
                    covered.insert(*i);
                }
                continue;
            }
            if inside.len() == 1 && t.concept_id != C_WINDOW && t.concept_id != "desktop.dialog" {
                // A pixel guess that lies on an application window is that
                // window: the window manager's record of it is what is acted
                // on and closed.
                out.push(x11_instance(&apps[inside[0]]));
                covered.insert(inside[0]);
                continue;
            }
            out.push(t);
            for i in &inside {
                covered.insert(*i);
            }
        }
        for (i, w) in apps.iter().enumerate() {
            if !covered.contains(&i) && !self.looks_like_menu(&ev, w.rect()) {
                out.push(x11_instance(w));
            }
        }
        out
    }

    /// Reports whether a close target is a popup (a popup window the window
    /// manager lists, a menu or popup the pixels found) — never a program's
    /// window.
    pub fn popup_target(&self, obs: &Observation, t: &Instance) -> bool {
        if let Some(w) = self.x11_window_for(obs, t) {
            return popup_like_window(&w);
        }
        t.concept_id == C_MENU || t.concept_id == "desktop.popup"
    }

    /// Reports whether the window manager's active window lies over the rect
    /// (after a click meant to focus it).
    pub fn window_focused(&mut self, ctx: &Ctx, rct: Rect) -> bool {
        let obs = match self.observe(ctx, false) {
            Some(o) => o,
            None => return false,
        };
        for w in x11_windows_of(&obs) {
            if !w.active {
                continue;
            }
            let wr = w.rect();
            if wr.iou(&rct) >= 0.5 {
                return true;
            }
            // A bigger window that contains the target is the window on top
            // of it, not the target.
            if wr.contains_rect(&rct) && wr.area() > rct.area() * 3 / 2 {
                continue;
            }
            if wr.overlaps(&rct) {
                return true;
            }
        }
        false
    }

    /// Returns a point of the window's frame that is on screen and is not one
    /// of its buttons: a click there only gives it the keyboard focus.
    pub fn safe_focus_point(&self, rct: Rect) -> Option<Point> {
        let screen = obs_rect_size(self);
        let vis = rct.intersection(&screen);
        if vis.is_empty() || vis.w() < 10 || vis.h() < 4 {
            return None;
        }
        let mut band =
            Rect::new(rct.x0, rct.y0, rct.x1, rct.y1.min(rct.y0 + 30)).intersection(&screen);
        if band.is_empty() || band.h() < 4 {
            band = vis;
        }
        let mut x = band.x0 + (band.w() / 4).min(140);
        if x < band.x0 + 6 {
            x = band.x0 + 6;
        }
        if x >= band.x1 - 4 {
            x = band.x1 - 6;
        }
        let y = band.y0 + band.h() / 2;
        Some(Point::new(x, y))
    }

    /// Closes a window through the window manager (EWMH _NET_CLOSE_WINDOW) by
    /// its id, and confirms the window manager no longer lists it.
    pub fn close_window_by_id(&mut self, ctx: &Ctx, id: u32) -> bool {
        if self.deps.actuator.is_none() || id == 0 {
            return false;
        }
        self.event(
            "act",
            C_WINDOW,
            "x11.windows",
            &format!("close the window (id {}) through the window manager", id),
        );
        let cmd = format!(
            "wmctrl -i -c 0x{:x} 2>/dev/null || xdotool windowclose {}",
            id, id
        );
        if let Some(act) = self.deps.actuator.clone() {
            if act.run_sync(ctx, &cmd).is_err() {
                return false;
            }
        }
        let deadline = scaled_deadline(Duration::from_secs(3));
        while Utc::now() < deadline {
            if ctx.is_done() {
                return false;
            }
            sleep_ctx(ctx, Duration::from_millis(120));
            let obs = match self.observe(ctx, false) {
                Some(o) => o,
                None => continue,
            };
            if x11_window_in_obs(&obs, id).is_none() {
                return true;
            }
        }
        false
    }

    /// Brings the desktop's own icons back into view when the windows on the
    /// workspace cover them: every visible application window is minimized
    /// (what "show desktop" does). It reports whether anything was hidden.
    pub fn uncover_desktop(&mut self, ctx: &Ctx) -> bool {
        if self.deps.actuator.is_none() || ctx.is_done() {
            return false;
        }
        let obs = match self.observe(ctx, false) {
            Some(o) => o,
            None => return false,
        };
        let mut ids: Vec<u32> = Vec::new();
        for w in x11_windows_of(&obs) {
            if !w.app() || w.minimized || w.override_redirect {
                continue;
            }
            if w.width < 120 || w.height < 80 {
                continue;
            }
            ids.push(w.id);
        }
        if ids.is_empty() {
            return false;
        }
        self.event(
            "act",
            "desktop.icon",
            "x11.windows",
            &format!("the icon is hidden behind {} window(s) on the workspace: showing the desktop to reach it", ids.len()),
        );
        let mut minimized = 0;
        for id in ids {
            if self.minimize_window_by_id(ctx, id) {
                minimized += 1;
            }
        }
        minimized > 0
    }

    /// Minimizes a window through the window manager by its id.
    pub fn minimize_window_by_id(&mut self, ctx: &Ctx, id: u32) -> bool {
        if self.deps.actuator.is_none() || id == 0 {
            return false;
        }
        self.event(
            "act",
            C_WINDOW,
            "x11.windows",
            &format!("minimize the window (id {}) through the window manager", id),
        );
        let cmd = format!(
            "xdotool windowminimize {} 2>/dev/null || wmctrl -i -r 0x{:x} -b add,hidden",
            id, id
        );
        if let Some(act) = self.deps.actuator.clone() {
            if act.run_sync(ctx, &cmd).is_err() {
                return false;
            }
        }
        let deadline = scaled_deadline(Duration::from_secs(3));
        while Utc::now() < deadline {
            if ctx.is_done() {
                return false;
            }
            sleep_ctx(ctx, Duration::from_millis(120));
            let obs = match self.observe(ctx, false) {
                Some(o) => o,
                None => continue,
            };
            for w in x11_windows_of(&obs) {
                if w.id == id && (w.minimized || w.width == 0 || w.height == 0) {
                    return true;
                }
            }
        }
        false
    }

    /// Picks the program that realizes a kind ("web browser") when the request
    /// names the kind itself: an installed program that is that kind first;
    /// otherwise one that fits this desktop and has the most known ways to be
    /// installed.
    pub fn realize_kind(&mut self, kind: &str) -> String {
        let g = Arc::clone(self.s.graph());
        if kind.is_empty() || kind == "program" {
            return String::new();
        }
        let de = self.active_de();
        let mut best = String::new();
        let mut best_score = -1i32;
        for e in g.in_(kind, REL_IS_A) {
            let sub = e.from.clone();
            if sub == kind || !g.is_a(&sub, "program") {
                continue;
            }
            let mut fits = false;
            let mut ways = 0i32;
            for ce in g.out(&sub, REL_DONE_BY) {
                let cmd = ce.meta_string("cmd");
                if cmd.is_empty() || ce.meta_bool("delegate") {
                    continue;
                }
                let req = ce.meta_string("requires").to_lowercase();
                if req.is_empty()
                    || req == "none"
                    || (!de.is_empty() && req == de)
                    || self.on_screen(&req)
                {
                    fits = true;
                }
                if ce.meta_string("action") == "act.install" || cmd.contains("{installer}") {
                    ways += 1;
                }
            }
            if !fits {
                continue;
            }
            let mut score = ways;
            if self.any_command_installed(&sub) {
                score += 100;
            }
            if score > best_score {
                best_score = score;
                best = sub;
            } else if score == best_score && !best.is_empty() {
                if let Some(a) = g.get(&sub) {
                    if let Some(b) = g.get(&best) {
                        if a.prior > b.prior {
                            best = sub;
                        }
                    }
                }
            }
        }
        best
    }

    /// Installs and multiplies: the ways that install a program.
    pub fn install_ways(&mut self, act_on: &str, res: &Resolution) -> (Vec<String>, Vec<String>) {
        let mut ways: Vec<String> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let cmds = self.commands_for(
            &Resolution {
                concept_id: act_on.to_string(),
                act_on: act_on.to_string(),
                action_id: "act.install".into(),
                concept_name: res.concept_name.clone(),
                ..Default::default()
            },
            &Plan {
                command: true,
                ..Default::default()
            },
        );
        let mut installs: Vec<String> = Vec::new();
        for raw in cmds {
            if raw.contains("{installer}") {
                installs.push(raw);
            }
        }
        let installs = prefer_archive_installs(&installs);
        let pkg = launch_package(self, act_on);
        let (w, skipped) = filter_snap_stub_installs(&installs, &pkg, snap_stub_package);
        for raw in skipped {
            let msg = format!(
                "the distribution's package ({:?}) is only a snap wrapper: skipped — the program's own archive installs it",
                raw
            );
            self.event("plan", act_on, "", &msg);
            self.s
                .memory()
                .record_event("plan", act_on, &res.concept_name, &msg, 0);
            notes.push("the distribution's package is only a snap wrapper".to_string());
        }
        ways.extend(w);
        (ways, notes)
    }

    /// Reports whether a way only hands the job to the desktop's default
    /// ("exo-open --launch WebBrowser", "xdg-open …"): the launcher being on
    /// the computer says nothing about the program itself being installed.
    pub fn command_delegates(&self, concept_id: &str, cmd: &str) -> bool {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            return false;
        }
        let bin = command_binary(cmd);
        for e in self.s.graph().out(concept_id, REL_DONE_BY) {
            if !e.meta_bool("delegate") {
                continue;
            }
            let dc = e.meta_string("cmd");
            let dc = dc.trim();
            if dc == cmd || (!bin.is_empty() && bin == command_binary(dc)) {
                return true;
            }
        }
        false
    }

    /// Reports whether at least one candidate command for a known program
    /// concept exists on this computer (or matches a .desktop entry).
    pub fn any_command_installed(&mut self, concept_id: &str) -> bool {
        let cmds = self.commands_for(
            &Resolution {
                concept_id: concept_id.to_string(),
                act_on: concept_id.to_string(),
                action_id: "act.open".into(),
                ..Default::default()
            },
            &Plan {
                command: true,
                ..Default::default()
            },
        );
        for c in cmds {
            if self.command_delegates(concept_id, &c) {
                continue;
            }
            let fields: Vec<&str> = c.split_whitespace().collect();
            if let Some(first) = fields.first() {
                if !first.starts_with('{') && command_works_cached(first) {
                    return true;
                }
            }
        }
        if let Some(c) = self.s.graph().get(concept_id) {
            // A desktop entry named after the concept may only run the
            // desktop's generic launcher: that is not a browser installed.
            let real = |cmd: &str| -> bool {
                !cmd.is_empty()
                    && !self.command_delegates(concept_id, cmd)
                    && command_works_cached(&command_binary(cmd))
            };
            let (cmd, found) = find_installed_app(&c.name);
            if found && real(&cmd) {
                return true;
            }
            for a in &c.aliases {
                let (cmd, found) = find_installed_app(a);
                if found && real(&cmd) {
                    return true;
                }
            }
        }
        false
    }

    /// Handles requests to launch/open a program that is not a known concept
    /// in the graph: probes locally whether it is installed, launches it if
    /// found, or fails immediately with a clear explanation if not.
    pub fn handle_unknown_program(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let name = res
            .params
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if name.is_empty() {
            return Ok(());
        }
        let fact_key = format!("installed:{}", name.to_lowercase());
        let mut cmd = String::new();
        let mut installed: bool;
        if let Some(f) = self.s.memory().get_fact(&fact_key) {
            if let Some(s) = f.value.as_str().filter(|s| !s.is_empty()) {
                cmd = s.to_string();
                installed = true;
            } else {
                installed = f.value.as_bool().unwrap_or(false);
            }
        } else {
            let (c, ok) = find_installed_app(&name);
            cmd = c;
            installed = ok;
            if installed {
                self.s.memory().set_fact(
                    &fact_key,
                    "program",
                    serde_json::json!(cmd),
                    1.0,
                    "probe",
                    Duration::from_secs(120),
                );
            } else {
                self.s.memory().set_fact(
                    &fact_key,
                    "program",
                    Value::Bool(false),
                    1.0,
                    "probe",
                    Duration::from_secs(120),
                );
            }
        }
        if !installed {
            let msg = format!(
                "{:?} is not installed on this computer (checked PATH and desktop applications)",
                name
            );
            self.event("judge", "program", "env.installed", &msg);
            return Err(self.fail(ctx, &msg));
        }
        self.event(
            "plan",
            "program",
            "env.installed",
            &format!("found {:?} installed ({}): launching", name, cmd),
        );
        if self.deps.actuator.is_none() {
            return Err(self.fail(
                ctx,
                &format!("found {:?} ({}) but no actuator is available", name, cmd),
            ));
        }
        self.before = self.windows_before();
        self.s
            .memory()
            .record_action("program", &name, &format!("launch {}", cmd));
        if let Some(act) = self.deps.actuator.clone() {
            if let Err(err) = act.run(ctx, &cmd) {
                return Err(self.fail(
                    ctx,
                    &format!("could not launch {:?} ({}): {}", name, cmd, err),
                ));
            }
        }
        // Confirm a new window appears (best-effort short wait).
        let exp = Arc::new(ExpectationState {
            concept_id: C_WINDOW.into(),
            concept_name: format!("{} window", name),
            min_ms: 250,
            max_ms: 4000,
            ..Default::default()
        });
        if let Some(ep) = self.ep.as_mut() {
            ep.expectations = vec![exp.clone()];
        }
        let inst = Arc::new(Instance {
            concept_id: "program".into(),
            concept_name: name.clone(),
            ..Default::default()
        });
        let mut exps = vec![exp.clone()];
        if self.verify(ctx, res, &mut exps, &inst, Utc::now()) {
            self.s.memory().set_fact(
                "last.opened",
                "program",
                serde_json::json!(name),
                0.95,
                "action",
                Duration::ZERO,
            );
            return self.finish(STATUS_COMPLETED, &format!("launched {} ({})", name, cmd));
        }
        Err(self.fail(
            ctx,
            &format!(
                "started {} ({}), but no window appeared within 4s",
                name, cmd
            ),
        ))
    }

    /// Performs a fast, bounded local filesystem search without invoking an
    /// LLM or hanging on virtual filesystems.
    pub fn find_in_filesystem(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let query = res
            .params
            .get("query")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if query.is_empty() {
            return Err(self.fail(ctx, "no file or pattern name was given to search for"));
        }
        let raw_path = res
            .params
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let root = expand_path(raw_path);
        self.event(
            "plan",
            &res.concept_id,
            "env.fs-find",
            &format!("searching for {:?} under {}", query, root),
        );
        self.subtask(2, &format!("Search {} for {:?}", root, query), true, None);
        let search_start = Instant::now();
        let low_query = query.to_lowercase();
        let is_glob = query.contains('*') || query.contains('?') || query.contains('[');
        let skip_dirs: HashSet<&str> = ["/proc", "/sys", "/dev", "/run", "/snap"]
            .into_iter()
            .collect();
        let skip_names: HashSet<&str> = [".git", "node_modules", ".cache", "__pycache__"]
            .into_iter()
            .collect();
        let root_depth = path_depth(&root);
        let max_depth = if root == "/" { 6 } else { 8 };
        const MAX_MATCHES: usize = 20;
        let mut matches: Vec<String> = Vec::new();
        let mut stack: Vec<(PathBuf, i32)> = vec![(PathBuf::from(&root), 0)];
        let mut visited = 0usize;
        while let Some((dir, depth)) = stack.pop() {
            if ctx.is_done()
                || search_start.elapsed() > Duration::from_secs(5)
                || matches.len() >= MAX_MATCHES
            {
                break;
            }
            visited += 1;
            if visited > 40000 {
                break; // bounded: a huge tree does not stall the task
            }
            let entries = match std::fs::read_dir(&dir) {
                Ok(e) => e,
                Err(_) => continue,
            };
            for entry in entries.flatten() {
                if ctx.is_done()
                    || search_start.elapsed() > Duration::from_secs(5)
                    || matches.len() >= MAX_MATCHES
                {
                    break;
                }
                let p = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                if is_dir {
                    let ps = p.to_string_lossy().into_owned();
                    if skip_dirs.contains(ps.as_str()) || skip_names.contains(name.as_str()) {
                        continue;
                    }
                    if depth + 1 > max_depth {
                        continue;
                    }
                }
                let low_name = name.to_lowercase();
                let matched = if is_glob {
                    glob_match(&low_query, &low_name)
                } else {
                    low_name.contains(&low_query)
                };
                if matched {
                    matches.push(p.to_string_lossy().into_owned());
                    if matches.len() >= MAX_MATCHES {
                        break;
                    }
                }
                if is_dir {
                    stack.push((p, depth + 1));
                }
            }
        }
        let dur_ms = search_start.elapsed().as_millis() as i64;
        self.s.memory().set_fact(
            "last.found.query",
            &res.concept_id,
            serde_json::json!(query),
            1.0,
            "probe",
            Duration::from_secs(300),
        );
        self.s.memory().set_fact(
            "last.found",
            &res.concept_id,
            serde_json::json!(matches),
            1.0,
            "probe",
            Duration::from_secs(300),
        );
        if matches.is_empty() {
            let msg = format!(
                "no files matching {:?} found in {} ({}ms)",
                query, root, dur_ms
            );
            self.event_nums(
                "met",
                &res.concept_id,
                "env.fs-find",
                &msg,
                &[0, 5000, dur_ms],
            );
            self.s.memory().record_event(
                "goal-met",
                &res.concept_id,
                &res.concept_name,
                &msg,
                dur_ms,
            );
            return self.finish(STATUS_COMPLETED, &msg);
        }
        let mut shown = matches.clone();
        let mut more = String::new();
        if shown.len() > 5 {
            more = format!(" (+{} more)", shown.len() - 5);
            shown.truncate(5);
        }
        let msg = format!(
            "found {} match(es) for {:?} in {} ({}ms): {}{}",
            matches.len(),
            query,
            root,
            dur_ms,
            shown.join(", "),
            more
        );
        self.event_nums(
            "met",
            &res.concept_id,
            "env.fs-find",
            &msg,
            &[0, 5000, dur_ms],
        );
        self.s
            .memory()
            .record_event("goal-met", &res.concept_id, &res.concept_name, &msg, dur_ms);
        self.finish(STATUS_COMPLETED, &msg)
    }

    /// Brings the window of the program a request names ("switch to the
    /// terminal window") to the front: the window manager is asked to
    /// activate it, and the window manager's own list is read to confirm the
    /// window is the active one.
    pub fn switch_to_window(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        act_on: &str,
    ) -> anyhow::Result<()> {
        let obs = match self.observe(ctx, true) {
            Some(o) => o,
            None => return Err(self.cancel(ctx)),
        };
        let mut cands: Vec<X11Window> = Vec::new();
        for w in self.x11_program_windows(&obs, act_on) {
            if w.width > 60 && w.height > 40 {
                cands.push(w);
            }
        }
        if cands.is_empty()
            && (act_on == C_WINDOW
                || act_on == "desktop"
                || act_on == "display"
                || act_on.is_empty())
        {
            for w in x11_windows_of(&obs) {
                if w.app() && w.width > 60 && w.height > 40 {
                    cands.push(w);
                }
            }
        }
        if cands.is_empty() {
            return Err(self.fail(
                ctx,
                &format!(
                    "no window of the {} is on screen to switch to",
                    res.concept_name
                ),
            ));
        }
        // The frontmost window of the program (highest stacking rank).
        cands.sort_by(|a, b| tag_rank(b.stack_rank).cmp(&tag_rank(a.stack_rank)));
        let w = cands[0].clone();
        self.event(
            "act",
            act_on,
            "",
            &format!(
                "switch to the {} window ({:?}): the window manager activates it",
                res.concept_name, w.title
            ),
        );
        self.subtask(
            3,
            &format!("Switch to the {} window", res.concept_name),
            true,
            None,
        );
        if self.deps.actuator.is_none() {
            return Err(self.fail(ctx, "no way to switch windows here"));
        }
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.run_sync(
                ctx,
                &format!(
                    "wmctrl -i -a 0x{:x} 2>/dev/null || xdotool windowactivate {} 2>/dev/null",
                    w.id, w.id
                ),
            );
        }
        let deadline = scaled_deadline(Duration::from_secs(4));
        let mut active = false;
        while Utc::now() < deadline && !ctx.is_done() {
            sleep_ctx(ctx, Duration::from_millis(200));
            let o = match self.observe(ctx, false) {
                Some(o) => o,
                None => continue,
            };
            for cw in x11_windows_of(&o) {
                if cw.id == w.id && cw.active {
                    active = true;
                    break;
                }
            }
            if !active {
                for cw in self.x11_program_windows(&o, act_on) {
                    if cw.active {
                        active = true;
                        break;
                    }
                }
            }
            if active {
                break;
            }
        }
        if !active {
            return Err(self.fail(
                ctx,
                &format!(
                    "the {} window could not be made the active window",
                    res.concept_name
                ),
            ));
        }
        self.finish(
            STATUS_COMPLETED,
            &format!("switched to the {} window ({})", res.concept_name, w.title),
        )
    }

    /// The program a workspace-move request moves ("move the calculator to
    /// workspace 2"), or "" when the request is not a move.
    pub fn workspace_move_program(&self, res: &Resolution, text: &str) -> String {
        let mut moving = false;
        for w in ["move", "send", "put", "take", "bring", "shift"] {
            if format!(" {} ", text).contains(&format!(" {} ", w)) {
                moving = true;
                break;
            }
        }
        if !moving {
            return String::new();
        }
        let same = |id: &str| {
            matches!(
                id,
                "" | "workspace" | "desktop" | "display" | "window" | "background"
            ) || id == C_WINDOW
        };
        if !same(&res.act_on) {
            return res.act_on.clone();
        }
        if !same(&res.concept_id) {
            return res.concept_id.clone();
        }
        let (wid, _) = window_concept_in_text(self.s.graph(), text);
        if !wid.is_empty() {
            return wid;
        }
        if text.contains("window") || text.contains(" it ") {
            return "active".to_string();
        }
        String::new()
    }

    /// Moves every window of the program (or the active window) to the given
    /// virtual desktop (0-based) through the window manager (_NET_WM_DESKTOP)
    /// and verifies the window manager now lists each of them on that
    /// desktop.
    pub fn move_window_to_workspace(
        &mut self,
        ctx: &Ctx,
        prog: &str,
        target: i32,
        n: i32,
    ) -> (String, bool) {
        let obs = match self.observe(ctx, false) {
            Some(o) if self.deps.actuator.is_some() => o,
            _ => return (String::new(), false),
        };
        #[derive(Clone)]
        struct MoveTarget {
            id: u32,
            title: String,
        }
        let mut wins: Vec<MoveTarget> = Vec::new();
        let mut seen: HashSet<u32> = HashSet::new();
        let mut add =
            |wins: &mut Vec<MoveTarget>, seen: &mut HashSet<u32>, id: u32, title: &str| {
                if id == 0 || !seen.insert(id) {
                    return;
                }
                wins.push(MoveTarget {
                    id,
                    title: title.to_string(),
                });
            };
        let all = x11_windows_of(&obs);
        if prog == "active" || prog.is_empty() {
            let mut pick: Option<X11Window> = None;
            for w in &all {
                if w.active && w.app() && !w.minimized {
                    pick = Some(w.clone());
                    break;
                }
            }
            if pick.is_none() {
                for w in &all {
                    if w.app() && !w.minimized && w.width > 80 && w.height > 60 {
                        pick = Some(w.clone());
                        break;
                    }
                }
            }
            if let Some(p) = pick {
                add(&mut wins, &mut seen, p.id, &p.title);
            }
        } else {
            // All windows of the program (the window manager lists them,
            // minimized ones included) — the same scope rule as closing a
            // whole program.
            for w in self.x11_program_windows(&obs, prog) {
                if w.width <= 0 || w.height <= 0 {
                    continue;
                }
                add(&mut wins, &mut seen, w.id, &w.title);
            }
            // A window on another workspace is unmapped and absent from the
            // on-screen snapshot: the window manager's client list still
            // knows it.
            for c in x11_window_desktops_fn(&th_config::display()) {
                if c.desktop == -1 {
                    continue; // on every workspace (sticky): not this program's window
                }
                let cw = X11Window {
                    id: c.id,
                    class: c.class.clone(),
                    instance: c.instance.clone(),
                    title: c.title.clone(),
                    desktop: c.desktop,
                    width: 1,
                    height: 1,
                    ..Default::default()
                };
                if !self.window_names_program(&cw, prog) {
                    continue;
                }
                add(&mut wins, &mut seen, c.id, &c.title);
            }
        }
        if wins.is_empty() {
            self.event(
                "judge",
                "workspace",
                "x11.windows",
                &format!(
                    "no window of {} on the desktop to move to workspace {}",
                    prog,
                    target + 1
                ),
            );
            return (String::new(), false);
        }
        let raw = self.raw.clone();
        let actuator = self.deps.actuator.clone();
        for w in &wins {
            self.event(
                "act",
                "workspace",
                "x11.windows",
                &format!(
                    "move the window {:?} (id {}) to workspace {} of {} through the window manager",
                    w.title,
                    w.id,
                    target + 1,
                    n
                ),
            );
            let cmd = format!(
                "wmctrl -i -r 0x{:x} -t {} 2>/dev/null || xdotool set_desktop_for_window {} {}",
                w.id, target, w.id, target
            );
            let res = match (&raw, &actuator) {
                (Some(r), _) => r.run_sync(ctx, &cmd),
                (None, Some(a)) => a.run_sync(ctx, &cmd),
                _ => Ok(()),
            };
            if let Err(err) = res {
                self.event(
                    "judge",
                    "workspace",
                    "",
                    &format!("the window manager could not move the window: {}", err),
                );
            }
        }
        // Verify: every window of the program is on the target workspace as
        // the window manager reports it.
        let ids: Vec<u32> = wins.iter().map(|w| w.id).collect();
        let mut left;
        let deadline = scaled_deadline(Duration::from_secs(3));
        while Utc::now() < deadline {
            if ctx.is_done() {
                return (String::new(), false);
            }
            sleep_ctx(ctx, Duration::from_millis(150));
            left = self.windows_left_off_workspace(ctx, &ids, target);
            if left.is_empty() {
                break;
            }
        }
        left = self.windows_left_off_workspace(ctx, &ids, target);
        if !left.is_empty() {
            self.event(
                "judge",
                "workspace",
                "x11.windows",
                &format!(
                    "{} of {} window(s) did not reach workspace {} of {}",
                    left.len(),
                    wins.len(),
                    target + 1,
                    n
                ),
            );
            return (String::new(), false);
        }
        if wins.len() == 1 {
            self.event_nums(
                "met",
                "workspace",
                "x11.windows",
                &format!("the window manager put the window {:?} on workspace {} of {} (its _NET_WM_DESKTOP changed)", wins[0].title, target + 1, n),
                &[100, 2500, 0],
            );
            return (
                format!(
                    "moved the window {:?} to workspace {} of {}",
                    wins[0].title,
                    target + 1,
                    n
                ),
                true,
            );
        }
        let titles: Vec<String> = wins.iter().map(|w| w.title.clone()).collect();
        self.event_nums(
            "met",
            "workspace",
            "x11.windows",
            &format!(
                "the window manager put all {} window(s) on workspace {} of {} (their _NET_WM_DESKTOP changed)",
                wins.len(),
                target + 1,
                n
            ),
            &[100, 2500, 0],
        );
        (
            format!(
                "moved the {} windows ({}) to workspace {} of {}",
                wins.len(),
                titles.join(", "),
                target + 1,
                n
            ),
            true,
        )
    }

    fn windows_left_off_workspace(&mut self, ctx: &Ctx, ids: &[u32], target: i32) -> Vec<u32> {
        let mut left: Vec<u32> = Vec::new();
        let o = self.observe(ctx, false);
        let display = th_config::display();
        for id in ids {
            if let Some(o) = &o {
                if let Some(cur) = x11_window_in_obs(o, *id) {
                    if cur.desktop == target {
                        continue;
                    }
                }
            }
            if let Some(d) = x11_desktop_of_window(&display, *id) {
                if d == target {
                    continue;
                }
            }
            left.push(*id);
        }
        left
    }

    /// Waits for the workspace to be the given one: the window manager's
    /// current desktop, else the switcher's shaded cell.
    pub fn workspace_now(&mut self, ctx: &Ctx, target: i32, n: i32) -> bool {
        let _ = n;
        let deadline = scaled_deadline(Duration::from_secs(3));
        while Utc::now() < deadline {
            if let Some(o) = self.observe(ctx, false) {
                let (now, _) = x11_desktops(&o);
                if now >= 0 {
                    if now == target {
                        self.event_nums(
                            "met",
                            "workspace",
                            "x11.windows",
                            &format!("the window manager's current desktop is {} now", target + 1),
                            &[100, 2000, 0],
                        );
                        return true;
                    }
                } else {
                    let (_, cur) = pager_cells(&o);
                    if cur == target {
                        self.event_nums(
                            "met",
                            "workspace",
                            "pixel.pager",
                            &format!(
                                "the switcher shades cell {} as the current workspace now",
                                target + 1
                            ),
                            &[100, 2000, 0],
                        );
                        return true;
                    }
                }
            }
            sleep_ctx(ctx, Duration::from_millis(150));
        }
        false
    }

    /// Finds the panel clock and confirms it is on a real panel: the clock
    /// whose text was read as a time (pixel.panel-clock), or a clock instance
    /// lying on a full-width panel along a screen edge.
    pub fn panel_clock_on_panel(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
    ) -> Option<Arc<Instance>> {
        // The clock's own prober is run here: on a frame that did not change
        // the concepts are kept and their probers are not run again, and the
        // clock's text may have been unreadable on the frame that did.
        let _ = self.s.ensure_evidence(ctx, obs, "de.panel-clock", 0);
        let mut panels: Vec<Rect> = Vec::new();
        for pn in obs.evidence(C_PANEL) {
            let pr = pn.rect.clamp(obs.w, obs.h);
            if pr.w() < 200.max(obs.w / 2)
                || pr.h() < 14
                || pr.h() > obs.h / 6
                || strip_in_window(obs, pr)
            {
                continue;
            }
            if pr.y0 > 4 && pr.y1 < obs.h - 4 && pr.x0 > 4 && pr.x1 < obs.w - 4 {
                continue;
            }
            panels.push(pr);
        }
        let on_panel = |inst: &Arc<Instance>| -> bool {
            let (cx, cy) = inst.rect.center();
            panels.iter().any(|p| p.pad(6).contains_point(cx, cy))
        };
        let space = self.s.clone();
        let mut best: Option<Arc<Instance>> = None;
        for inst in space.new_evaluator(obs).evaluate(ctx, "de.panel-clock", 12) {
            if !inst.identified {
                continue;
            }
            let anchor = match &inst.anchor {
                Some(a) => a,
                None => continue,
            };
            if anchor.prober_id == "pixel.panel-clock" && (panels.is_empty() || on_panel(&inst)) {
                return Some(inst);
            }
            if on_panel(&inst)
                && best
                    .as_ref()
                    .map(|b| inst.posterior > b.posterior)
                    .unwrap_or(true)
            {
                best = Some(inst);
            }
        }
        best
    }
}

/// The window manager's titles of a list of windows, quoted and joined.
pub fn x11_titles(ws: &[X11Window]) -> String {
    ws.iter()
        .map(|w| format!("{:?}", w.title))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Reports whether a concept is a program (or a kind of one): its instances
/// are program windows, named by evidence of their own.
pub fn is_program_concept(g: &Graph, id: &str) -> bool {
    id == "program" || (!id.is_empty() && g.is_a(id, "program"))
}

/// Reports whether the request asks for every window of its target ("close
/// all thunar instances", "close every thunar window", "close both terminal
/// windows"), not one.
pub fn wants_all_windows(request: &str) -> bool {
    for tok in tokenize(request) {
        match tok.as_str() {
            "all" | "every" | "each" | "everything" | "both" => return true,
            _ => {}
        }
    }
    false
}

/// Reports whether the instance is a minimized window the window manager
/// lists: it has nothing of its own on screen — only a saved rectangle which
/// another window's pixels may occupy.
pub fn instance_minimized(inst: &Instance) -> bool {
    match &inst.anchor {
        Some(a) if a.prober_id == "x11.windows" => a
            .details
            .get("minimized")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        _ => false,
    }
}

/// Reports whether a program name is written in a window's class/instance or
/// title. A short name ("vi", "sh", "R") is matched as a whole word only.
pub fn name_matches_window(name: &str, text: &str) -> bool {
    if name.is_empty() || text.is_empty() {
        return false;
    }
    if name.chars().count() >= 4 {
        return text.contains(name);
    }
    text.split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'))
        .any(|w| w == name)
}

/// The panel item that stands for the program on screen: the label inside a
/// panel that names it (a task list button reading its name).
pub fn panel_entry(obs: &Observation, concept_id: &str) -> Option<Arc<Evidence>> {
    if concept_id.is_empty() || concept_id == "program" {
        return None;
    }
    let panels = obs.evidence(C_PANEL);
    for e in obs.evidence(concept_id) {
        if e.prober_id != "pixel.letters" {
            continue;
        }
        for pn in &panels {
            if pn.rect.pad(2).contains_rect(&e.rect) {
                return Some(e);
            }
        }
    }
    None
}

/// Reports the application window at the top of the stack and the window at
/// the instance's rect when those differ: `(top, self, covered)`.
pub fn top_window_over(obs: Option<&Observation>, inst: &Instance) -> (X11Window, X11Window, bool) {
    let obs = match obs {
        Some(o) if !inst.rect.is_empty() => o,
        _ => return (X11Window::default(), X11Window::default(), false),
    };
    let id = x11_window_id_of(inst);
    let mut top = X11Window::default();
    let mut me = X11Window::default();
    for w in x11_windows_of(obs) {
        if !w.app() || w.minimized || w.width <= 0 || w.height <= 0 || w.stack_rank == 0 {
            continue;
        }
        if w.stack_rank >= top.stack_rank {
            top = w.clone();
        }
        if id != 0 {
            if w.id == id {
                me = w;
            }
            continue;
        }
        if w.rect().iou(&inst.rect) >= 0.5 && w.stack_rank > me.stack_rank {
            me = w;
        }
    }
    if top.id == 0 || me.id == 0 || top.id == me.id || me.active {
        return (top, me, false);
    }
    (top, me, true)
}

/// A window instance as the window manager describes it.
pub fn x11_instance(w: &X11Window) -> Arc<Instance> {
    let id = format!("x11-{}", w.id);
    let now = Utc::now();
    let mut details: HashMap<String, Value> = HashMap::new();
    details.insert("static".into(), Value::Bool(true));
    details.insert("title".into(), Value::from(w.title.clone()));
    details.insert("class".into(), Value::from(w.class.clone()));
    details.insert("id".into(), Value::from(w.id));
    details.insert("active".into(), Value::Bool(w.active));
    Arc::new(Instance {
        id: id.clone(),
        concept_id: C_WINDOW.into(),
        concept_name: "window".into(),
        rect: w.rect(),
        prior: 1.0,
        posterior: 0.9,
        identified: true,
        evaluated_at: now,
        anchor: Some(Arc::new(Evidence {
            id,
            concept_id: C_WINDOW.into(),
            prober_id: "x11.windows".into(),
            conf: 0.9,
            rect: w.rect(),
            details,
            at: now,
            ..Default::default()
        })),
        ..Default::default()
    })
}

/// The window manager's id of an instance the window manager listed (0 for
/// an instance found only by the pixels).
pub fn x11_window_id_of(inst: &Instance) -> u32 {
    match &inst.anchor {
        Some(a) if a.prober_id == "x11.windows" => {
            a.details.get("id").and_then(|v| v.as_u64()).unwrap_or(0) as u32
        }
        _ => 0,
    }
}

/// Finds a window of the window manager's list by its id.
pub fn x11_window_by_id(ws: &[X11Window], id: u32) -> Option<X11Window> {
    ws.iter().find(|w| w.id == id).cloned()
}

/// Reports whether another listed application window lies at (mostly over)
/// the same place as `r`: windows of one program opened at the same spot lie
/// exactly on one another, and a click at r's close button closes whichever
/// of them is on top, not the one meant.
pub fn stacked_x11_window(r: Rect, all: &[X11Window], self_id: u32) -> bool {
    if r.is_empty() || self_id == 0 {
        return false;
    }
    for w in all {
        if w.id == self_id || w.minimized || !w.app() || w.width <= 0 || w.height <= 0 {
            continue;
        }
        if w.rect().iou(&r) >= 0.5 {
            return true;
        }
    }
    false
}

/// A point of a window that no other listed window covers (the title band
/// first: a click there only focuses).
pub fn uncovered_point(r: Rect, all: &[X11Window], self_id: u32) -> (i32, i32, bool) {
    if r.is_empty() {
        return (0, 0, false);
    }
    let mut candidates: Vec<(i32, i32)> = Vec::new();
    // A dense grid, right to left (a window partly under another usually
    // shows on its right and lower side), the title band first — but not the
    // band's right end (the window buttons) nor its left end (the icon).
    for fy in 0..=12 {
        for fx in (1..=12).rev() {
            let x = r.x0 + r.w() * fx / 13;
            let mut y = r.y0 + 8 + fy * 10;
            if fy > 2 {
                y = r.y0 + r.h() * fy / 13;
            } else if x > r.x1 - 140 || x < r.x0 + 48 || y > r.y0 + 26 {
                continue;
            }
            candidates.push((x, y));
        }
    }
    let covered = |x: i32, y: i32| -> bool {
        for w in all {
            if w.id == self_id || w.minimized || !w.app() {
                continue;
            }
            let wr = w.rect();
            // The target's own window (found by the pixels, so without the
            // window manager's id here) does not cover itself. When the
            // window manager's id is known the target is exactly `self`
            // (skipped above), so any other window over it does cover it.
            if self_id == 0 && (wr.iou(&r) >= 0.5 || r.contains_rect(&wr) || wr.contains_rect(&r)) {
                continue;
            }
            if wr.contains_point(x, y) {
                return true;
            }
        }
        false
    };
    for (x, y) in candidates {
        if r.contains_point(x, y) && !covered(x, y) {
            return (x, y, true);
        }
    }
    (0, 0, false)
}

/// Reports whether a close request is about a popup surface (a panel's clock
/// calendar, a menu, "that popup") rather than a program's window or dialog:
/// popups only are closed then — the calculator under a clock popup stays.
pub fn popup_only_request(request: &str, res: Option<&Resolution>) -> bool {
    let res = match res {
        Some(r) => r,
        None => return false,
    };
    let low = request.to_lowercase();
    // A menu named by the concept alone ("close a menu") is closed the
    // graph's way (Escape); only a popup/calendar/clock-popup request takes
    // the popup-only path.
    if res.concept_id == "desktop.popup" || res.concept_id == "de.panel-clock" {
        return true;
    }
    low.contains("popup") || low.contains("calendar") || low.contains("clock menu")
}

/// Reports whether a window the window manager lists is a popup surface — a
/// dialog, utility, popup, menu or combo window, or an override-redirect
/// window — rather than a program's window, a panel, the desktop or a dock.
pub fn popup_like_window(w: &X11Window) -> bool {
    if w.minimized || w.width <= 0 || w.height <= 0 {
        return false;
    }
    let t = w.type_.to_lowercase();
    if t.contains("desktop") || t.contains("dock") || t.contains("panel") {
        return false;
    }
    t.contains("dialog")
        || t.contains("utility")
        || t.contains("popup")
        || t.contains("menu")
        || t.contains("combo")
        || w.override_redirect
}

/// Reports whether a window the window manager lists can be the clock's
/// popup: an application window, or the panel's own popup — a
/// dialog/utility/popup/menu window or an override-redirect popup.
pub fn clock_popup_window(w: &X11Window) -> bool {
    if w.minimized || w.width < 60 || w.height < 40 {
        return false;
    }
    if w.title.is_empty() && w.class.is_empty() && w.instance.is_empty() {
        return false;
    }
    if w.app() {
        return true;
    }
    let t = w.type_.to_lowercase();
    if t.contains("desktop") {
        return false;
    }
    t.contains("dialog")
        || t.contains("utility")
        || t.contains("popup")
        || t.contains("menu")
        || t.contains("combo")
        || w.override_redirect
}

/// Reports whether a command-line tool exists on this computer.
pub fn tool_available(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let first = name.split_whitespace().next().unwrap_or("");
    std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {} >/dev/null 2>&1", first))
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Reports whether a command on this computer can really run: some packages
/// are only wrappers (Ubuntu's firefox is a snap stub). The check reads the
/// file (a stub is a small text script, a real program is ELF): it never runs
/// the command.
pub fn command_works(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let first = name.split_whitespace().next().unwrap_or("");
    let exe = match which(first) {
        Some(e) => e,
        None => return false,
    };
    let mut f = match std::fs::File::open(&exe) {
        Ok(f) => f,
        Err(_) => return true, // exists but unreadable: let the caller try it
    };
    use std::io::Read;
    let mut head = [0u8; 4096];
    let n = f.read(&mut head).unwrap_or(0);
    let head = &head[..n];
    if head.len() >= 4 && head[0] == 0x7f && head[1] == b'E' && head[2] == b'L' && head[3] == b'F' {
        return true; // a real binary
    }
    let body = String::from_utf8_lossy(head).to_lowercase();
    if !body.contains("snap") {
        return true; // a script, but not a snap wrapper
    }
    // A snap wrapper only works when the snap is installed.
    let mut base = Path::new(&exe)
        .file_name()
        .map(|x| x.to_string_lossy().into_owned())
        .unwrap_or_default();
    if let Some(stripped) = base.strip_suffix(".wrapper") {
        base = stripped.to_string();
    }
    Path::new(&format!("/snap/bin/{}", base)).exists()
}

/// Finds an executable on PATH (Go's `exec.LookPath`).
pub fn which(name: &str) -> Option<String> {
    if name.contains('/') {
        let p = Path::new(name);
        return if p.is_file() {
            Some(name.to_string())
        } else {
            None
        };
    }
    let path = std::env::var("PATH").ok()?;
    for dir in path.split(':') {
        let cand = Path::new(dir).join(name);
        if cand.is_file() {
            return Some(cand.to_string_lossy().into_owned());
        }
    }
    None
}

const COMMAND_WORKS_TTL: Duration = Duration::from_secs(30);

type CommandWorksCache = HashMap<String, (Instant, bool)>;

fn command_works_cache() -> &'static Mutex<CommandWorksCache> {
    static CACHE: OnceLock<Mutex<CommandWorksCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Seeds the command-probe cache for a test (Go's tests write
/// `commandWorksCache.good[name]` directly): `command_works_cached` answers
/// `good` for `name` until the cache is dropped (`forget_command_works`).
#[cfg(test)]
pub(crate) fn seed_command_works_cache_for_test(name: &str, good: bool) {
    let key = name.split_whitespace().next().unwrap_or("").to_string();
    command_works_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, (Instant::now(), good));
}

/// `command_works` with the short cache: the planner asks about the same
/// commands many times in one pass, and each answer starts a process.
pub fn command_works_cached(name: &str) -> bool {
    let key = name.split_whitespace().next().unwrap_or("").to_string();
    {
        let cache = command_works_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((at, good)) = cache.get(&key) {
            if at.elapsed() < COMMAND_WORKS_TTL {
                return *good;
            }
        }
    }
    let good = command_works(name);
    command_works_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, (Instant::now(), good));
    good
}

/// Drops the cached answers: an install just changed what the computer has.
pub fn forget_command_works() {
    command_works_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    find_app_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

/// Returns the first of the candidate tools that is installed here.
pub fn pick_tool(candidates: &[String]) -> String {
    for c in candidates {
        if tool_available(c) {
            return c.clone();
        }
    }
    String::new()
}

/// Resolves ~ and standard prefixes to an absolute path.
pub fn expand_path(p: &str) -> String {
    let p = p.trim();
    if p.is_empty() {
        return home_dir().unwrap_or_else(|| "/".to_string());
    }
    if p == "~" || p.starts_with("~/") {
        if let Some(h) = home_dir() {
            if p == "~" {
                return h;
            }
            return format!("{}/{}", h.trim_end_matches('/'), &p[2..]);
        }
    }
    p.to_string()
}

fn home_dir() -> Option<String> {
    let h = std::env::var("HOME").ok().filter(|h| !h.is_empty())?;
    Some(h)
}

type FindAppCache = HashMap<String, (Instant, String, bool)>;

fn find_app_cache() -> &'static Mutex<FindAppCache> {
    static CACHE: OnceLock<Mutex<FindAppCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The desktop-entry directories `find_installed_app` scans. The tests point
/// it at an empty directory with `TH_XDG_APP_DIRS` (a colon-separated list,
/// like `PATH`) so the machine's own installed browsers are not seen.
fn xdg_app_dirs() -> Vec<String> {
    if let Ok(v) = std::env::var("TH_XDG_APP_DIRS") {
        return v
            .split(':')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();
    }
    let mut dirs = vec![
        "/usr/share/applications".to_string(),
        "/usr/local/share/applications".to_string(),
    ];
    if let Some(h) = home_dir() {
        dirs.push(format!("{}/.local/share/applications", h));
    }
    dirs
}

/// Probes the local machine (PATH + standard XDG .desktop entries) for a
/// program by name. Returns the executable command and true if installed.
pub fn find_installed_app(name: &str) -> (String, bool) {
    let key = name.trim().to_lowercase();
    if key.is_empty() {
        return (String::new(), false);
    }
    {
        let cache = find_app_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, cmd, ok)) = cache.get(&key) {
            if at.elapsed() < Duration::from_secs(20) {
                return (cmd.clone(), *ok);
            }
        }
    }
    let (cmd, ok) = find_installed_app_uncached(name);
    find_app_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, (Instant::now(), cmd.clone(), ok));
    (cmd, ok)
}

fn find_installed_app_uncached(name: &str) -> (String, bool) {
    let raw = name.trim();
    if raw.is_empty() {
        return (String::new(), false);
    }
    let low = raw.to_lowercase();
    let candidates = vec![
        raw.to_string(),
        low.clone(),
        low.replace(' ', "-"),
        low.replace(' ', ""),
    ];
    let mut seen: HashSet<String> = HashSet::new();
    for c in candidates {
        if c.is_empty()
            || c.contains('/')
            || c.chars().any(|ch| " \t\n;&|$`".contains(ch))
            || !seen.insert(c.clone())
        {
            continue;
        }
        if which(&c).is_some() {
            return (c, true);
        }
    }
    // Scan XDG desktop entry directories.
    for dir in xdg_app_dirs() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for e in entries.flatten() {
            let fname = e.file_name().to_string_lossy().into_owned();
            if !fname.ends_with(".desktop") {
                continue;
            }
            let base = fname.trim_end_matches(".desktop").to_lowercase();
            let data = match std::fs::read_to_string(e.path()) {
                Ok(d) => d,
                Err(_) => continue,
            };
            let mut entry_name = String::new();
            let mut exec_line = String::new();
            let mut in_main = false;
            for line in data.split('\n') {
                let line = line.trim();
                if line.starts_with('[') {
                    in_main = line == "[Desktop Entry]";
                    continue;
                }
                if !in_main {
                    continue;
                }
                if let Some(rest) = line.strip_prefix("Name=") {
                    if entry_name.is_empty() {
                        entry_name = rest.trim().to_string();
                    }
                } else if let Some(rest) = line.strip_prefix("Exec=") {
                    if exec_line.is_empty() {
                        exec_line = rest.trim().to_string();
                    }
                }
            }
            if exec_line.is_empty() {
                continue;
            }
            if base == low
                || entry_name.to_lowercase() == low
                || base.ends_with(&format!(".{}", low))
            {
                // Strip %u/%f/%F field codes and verify binary exists.
                let clean: Vec<&str> = exec_line
                    .split_whitespace()
                    .filter(|f| !f.starts_with('%'))
                    .collect();
                if clean.is_empty() {
                    continue;
                }
                let bin = clean[0].trim_matches(|c| c == '"' || c == '\'');
                if which(bin).is_some() {
                    return (clean.join(" "), true);
                }
            }
        }
    }
    (String::new(), false)
}

/// Puts a program's own release archive before the distribution's package of
/// it. The order within each kind is kept.
pub fn prefer_archive_installs(ways: &[String]) -> Vec<String> {
    let mut archive: Vec<String> = Vec::new();
    let mut packages: Vec<String> = Vec::new();
    for w in ways {
        if install_command_for_package(w) {
            packages.push(w.clone());
        } else {
            archive.push(w.clone());
        }
    }
    archive.extend(packages);
    archive
}

/// Leaves out the package manager's install of a program's distribution
/// package when that package is only a snap wrapper (`is_stub` reports it).
pub fn filter_snap_stub_installs(
    ways: &[String],
    pkg: &str,
    is_stub: fn(&str) -> bool,
) -> (Vec<String>, Vec<String>) {
    let mut kept: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for w in ways {
        if !pkg.is_empty() && install_command_for_package(w) && is_stub(pkg) {
            skipped.push(w.clone());
            continue;
        }
        kept.push(w.clone());
    }
    (kept, skipped)
}

/// Reports whether an install way is the package manager installing the
/// program's own package by name ("{installer} install -y {name}") — as
/// opposed to the program's own release archive.
pub fn install_command_for_package(raw: &str) -> bool {
    raw.contains("{installer}") && raw.contains("{name}")
}

/// Reports whether the distribution's package named `pkg` is only a wrapper
/// that installs a snap.
pub fn snap_stub_package(pkg: &str) -> bool {
    if pkg.is_empty() || !tool_available("apt-cache") {
        return false;
    }
    if let Ok(out) = std::process::Command::new("apt-cache")
        .arg("show")
        .arg(pkg)
        .output()
    {
        if out.status.success() && !out.stdout.is_empty() {
            return apt_show_is_snap_stub(&String::from_utf8_lossy(&out.stdout));
        }
    }
    // The package name may be provided by a snap wrapper under another name:
    // the candidate policy names that package.
    match std::process::Command::new("apt-cache")
        .arg("policy")
        .arg(pkg)
        .output()
    {
        Ok(pol) if pol.status.success() && !pol.stdout.is_empty() => {
            String::from_utf8_lossy(&pol.stdout)
                .to_lowercase()
                .contains("snap")
        }
        _ => false,
    }
}

/// Reads `apt-cache show` output for a package and reports whether it is a
/// snap wrapper.
pub fn apt_show_is_snap_stub(show: &str) -> bool {
    for para in show.split("\n\n") {
        let low = para.to_lowercase();
        if !low.contains("package:") {
            continue;
        }
        for line in low.split('\n') {
            let line = line.trim();
            if line.starts_with("pre-depends:") || line.starts_with("depends:") {
                if line.contains("snapd") {
                    return true;
                }
            } else if line.starts_with("version:") {
                if line.contains("snap") {
                    return true;
                }
            } else if line.starts_with("description") {
                if line.contains("snap")
                    && (line.contains("install") || line.contains("transitional"))
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Reports whether the request explicitly asks to work without showing it.
pub fn behind_the_scenes(request: &str) -> bool {
    let l = request.to_lowercase();
    for s in [
        "in the background",
        "in background",
        "behind the scenes",
        "without a terminal",
        "no terminal",
        "without showing",
        "without opening",
        "silently",
        "no windows",
        "no gui",
        "headless",
        "directly",
        "as fast as possible",
        "efficiently",
        "without any ui",
        "maximally effective",
        "maximally effectively",
        "most effective",
        "most effectively",
        "as effectively as possible",
        "as efficiently as possible",
        "most efficient",
        "most efficiently",
    ] {
        if l.contains(s) {
            return true;
        }
    }
    false
}

/// The share of sampled pixels of a rect that differ between two frames — a
/// deterministic grid, so a blinking cursor is nearly nothing and a screen of
/// new text is a lot.
pub fn region_diff_ratio(a: Option<&Observation>, b: Option<&Observation>, r: Rect) -> f64 {
    let (a, b) = match (a, b) {
        (Some(a), Some(b)) if a.w == b.w && a.h == b.h => (a, b),
        _ => return 0.0,
    };
    let r = r.clamp(a.w, a.h);
    if r.area() == 0 {
        return 0.0;
    }
    let step = 2.max(r.w().min(r.h()) / 40);
    let mut changed = 0i32;
    let mut n = 0i32;
    let mut y = r.y0;
    while y < r.y1 {
        let mut x = r.x0;
        while x < r.x1 {
            n += 1;
            let ia = (y * a.w + x) as usize;
            let ib = (y * b.w + x) as usize;
            if let (Some(pa), Some(pb)) = (a.pix.get(ia), b.pix.get(ib)) {
                if dist(*pa, *pb) > 40 {
                    changed += 1;
                }
            }
            x += step;
        }
        y += step;
    }
    if n == 0 {
        0.0
    } else {
        changed as f64 / n as f64
    }
}

/// The share of pixels of a rect that differ from its background (for the
/// terminal reading).
pub fn read_terminal_said(obs: Option<&Arc<Observation>>, r: Rect) -> String {
    let obs = match obs {
        Some(o) => o,
        None => return String::new(),
    };
    let r = r.clamp(obs.w, obs.h);
    if r.w() < 40 || r.h() < 20 {
        return String::new();
    }
    let px = Pixels::new(obs.clone(), "desktop.output");
    let bg = line_background(&px, r);
    let mut bands = text_bands(&px, r, bg);
    if bands.is_empty() {
        return String::new();
    }
    if bands.len() > 6 {
        bands = bands[bands.len() - 6..].to_vec(); // the last lines: the result is at the bottom
    }
    let mut lines: Vec<String> = Vec::new();
    for b in bands {
        let rd = read_line(&px, b, None);
        let t = rd.text.trim().to_string();
        if !t.is_empty() {
            lines.push(t);
        }
    }
    lines.join(" ")
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// A short path under /tmp for a file a typed command line names: the whole
/// line is typed into the terminal, and every character is a key that can
/// land twice.
pub fn temp_path(prefix: &str) -> String {
    let dir = std::env::temp_dir();
    let pid = std::process::id();
    let seq = TEMP_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    dir.join(format!("{}{}-{}", prefix, pid, seq))
        .to_string_lossy()
        .into_owned()
}

/// Where the visible terminal's shell writes the exit code of the command it
/// just ran.
pub fn exit_marker_path() -> String {
    temp_path(".te-")
}

/// Reads the exit code the shell wrote when the command ended.
pub fn read_exit_marker(path: &str) -> Option<i32> {
    let s = std::fs::read_to_string(path).ok()?;
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    s.parse::<i32>().ok()
}

/// Appends what the terminal shows after a colon, when it shows anything
/// readable at all.
pub fn said_suffix(s: &str) -> String {
    let s = s.trim();
    if s.is_empty() {
        String::new()
    } else {
        format!(": {}", s)
    }
}

/// Collapses a string to lowercase letters and digits for fuzzy matching of a
/// read line.
pub fn compact_for_match(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Reports whether a line read off the screen is noise (a cursor glyph, the
/// edge of a scroll bar) rather than text: a couple of characters, or mostly
/// punctuation.
pub fn junk_text_line(l: &str) -> bool {
    let mut good = 0i32;
    let mut bad = 0i32;
    for c in l.chars() {
        if c.is_ascii_alphanumeric() {
            good += 1;
        } else if c != ' ' {
            bad += 1;
        }
    }
    if good + bad == 0 {
        return true;
    }
    if good < 2 {
        return true;
    }
    bad > good
}

/// Reports the shell error a command printed, when the text holds one.
pub fn shell_error_in(out: &str) -> String {
    let low = out.to_lowercase();
    for s in [
        "command not found",
        "no such file or directory",
        "permission denied",
        "cannot ",
        "can't open",
        "is a directory",
        "not a directory",
        "syntax error",
        "invalid option",
        "unrecognized option",
        "operation not permitted",
        "read-only file system",
        "no space left",
        "segmentation fault",
    ] {
        if let Some(i) = low.find(s) {
            let lo = i.saturating_sub(24);
            let hi = out.len().min(i + s.len() + 8);
            // Byte indices from the lowercased copy may fall on a char
            // boundary of the original: clamp them to valid boundaries.
            let mut lo = lo.min(out.len());
            while lo > 0 && !out.is_char_boundary(lo) {
                lo -= 1;
            }
            let mut hi = hi.max(lo);
            while hi < out.len() && !out.is_char_boundary(hi) {
                hi += 1;
            }
            return out[lo..hi].trim().to_string();
        }
    }
    String::new()
}

/// Reports whether a package manager's failure is about its package list
/// rather than about the package.
pub fn looks_like_missing_index(msg: &str) -> bool {
    let m = msg.to_lowercase();
    for s in [
        "unable to locate package",
        "no installation candidate",
        "has no installation candidate",
        "cannot locate",
        "not available, but is referred to",
        "could not resolve",
        "no match for argument",
    ] {
        if m.contains(s) {
            return true;
        }
    }
    false
}

/// Reports whether a closing request names something to leave open.
pub fn says_except(request: &str) -> bool {
    let low = request.to_lowercase();
    for w in [
        "except",
        "other than",
        "apart from",
        "but not",
        "but the ",
        "excluding",
        "leave the ",
        "leaving the ",
        "keeping the ",
    ] {
        if low.contains(w) {
            return true;
        }
    }
    false
}

/// Reports whether a button read on a window's header band is the right-most
/// button there: no other window button was seen to its right.
pub fn rightmost_header_button(s: &Space, obs: &Arc<Observation>, band: Rect, btn: Rect) -> bool {
    if btn.is_empty() {
        return false;
    }
    for b in s
        .new_evaluator(obs)
        .evaluate(&Ctx::background(), "desktop.window-button", 12)
    {
        if !b.identified || b.rect.is_empty() {
            continue;
        }
        if b.rect.x0 >= btn.x1 - 2
            && b.rect.x1 <= btn.x1 + 120
            && band.pad(6).contains_rect(&b.rect)
        {
            return false; // a button sits to its right: this one is not the last
        }
    }
    true
}

/// Reports whether a button read on a header belongs to another window lying
/// over it: the button sits inside that other window's frame.
pub fn button_of_another_window(ws: &[X11Window], id: u32, btn: Rect) -> bool {
    if btn.is_empty() {
        return false;
    }
    let mut owner: Option<X11Window> = None;
    for w in ws {
        if !w.app() || w.minimized || w.width <= 0 {
            continue;
        }
        if w.rect().contains_rect(&btn) {
            let better = match &owner {
                None => true,
                Some(o) => {
                    w.stack_rank > o.stack_rank
                        || (w.stack_rank == o.stack_rank && o.id == id && w.id != id)
                }
            };
            if better {
                owner = Some(w.clone());
            }
        }
    }
    owner.map(|o| o.id != id).unwrap_or(false)
}

/// Reports whether the request asked for the window a program opens to stay
/// the size it opens at: a person maximizes a window they opened (a browser
/// especially), but not when asked not to.
pub fn keep_opened_window(request: &str) -> bool {
    let l = request.to_lowercase();
    for s in [
        "without maximizing",
        "without maximising",
        "without maximizing it",
        "without maximising it",
        "don't maximize",
        "do not maximize",
        "dont maximize",
        "don't maximis",
        "do not maximis",
        "dont maximis",
        "no maximize",
        "not maximized",
        "not maximised",
        "unmaximized",
        "unmaximised",
        "without fullscreen",
        "without full screen",
        "not fullscreen",
        "not full screen",
        "don't fullscreen",
        "do not fullscreen",
        "don't make it fullscreen",
        "don't make it full screen",
        "keep it small",
        "keep the window small",
        "leave it small",
        "leave the window small",
        "keep it as it is",
        "keep the window as it is",
        "keep it as opened",
        "leave it as it is",
    ] {
        if l.contains(s) {
            return true;
        }
    }
    false
}

/// Reports whether a program is a small utility whose window a person leaves
/// at the size it opened at: a calculator (and a calendar).
pub fn small_utility_program(g: &Graph, id: &str) -> bool {
    let mut cids = vec![id.to_string()];
    cids.extend(g.lineage(id));
    for cid in cids {
        match cid.as_str() {
            "app.calculator" | "desktop.calculator" | "app.calendar" | "desktop.calendar" => {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// Simple glob match (`*`, `?`, `[...]`) for a lower-case file name.
fn glob_match(pattern: &str, text: &str) -> bool {
    fn rec(p: &[char], t: &[char]) -> bool {
        match (p.first(), t.first()) {
            (None, None) => true,
            (Some('*'), _) => rec(&p[1..], t) || (!t.is_empty() && rec(p, &t[1..])),
            (Some('?'), Some(_)) => rec(&p[1..], &t[1..]),
            (Some(c), Some(tc)) => *c == *tc && rec(&p[1..], &t[1..]),
            _ => false,
        }
    }
    rec(
        &pattern.chars().collect::<Vec<_>>(),
        &text.chars().collect::<Vec<_>>(),
    )
}

/// The number of path components of a path (its depth under /).
fn path_depth(p: &str) -> i32 {
    Path::new(p)
        .components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .count() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_matching_short_names_are_whole_words() {
        assert!(name_matches_window("firefox", "mozilla firefox"));
        assert!(name_matches_window("vi", "vi notes.txt"));
        assert!(
            !name_matches_window("vi", "vivaldi"),
            "a short name must not match inside a word"
        );
        assert!(!name_matches_window("", "x"));
        assert!(name_matches_window("gimp", "gimp-2.10"));
    }

    #[test]
    fn popup_windows_and_requests() {
        let w = X11Window {
            type_: "popup".into(),
            width: 200,
            height: 150,
            title: "Calendar".into(),
            ..Default::default()
        };
        assert!(popup_like_window(&w));
        let w = X11Window {
            type_: "normal".into(),
            width: 900,
            height: 600,
            title: "Terminal".into(),
            ..Default::default()
        };
        assert!(!popup_like_window(&w));
        let res = Resolution {
            concept_id: "desktop.popup".into(),
            ..Default::default()
        };
        assert!(popup_only_request("close the clock popup", Some(&res)));
        let res2 = Resolution {
            concept_id: "desktop.menu".into(),
            ..Default::default()
        };
        assert!(!popup_only_request("close the menu", Some(&res2)));
        assert!(popup_only_request("close the calendar", Some(&res2)));
    }

    #[test]
    fn junk_lines_and_shell_errors() {
        assert!(junk_text_line("--"));
        assert!(junk_text_line("|."));
        assert!(!junk_text_line("hello world"));
        assert_eq!(
            shell_error_in("ls: cannot access 'x': No such file or directory").is_empty(),
            false
        );
        assert_eq!(shell_error_in("all good"), "");
        assert!(looks_like_missing_index(
            "E: Unable to locate package firefox"
        ));
        assert!(!looks_like_missing_index("No space left on device"));
    }

    #[test]
    fn in_screen_region_layout() {
        let screen = Rect::new(0, 0, 1920, 1080);
        assert!(in_screen_region(
            Rect::new(10, 10, 100, 100),
            "top-left",
            screen
        ));
        assert!(!in_screen_region(
            Rect::new(10, 10, 100, 100),
            "bottom-right",
            screen
        ));
        assert!(in_screen_region(
            Rect::new(1800, 900, 1900, 1000),
            "bottom-right",
            screen
        ));
        assert!(in_screen_region(Rect::new(10, 10, 100, 100), "", screen));
    }

    #[test]
    fn misc_helpers() {
        assert_eq!(compact_for_match("Hello, World!"), "helloworld");
        assert_eq!(said_suffix("  "), "");
        assert_eq!(said_suffix(" ok "), ": ok");
        assert!(behind_the_scenes("do it in the background"));
        assert!(!behind_the_scenes("open a terminal"));
        assert!(says_except("close all windows except the terminal"));
        assert!(wants_all_windows("close all thunar windows"));
        assert!(!wants_all_windows("close the terminal"));
        assert!(install_command_for_package(
            "sudo {installer} install -y {name}"
        ));
        assert!(!install_command_for_package("curl -o {installer} x"));
        assert!(apt_show_is_snap_stub("Package: firefox\nDepends: snapd\n"));
        assert!(!apt_show_is_snap_stub("Package: firefox\nDepends: libc6\n"));
        assert!(glob_match("*.txt", "notes.txt"));
        assert!(!glob_match("*.txt", "notes.md"));
        assert_eq!(path_depth("/a/b/c"), 3);
        assert!(dedupe_pair());
    }

    fn dedupe_pair() -> bool {
        // prefer_archive_installs puts archives before packages.
        let ways = vec![
            "sudo {installer} install -y {name}".to_string(),
            "curl x | tar z".to_string(),
        ];
        let out = prefer_archive_installs(&ways);
        out[0] == "curl x | tar z"
    }
}

/// The parts of a task the concept space lacks are asked from a language
/// model: concepts and ways, in a form the engine can read, marked as coming
/// from outside (trust: llm).
impl Runner {
    pub fn ask_outside(&mut self, ctx: &Ctx, res: &Resolution, act_on: &str) {
        if self.deps.llm.is_none() || !self.s.llm_allowed() {
            return;
        }
        let access = match self.deps.llm.clone() {
            Some(a) => a,
            None => return,
        };
        let (client, model) = match access.client(&self.deps.provider, &self.deps.model) {
            Ok((c, m)) => (c, m),
            Err(err) => {
                self.s.record_llm_failure(Some(&err));
                return;
            }
        };
        if let Some(ep) = self.ep.as_mut() {
            ep.llm_requests += 1;
        }
        if let Some(f) = self.deps.llm_requests.clone() {
            f(1);
        }
        let g = self.s.graph();
        let mut kinds: Vec<String> = Vec::new();
        for c in g.lineage(&res.concept_id) {
            kinds.push(c);
        }
        let mut prims: Vec<String> = PRIMITIVES.iter().map(|p| p.to_string()).collect();
        prims.sort();
        let prompt = format!(
            "You extend a concept graph that a desktop automation engine reasons with.\n\
Goal: {:?} on {:?} (a {}). The graph has no way to reach it yet.\n\
Primitives the engine can perform: {}.\n\
Known ways look like: {{\"goal\":\"act.open\",\"primitive\":\"act.click\",\"params\":{{\"target\":\"desktop.menu-entry\"}},\"p\":0.7}}.\n\
Reply with JSON only:\n\
{{\"concepts\":[{{\"id\":\"desktop.xyz\",\"name\":\"xyz\",\"aliases\":[\"x\"],\"isA\":\"program\",\"description\":\"what it is\"}}],\n \
\"ways\":[{{\"goal\":\"{}\",\"primitive\":\"act.click|act.key|act.type|act.run|act.drag|act.move|act.scroll|act.double-click|act.right-click\",\"params\":{{\"target\":\"<optional concept id>\",\"key\":\"<optional>\",\"cmd\":\"<optional command>\"}},\"p\":0.0,\"note\":\"why\"}}]}}\n\
Only ways made of the primitives; params only those shown; at most 4 ways; p is your estimate of how often it works on Linux.",
            res.action_name,
            res.concept_name,
            kinds.join("/"),
            prims.join(", "),
            res.action_id
        );
        // What the user asked to keep (goals, preferences, constraints) and
        // how this request read semantically go in the prompt, so outside
        // knowledge is asked for in the light of the user's intent.
        let mut prompt = prompt;
        let mem_ctx = self.s.memory().semantic_context(6);
        if !mem_ctx.is_empty() {
            prompt = format!(
                "What the user wants remembered (goals, preferences, constraints):\n{}\n{}",
                mem_ctx, prompt
            );
        }
        if let Some(ep) = self.ep.as_ref() {
            if let Some(f) = ep.semantics.as_deref() {
                let mut sem_ctx = format!("The request reads as a {}", f.kind);
                if !f.roles.target.is_empty() {
                    sem_ctx.push_str(&format!("; target: {}", f.roles.target));
                }
                if let Some(intent) = &f.intent {
                    if !intent.action_name.is_empty() {
                        sem_ctx.push_str(&format!("; action: {}", intent.action_name));
                    }
                }
                if let Some(g0) = f.goals.first() {
                    sem_ctx.push_str(&format!("; goal phrase: {}", g0.text));
                }
                if let Some(v) = &f.visual {
                    if !v.is_empty() {
                        sem_ctx.push_str(&format!("; appearance: {}", v.summary()));
                    }
                }
                prompt = format!("{}.\n{}", sem_ctx, prompt);
            }
        }
        let mut req = th_llm::ChatCompletionRequest {
            model,
            messages: vec![
                th_llm::Message::new(th_llm::ROLE_SYSTEM, "You answer with JSON only."),
                th_llm::Message::new(th_llm::ROLE_USER, prompt),
            ],
            json_mode: true,
            max_tokens: 600,
            thinking_level: self.deps.thinking.clone(),
            ..Default::default()
        };
        let llm_ctx = ctx.with_timeout(Duration::from_secs(12));
        let resp = match client.create_chat_completion(&llm_ctx, &mut req) {
            Ok(r) if !r.choices.is_empty() => r,
            Ok(_) => {
                self.s.record_llm_failure(None);
                self.event(
                    "ask",
                    &res.concept_id,
                    "llm",
                    "asking outside failed (continuing locally)",
                );
                return;
            }
            Err(err) => {
                let e = anyhow::anyhow!("{}", err);
                self.s.record_llm_failure(Some(&e));
                self.event(
                    "ask",
                    &res.concept_id,
                    "llm",
                    &format!("asking outside failed (continuing locally): {}", e),
                );
                return;
            }
        };
        let mut content = resp.choices[0].message.content.clone();
        if let (Some(i), Some(j)) = (content.find('{'), content.rfind('}')) {
            if j > i {
                content = content[i..=j].to_string();
            }
        }
        #[derive(Deserialize, Default)]
        struct OutConcept {
            #[serde(default)]
            id: String,
            #[serde(default)]
            name: String,
            #[serde(rename = "isA", default)]
            is_a: String,
            #[serde(default)]
            description: String,
            #[serde(default)]
            aliases: Vec<String>,
        }
        #[derive(Deserialize, Default)]
        struct OutWay {
            #[serde(default)]
            goal: String,
            #[serde(default)]
            primitive: String,
            #[serde(default)]
            params: HashMap<String, Value>,
            #[serde(default)]
            p: f64,
            #[serde(default)]
            note: String,
        }
        #[derive(Deserialize, Default)]
        struct Out {
            #[serde(default)]
            concepts: Vec<OutConcept>,
            #[serde(default)]
            ways: Vec<OutWay>,
        }
        let out: Out = match serde_json::from_str(&content) {
            Ok(o) => o,
            Err(_) => {
                self.event(
                    "ask",
                    &res.concept_id,
                    "llm",
                    "the answer was not readable as JSON",
                );
                return;
            }
        };
        let mut added = 0i32;
        for c in out.concepts {
            if c.id.is_empty() || c.name.is_empty() {
                continue;
            }
            let mut id = c.id.clone();
            if !id.starts_with("desktop.") && !id.starts_with("program.") && !id.starts_with("app.")
            {
                id = format!("desktop.{}", id);
            }
            let mut aliases = vec![c.name.to_lowercase()];
            aliases.extend(c.aliases.clone());
            let nc = Concept {
                id: id.clone(),
                name: c.name.clone(),
                description: c.description.clone(),
                kind: KIND_DESKTOP.into(),
                aliases,
                taskable: true,
                ..Default::default()
            };
            self.s.add_concept(
                nc,
                &RevisionMeta {
                    cause: "llm".into(),
                    source: "llm".into(),
                    confidence: 0.6,
                    reason: format!("concept suggested by the LLM for {}", res.action_name),
                    ..Default::default()
                },
            );
            if !c.is_a.is_empty() && self.s.graph().get(&c.is_a).is_some() {
                let meta = edge_meta(&[("trust", Value::from("llm"))]);
                let m = RevisionMeta {
                    cause: "llm".into(),
                    source: "llm".into(),
                    confidence: 0.6,
                    reason: "kind suggested by the LLM".into(),
                    ..Default::default()
                };
                if self
                    .s
                    .add_edge(&id, &c.is_a, REL_IS_A, 0.6, meta.clone(), &m)
                    .is_err()
                {
                    self.s.graph().add_edge(&id, &c.is_a, REL_IS_A, 0.6, meta);
                }
            }
            added += 1;
        }
        for w in out.ways {
            if !is_primitive(&w.primitive) || w.goal.is_empty() {
                continue;
            }
            if let Some(a) = self.s.graph().get(&w.primitive) {
                let crit = a.attributes.get("criticality").map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                });
                if let Some(crit) = crit {
                    if critical_rank(&crit) >= 3 {
                        self.event(
                            "ask",
                            &res.concept_id,
                            "llm",
                            &format!(
                                "refused a suggested {}: it is critical and comes from outside",
                                a.name
                            ),
                        );
                        continue;
                    }
                }
            }
            if w.primitive == "act.run"
                && !self.s.graph().is_a(&res.act_on, "program")
                && res.action_id != "act.set"
            {
                continue; // commands only where the graph already knows they belong
            }
            let mut meta: HashMap<String, Value> = HashMap::new();
            meta.insert("trust".into(), Value::from("llm"));
            meta.insert("note".into(), Value::from(w.note.clone()));
            for (k, v) in &w.params {
                if k == "target" || k == "scope" || k == "requires" || k == "key" {
                    meta.insert(k.clone(), v.clone());
                }
            }
            if let Some(cmd) = w.params.get("cmd").and_then(|v| v.as_str()) {
                if w.primitive == "act.run" {
                    meta.insert("cmd".into(), Value::from(cmd));
                    meta.insert("command".into(), Value::Bool(true));
                }
            }
            if meta
                .get("scope")
                .and_then(|v| v.as_str())
                .map(|s| s.is_empty())
                .unwrap_or(true)
            {
                meta.insert("scope".into(), Value::from("program"));
            }
            let p = clamp(w.p, 0.05, 0.6);
            let m = RevisionMeta {
                cause: "llm".into(),
                source: "llm".into(),
                confidence: 0.6,
                reason: w.note.clone(),
                ..Default::default()
            };
            if self
                .s
                .add_edge(&w.goal, &w.primitive, REL_MEANS, p, meta.clone(), &m)
                .is_err()
            {
                self.s
                    .graph()
                    .add_edge(&w.goal, &w.primitive, REL_MEANS, p, meta);
            }
            added += 1;
        }
        let _ = act_on;
        self.event(
            "ask",
            &res.concept_id,
            "llm",
            &format!(
                "asked outside about {}: {} concept(s) and way(s) added, to be verified",
                res.action_name, added
            ),
        );
    }

    /// Goes to another virtual desktop: "another"/"next" is the one after the
    /// current (round the end), "previous" the one before, a number names it
    /// (1-based). The window manager is told which desktop to show (EWMH's
    /// _NET_CURRENT_DESKTOP through wmctrl or xdotool); the desktop's own
    /// shortcut is the fallback. Verified by the window manager's current
    /// desktop being another one.
    pub fn switch_workspace(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let obs = match self.observe(ctx, true) {
            Some(o) => o,
            None => return Err(self.cancel(ctx)),
        };
        let (mut cur, mut n) = x11_desktops(&obs);
        let (cells, current_cell) = pager_cells(&obs);
        if cur < 0 && !cells.is_empty() {
            cur = current_cell;
            n = cells.len() as i32; // no word from the window manager: the switcher's own cells
        }
        let text = self.deps.request.to_lowercase();
        let prev = text.contains("prev") || text.contains("back");
        let mut target = if prev { cur - 1 } else { cur + 1 };
        if let Some(c) = re_ordinal().captures(&text) {
            if let Some(nm) = c.get(1) {
                if let Ok(v) = nm.as_str().parse::<i32>() {
                    if v >= 1 {
                        target = v - 1;
                    }
                }
            }
        }
        // "the first workspace", "the third one": ordinal words are numbers.
        for (i, w) in [
            "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth",
            "tenth",
        ]
        .iter()
        .enumerate()
        {
            if text.contains(w) {
                target = i as i32;
                break;
            }
        }
        if text.contains("last workspace") || text.contains("final workspace") {
            if n > 0 {
                target = n - 1;
            }
        }
        if cur >= 0 && n > 0 && n == 1 && self.raw.is_some() {
            // Only one workspace exists: "another" one is added (the window
            // manager's desktop count is the number of them), then gone to.
            self.event(
                "plan",
                "workspace",
                "",
                "only one workspace exists: add a second one, then go to it",
            );
            let raw = self.raw.clone();
            let r = match &raw {
                Some(a) => a.run_sync(ctx, "xdotool set_num_desktops 2"),
                None => Ok(()),
            };
            match r {
                Err(err) => self.event(
                    "judge",
                    "workspace",
                    "",
                    &format!("the window manager would not add a workspace: {}", err),
                ),
                Ok(()) => {
                    sleep_ctx(ctx, Duration::from_millis(400));
                    if let Some(o) = self.observe(ctx, true) {
                        let (_, k) = x11_desktops(&o);
                        if k > 1 {
                            n = k;
                        }
                    }
                }
            }
        }
        if cur >= 0 && n > 0 {
            target = ((target % n) + n) % n;
            // "move the calculator to workspace 2": the window is moved to
            // that workspace and that workspace is shown.
            let mut moved_note = String::new();
            let move_prog = self.workspace_move_program(res, &text);
            if !move_prog.is_empty() {
                let (note, ok) = self.move_window_to_workspace(ctx, &move_prog, target, n);
                if !ok {
                    return Err(self.fail(
                        ctx,
                        &format!("did not succeed: no window of the {} could be moved to workspace {} of {}", res.concept_name, target + 1, n),
                    ));
                }
                moved_note = note;
            }
            if target == cur {
                if !moved_note.is_empty() {
                    return self.finish(
                        STATUS_COMPLETED,
                        &format!("{} (already on workspace {})", moved_note, target + 1),
                    );
                }
                return self.finish(
                    STATUS_COMPLETED,
                    &format!("workspace {} of {} is already the current one", cur + 1, n),
                );
            }
            // The switcher on the panel is the way a person goes about it: the
            // cell of the workspace is clicked.
            if (target as usize) < cells.len() && self.deps.actuator.is_some() {
                let cell = cells[target as usize];
                let (cx, cy) = cell.center();
                self.event(
                    "act",
                    "workspace",
                    "pixel.pager",
                    &format!(
                        "go from workspace {} to workspace {} of {}: click cell {} of the workspace switcher at ({},{})",
                        cur + 1, target + 1, n, target + 1, cx, cy
                    ),
                );
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.click(ctx, cx, cy);
                }
                if self.workspace_now(ctx, target, cells.len() as i32) {
                    let mut msg = format!(
                        "switched to workspace {} of {} (clicked it in the workspace switcher)",
                        target + 1,
                        n
                    );
                    if !moved_note.is_empty() {
                        msg = format!("{}; {}", moved_note, msg);
                    }
                    return self.finish(STATUS_COMPLETED, &msg);
                }
                self.event("judge", "workspace", "pixel.pager", "the click on the switcher did not change the workspace: telling the window manager instead");
            }
            self.event(
                "act",
                "workspace",
                "x11.windows",
                &format!(
                    "go from workspace {} to workspace {} of {}: tell the window manager",
                    cur + 1,
                    target + 1,
                    n
                ),
            );
            if let Some(act) = self.raw.clone() {
                // wmctrl switches with -s (its -n is not an option in 1.07).
                if let Err(err) = act.run_sync(
                    ctx,
                    &format!(
                        "wmctrl -s {} 2>/dev/null || xdotool set_desktop {}",
                        target, target
                    ),
                ) {
                    self.event(
                        "judge",
                        "workspace",
                        "",
                        &format!("the window manager could not be told: {}", err),
                    );
                }
            }
            if self.workspace_now(ctx, target, n) {
                let mut msg = format!("switched to workspace {} of {}", target + 1, n);
                if !moved_note.is_empty() {
                    msg = format!("{}; {}", moved_note, msg);
                }
                return self.finish(STATUS_COMPLETED, &msg);
            }
            return Err(self.fail(
                ctx,
                &format!(
                    "did not succeed: the current workspace is still {} of {}",
                    cur + 1,
                    n
                ),
            ));
        }
        // No word from the window manager about the desktops: the desktop's
        // own shortcut for the next (or previous) workspace, then a look at
        // the screen.
        let key = if prev { "left" } else { "right" };
        self.event(
            "act",
            "workspace",
            "",
            &format!(
                "no desktop count from the window manager: the desktop's shortcut ctrl+alt+{}",
                key
            ),
        );
        let mut reference = self.act_ref.clone();
        if self.deps.actuator.is_some() {
            if let Some(cap) = &self.deps.capture {
                if let Ok(frame) = cap(ctx) {
                    reference = Some(Observation::new_shared(0, Some(frame), None));
                }
            }
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.tap_key(ctx, key, Some(&["ctrl".to_string(), "alt".to_string()]));
            }
        }
        let deadline = scaled_deadline(Duration::from_secs(3));
        while Utc::now() < deadline {
            if let Some(o) = self.observe(ctx, false) {
                if let Some(r0) = &reference {
                    let d = sentinel_diff(&o, r0);
                    if d >= 12 {
                        self.event_nums(
                            "met",
                            "workspace",
                            "",
                            &format!("the screen changed to another workspace ({} samples)", d),
                            &[100, 3000, 0],
                        );
                        return self.finish(
                            STATUS_COMPLETED,
                            &format!("switched workspace (ctrl+alt+{})", key),
                        );
                    }
                }
            }
            sleep_ctx(ctx, Duration::from_millis(150));
        }
        Err(self.fail(
            ctx,
            "did not succeed: the screen did not change to another workspace",
        ))
    }

    /// Answers requests to show the current time or open the panel clock:
    /// clicks the recognized panel clock applet if present on screen (opening
    /// the desktop's clock/calendar popup) and always reports the current
    /// local time.
    pub fn show_time(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let now = Utc::now();
        let formatted = now.format("%H:%M:%S %Z (%a, %d %b %Y)").to_string();
        self.s.memory().set_fact(
            "current.time",
            "de.panel-clock",
            serde_json::json!(formatted),
            1.0,
            "probe",
            Duration::from_secs(15),
        );
        // "show time" / "what time is it": the time is the answer — nothing
        // is clicked. "open clock" (and "show time on the panel") opens the
        // panel clock's popup; "open clock" must actually open it or fail
        // honestly.
        let open_popup = res.action_id != "act.ask"
            && (res.concept_id == "de.panel-clock"
                || (res.concept_id == "fn.show-time"
                    && contains_any_token(&res.tokens, &["panel", "clock"])));
        if !open_popup {
            self.event(
                "met",
                "de.panel-clock",
                "env.clock",
                &format!("current time: {}", formatted),
            );
            self.s.memory().record_event(
                "goal-met",
                "de.panel-clock",
                "clock",
                &format!("time: {}", formatted),
                0,
            );
            return self.finish(STATUS_COMPLETED, &format!("current time: {}", formatted));
        }
        let strict = res.concept_id == "de.panel-clock";
        let report = |r: &mut Runner, formatted: &str| -> anyhow::Result<()> {
            r.event(
                "met",
                "de.panel-clock",
                "env.clock",
                &format!("current time: {}", formatted),
            );
            r.s.memory().record_event(
                "goal-met",
                "de.panel-clock",
                "clock",
                &format!("time: {}", formatted),
                0,
            );
            r.finish(STATUS_COMPLETED, &format!("current time: {}", formatted))
        };
        self.set_phase(PHASE_OBSERVE);
        let obs = match self.observe(ctx, true) {
            Some(o) => o,
            None => {
                if ctx.is_done() {
                    return Err(self.cancel(ctx));
                }
                if strict {
                    return Err(self.fail(
                        ctx,
                        "open clock did not succeed: the screen could not be captured",
                    ));
                }
                return report(self, &formatted);
            }
        };
        let clk = self.panel_clock_on_panel(ctx, &obs);
        let clk = match clk {
            Some(c) if self.deps.actuator.is_some() => c,
            _ => {
                if strict {
                    return Err(self.fail(
                        ctx,
                        "open clock did not succeed: the panel clock could not be confirmed on the panel (no panel item reads a clock time)",
                    ));
                }
                self.event(
                    "judge",
                    "de.panel-clock",
                    "",
                    "the panel clock could not be confirmed; the time is reported without clicking",
                );
                return report(self, &formatted);
            }
        };
        // A popup already open next to the clock (from an earlier click) is
        // the clock popup itself: clicking the clock again would close it.
        for w in x11_windows_of(&obs) {
            if !clock_popup_window(&w) || w.app() {
                continue;
            }
            let wr = w.rect();
            if wr.x1 >= clk.rect.x0 - 480
                && wr.x0 <= clk.rect.x1 + 480
                && wr.y1 >= clk.rect.y0 - 520
                && wr.y0 <= clk.rect.y1 + 520
            {
                self.event(
                    "met",
                    "desktop.popup",
                    "x11.windows",
                    &format!(
                        "the clock's popup {:?} is already open near the clock at {:?}",
                        w.title, wr
                    ),
                );
                self.s.memory().record_event(
                    "goal-met",
                    "de.panel-clock",
                    "clock",
                    &format!("time: {}; popup already open {}", formatted, w.title),
                    0,
                );
                return self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "current time: {} (the panel clock popup is already open at {},{})",
                        formatted, wr.x0, wr.y0
                    ),
                );
            }
        }
        let menus_before = menu_rects_of(&obs);
        let mut wins_before: HashSet<u32> = HashSet::new();
        for w in x11_windows_of(&obs) {
            wins_before.insert(w.id);
        }
        let screen = obs_rect_size(self);
        let (cx, cy) = clk.rect.center();
        self.set_phase(PHASE_ACT);
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.move_to(ctx, cx, cy);
        }
        sleep_ctx(ctx, Duration::from_millis(100));
        if let Some(act) = self.deps.actuator.clone() {
            if let Err(err) = act.click(ctx, cx, cy) {
                if strict {
                    return Err(self.fail(
                        ctx,
                        &format!("open clock did not succeed: the panel clock at ({},{}) could not be clicked: {}", cx, cy, err),
                    ));
                }
                self.event(
                    "judge",
                    "de.panel-clock",
                    "",
                    &format!(
                        "the panel clock at ({},{}) could not be clicked: {}",
                        cx, cy, err
                    ),
                );
                return report(self, &formatted);
            }
        }
        self.event(
            "act",
            "de.panel-clock",
            "pixel.panel-clock",
            &format!("clicked panel clock at ({},{})", cx, cy),
        );
        self.s.memory().record_action(
            "de.panel-clock",
            "clock",
            &format!("click panel clock at ({},{})", cx, cy),
        );
        if let Some(ep) = self.ep.as_mut() {
            ep.attempts.push(Attempt {
                index: 1,
                rect: clk.rect,
                action_id: "act.click".into(),
                at: Utc::now(),
                plan_edge: "human:panel-clock".into(),
                goal: "act.open".into(),
                concept_id: "de.panel-clock".into(),
                ..Default::default()
            });
        }
        let exp = Arc::new(ExpectationState {
            concept_id: "desktop.popup".into(),
            concept_name: "clock popup".into(),
            relation: "clock-popup".into(),
            min_ms: 150,
            max_ms: 2500,
            status: "waiting".into(),
            ..Default::default()
        });
        if let Some(ep) = self.ep.as_mut() {
            ep.expectations = vec![exp.clone()];
        }
        self.event_nums(
            "expect",
            "desktop.popup",
            "",
            "the clock's popup/calendar opens near the clock in 0.2–2.5s",
            &[exp.min_ms, exp.max_ms, 0],
        );
        self.set_phase(PHASE_VERIFY);
        self.subtask(4, "Verify the clock popup opened (not a menu)", true, None);
        let act_start = Utc::now();
        let deadline = scaled_deadline(Duration::from_millis(2500));
        // The area around the clock where its popup opens: above a bottom
        // panel, below a top one.
        let mut area = Rect::new(
            (clk.rect.x0 - 360).max(0),
            0,
            (clk.rect.x1 + 360).min(screen.x1),
            screen.y1,
        );
        if cy < screen.h() / 2 {
            area.y0 = clk.rect.y0 - 4;
            area.y1 = screen.y1.min(clk.rect.y1 + 520);
        } else {
            area.y0 = (clk.rect.y0 - 520).max(0);
            area.y1 = screen.y1.min(clk.rect.y1 + 4);
        }
        let mut exp_status = String::new();
        let mut exp_actual = 0i64;
        'verify: while !ctx.is_done() {
            sleep_ctx(ctx, Duration::from_millis(200));
            let o = match self.observe(ctx, true) {
                Some(o) => o,
                None => break,
            };
            // A new window near the clock / a small dialog (a calendar window).
            for w in x11_windows_of(&o) {
                if wins_before.contains(&w.id) || !clock_popup_window(&w) {
                    continue;
                }
                let wr = w.rect();
                if self.window_names_program(&w, "de.appfinder")
                    || program_named_by(self.s.graph(), &w) == "de.appfinder"
                {
                    continue; // the application finder is not the clock
                }
                if !wr.overlaps(&area)
                    && (wr.w() > screen.w() * 3 / 4 || wr.h() > screen.h() * 3 / 4)
                {
                    continue; // a full-size window opened elsewhere is not the clock popup
                }
                exp_status = "met".into();
                exp_actual = (Utc::now() - act_start).num_milliseconds();
                self.event_nums(
                    "met",
                    "desktop.popup",
                    "x11.windows",
                    &format!("the clock's popup window opened: {:?}", w.title),
                    &[exp.min_ms, exp.max_ms, exp_actual],
                );
                self.subtask(
                    4,
                    &format!("Clock popup opened ({:?})", w.title),
                    false,
                    None,
                );
                self.s.memory().record_event(
                    "goal-met",
                    "de.panel-clock",
                    "clock",
                    &format!("time: {}; popup {}", formatted, w.title),
                    exp_actual,
                );
                return self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "current time: {} (opened the panel clock popup {:?} at {},{})",
                        formatted, w.title, cx, cy
                    ),
                );
            }
            // A menu-like surface near the clock is the clock's popup.
            let menus_now = menu_rects_of(&o);
            for m in &menus_now {
                if overlaps_any(*m, &menus_before) {
                    continue; // a menu that was already open
                }
                if m.overlaps(&area) || m.overlaps(&clk.rect) {
                    exp_status = "met".into();
                    exp_actual = (Utc::now() - act_start).num_milliseconds();
                    self.event_nums(
                        "met",
                        "desktop.popup",
                        "pixel.menu",
                        &format!("the clock popup opened next to the clock at {:?}", m),
                        &[exp.min_ms, exp.max_ms, exp_actual],
                    );
                    self.subtask(4, "Clock popup opened next to the clock", false, None);
                    self.s.memory().record_event(
                        "goal-met",
                        "de.panel-clock",
                        "clock",
                        &format!("time: {}; popup at the clock", formatted),
                        exp_actual,
                    );
                    return self.finish(
                        STATUS_COMPLETED,
                        &format!(
                            "current time: {} (opened the panel clock popup at {},{})",
                            formatted, cx, cy
                        ),
                    );
                }
                // A menu that opened somewhere else (the applications menu at
                // the other end of the panel): the click hit the wrong panel
                // item.
                self.event(
                    "judge",
                    "de.panel-clock",
                    "",
                    &format!(
                        "the click at ({},{}) opened a menu at {:?}, not the clock popup",
                        cx, cy, m
                    ),
                );
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.tap_key(ctx, "esc", None);
                }
                sleep_ctx(ctx, Duration::from_millis(200));
                exp_status = "missed".into();
                if strict {
                    return Err(self.fail(
                        ctx,
                        &format!(
                            "open clock did not succeed: the click at ({},{}) opened a menu, not the clock popup — the panel clock was not where it was clicked",
                            cx, cy
                        ),
                    ));
                }
                self.event(
                    "judge",
                    "de.panel-clock",
                    "",
                    "the click opened a menu, not the clock popup; the clock popup is not opened",
                );
                return report(self, &formatted);
            }
            // A client-side popup drawn by the panel over the wallpaper: the
            // pixels around the clock changed substantially.
            if region_changed(&o, &obs, area) {
                exp_status = "met".into();
                exp_actual = (Utc::now() - act_start).num_milliseconds();
                self.event_nums(
                    "met",
                    "desktop.popup",
                    "pixel.verify",
                    &format!(
                        "a popup was drawn next to the panel clock at ({},{})",
                        cx, cy
                    ),
                    &[exp.min_ms, exp.max_ms, exp_actual],
                );
                self.subtask(4, "Clock popup drawn next to the clock", false, None);
                self.s.memory().record_event(
                    "goal-met",
                    "de.panel-clock",
                    "clock",
                    &format!("time: {}; popup drawn at the clock", formatted),
                    exp_actual,
                );
                return self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "current time: {} (opened the panel clock popup at {},{})",
                        formatted, cx, cy
                    ),
                );
            }
            if Utc::now() > deadline {
                break 'verify;
            }
        }
        if ctx.is_done() {
            return Err(self.cancel(ctx));
        }
        exp_status = "missed".into();
        exp_actual = (Utc::now() - act_start).num_milliseconds();
        self.event_nums(
            "missed",
            "desktop.popup",
            "",
            &format!("no clock popup appeared after clicking ({},{})", cx, cy),
            &[exp.min_ms, exp.max_ms, exp_actual],
        );
        if strict {
            return Err(self.fail(
                ctx,
                &format!("open clock did not succeed: clicking the panel clock at ({},{}) opened no clock popup", cx, cy),
            ));
        }
        report(self, &formatted)
    }

    /// Closes the panel clock's calendar popup the way a person does: clicking
    /// the clock again (or Escape). `handled` is false when no panel popup is
    /// on screen (the windows path is used then).
    pub fn close_panel_clock_popup(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
    ) -> (bool, anyhow::Result<()>) {
        let _ = res;
        if self.deps.actuator.is_none() {
            return (false, Ok(()));
        }
        let obs = match self.observe(ctx, true) {
            Some(o) => o,
            None => return (false, Ok(())),
        };
        let mut popup: Option<X11Window> = None;
        for w in x11_windows_of(&obs) {
            if clock_popup_window(&w) && !w.app() {
                popup = Some(w);
                break;
            }
        }
        let popup = match popup {
            Some(p) => p,
            None => return (false, Ok(())),
        };
        let gone = |r: &mut Runner, ctx: &Ctx| -> bool {
            match r.observe(ctx, false) {
                Some(o) => !x11_windows_of(&o)
                    .iter()
                    .any(|w| w.id == popup.id && !w.minimized),
                None => false,
            }
        };
        let mut wait = |r: &mut Runner, ctx: &Ctx| -> bool {
            let deadline = Instant::now() + Duration::from_millis(1500);
            while Instant::now() < deadline {
                if gone(r, ctx) {
                    return true;
                }
                sleep_ctx(ctx, Duration::from_millis(150));
            }
            false
        };
        // A person clicks the clock again: the calendar folds away.
        if let Some(clk) = self.panel_clock_on_panel(ctx, &obs) {
            let (cx, cy) = clk.rect.center();
            self.event(
                "act",
                "desktop.popup",
                "pixel.panel-clock",
                &format!(
                    "close the clock's popup: click the panel clock again at ({},{})",
                    cx, cy
                ),
            );
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.click(ctx, cx, cy);
            }
            if wait(self, ctx) {
                let msg = format!(
                    "{}: closed the clock popup (clicked the panel clock again)",
                    ep_request(self)
                );
                return (true, self.finish(STATUS_COMPLETED, &msg));
            }
        }
        // Escape closes a panel popup that has the focus.
        self.event(
            "act",
            "desktop.popup",
            "key.escape",
            "close the popup with Escape",
        );
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "Escape", None);
        }
        if wait(self, ctx) {
            let msg = format!("{}: closed the clock popup (Escape)", ep_request(self));
            return (true, self.finish(STATUS_COMPLETED, &msg));
        }
        (false, Ok(())) // the windows path closes it through the window manager
    }

    /// A terminal window on screen now (a light look: the window manager's
    /// list is enough).
    pub fn visible_terminal(&mut self, ctx: &Ctx) -> Option<X11Window> {
        let obs = self.observe(ctx, false)?;
        self.visible_terminal_in(&obs)
    }

    /// Starts a terminal program (its own command) and waits for its window:
    /// a person opens a terminal first.
    pub fn open_terminal(&mut self, ctx: &Ctx) -> bool {
        // The terminals already on screen are not the one this opens: they
        // are left as they are.
        let mut before: HashSet<u32> = HashSet::new();
        for w in self.terminal_windows(ctx) {
            before.insert(w.id);
        }
        let cmds = self.commands_for(
            &Resolution {
                concept_id: "desktop.terminal".into(),
                act_on: "desktop.terminal".into(),
                action_id: "act.open".into(),
                ..Default::default()
            },
            &Plan {
                command: true,
                ..Default::default()
            },
        );
        for c in cmds {
            if c.contains('{') {
                continue;
            }
            self.event(
                "act",
                "desktop.terminal",
                "",
                &format!("open a terminal for the command: {}", c),
            );
            let run = match self.deps.actuator.clone() {
                Some(a) => a.run(ctx, &c),
                None => return false,
            };
            if run.is_err() {
                continue;
            }
            // Wait for a terminal at a shell prompt. A new window that lands
            // behind another is brought to the front once.
            let mut raised: HashSet<u32> = HashSet::new();
            let deadline = scaled_deadline(Duration::from_secs(10));
            while Utc::now() < deadline {
                if self.shell_terminal(ctx).is_some() {
                    return true;
                }
                for w in self.terminal_windows(ctx) {
                    if before.contains(&w.id) || raised.contains(&w.id) {
                        continue;
                    }
                    raised.insert(w.id);
                    let _ = self.raise_terminal(ctx, &w);
                }
                sleep_ctx(ctx, Duration::from_millis(300));
            }
        }
        false
    }

    /// Makes the terminal wide enough that a command line fits without
    /// wrapping — what a person does before typing a long command: pull the
    /// window wider and maximize it (a double-click on its title bar).
    pub fn widen_terminal(&mut self, ctx: &Ctx) -> Option<X11Window> {
        let mut term = match self.shell_terminal(ctx) {
            Some(t) if self.deps.actuator.is_some() => t,
            other => return other,
        };
        let mut obs = self.recog_ref.clone();
        if obs.as_ref().map(|o| o.w == 0).unwrap_or(true) {
            obs = self.observe(ctx, false);
        }
        let obs = match obs {
            Some(o) => o,
            None => return Some(term),
        };
        let tr = term.rect();
        if term.maximized || tr.w() >= obs.w * 9 / 10 {
            return Some(term); // already wide: most command lines fit
        }
        // The title bar is the top band of the frame, clear of the buttons at
        // the right and the icon at the left.
        let ty = tr.y0 + 8.max(14.min(tr.h() / 24));
        if ty >= tr.y1 - 4 {
            return Some(term);
        }
        let cx = tr.x0 + tr.w() / 2;
        self.event("act", "desktop.terminal", "", &format!("widen the terminal (double-click its title bar at ({},{})) so a command fits on one line", cx, ty));
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.double_click(ctx, cx, ty);
        }
        sleep_ctx(ctx, Duration::from_millis(500));
        if let Some(cur) = self.terminal_by_id(ctx, term.id) {
            term = cur;
        }
        Some(term)
    }

    /// Reports whether the screen of the terminal changed since before the
    /// command was typed (the command echoed, output drawn): a shell echoes it
    /// at once, a dead terminal stays as it was.
    pub fn terminal_took_typing(
        &mut self,
        ctx: &Ctx,
        term: Option<&X11Window>,
        before: Option<&Observation>,
        grace: Duration,
    ) -> bool {
        let (term, before) = match (term, before) {
            (Some(t), Some(b)) => (t, b),
            _ => return true,
        };
        let deadline = scaled_deadline(grace);
        while Utc::now() < deadline {
            if ctx.is_done() {
                return true;
            }
            sleep_ctx(ctx, Duration::from_millis(250));
            let cur = match self.observe(ctx, false) {
                Some(c) => c,
                None => return true,
            };
            if region_diff_ratio(Some(&cur), Some(before), term.rect()) > 0.001 {
                return true;
            }
        }
        false
    }

    /// Clears the terminal that did not take the command (its dialog
    /// dismissed, its dead window closed) so the next attempt opens a fresh
    /// terminal in its place.
    pub fn replace_dead_terminal(&mut self, ctx: &Ctx, what: &str) {
        self.event(
            "recover",
            "desktop.terminal",
            "x11.windows",
            &format!("{}: the terminal did not take the command (no shell behind it): replacing it with a fresh terminal", what),
        );
        let _ = self.recover_dead_terminals(ctx);
    }

    /// Runs a command the way a person would: in a terminal window on the
    /// desktop (opening one if there is none), typed at its prompt and watched
    /// on the screen — not as a hidden subprocess. It reports whether the
    /// command ran this way; false means the caller runs it on the host.
    pub fn run_visible(
        &mut self,
        ctx: &Ctx,
        cmd: &str,
        what: &str,
        done: Option<&dyn Fn() -> bool>,
    ) -> (bool, anyhow::Result<()>) {
        self.run_visible_attempt(ctx, cmd, what, done, true)
    }

    /// `run_visible`; `may_replace` allows one retry in a fresh terminal when
    /// the terminal it typed in turns out to have no working shell.
    pub fn run_visible_attempt(
        &mut self,
        ctx: &Ctx,
        cmd: &str,
        what: &str,
        done: Option<&dyn Fn() -> bool>,
        may_replace: bool,
    ) -> (bool, anyhow::Result<()>) {
        if self.deps.actuator.is_none() || self.deps.windows.is_none() {
            return (false, Ok(()));
        }
        // The command goes into a shell at its prompt.
        let mut term = self.shell_terminal(ctx);
        if term.is_none() {
            // A terminal may be covered by another window: bring each visible
            // terminal to the front and look again.
            for w in self.terminal_windows(ctx) {
                let _ = self.raise_terminal(ctx, &w);
                if let Some(t) = self.shell_terminal(ctx) {
                    term = Some(t);
                    break;
                }
            }
        }
        let mut term = match term {
            Some(t) => t,
            None => {
                if let Some(other) = self.visible_terminal(ctx) {
                    self.event(
                        "explore",
                        "desktop.terminal",
                        "",
                        &format!(
                            "the terminal {:?} is not at a shell prompt (a program is running in it, or its child failed to start): a fresh terminal is opened instead",
                            other.title
                        ),
                    );
                }
                let _ = self.recover_dead_terminals(ctx);
                if !self.open_terminal(ctx) {
                    return (false, Ok(()));
                }
                match self.shell_terminal(ctx) {
                    Some(t) => {
                        self.term_owned = true;
                        t
                    }
                    None => return (false, Ok(())),
                }
            }
        };
        // A covered terminal would take no typing: it is brought to the front.
        if let Some(cur) = self.raise_terminal(ctx, &term) {
            term = cur;
        }
        // A person about to type a long command makes the terminal wider first.
        if let Some(wide) = self.widen_terminal(ctx) {
            if wide.id == term.id {
                term = wide;
            }
        }
        self.event(
            "act",
            "desktop.terminal",
            "x11.windows",
            &format!("{} in the terminal: {}", what, cmd),
        );
        self.subtask(
            3,
            &format!("{}: {} (typed in the terminal)", what, cmd),
            true,
            None,
        );
        // The command's output is the engine's own doing: while it runs a
        // screen that keeps changing is not a dialog that appeared.
        let act_at = Utc::now();
        let tr = term.rect();
        let (tx, ty) = (tr.x0 + tr.w() / 2, tr.y1 - 24.max(tr.h() / 10));
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.click(ctx, tx, ty);
        }
        sleep_ctx(ctx, Duration::from_millis(200));
        // Keys go to whatever has the keyboard focus: the terminal's header is
        // clicked once to focus it; if it still has no focus nothing is typed.
        if !self.terminal_focused(ctx, tr) {
            if let Some(pt) = self.safe_focus_point(tr) {
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.click(ctx, pt.x, pt.y);
                }
                sleep_ctx(ctx, Duration::from_millis(200));
            }
        }
        if !self.terminal_focused(ctx, tr) {
            self.event(
                "explore",
                "desktop.terminal",
                "x11.windows",
                "the terminal did not take the keyboard focus: the command is not typed (the host runs it instead)",
            );
            self.last_action_at = act_at;
            return (false, Ok(()));
        }
        let before = self.observe(ctx, false);
        let marker = exit_marker_path();
        let _ = std::fs::remove_file(&marker);
        // The person sees the command typed at the prompt; the small echo of
        // its exit status on the same line is what the wait reads. A space
        // goes first: the first key after the click can be lost.
        sleep_ctx(ctx, Duration::from_millis(150));
        if cmd.contains('\n') {
            // A documented multi-line step: each line is typed and entered in
            // turn at the prompt, the exit status echoed once the last line
            // has run.
            for ln in cmd.split('\n') {
                if let Some(act) = self.deps.actuator.clone() {
                    if let Err(e) = act.type_text(ctx, &format!(" {}", ln)) {
                        self.last_action_at = act_at;
                        return (true, Err(anyhow::anyhow!("{}", e)));
                    }
                    if let Err(e) = act.tap_key(ctx, "enter", None) {
                        self.last_action_at = act_at;
                        return (true, Err(anyhow::anyhow!("{}", e)));
                    }
                }
                sleep_ctx(ctx, Duration::from_millis(80));
            }
            sleep_ctx(ctx, Duration::from_millis(120));
            if let Some(act) = self.deps.actuator.clone() {
                if let Err(e) = act.type_text(ctx, &format!(" echo $? > {}", marker)) {
                    self.last_action_at = act_at;
                    return (true, Err(anyhow::anyhow!("{}", e)));
                }
                if let Err(e) = act.tap_key(ctx, "enter", None) {
                    self.last_action_at = act_at;
                    return (true, Err(anyhow::anyhow!("{}", e)));
                }
            }
        } else {
            let line = format!("{}; echo $? > {}", cmd, marker);
            if let Some(act) = self.deps.actuator.clone() {
                if let Err(e) = act.type_text(ctx, &format!(" {}", line)) {
                    self.last_action_at = act_at;
                    return (true, Err(anyhow::anyhow!("{}", e)));
                }
                if let Err(e) = act.tap_key(ctx, "enter", None) {
                    self.last_action_at = act_at;
                    return (true, Err(anyhow::anyhow!("{}", e)));
                }
            }
        }
        // A shell echoes the command at once. A terminal whose screen has not
        // changed at all after a few seconds has no working shell behind it:
        // it is replaced and the command typed in a fresh terminal.
        if may_replace
            && !self.terminal_took_typing(ctx, Some(&term), before.as_deref(), DEAD_TERMINAL_GRACE)
        {
            self.replace_dead_terminal(ctx, what);
            return self.run_visible_attempt(ctx, cmd, what, done, false);
        }
        let start = Instant::now();
        let mut last_tick = start;
        let result = loop {
            if ctx.is_done() {
                self.abort_terminal_command(ctx);
                let _ = std::fs::remove_file(&marker);
                self.last_action_at = Utc::now();
                return (true, Err(anyhow::anyhow!("context canceled")));
            }
            if let Some(code) = read_exit_marker(&marker) {
                if code == 0 {
                    // The command just changed what the computer has: the
                    // remembered command probes are dropped before checking
                    // that it worked.
                    forget_command_works();
                    if done.map(|d| d()).unwrap_or(true) {
                        let _ = std::fs::remove_file(&marker);
                        self.last_action_at = Utc::now();
                        return (true, Ok(()));
                    }
                    // The command succeeded but what was asked for is not
                    // there yet: give the system a moment, then check once more.
                    sleep_ctx(ctx, Duration::from_millis(1500));
                    if done.map(|d| d()).unwrap_or(true) {
                        let _ = std::fs::remove_file(&marker);
                        self.last_action_at = Utc::now();
                        return (true, Ok(()));
                    }
                    let said = match self.observe(ctx, false) {
                        Some(cur) => read_terminal_said(Some(&cur), term.rect()),
                        None => String::new(),
                    };
                    let _ = std::fs::remove_file(&marker);
                    self.last_action_at = Utc::now();
                    return (
                        true,
                        Err(anyhow::anyhow!(
                            "{} finished without doing it{}",
                            what,
                            said_suffix(&said)
                        )),
                    );
                }
                let said = match self.observe(ctx, false) {
                    Some(cur) => read_terminal_said(Some(&cur), term.rect()),
                    None => String::new(),
                };
                let _ = std::fs::remove_file(&marker);
                self.last_action_at = Utc::now();
                return (
                    true,
                    Err(anyhow::anyhow!(
                        "{} failed (exit {}){}",
                        what,
                        code,
                        said_suffix(&said)
                    )),
                );
            }
            let now = Utc::now();
            let now_i = Instant::now();
            self.last_action_at = now; // the terminal's output is this command's own
            if now_i.duration_since(last_tick) >= Duration::from_secs(5) {
                last_tick = now_i;
                let el = now_i.duration_since(start).as_secs();
                self.event(
                    "act",
                    "desktop.terminal",
                    "",
                    &format!("{}: still running ({}s)…", what, el),
                );
                self.subtask(3, &format!("{} ({}s)…", what, el), true, None);
                self.emit(false);
            }
            if now_i.duration_since(start) > VISIBLE_COMMAND_TIMEOUT {
                // It may have finished just as the limit hit: check the thing
                // asked for before giving up on it.
                if done.map(|d| d()).unwrap_or(false) {
                    let _ = std::fs::remove_file(&marker);
                    return (true, Ok(()));
                }
                self.abort_terminal_command(ctx);
                let _ = std::fs::remove_file(&marker);
                return (
                    true,
                    Err(anyhow::anyhow!(
                        "{} did not finish within {} minutes",
                        what,
                        VISIBLE_COMMAND_TIMEOUT.as_secs() / 60
                    )),
                );
            }
            // A screen that did not change at all 15 s after typing means the
            // command never appeared.
            if now_i.duration_since(start) > Duration::from_secs(15)
                && before.is_some()
                && now_i.duration_since(last_tick) < Duration::from_secs(2)
            {
                if let Some(cur) = self.observe(ctx, false) {
                    if region_diff_ratio(Some(&cur), before.as_deref(), term.rect()) < 0.005 {
                        if may_replace {
                            self.replace_dead_terminal(ctx, what);
                            let _ = std::fs::remove_file(&marker);
                            return self.run_visible_attempt(ctx, cmd, what, done, false);
                        }
                        let _ = std::fs::remove_file(&marker);
                        return (
                            true,
                            Err(anyhow::anyhow!(
                                "{}: the command did not appear in the terminal (the typing went elsewhere)",
                                what
                            )),
                        );
                    }
                }
            }
            sleep_ctx(ctx, Duration::from_millis(300));
        };
        #[allow(unreachable_code)]
        {
            let _ = std::fs::remove_file(&marker);
            self.last_action_at = Utc::now();
            result
        }
    }

    /// Types a command line at the visible terminal's prompt EXACTLY as given
    /// — the person sees the command and Enter, nothing else — and reads what
    /// the terminal shows afterwards. Returns `(ran, out, result)`.
    pub fn run_visible_plain(
        &mut self,
        ctx: &Ctx,
        cmd: &str,
        what: &str,
        check: Option<&dyn Fn() -> bool>,
        read_out: bool,
    ) -> (bool, String, Option<anyhow::Error>) {
        self.run_visible_plain_attempt(ctx, cmd, what, check, read_out, true)
    }

    /// `run_visible_plain`; `may_replace` allows one retry in a fresh terminal.
    pub fn run_visible_plain_attempt(
        &mut self,
        ctx: &Ctx,
        cmd: &str,
        what: &str,
        check: Option<&dyn Fn() -> bool>,
        read_out: bool,
        may_replace: bool,
    ) -> (bool, String, Option<anyhow::Error>) {
        if self.deps.actuator.is_none() || self.deps.windows.is_none() {
            return (false, String::new(), None);
        }
        let mut term = self.shell_terminal(ctx);
        if term.is_none() {
            for w in self.terminal_windows(ctx) {
                let _ = self.raise_terminal(ctx, &w);
                if let Some(t) = self.shell_terminal(ctx) {
                    term = Some(t);
                    break;
                }
            }
        }
        let mut term = match term {
            Some(t) => t,
            None => {
                // A terminal with no working shell is cleared away before a
                // fresh terminal is opened in its place.
                let _ = self.recover_dead_terminals(ctx);
                if !self.open_terminal(ctx) {
                    return (false, String::new(), None);
                }
                match self.shell_terminal(ctx) {
                    Some(t) => {
                        self.term_owned = true;
                        t
                    }
                    None => return (false, String::new(), None),
                }
            }
        };
        if let Some(cur) = self.raise_terminal(ctx, &term) {
            term = cur;
        }
        if let Some(wide) = self.widen_terminal(ctx) {
            if wide.id == term.id {
                term = wide;
            }
        }
        self.event(
            "act",
            "desktop.terminal",
            "x11.windows",
            &format!("{} in the terminal: {}", what, cmd),
        );
        self.subtask(
            3,
            &format!("{}: {} (typed in the terminal)", what, cmd),
            true,
            None,
        );
        let act_at = Utc::now();
        self.last_action_at = act_at;
        let tr = term.rect();
        let (tx, ty) = (tr.x0 + tr.w() / 2, tr.y1 - 24.max(tr.h() / 10));
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.click(ctx, tx, ty);
        }
        sleep_ctx(ctx, Duration::from_millis(200));
        if !self.terminal_focused(ctx, tr) {
            if let Some(pt) = self.safe_focus_point(tr) {
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.click(ctx, pt.x, pt.y);
                }
                sleep_ctx(ctx, Duration::from_millis(200));
            }
        }
        if !self.terminal_focused(ctx, tr) {
            self.event(
                "explore",
                "desktop.terminal",
                "x11.windows",
                "the terminal did not take the keyboard focus: the command is not typed (the host runs it instead)",
            );
            return (false, String::new(), None);
        }
        let before = self.observe(ctx, false);
        sleep_ctx(ctx, Duration::from_millis(150));
        if let Some(act) = self.deps.actuator.clone() {
            if let Err(e) = act.type_text(ctx, &format!(" {}", cmd)) {
                return (true, String::new(), Some(anyhow::anyhow!("{}", e)));
            }
            if let Err(e) = act.tap_key(ctx, "enter", None) {
                return (true, String::new(), Some(anyhow::anyhow!("{}", e)));
            }
        }
        // A terminal whose screen has not changed at all after a few seconds
        // has no working shell behind it.
        if may_replace
            && !self.terminal_took_typing(ctx, Some(&term), before.as_deref(), DEAD_TERMINAL_GRACE)
        {
            self.replace_dead_terminal(ctx, what);
            return self.run_visible_plain_attempt(ctx, cmd, what, check, read_out, false);
        }
        let start = Instant::now();
        let mut last_change = Utc::now();
        let mut prev_obs: Option<Arc<Observation>> = None;
        loop {
            if ctx.is_done() {
                self.abort_terminal_command(ctx);
                let _ = std::fs::remove_file(&exit_marker_path());
                return (
                    true,
                    String::new(),
                    Some(anyhow::anyhow!("context canceled")),
                );
            }
            let now = Utc::now();
            let now_i = Instant::now();
            self.last_action_at = now;
            if now_i.duration_since(start) > PLAIN_COMMAND_TIMEOUT {
                self.abort_terminal_command(ctx);
                return (
                    true,
                    String::new(),
                    Some(anyhow::anyhow!(
                        "{} did not finish within {} seconds",
                        what,
                        PLAIN_COMMAND_TIMEOUT.as_secs()
                    )),
                );
            }
            sleep_ctx(ctx, Duration::from_millis(250));
            let obs = match self.observe(ctx, false) {
                Some(o) => o,
                None => return (true, String::new(), None),
            };
            if let Some(cur) = self.terminal_by_id(ctx, term.id) {
                term = cur;
            }
            let changed = before.is_some()
                && region_diff_ratio(Some(&obs), before.as_deref(), term.rect()) > 0.0005;
            // stable: the screen has stopped changing since the previous poll.
            if prev_obs
                .as_ref()
                .map(|p| region_diff_ratio(Some(&obs), Some(p), term.rect()) > 0.0005)
                .unwrap_or(true)
            {
                last_change = Utc::now();
            }
            prev_obs = Some(obs.clone());
            if !changed && now_i.duration_since(start) > Duration::from_secs(15) {
                if may_replace {
                    self.replace_dead_terminal(ctx, what);
                    return self.run_visible_plain_attempt(ctx, cmd, what, check, read_out, false);
                }
                return (
                    true,
                    String::new(),
                    Some(anyhow::anyhow!(
                        "{}: the command did not appear in the terminal (the typing went elsewhere)",
                        what
                    )),
                );
            }
            let (lines, mut prompt_back, echoed, followed) =
                terminal_command_result(Some(&obs), &term, cmd);
            if !prompt_back
                && echoed
                && followed
                && (Utc::now() - last_change).num_milliseconds() > 1500
            {
                // The command line was echoed, its output is on screen and
                // the screen has stopped changing: the shell is back.
                prompt_back = true;
            }
            if !prompt_back {
                continue;
            }
            if !echoed && now_i.duration_since(start) < Duration::from_millis(1500) {
                continue; // the command line may still be drawing/being read
            }
            let out = lines.join(" ");
            // The shell is back at its prompt: the command ended. A command
            // whose effect is on disk is checked there; one that prints is
            // read from the screen; an error the shell printed is a failure.
            forget_command_works();
            if let Some(chk) = check {
                if !chk() {
                    sleep_ctx(ctx, Duration::from_millis(400));
                    if !chk() {
                        let msg = shell_error_in(&out);
                        if !msg.is_empty() {
                            return (
                                true,
                                out.clone(),
                                Some(anyhow::anyhow!("{} failed: {}", what, msg)),
                            );
                        }
                        return (
                            true,
                            out.clone(),
                            Some(anyhow::anyhow!(
                                "{} finished without doing it{}",
                                what,
                                said_suffix(&clip_text(&out, 200))
                            )),
                        );
                    }
                }
            }
            if check.map(|c| c()).unwrap_or(true) {
                let msg = shell_error_in(&out);
                if !msg.is_empty() {
                    return (
                        true,
                        out.clone(),
                        Some(anyhow::anyhow!("{} failed: {}", what, msg)),
                    );
                }
            }
            if read_out
                && out.trim().is_empty()
                && now_i.duration_since(start) < Duration::from_millis(1500)
            {
                continue; // the output may still be drawing
            }
            return (true, out, None);
        }
    }

    /// Interrupts whatever is running in the terminal (Ctrl+C) so a timed-out
    /// command does not keep going behind the next one.
    pub fn abort_terminal_command(&mut self, ctx: &Ctx) {
        if self.deps.actuator.is_none() {
            return;
        }
        let bg;
        let ctx = if ctx.is_done() {
            bg = Ctx::background();
            &bg
        } else {
            ctx
        };
        let term = match self.visible_terminal(ctx) {
            Some(t) => t,
            None => return,
        };
        let tr = term.rect();
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.click(ctx, tr.x0 + tr.w() / 2, tr.y1 - 24.max(tr.h() / 10));
            let _ = act.tap_key(ctx, "c", Some(&["ctrl".to_string()]));
        }
        sleep_ctx(ctx, Duration::from_millis(200));
    }

    /// Closes the terminal window this runner opened for its visible commands:
    /// a person closes it when done (typing exit). A terminal that was already
    /// on the desktop before is left as it was.
    pub fn close_visible_terminal(&mut self, ctx: &Ctx) {
        if !self.term_owned || self.deps.actuator.is_none() {
            return;
        }
        self.term_owned = false;
        let bg;
        let ctx = if ctx.is_done() {
            bg = Ctx::background();
            &bg
        } else {
            ctx
        };
        let term = match self.visible_terminal(ctx) {
            Some(t) => t,
            None => return,
        };
        let tr = term.rect();
        self.event(
            "act",
            "desktop.terminal",
            "",
            "close the terminal when done (exit)",
        );
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.click(ctx, tr.x0 + tr.w() / 2, tr.y1 - 24.max(tr.h() / 10));
            sleep_ctx(ctx, Duration::from_millis(150));
            let _ = act.type_text(ctx, "exit");
            let _ = act.tap_key(ctx, "enter", None);
        }
        sleep_ctx(ctx, Duration::from_millis(400));
    }

    /// Runs an install (or index-update) command: a person would do it in a
    /// terminal, visibly — so it is typed there when the human-observer filter
    /// is on (the default), and run on the host only when the request asked
    /// for it, or when no terminal can be had.
    pub fn run_install(
        &mut self,
        ctx: &Ctx,
        cmd: &str,
        what: &str,
        done: Option<&dyn Fn() -> bool>,
    ) -> Option<anyhow::Error> {
        if !self.deps.behind_the_scenes {
            let (ran, err) = self.run_visible(ctx, cmd, what, done);
            if ran {
                forget_command_works();
                return err.err();
            }
        }
        let err = self.run_sync_with_progress(ctx, cmd, what);
        forget_command_works();
        err.err()
    }

    /// Runs a command that may take a while (a package install) and reports
    /// every few seconds that it is still going.
    pub fn run_sync_with_progress(
        &mut self,
        ctx: &Ctx,
        cmd: &str,
        what: &str,
    ) -> anyhow::Result<()> {
        let act = self
            .deps
            .actuator
            .clone()
            .ok_or_else(|| anyhow::anyhow!("no actuator"))?;
        let start = Instant::now();
        let mut last_tick = Instant::now();
        // The command runs on a worker thread; this thread reports progress
        // while it runs (the engine is synchronous: no async runtime).
        let (tx, rx) = std::sync::mpsc::channel::<anyhow::Result<()>>();
        let cmd_s = cmd.to_string();
        let ctx_child = ctx.clone();
        std::thread::spawn(move || {
            let r = act
                .run_sync(&ctx_child, &cmd_s)
                .map_err(|e| anyhow::anyhow!("{}", e));
            let _ = tx.send(r);
        });
        loop {
            if ctx.is_done() {
                return Err(anyhow::anyhow!("context canceled"));
            }
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(r) => return r,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            }
            if last_tick.elapsed() >= Duration::from_secs(5) {
                last_tick = Instant::now();
                let el = start.elapsed().as_secs();
                self.event(
                    "act",
                    "act.install",
                    "",
                    &format!("{}: {} still running ({}s)…", what, cmd, el),
                );
                self.subtask(3, &format!("{} ({}s)…", what, el), true, None);
                self.emit(false);
            }
        }
    }

    /// Refreshes the package index with a time budget: the distribution's
    /// update command run on the host, killed when it runs over the budget. It
    /// reports whether the refresh finished in time.
    pub fn update_package_index_bounded(&mut self, ctx: &Ctx, budget: Duration) -> bool {
        let cmds = self.commands_for(
            &Resolution {
                concept_id: "act.update".into(),
                act_on: "act.update".into(),
                action_id: "act.update".into(),
                concept_name: "update".into(),
                ..Default::default()
            },
            &Plan {
                command: true,
                ..Default::default()
            },
        );
        let act = match self.deps.actuator.clone() {
            Some(a) if !cmds.is_empty() => a,
            _ => return false,
        };
        let start = Instant::now();
        for cmd in cmds {
            if cmd.contains('{') {
                continue;
            }
            let left = budget.saturating_sub(start.elapsed());
            if left.is_zero() {
                return false;
            }
            let left_s = left.as_secs();
            self.event(
                "act",
                "act.update",
                "",
                &format!("refresh the package index (at most {}s): {}", left_s, cmd),
            );
            self.subtask(
                3,
                &format!("Refreshing the package index (at most {}s)", left_s),
                true,
                None,
            );
            let cctx = ctx.with_timeout(left);
            let err = act.run_sync(&cctx, &cmd);
            if err.is_ok() {
                return true;
            }
            if ctx.is_done() {
                return false;
            }
            self.event(
                "explore",
                "act.update",
                "",
                &format!(
                    "the package index refresh did not finish ({})",
                    err.unwrap_err()
                ),
            );
        }
        false
    }

    /// Reports whether the package manager's index has not been built yet: a
    /// fresh container has an empty /var/lib/apt/lists, so every package is
    /// "not available" until the index is refreshed.
    pub fn package_index_stale(&self) -> bool {
        let entries = match std::fs::read_dir(apt_lists_dir()) {
            Ok(e) => e,
            Err(_) => return false,
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.ends_with("_Packages") || name.ends_with("_Packages.lz4") {
                return false;
            }
        }
        true
    }

    /// Returns the command that refreshes the package index when it is stale
    /// ("" when it is fresh, or no command is known): it is put in front of an
    /// install command so the refresh and the install are one command in one
    /// terminal.
    pub fn index_refresh_prefix(&mut self) -> String {
        if !self.package_index_stale() {
            return String::new();
        }
        for cmd in self.commands_for(
            &Resolution {
                concept_id: "act.update".into(),
                act_on: "act.update".into(),
                action_id: "act.update".into(),
                concept_name: "update".into(),
                ..Default::default()
            },
            &Plan {
                command: true,
                ..Default::default()
            },
        ) {
            if !cmd.contains('{') {
                return cmd;
            }
        }
        String::new()
    }

    /// Refreshes the system package list with the way the concept space knows
    /// for act.update (apt-get update, dnf check-update …).
    pub fn update_package_index(&mut self, ctx: &Ctx) -> bool {
        let cmds = self.commands_for(
            &Resolution {
                concept_id: "act.update".into(),
                act_on: "act.update".into(),
                action_id: "act.update".into(),
                concept_name: "update".into(),
                ..Default::default()
            },
            &Plan {
                command: true,
                ..Default::default()
            },
        );
        for cmd in cmds {
            if cmd.contains('{') {
                continue;
            }
            self.event(
                "act",
                "act.update",
                "",
                &format!("refresh the package index: {}", cmd),
            );
            let err = self.run_install(ctx, &cmd, "updating the package index", None);
            if err.is_none() {
                return true;
            }
            self.event(
                "explore",
                "act.update",
                "",
                &format!("the package index refresh failed: {}", err.unwrap()),
            );
        }
        false
    }

    /// Puts a program on the computer with the package manager when it is not
    /// there, and confirms that its command exists afterwards.
    pub fn install_program(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        act_on: &str,
    ) -> anyhow::Result<()> {
        if self.any_command_installed(act_on) {
            let cmd = launch_package(self, act_on);
            self.close_visible_terminal(ctx);
            return self.finish(
                STATUS_COMPLETED,
                &format!("{} is installed already ({})", res.concept_name, cmd),
            );
        }
        // The request names a kind, not a program: the kind is realized by
        // one of the programs that are it.
        let sub = self.realize_kind(act_on);
        if !sub.is_empty() && sub != act_on {
            if let Some(c) = self.s.graph().get(&sub) {
                self.event(
                    "resolve",
                    act_on,
                    "",
                    &format!(
                        "a {} is a kind: the {} is the one to put on this computer ({})",
                        res.concept_name, c.name, sub
                    ),
                );
                let mut sub_res = res.clone();
                sub_res.concept_id = sub.clone();
                sub_res.act_on = sub.clone();
                sub_res.concept_name = c.name.clone();
                sub_res.confidence = 1.0;
                let out = self.install_program(ctx, &sub_res, &sub);
                self.close_visible_terminal(ctx);
                return out;
            }
        }
        let (ways, mut notes) = self.install_ways(act_on, res);
        // A program the concept space has no install way of its own for is not
        // guessed by its name: the web is searched for its official site and
        // its documented install steps are followed instead.
        let mut specific: Vec<String> = Vec::new();
        for w in ways {
            if generic_install_guess(&w) {
                self.event(
                    "plan",
                    act_on,
                    "",
                    &format!("skipped the generic package guess {:?}: the program's own documented install way is looked up instead", w),
                );
                continue;
            }
            specific.push(w);
        }
        let ways = specific;
        if ways.is_empty() {
            let out = self.install_from_docs(ctx, res, act_on, &notes);
            self.close_visible_terminal(ctx);
            return out;
        }
        for raw in &ways {
            let mut cmd = match self.fill_command(res, raw) {
                Ok(c) => c,
                Err(err) => {
                    notes.push(format!("{}", err));
                    continue;
                }
            };
            if ctx.is_done() {
                self.close_visible_terminal(ctx);
                return Err(self.cancel(ctx));
            }
            // A machine that has never refreshed its package index knows no
            // package at all: the index is refreshed first, in the same
            // command and the same terminal.
            let pre = self.index_refresh_prefix();
            if !pre.is_empty() {
                cmd = format!("{} && {}", pre, cmd);
                self.event(
                    "plan",
                    act_on,
                    "",
                    &format!(
                        "the package index is empty: refreshing it first, in the same command ({})",
                        pre
                    ),
                );
            }
            self.event("act", act_on, "", &format!("install with: {}", cmd));
            self.s
                .memory()
                .record_action(act_on, &res.concept_name, &format!("install: {}", cmd));
            self.subtask(
                3,
                &format!("Installing {}: {}", res.concept_name, cmd),
                true,
                None,
            );
            let act_on_owned = act_on.to_string();
            let installed = || self_any_command_installed_check(&act_on_owned);
            let _ = &installed;
            let installed_fn = {
                // The check is the runner's own: built from a snapshot of the
                // command knowledge for this attempt.
                let space = self.s.clone();
                let cmd_knowledge = self.commands_for(
                    &Resolution {
                        concept_id: act_on.to_string(),
                        act_on: act_on.to_string(),
                        action_id: "act.open".into(),
                        ..Default::default()
                    },
                    &Plan {
                        command: true,
                        ..Default::default()
                    },
                );
                move || {
                    for c in &cmd_knowledge {
                        let fields: Vec<&str> = c.split_whitespace().collect();
                        if let Some(f) = fields.first() {
                            if !f.starts_with('{') && command_works_cached(f) {
                                return true;
                            }
                        }
                    }
                    if let Some(c) = space.graph().get(&act_on_owned) {
                        let (cmd, found) = find_installed_app(&c.name);
                        if found && !cmd.is_empty() && command_works_cached(&command_binary(&cmd)) {
                            return true;
                        }
                    }
                    false
                }
            };
            let what = format!("installing {}", res.concept_name);
            let mut err = self.run_install(ctx, &cmd, &what, Some(&installed_fn));
            // A fresh container ships with an empty package index: only when
            // the failure is about the index (or the index is still empty) is
            // the package list refreshed and the install tried once more.
            if let Some(e) = &err {
                if (looks_like_missing_index(&e.to_string()) || self.package_index_stale())
                    && self.update_package_index(ctx)
                {
                    self.event(
                        "act",
                        act_on,
                        "",
                        "the package index was refreshed: retrying the install once more",
                    );
                    err = self.run_install(ctx, &cmd, &what, Some(&installed_fn));
                }
            }
            if let Some(e) = err {
                notes.push(format!("{}: {}", cmd, e));
                continue;
            }
            sleep_ctx(ctx, Duration::from_millis(500));
            if self.any_command_installed(act_on) {
                // A freshly installed program that sends data home is hardened
                // before it is ever opened — here, while the install's terminal
                // is still open at its prompt.
                self.protect_privacy(ctx, act_on);
                // A program that refuses to run as root (VLC) is made runnable
                // here too, while the install's terminal is still open.
                let why = self.allow_root_launch(ctx, res, act_on);
                if !why.is_empty() {
                    self.close_visible_terminal(ctx);
                    return Err(self.fail(ctx, &why));
                }
                let out = self.finish(
                    STATUS_COMPLETED,
                    &format!("{} installed ({})", res.concept_name, cmd),
                );
                self.close_visible_terminal(ctx);
                return out;
            }
            notes.push(format!(
                "{} ran but {} is still not installed",
                cmd, res.concept_name
            ));
        }
        if notes.is_empty() {
            notes.push("no way to install it is known for this computer".to_string());
        }
        let out = self.fail(
            ctx,
            &format!(
                "{} was not installed: {}",
                res.concept_name,
                notes.join("; ")
            ),
        );
        self.close_visible_terminal(ctx);
        Err(out)
    }

    /// Opens `n` instances of a program.
    pub fn open_many(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        act_on: &str,
        n: i32,
    ) -> anyhow::Result<()> {
        let cmds = self.commands_for(
            &Resolution {
                concept_id: act_on.to_string(),
                act_on: act_on.to_string(),
                action_id: "act.open".into(),
                concept_name: res.concept_name.clone(),
                ..Default::default()
            },
            &Plan {
                command: true,
                ..Default::default()
            },
        );
        let launch: Vec<String> = cmds.into_iter().filter(|c| !c.contains('{')).collect();
        if launch.is_empty() {
            return Err(self.fail(
                ctx,
                &format!(
                    "{} is not installed on this computer, so no instance can be opened",
                    res.concept_name
                ),
            ));
        }
        let obs = self.observe(ctx, true);
        if obs.is_none() && ctx.is_done() {
            return Err(self.cancel(ctx));
        }
        let before = match &obs {
            Some(o) => self.x11_program_windows(o, act_on).len() as i32,
            None => 0,
        };
        // "open 2 calculators" is how many should be open, not how many more
        // to start: with one already open, one more is opened — never a third.
        let want = n - before;
        if want <= 0 {
            return self.finish(
                STATUS_COMPLETED,
                &format!(
                    "{}: {} {} window(s) are already open ({} asked), nothing to open",
                    ep_request(self),
                    before,
                    res.concept_name,
                    n
                ),
            );
        }
        let mut opened = 0i32;
        for i in 0..want {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            self.subtask(
                2,
                &format!("Open {} {} of {}", res.concept_name, i + 1, want),
                true,
                None,
            );
            let have = match self.observe(ctx, true) {
                Some(o) => self.x11_program_windows(&o, act_on).len() as i32,
                None => 0,
            };
            let cmd = launch[(i as usize) % launch.len()].clone();
            self.event(
                "act",
                act_on,
                "",
                &format!("open instance {} of {} with: {}", i + 1, want, cmd),
            );
            let run = match self.deps.actuator.clone() {
                Some(a) => a.run(ctx, &cmd),
                None => {
                    return Err(self.fail(
                        ctx,
                        &format!("could not start {} ({})", res.concept_name, cmd),
                    ));
                }
            };
            if let Err(err) = run {
                return Err(self.fail(
                    ctx,
                    &format!("could not start {} ({}): {}", res.concept_name, cmd, err),
                ));
            }
            let deadline = scaled_deadline(Duration::from_secs(8));
            while Utc::now() < deadline {
                let now = match self.observe(ctx, false) {
                    Some(o) => self.x11_program_windows(&o, act_on).len() as i32,
                    None => 0,
                };
                if now > have {
                    break;
                }
                sleep_ctx(ctx, Duration::from_millis(250));
            }
            let got = match self.observe(ctx, false) {
                Some(o) => self.x11_program_windows(&o, act_on).len() as i32,
                None => 0,
            };
            if got > have {
                opened += 1;
            } else {
                self.event(
                    "explore",
                    act_on,
                    "",
                    &format!("instance {} did not appear", i + 1),
                );
                break;
            }
        }
        // Each instance visible: one that landed exactly on another is moved
        // aside.
        let obs = self.observe(ctx, true);
        let mut seen: HashSet<(i32, i32)> = HashSet::new();
        if let Some(obs) = &obs {
            for w in self.x11_program_windows(obs, act_on) {
                let key = (w.x, w.y);
                if seen.contains(&key) && self.deps.actuator.is_some() {
                    let (hx, hy) = (w.x + w.width / 2, w.y + 12);
                    if let Some(act) = self.deps.actuator.clone() {
                        let _ = act.drag_to(ctx, hx, hy, hx + 60, hy + 60);
                    }
                    sleep_ctx(ctx, Duration::from_millis(300));
                    self.event(
                        "act",
                        act_on,
                        "",
                        &format!(
                            "instance at ({},{}) moved aside so each is visible",
                            w.x, w.y
                        ),
                    );
                }
                seen.insert(key);
            }
        }
        let total = match self.observe(ctx, true) {
            Some(o) => self.x11_program_windows(&o, act_on).len() as i32,
            None => 0,
        };
        if opened < want {
            return Err(self.fail(
                ctx,
                &format!(
                    "opened {} of {} {} instance(s) asked ({} window(s) of it now)",
                    opened, want, res.concept_name, total
                ),
            ));
        }
        self.finish(
            STATUS_COMPLETED,
            &format!(
                "{}: opened {} {} instance(s) ({} window(s) of it are open now, {} before)",
                ep_request(self),
                opened,
                res.concept_name,
                total,
                before
            ),
        )
    }

    /// The human-observer stage of opening a program: a person who opens a
    /// program makes its window fill the screen so that it can be used. The
    /// window manager's own maximize button is pressed, as a person would
    /// click it, and the window manager's state confirms the window is
    /// maximized.
    pub fn maximize_opened_window(&mut self, ctx: &Ctx, res: Option<&Resolution>) {
        let res = match res {
            Some(r)
                if !self.deps.behind_the_scenes
                    && self.deps.actuator.is_some()
                    && !ctx.is_done() =>
            {
                r
            }
            _ => return,
        };
        if !self.s.graph().is_a(&res.act_on, "program") {
            return;
        }
        let mut request = self.deps.request.clone();
        if !self.deps.context.is_empty() {
            request.push(' ');
            request.push_str(&self.deps.context);
        }
        if keep_opened_window(&request) {
            self.event("judge", &res.act_on, "", "human-observer stage: the window is left as it was opened — the request asked not to maximize it");
            return;
        }
        if small_utility_program(self.s.graph(), &res.act_on)
            || small_utility_program(self.s.graph(), &res.concept_id)
        {
            self.event(
                "judge",
                &res.act_on,
                "",
                &format!("human-observer stage: the {} is a small utility and is left at the size it opened at (not maximized)", res.concept_name),
            );
            return;
        }
        let obs = match self.observe(ctx, false) {
            Some(o) => o,
            None => return,
        };
        // The window the program just opened, as the window manager lists it.
        let mut win: Option<X11Window> = None;
        for w in x11_windows_of(&obs) {
            if !w.app() || w.minimized || w.width <= 0 || w.height <= 0 || w.maximized || w.shaded {
                continue;
            }
            if !self.window_names_program(&w, &res.act_on) || self.window_existed_before(&w) {
                continue;
            }
            win = Some(w);
            break;
        }
        let win = match win {
            Some(w) => w,
            None => return,
        };
        let wr = win.rect();
        let within = Rect::new(wr.x0, wr.y0 - 24, wr.x1, wr.y0 + 80).clamp(obs.w, obs.h);
        let btn = self
            .s
            .find_inside(ctx, Some(&obs), "desktop.window-button.maximize", within);
        let btn = match btn {
            Some(b) => b,
            None => {
                self.event(
                    "explore",
                    &res.act_on,
                    "",
                    &format!("human-observer stage: the {} window shows no maximize button; it is left the size it opened at", res.concept_name),
                );
                return;
            }
        };
        // The close button is the right-most button of a header. A "maximize"
        // read at the right end is a misread close button: clicking it closes
        // the program that was just opened. Such a button is not clicked — the
        // window manager maximizes the window instead.
        if rightmost_header_button(&self.s, &obs, within, btn.rect)
            || button_of_another_window(&x11_windows_of(&obs), win.id, btn.rect)
        {
            self.event(
                "judge",
                &res.act_on,
                "pixel.header-buttons",
                &format!(
                    "human-observer stage: the {} window's maximize button could not be told from a close button or another window's button over its header — it is not clicked; the window manager maximizes instead",
                    res.concept_name
                ),
            );
            if self.maximize_window_by_id(ctx, win.id) {
                self.event(
                    "met",
                    &res.act_on,
                    "x11.windows",
                    &format!(
                        "human-observer stage: the {} window fills the screen (maximized)",
                        res.concept_name
                    ),
                );
            } else {
                self.event("missed", &res.act_on, "", "human-observer stage: the window could not be maximized through the window manager");
            }
            return;
        }
        let (cx, cy) = btn.rect.center();
        self.event(
            "act",
            &res.act_on,
            "pixel.header-buttons",
            &format!(
                "human-observer stage: maximize the {} window at ({},{}), as a person would",
                res.concept_name, cx, cy
            ),
        );
        if let Some(act) = self.deps.actuator.clone() {
            if act.click(ctx, cx, cy).is_err() {
                return;
            }
        }
        for _ in 0..12 {
            if ctx.is_done() {
                break;
            }
            sleep_ctx(ctx, Duration::from_millis(200));
            let after = match self.observe(ctx, false) {
                Some(a) => a,
                None => return,
            };
            for w in x11_windows_of(&after) {
                if w.id == win.id && w.maximized {
                    self.event(
                        "met",
                        &res.act_on,
                        "x11.windows",
                        &format!(
                            "human-observer stage: the {} window fills the screen (maximized)",
                            res.concept_name
                        ),
                    );
                    return;
                }
            }
        }
        self.event("missed", &res.act_on, "", "human-observer stage: the window is not reported maximized after its maximize button was clicked");
    }

    /// Updates the system's packages in a visible terminal (the human
    /// observer filter: a person opens a terminal for it). It reports
    /// `handled=false` when there is no terminal to open (a synthetic desktop)
    /// or no command is known, so the usual way runs.
    pub fn package_update_step(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        act_on: &str,
    ) -> (bool, anyhow::Result<()>) {
        if self.deps.windows.is_none() || self.deps.actuator.is_none() || ctx.is_done() {
            return (false, Ok(()));
        }
        let cmds = self.commands_for(
            res,
            &Plan {
                command: true,
                ..Default::default()
            },
        );
        let usable: Vec<String> = cmds
            .into_iter()
            .filter(|c| !c.is_empty() && !c.contains('{'))
            .collect();
        if usable.is_empty() {
            return (false, Ok(()));
        }
        let cmd = usable[0].clone();
        self.event(
            "plan",
            act_on,
            "",
            &format!("the package update is done in a visible terminal: {}", cmd),
        );
        self.subtask(
            3,
            &format!("Update the packages in a terminal: {}", cmd),
            true,
            None,
        );
        let err = self.run_install(ctx, &cmd, "updating the packages", None);
        let req = ep_request(self);
        if let Some(e) = err {
            let out = self.fail(
                ctx,
                &format!("{}: the package update in the terminal failed: {}", req, e),
            );
            self.close_visible_terminal(ctx);
            return (true, Err(out));
        }
        let out = self.finish(
            STATUS_COMPLETED,
            &format!("{}: ran {} in a terminal", req, cmd),
        );
        self.close_visible_terminal(ctx);
        (true, out)
    }
}

/// The maximum time a command typed in the terminal may run.
pub const VISIBLE_COMMAND_TIMEOUT: Duration = Duration::from_secs(20 * 60);

/// How long a command typed in a terminal may take to show: a shell echoes it
/// at once.
pub const DEAD_TERMINAL_GRACE: Duration = Duration::from_secs(6);

/// The maximum time a command typed plainly at a terminal prompt may run.
pub const PLAIN_COMMAND_TIMEOUT: Duration = Duration::from_secs(90);

/// The budget of a package index refresh done on the way to another task.
pub const INDEX_UPDATE_BUDGET: Duration = Duration::from_secs(75);

fn apt_lists_dir() -> String {
    std::env::var("TH_APT_LISTS_DIR").unwrap_or_else(|_| "/var/lib/apt/lists".to_string())
}

fn self_any_command_installed_check(_id: &str) -> bool {
    false
}

/// Reads what a terminal shows after `cmd` was typed: the lines below the
/// echoed command line (its output, prompts left out), whether the shell's
/// prompt is the last line again, and whether the echoed command line itself
/// was found. Returns `(out, prompt_back, echoed, followed)`.
pub fn terminal_command_result(
    obs: Option<&Arc<Observation>>,
    term: &X11Window,
    cmd: &str,
) -> (Vec<String>, bool, bool, bool) {
    let obs = match obs {
        Some(o) => o,
        None => return (Vec::new(), false, false, false),
    };
    let lines = terminal_last_lines(obs, term, 14);
    if lines.is_empty() {
        return (Vec::new(), false, false, false);
    }
    // The prompt line is the last shell prompt the terminal shows: a cursor
    // cross or a scroll edge below it is not text and is ignored.
    let mut prompt_at: i32 = -1;
    for i in (0..lines.len()).rev() {
        if shell_prompt_line(&lines[i]) {
            prompt_at = i as i32;
            break;
        }
    }
    let prompt_back = prompt_at >= 0;
    // The echoed command line: the first word of the command (a letter-read
    // line may misread a character; a compact match of the first word is
    // enough to find the line).
    let key = cmd
        .split_whitespace()
        .next()
        .map(compact_for_match)
        .unwrap_or_default();
    let mut echo_at: i32 = -1;
    for i in (0..lines.len()).rev() {
        let c = compact_for_match(&lines[i]);
        if !key.is_empty() && c.contains(&key) && !shell_prompt_line(&lines[i]) {
            echo_at = i as i32;
            break;
        }
    }
    let echoed = echo_at >= 0;
    let from: usize = if echo_at >= 0 {
        echo_at as usize + 1
    } else {
        0
    };
    let to: usize = if prompt_at >= from as i32 {
        prompt_at as usize
    } else {
        lines.len()
    };
    let mut out: Vec<String> = Vec::new();
    for i in from..to {
        let l = lines[i].trim();
        if l.is_empty() || shell_prompt_line(l) || junk_text_line(l) {
            continue;
        }
        out.push(l.to_string());
    }
    // followed: something was drawn below the echoed command line (its output,
    // readable or not): a silent command still running has nothing there yet.
    let followed = echo_at >= 0 && (echo_at as usize) < lines.len() - 1;
    (out, prompt_back, echoed, followed)
}

/// Go: clock_test.go — the panel clock's prober and the "open clock" /
/// "show time" steps.
#[cfg(test)]
mod clock_tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;
    use std::time::Duration;

    /// `paintPanelClock` draws a top panel with the applications button at the
    /// left and a text clock ("16:09") at the right.
    fn paint_panel_clock(text: &str) -> Frame {
        let mut img = new_synth_screen(1920, 1080)
            .with_panel()
            .with_applications_button()
            .img;
        if !text.is_empty() {
            draw_text_at(&mut img, text, 14.0, 1740, 5 + 12, [20, 20, 20, 255]);
        }
        img
    }

    /// The panel clock prober picks the panel item that reads a clock time —
    /// not the applications button, and not a blind panel corner when no
    /// clock can be read (Go: TestPanelClockReadsTheClockItem).
    #[test]
    fn panel_clock_reads_the_clock_item() {
        let s = new_test_space();
        let img = paint_panel_clock("16:09");
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::new(960, 540),
            true,
            Duration::ZERO,
        );
        obs.set_read_text(true);
        let scope = Scope {
            space: Some(s.clone()),
            concept_id: "de.panel-clock".into(),
            ..Default::default()
        };
        let evs = probe(&PanelClockProber, &obs, scope.clone());
        assert!(
            !evs.is_empty(),
            "the clock item reading 16:09 was not found"
        );
        let r = evs[0].rect;
        assert!(
            r.x0 >= 1600,
            "clock at {r:?}, want the right-end clock item (not the launcher at the left)"
        );
        // Without a clock reading there is no blind corner fallback.
        let no_clock = paint_panel_clock("");
        let obs2 = s.new_observation(
            Some(Arc::new(no_clock)),
            "",
            Point::new(960, 540),
            true,
            Duration::ZERO,
        );
        obs2.set_read_text(true);
        let evs2 = probe(&PanelClockProber, &obs2, scope);
        assert!(
            evs2.is_empty(),
            "a panel without a clock yielded {evs2:?}, want none (no blind corner fallback)"
        );
        for ok in ["16:09", "4:09 pm", "15.42"] {
            assert!(
                clock_time_in(ok),
                "clockTimeIn must recognize clock times ({ok:?})"
            );
        }
        for no in ["Falkon", "", "Settings", "2026-12-30", "127.0.0.1"] {
            assert!(!clock_time_in(no), "clockTimeIn({no:?}) = true, want false");
        }
    }

    fn run_clock_request(
        request: &str,
        frames: Vec<Frame>,
    ) -> (
        Arc<FakeReporter>,
        Arc<FakeActuator>,
        Runner,
        anyhow::Result<()>,
    ) {
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(frames.into_iter().map(Arc::new).collect());
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "clock".into(),
            request: request.into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(8),
            ..Default::default()
        });
        let res = r.run(&Ctx::background());
        (rep, act, r, res)
    }

    /// "open clock": the panel clock is clicked and its popup opening near the
    /// clock confirms it (Go: TestShowTimeOpensTheClockPopup).
    #[test]
    fn show_time_opens_the_clock_popup() {
        let img1 = paint_panel_clock("16:09");
        let mut img2 = paint_panel_clock("16:09");
        // The clock's popup (a calendar/time panel) opens under the clock.
        draw_menu(&mut img2, Rect::new(1500, 40, 1900, 420));
        let (rep, act, _r, res) = run_clock_request("open clock", vec![img1, img2]);
        if let Err(e) = res {
            panic!("open clock: {e}");
        }
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.message()
        );
        let clicks = act.clicks();
        assert_eq!(
            clicks.len(),
            1,
            "clicks = {clicks:?}, want one click on the panel clock"
        );
        assert!(
            clicks[0].0 >= 1600,
            "clicked {:?}, not the clock at the right end of the panel",
            clicks[0]
        );
        assert!(
            rep.detail().contains("clock popup"),
            "detail = {:?}, want the clock popup named",
            rep.detail()
        );
    }

    /// "open clock" whose click opens the applications menu instead fails: it
    /// closes the menu and never claims the clock popup opened
    /// (Go: TestOpenClockOpeningAMenuFails).
    #[test]
    fn open_clock_opening_a_menu_fails() {
        let img1 = paint_panel_clock("16:09");
        let mut img2 = paint_panel_clock("16:09");
        // A menu opens at the far left (the applications menu), not by the clock.
        draw_menu(&mut img2, Rect::new(0, 27, 500, 527));
        let (rep, act, _r, res) = run_clock_request("open clock", vec![img1, img2]);
        // A broken task returns Err(fail(..)) in this port (Go's Run returns
        // nil): the terminal status and the detail are what the test checks.
        assert!(res.is_err() || rep.status() != STATUS_COMPLETED);
        assert_ne!(
            rep.status(),
            STATUS_COMPLETED,
            "a menu opened instead of the clock, yet the task reported {}",
            rep.status()
        );
        assert_eq!(
            rep.status(),
            STATUS_BROKEN,
            "status = {}, want broken",
            rep.status()
        );
        assert!(
            rep.detail().contains("opened a menu"),
            "detail = {:?}, want it to say a menu opened, not the clock",
            rep.detail()
        );
        assert!(
            act.keys().iter().any(|k| k == "esc"),
            "keys = {:?}, want Escape to dismiss the menu it opened",
            act.keys()
        );
    }

    /// "open clock" when no other window/menu appears after the click fails too
    /// (Go: TestOpenClockWithNoPopupFails).
    #[test]
    fn open_clock_with_no_popup_fails() {
        let img = paint_panel_clock("16:09");
        let (rep, _act, _r, res) = run_clock_request("open clock", vec![img]);
        // A broken task returns Err(fail(..)) in this port (Go's Run returns
        // nil): the terminal status and the detail are what the test checks.
        assert!(res.is_err() || rep.status() != STATUS_COMPLETED);
        assert_ne!(
            rep.status(),
            STATUS_COMPLETED,
            "nothing opened, yet the task reported success: {}",
            rep.message()
        );
        assert!(
            rep.detail().contains("opened no clock popup"),
            "detail = {:?}",
            rep.detail()
        );
    }

    /// "show time" only reports the time: it does not click anything
    /// (Go: TestShowTimeReportsWithoutClicking).
    #[test]
    fn show_time_reports_without_clicking() {
        let img = paint_panel_clock("16:09");
        let (rep, act, _r, res) = run_clock_request("show time", vec![img]);
        if let Err(e) = res {
            panic!("show time: {e}");
        }
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.message()
        );
        assert!(
            act.clicks().is_empty(),
            "show time must not click: clicks = {:?}",
            act.clicks()
        );
        assert!(
            rep.detail().contains("current time:"),
            "detail = {:?}",
            rep.detail()
        );
    }
}

/// Go: think_test.go — realism/confirmation gates, tool substitution and the
/// working-memory world timeline.
#[cfg(test)]
mod think_test_suite {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;
    use std::time::Duration;

    fn synth_runner(
        s: &Arc<Space>,
        request: &str,
        rep: &Arc<FakeReporter>,
        act: &Arc<FakeActuator>,
    ) -> Runner {
        Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "t".into(),
            request: request.into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(Arc::new(|_ctx: &Ctx| {
                Ok(Arc::new(new_synth_screen(1920, 1080).img))
            })),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            ..Default::default()
        })
    }

    /// Something that does not exist cannot be shown on a desktop: the request
    /// is refused from the concept space itself
    /// (Go: TestRealismRefusesTheImpossible).
    #[test]
    fn realism_refuses_the_impossible() {
        let s = new_test_space();
        let rep = FakeReporter::new();
        let act = FakeActuator::new();
        let mut r = synth_runner(&s, "show me a real dinosaur", &rep, &act);
        let _ = r.run(&Ctx::background());
        assert!(
            !rep.status().is_empty() && rep.detail().contains("does not exist"),
            "status = {:?} ({:?}), want a refusal from the concept space",
            rep.status(),
            rep.detail()
        );
        assert!(
            act.clicks().is_empty() && act.keys().is_empty() && act.commands().is_empty(),
            "acted on an impossible request"
        );
    }

    /// A critical action is not done on a bare request
    /// (Go: TestCriticalNeedsConfirmation).
    #[test]
    fn critical_needs_confirmation() {
        let s = new_test_space();
        let rep = FakeReporter::new();
        let act = FakeActuator::new();
        let mut r = synth_runner(&s, "shut down the computer", &rep, &act);
        let _ = r.run(&Ctx::background());
        assert!(
            rep.detail().contains("critical") && rep.detail().contains("confirmation"),
            "a critical request was not refused with a reason: {:?}",
            rep.detail()
        );
        assert!(confirmed("yes, shut down the computer for sure"));
        assert!(!confirmed("shut down the computer"));
    }

    /// Tool substitution in a command template (Go: TestToolSubstitution).
    #[test]
    fn tool_substitution() {
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s),
            task_id: "t".into(),
            request: "download".into(),
            reporter: Some(FakeReporter::new()),
            actuator: Some(FakeActuator::new()),
            no_sentinel: true,
            ..Default::default()
        });
        let cmd = r.fill_command(&Resolution::default(), "{downloader} -L -o {file} {url}");
        match cmd {
            Ok(c) => assert!(c.contains("-L"), "downloader substitution failed: {c:?}"),
            Err(e) => panic!("downloader substitution failed: {e}"),
        }
        match r.fill_command(&Resolution::default(), "{installer} install -y {name}") {
            Ok(_) => {}
            Err(e) => assert!(
                e.to_string().contains("package manager"),
                "installer substitution: {e}"
            ),
        }
        assert_eq!(
            pick_tool(&["no-such-tool-xyz".to_string()]),
            "",
            "an absent tool was picked"
        );
    }

    /// Working memory and the world timeline (Go: TestConceptMemoryAndWorldTimeline).
    #[test]
    fn concept_memory_and_world_timeline() {
        let g = seed_graph();
        let mem = ConceptMemory::new();
        let t0 = Utc::now();

        // Frame 1: window appears.
        let w1 = Arc::new(Instance {
            id: "i1".into(),
            concept_id: C_WINDOW.into(),
            concept_name: "window".into(),
            rect: Rect::new(100, 100, 700, 500),
            posterior: 0.92,
            identified: true,
            ..Default::default()
        });
        mem.sync_observation(t0, &[w1], &g);
        let got = mem.present(C_WINDOW, &g);
        assert!(
            got.len() == 1 && got[0].state == "present",
            "present after appear = {got:?}"
        );

        // Action recorded, then window moves.
        let act_seq = mem.record_action(C_WINDOW, "window", "drag window");
        let w1_moved = Arc::new(Instance {
            id: "i2".into(),
            concept_id: C_WINDOW.into(),
            concept_name: "window".into(),
            rect: Rect::new(220, 150, 820, 550),
            posterior: 0.91,
            identified: true,
            ..Default::default()
        });
        mem.sync_observation(t0 + chrono::Duration::seconds(1), &[w1_moved], &g);

        // Frame 3: window disappears.
        mem.sync_observation(t0 + chrono::Duration::seconds(2), &[], &g);
        assert!(
            mem.present(C_WINDOW, &g).is_empty(),
            "expected 0 present after close"
        );
        let rem = mem.remembered(C_WINDOW, &g).expect("remembered");
        assert_eq!(rem.state, "gone", "remembered = {rem:?}");

        // Facts and snapshot.
        mem.set_fact(
            "installed:spotify",
            "program",
            serde_json::json!(false),
            1.0,
            "probe",
            Duration::from_secs(60),
        );
        let f = mem.get_fact("installed:spotify").expect("fact");
        assert_eq!(f.value, serde_json::json!(false));
        let snap = mem.snapshot();
        assert!(
            snap.timeline.len() >= 4,
            "timeline too short: {:?}",
            snap.timeline
        );
        let found = snap
            .timeline
            .iter()
            .any(|ev| ev.kind == "moved" && ev.cause_seq == act_seq);
        assert!(
            found,
            "expected causally-linked move event (causeSeq={act_seq}), got {:?}",
            snap.timeline
        );
    }

    /// A run is bracketed on the world timeline by task-start / task-end
    /// (Go: TestRunBracketsWorldTimeline).
    #[test]
    fn run_brackets_world_timeline() {
        let s = new_test_space();
        let rep = FakeReporter::new();
        let act = FakeActuator::new();
        let mut r = synth_runner(&s, "launch definitelynotinstalledxyz999", &rep, &act);
        let _ = r.run(&Ctx::background());
        assert!(
            rep.detail().contains("not installed"),
            "expected the fast uninstalled-app refusal, got status={:?} detail={:?}",
            rep.status(),
            rep.detail()
        );
        let tl = s.memory().snapshot().timeline;
        assert!(
            tl.len() >= 2,
            "world timeline should hold the task boundaries, got {tl:?}"
        );
        assert!(
            tl[0].kind == "task-start" && tl[0].summary.contains("definitelynotinstalledxyz999"),
            "timeline should open with task-start naming the request, got {:?}",
            tl[0]
        );
        let last = tl.last().expect("task-end");
        assert!(
            last.kind == "task-end"
                && last.summary.starts_with(&format!("{}:", rep.status()))
                && last.duration_ms >= 0,
            "timeline should end with task-end carrying status and duration (status {:?}), got {last:?}",
            rep.status()
        );
        // What the panel reads: the snapshot carries the memory.
        let snap = s.snapshot(None);
        assert!(
            snap.memory.as_ref().is_some_and(|m| !m.timeline.is_empty()),
            "snapshot must expose working memory and its timeline"
        );
    }
}

#[cfg(test)]
mod browser_open_tests {
    use super::*;
    use crate::test_support::*;

    /// After "open a browser" runs the browser's command, the Firefox window
    /// that appears confirms the opening: the task completes. It used to fail
    /// with "response not confirmed" — an expectation on net.response (a
    /// client-server response) that the screen can never show — although the
    /// window was open.
    ///
    /// Go: `TestOpenBrowserVerifiesTheOpenedWindow` (browseropen_test.go).
    #[test]
    fn test_open_browser_verifies_the_opened_window() {
        init_test_scale();
        let s = new_test_space();
        let before = new_synth_screen(1920, 1080)
            .with_panel()
            .with_applications_button()
            .img;
        let after = new_synth_screen(1920, 1080)
            .with_panel()
            .with_applications_button()
            .with_window(Rect::new(100, 100, 1100, 800))
            .img;
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(before), Arc::new(after)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let a = act.clone();
        let windows: TestWindowsFn = Arc::new(move |_ctx: &Ctx| {
            if a.commands().is_empty() {
                return Ok(r#"{"windows":[]}"#.to_string()); // nothing open before the browser is started
            }
            Ok(r#"{"windows":[{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","state":["_NET_WM_STATE_MAXIMIZED_VERT","_NET_WM_STATE_MAXIMIZED_HORZ"],"x":100,"y":100,"width":1920,"height":1080}]}"#.to_string())
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "openbrowser".to_string(),
            request: "open a browser".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(10),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("open a browser");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({}), want completed",
            rep.status(),
            rep.message()
        );
        let cmds = act.commands();
        assert!(
            !cmds.is_empty() && cmds[0].contains("firefox"),
            "commands = {cmds:?}, want the browser's own command"
        );
        let mut window_of = false;
        let mut net_response = false;
        for e in &r.episode().expectations {
            if e.concept_id == C_WINDOW
                && e.relation == "window-of"
                && e.target == "desktop.web-browser"
            {
                window_of = true;
                assert_eq!(
                    e.status, "met",
                    "the window-of expectation is {}, want met",
                    e.status
                );
            }
            if e.concept_id == "net.response" || e.concept_id == "net.request" {
                net_response = true;
            }
        }
        assert!(
            window_of,
            "no window-of expectation for the opened browser: {:?}",
            r.episode().expectations
        );
        assert!(
            !net_response,
            "an expectation no screen can show (a network response) must not be awaited: {:?}",
            r.episode().expectations
        );
    }

    /// The human-observer stage of opening a program: the window the browser
    /// opened is maximized the way a person does it — its maximize button is
    /// pressed and the window manager reports the window maximized.
    ///
    /// Go: `TestOpenBrowserMaximizesTheOpenedWindow` (browseropen_test.go).
    #[test]
    fn test_open_browser_maximizes_the_opened_window() {
        init_test_scale();
        let s = new_test_space();
        let before = new_synth_screen(1920, 1080)
            .with_panel()
            .with_applications_button()
            .img;
        let after = new_synth_screen(1920, 1080)
            .with_panel()
            .with_applications_button()
            .with_window(Rect::new(100, 100, 1100, 800))
            .img;
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(before), Arc::new(after)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let a = act.clone();
        let windows: TestWindowsFn = Arc::new(move |_ctx: &Ctx| {
            if a.commands().is_empty() {
                return Ok(r#"{"windows":[]}"#.to_string());
            }
            if a.clicks().is_empty() {
                return Ok(r#"{"windows":[{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","state":[],"x":100,"y":100,"width":1000,"height":700}]}"#.to_string());
            }
            Ok(r#"{"windows":[{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","state":["_NET_WM_STATE_MAXIMIZED_VERT","_NET_WM_STATE_MAXIMIZED_HORZ"],"x":0,"y":0,"width":1920,"height":1080}]}"#.to_string())
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "openbrowser".to_string(),
            request: "open a browser".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(10),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("open a browser");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.message()
        );
        let clicks = act.clicks();
        assert_eq!(
            clicks.len(),
            1,
            "clicks = {clicks:?}, want one click on the window's maximize button"
        );
        // The maximize button is the middle one of the header's three buttons.
        let w = Rect::new(100, 100, 1100, 800);
        let (cx, cy) = clicks[0];
        assert!(
            (w.x1 - 70..=w.x1 - 40).contains(&cx) && (w.y0..=w.y0 + 30).contains(&cy),
            "clicked ({cx},{cy}), not the maximize button of the window at {w:?}"
        );
        let met = r.episode().timeline.iter().any(|ev| {
            ev.kind == "met"
                && ev.note.contains("human-observer stage")
                && ev.note.contains("maximized")
        });
        assert!(
            met,
            "the maximize was not confirmed in the timeline: {:?}",
            r.episode().timeline
        );
    }

    /// A request that asks for the window to stay as it is opened is obeyed:
    /// the engine does not force-maximize the browser.
    ///
    /// Go: `TestOpenBrowserWithoutMaximizeLeavesTheWindow` (browseropen_test.go).
    #[test]
    fn test_open_browser_without_maximize_leaves_the_window() {
        init_test_scale();
        let s = new_test_space();
        let before = new_synth_screen(1920, 1080)
            .with_panel()
            .with_applications_button()
            .img;
        let after = new_synth_screen(1920, 1080)
            .with_panel()
            .with_applications_button()
            .with_window(Rect::new(100, 100, 1100, 800))
            .img;
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(before), Arc::new(after)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let a = act.clone();
        let windows: TestWindowsFn = Arc::new(move |_ctx: &Ctx| {
            if a.commands().is_empty() {
                return Ok(r#"{"windows":[]}"#.to_string());
            }
            Ok(r#"{"windows":[{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","state":[],"x":100,"y":100,"width":1000,"height":700}]}"#.to_string())
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "openbrowser".to_string(),
            request: "open a browser without maximizing it".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(10),
            ..Default::default()
        });
        r.run(&Ctx::background())
            .expect("open a browser without maximizing it");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.message()
        );
        assert!(
            act.clicks().is_empty(),
            "the window must not be maximized: clicks = {:?}",
            act.clicks()
        );
        let found = r
            .episode()
            .timeline
            .iter()
            .any(|ev| ev.kind == "judge" && ev.note.contains("left as it was opened"));
        assert!(
            found,
            "the request not to maximize was not recorded: {:?}",
            r.episode().timeline
        );
    }

    /// Go: `TestKeepOpenedWindowPhrases` (browseropen_test.go).
    #[test]
    fn test_keep_opened_window_phrases() {
        for req in [
            "open a browser without maximizing it",
            "open firefox without maximizing",
            "open firefox and don't maximize it",
            "open firefox, keep it small",
            "open the browser not maximized",
            "open firefox without fullscreen",
            "open browser and leave it as it is",
        ] {
            assert!(
                keep_opened_window(req),
                "{req:?}: the window must be left as it opens"
            );
        }
        for req in [
            "open a browser",
            "open firefox",
            "open firefox and go to example.com",
        ] {
            assert!(
                !keep_opened_window(req),
                "{req:?}: a person maximizes the window that was opened"
            );
        }
    }
}

#[cfg(test)]
mod browser_raise_tests {
    use super::*;
    use crate::test_support::*;

    /// Go: `TestNamesBrowserRequests` (browserraise_test.go).
    #[test]
    fn test_names_browser_requests() {
        let r = |concept: &str, act_on: &str, action: &str| Resolution {
            concept_id: concept.to_string(),
            act_on: act_on.to_string(),
            action_id: action.to_string(),
            ..Default::default()
        };
        let cases: Vec<(Resolution, bool)> = vec![
            (r("web.site", "", "act.open"), true),
            (r("web.page", "", "act.click"), true),
            (r("desktop.web-browser", "", "act.new-tab"), true),
            (r("browser.tab", "", "act.close-tab"), true),
            (r("display", "browser.url-bar", "act.type"), true),
            (r("app.calculator", "", "act.open"), false),
            (r("desktop.terminal", "", "act.open"), false),
        ];
        for (res, want) in &cases {
            let got = r_names_browser(Some(res));
            assert_eq!(got, *want, "r_names_browser({res:?}) = {got}, want {want}");
        }
        assert!(
            !r_names_browser(None),
            "r_names_browser(nil) = true, want false"
        );
    }

    /// A request that works in the browser ("go to example.com") must bring
    /// the browser window to the front when another window covers it.
    ///
    /// Go: `TestBrowserRequestRaisesCoveredBrowserWindow` (browserraise_test.go).
    #[test]
    fn test_browser_request_raises_covered_browser_window() {
        init_test_scale();
        let covered = r#"{"windows":[
            {"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","x":0,"y":27,"width":1920,"height":1053,"stackRank":1,"active":false},
            {"id":8,"title":"VLC media player","class":"vlc","instance":"vlc","type":"normal","x":0,"y":27,"width":1920,"height":1053,"stackRank":2,"active":true}
        ]}"#;
        let raised = r#"{"windows":[
            {"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","x":0,"y":27,"width":1920,"height":1053,"stackRank":1,"active":true},
            {"id":8,"title":"VLC media player","class":"vlc","instance":"vlc","type":"normal","x":0,"y":27,"width":1920,"height":1053,"stackRank":2,"active":false}
        ]}"#;
        let raise_sent = |cmd: &str| cmd.contains("wmctrl -i -a 0x7");
        let act = FakeActuator::new();
        let a = act.clone();
        let windows: TestWindowsFn = Arc::new(move |_ctx: &Ctx| {
            for c in a.commands() {
                if raise_sent(&c) {
                    return Ok(raised.to_string());
                }
            }
            Ok(covered.to_string())
        });
        let s = new_test_space();
        let img = new_synth_screen(1920, 1080).with_panel().img;
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img)]);
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "browserraise".to_string(),
            request: "go to example.com".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_millis(400),
            ..Default::default()
        });
        let _ = r.run(&Ctx::background());
        let cmds = act.commands();
        assert!(
            cmds.iter().any(|c| raise_sent(c)),
            "commands = {cmds:?}, want the covered browser window raised (wmctrl -i -a 0x7) first"
        );
        assert!(
            !cmds.is_empty() && raise_sent(&cmds[0]),
            "commands = {cmds:?}, want the browser raised before anything else is tried"
        );
        // The raise is reported on the timeline.
        let noted =
            r.episode().timeline.iter().any(|ev| {
                ev.note.contains("brought to the front") && ev.note.contains("web browser")
            });
        assert!(
            noted,
            "timeline has no note that the browser was brought to the front: {:?}",
            r.episode().timeline
        );
    }

    /// The browser already on top is left alone: nothing to raise, no window
    /// manager command for it.
    ///
    /// Go: `TestBrowserRequestLeavesVisibleBrowserAlone` (browserraise_test.go).
    #[test]
    fn test_browser_request_leaves_visible_browser_alone() {
        init_test_scale();
        let on_top = r#"{"windows":[
            {"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","x":0,"y":27,"width":1920,"height":1053,"stackRank":2,"active":true},
            {"id":8,"title":"VLC media player","class":"vlc","instance":"vlc","type":"normal","x":0,"y":27,"width":1920,"height":1053,"stackRank":1,"active":false}
        ]}"#;
        let act = FakeActuator::new();
        let windows: TestWindowsFn = Arc::new(move |_ctx: &Ctx| Ok(on_top.to_string()));
        let s = new_test_space();
        let img = new_synth_screen(1920, 1080).with_panel().img;
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img)]);
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "browserontop".to_string(),
            request: "go to example.com".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_millis(300),
            ..Default::default()
        });
        let _ = r.run(&Ctx::background());
        for c in act.commands() {
            assert!(
                !c.contains("wmctrl -i -a"),
                "commands = {:?}, want no window raise when the browser is on top already",
                act.commands()
            );
        }
    }

    /// The hook leaves "open a browser" to the already-open program path: the
    /// page hook must not fire for the program open.
    ///
    /// Go: `TestBrowserPageHookSkipsOpenBrowserProgram` (browserraise_test.go).
    #[test]
    fn test_browser_page_hook_skips_open_browser_program() {
        let res = |concept: &str, action: &str| Resolution {
            concept_id: concept.to_string(),
            action_id: action.to_string(),
            ..Default::default()
        };
        assert!(
            !browser_page_hook(Some(&res("desktop.web-browser", "act.open"))),
            "browser_page_hook(open a browser) = true, want false (handled as an open program)"
        );
        for r in [
            res("desktop.web-browser", "act.new-tab"),
            res("web.site", "act.open"),
            res("browser.tab", "act.close-tab"),
        ] {
            assert!(
                browser_page_hook(Some(&r)),
                "browser_page_hook({} {}) = false, want true",
                r.action_id,
                r.concept_id
            );
        }
        assert!(
            !browser_page_hook(Some(&res("app.calculator", "act.open"))),
            "browser_page_hook(open the calculator) = true, want false"
        );
        assert!(
            !browser_page_hook(None),
            "browser_page_hook(nil) = true, want false"
        );
    }
}

/// Go: `install_test.go` — the snap-stub package detection (`apt-cache show`),
/// the install ways that leave out a snap-wrapper package, and preferring the
/// program's own release archive over the distribution package.
#[cfg(test)]
mod install_tests {
    use super::*;
    use crate::test_support::{ENV_LOCK, TempDir, new_test_space};

    /// Replaces `PATH` with `dir` for the test's duration and drops the
    /// command-probe cache before and after (Go's `t.Setenv("PATH", dir)` +
    /// `forgetCommandWorks()`).
    struct PathGuard(Option<std::ffi::OsString>);

    impl Drop for PathGuard {
        fn drop(&mut self) {
            // SAFETY: the tests that mutate the environment hold ENV_LOCK.
            unsafe {
                match &self.0 {
                    Some(v) => std::env::set_var("PATH", v),
                    None => std::env::remove_var("PATH"),
                }
            }
            forget_command_works();
        }
    }

    fn path_guard(dir: &str) -> PathGuard {
        let old = std::env::var_os("PATH");
        // SAFETY: the tests that mutate the environment hold ENV_LOCK.
        unsafe { std::env::set_var("PATH", dir) };
        forget_command_works();
        PathGuard(old)
    }

    /// A distribution package that only installs a snap (Ubuntu's firefox) is
    /// recognized from `apt-cache show`: it depends on snapd, its version
    /// carries "snap" and its description says it installs the snap. An
    /// ordinary package is not one (Go: `TestAptShowIsSnapStub`).
    #[test]
    fn apt_show_is_snap_stub_rejects_ordinary_packages() {
        let snap = "Package: firefox
Priority: optional
Section: web
Version: 1:1snap1-0ubuntu9.1
Pre-Depends: debconf, snapd (>= 2.54)
Description-en: Installs Firefox snap and provides some system integration
 This package is almost a transitional package, insofar as its main
 purpose is to install the Firefox snap, but it also configures
 *www-browser alternatives and provides the corresponding virtual
 packages which other deb packages might depend on.";
        assert!(
            apt_show_is_snap_stub(snap),
            "the Ubuntu firefox snap transition package must be recognized as a snap stub"
        );
        let normal = "Package: thunar
Priority: optional
Version: 4.18.6-1
Depends: libgtk-3-0 (>= 3.24), libxfce4ui-2 (>= 4.15.1)
Description-en: File manager for Xfce
 Thunar is the file manager designed to be compliant with Xfce.";
        assert!(
            !apt_show_is_snap_stub(normal),
            "an ordinary package must not be a snap stub"
        );
        // A package that merely mentions snap in its description is not a
        // stub unless it says it installs a snap.
        let mention = "Package: gnome-snap-helper
Version: 1.0-1
Depends: libgtk-3-0
Description-en: A helper for snapping windows
 A window snapping library.";
        assert!(
            !apt_show_is_snap_stub(mention),
            "a package that mentions snap in passing is not a snap stub"
        );
    }

    /// The distribution package that is only a snap wrapper is left out of
    /// the install ways: the program's own release archive is the install
    /// (Go: `TestInstallWaysSkipSnapStub`).
    #[test]
    fn install_ways_skip_snap_stub() {
        let archive = "DEBIAN_FRONTEND=noninteractive {installer} install -y --no-install-recommends aria2 libgtk-3-0t64 && \
(aria2c -q -x 8 -s 8 -d /tmp -o firefox.tar.xz 'https://download.mozilla.org/?product=firefox-latest-ssl&os=linux64&lang=en-US') && \
tar -xJf /tmp/firefox.tar.xz -C /opt && ln -sf /opt/firefox/firefox /usr/local/bin/firefox";
        let ways = vec![
            "{installer} install -y {name}".to_string(),
            archive.to_string(),
            "firefox".to_string(),
        ];
        let is_firefox = |p: &str| p == "firefox";
        let (kept, skipped) = filter_snap_stub_installs(&ways, "firefox", is_firefox);
        assert_eq!(
            skipped,
            vec!["{installer} install -y {name}".to_string()],
            "skipped = {skipped:?}, want the package-manager install of the wrapper"
        );
        assert!(
            kept.len() == 2 && kept[0] == archive,
            "kept = {kept:?}, want the archive install (and the programme itself)"
        );
        // A distribution whose package is the program itself keeps both ways.
        let not_stub = |_: &str| false;
        let (kept2, skipped2) = filter_snap_stub_installs(&ways, "firefox", not_stub);
        assert!(
            skipped2.is_empty() && kept2.len() == ways.len(),
            "nothing may be skipped: kept={kept2:?} skipped={skipped2:?}"
        );
    }

    /// On a machine whose apt cache carries the snap-stub firefox package,
    /// the detector says so (skipped elsewhere)
    /// (Go: `TestSnapStubPackageOnThisMachine`).
    #[test]
    fn snap_stub_package_on_this_machine() {
        if !tool_available("apt-cache") {
            eprintln!("skip: apt-cache is not installed");
            return;
        }
        let Ok(out) = std::process::Command::new("apt-cache")
            .args(["show", "firefox"])
            .output()
        else {
            eprintln!("skip: no firefox package in the apt cache");
            return;
        };
        if out.status.code() != Some(0) || out.stdout.is_empty() {
            eprintln!("skip: no firefox package in the apt cache");
            return;
        }
        let text = String::from_utf8_lossy(&out.stdout).to_lowercase();
        assert_eq!(
            snap_stub_package("firefox"),
            text.contains("snapd"),
            "snap_stub_package(\"firefox\") vs apt-cache says snapd: {}",
            text.contains("snapd")
        );
    }

    /// The program's own release archive is preferred over the
    /// distribution's package of it (Go: `TestInstallWaysPreferTheArchive`).
    #[test]
    fn install_ways_prefer_the_archive() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let empty = TempDir::new("install-path");
        let _guard = path_guard(&empty.str()); // nothing installed: the ways are listed
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s),
            ..Default::default()
        });
        let res = Resolution {
            concept_id: "app.firefox".into(),
            act_on: "app.firefox".into(),
            action_id: "act.install".into(),
            concept_name: "Firefox".into(),
            ..Default::default()
        };
        let installs: Vec<String> = r
            .commands_for(
                &res,
                &Plan {
                    command: true,
                    ..Default::default()
                },
            )
            .into_iter()
            .filter(|c| c.contains("{installer}"))
            .collect();
        assert!(
            installs.len() >= 2,
            "install ways = {installs:?}, want the archive and the package install"
        );
        let got = prefer_archive_installs(&installs);
        assert!(
            got[0].contains("firefox-latest-ssl"),
            "first install way = {:?}, want the program's own release archive",
            got[0]
        );
        assert!(
            install_command_for_package(&got[got.len() - 1]),
            "last install way = {:?}, want the distribution package as the fallback",
            got[got.len() - 1]
        );
        // The order within each kind is kept.
        assert_eq!(
            got.len(),
            installs.len(),
            "prefer_archive_installs dropped a way: {installs:?} -> {got:?}"
        );
    }
}

#[cfg(test)]
mod browser_page_nav_install_tests {
    use super::*;
    use crate::test_support::*;

    /// An empty package index (a fresh container) is refreshed first, in the
    /// same command as the install — never by opening a second terminal for
    /// the refresh.
    ///
    /// Go: `TestInstallRefreshesAStalePackageIndexInTheSameCommand` (browser_page_nav_test.go).
    #[test]
    fn test_install_refreshes_a_stale_package_index_in_the_same_command() {
        let dir = TempDir::new("apt-lists");
        let old = std::env::var_os("TH_APT_LISTS_DIR");
        // SAFETY: the environment is restored before returning.
        unsafe { std::env::set_var("TH_APT_LISTS_DIR", dir.str()) };
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "install firefox".to_string(),
            ..Default::default()
        });
        let stale = r.package_index_stale();
        let pre = r.index_refresh_prefix();
        let built_stale = {
            std::fs::write(
                dir.join("archive.ubuntu.com_ubuntu_dists_Packages.lz4"),
                b"x",
            )
            .expect("write index");
            r.package_index_stale()
        };
        let pre_built = r.index_refresh_prefix();
        match old {
            Some(v) => unsafe { std::env::set_var("TH_APT_LISTS_DIR", v) },
            None => unsafe { std::env::remove_var("TH_APT_LISTS_DIR") },
        }
        assert!(
            stale,
            "a directory with no package lists is not reported stale"
        );
        assert!(
            pre.starts_with("apt-get update"),
            "indexRefreshPrefix = {pre:?}, want the apt index refresh"
        );
        assert!(!built_stale, "a built package index is reported stale");
        assert_eq!(
            pre_built, "",
            "indexRefreshPrefix = {pre_built:?} with a built index, want none"
        );
    }
}

/// Go: `think_test.go` (`TestLocationPicksTheInstance`), `r5i_fixes_test.go`
/// (`TestR5iOpenFirefoxFromWorkspace2RestoresMinimizedOnWorkspace1`) and
/// `mistake_test.go` (`TestMistakeClosedWindowIsNamedAndReopened`).
#[cfg(test)]
mod think_e2e_tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// "Close the window at the top left corner" picks the window there: the
    /// window before and after the close are the two frames
    /// (Go: `TestLocationPicksTheInstance`).
    #[test]
    fn location_picks_the_instance() {
        let s = new_test_space();
        let before = Arc::new(
            new_synth_screen(1920, 1080)
                .with_panel()
                .with_window(Rect::new(1200, 700, 1800, 1000))
                .with_window(Rect::new(60, 120, 700, 600))
                .img,
        );
        let after = Arc::new(
            new_synth_screen(1920, 1080)
                .with_panel()
                .with_window(Rect::new(1200, 700, 1800, 1000))
                .img,
        );
        let res =
            resolve_local(s.graph(), "close the window at the top left corner").expect("resolved");
        assert_eq!(
            res.params.get("where").and_then(|v| v.as_str()),
            Some("top-left"),
            "location not read from the request: {res:?}"
        );
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![before, after]);
        let act = FakeActuator::new();
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "where".to_string(),
            request: "close the window at the top left corner".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            ..Default::default()
        });
        let _ = r.run(&Ctx::background());
        let clicks = act.clicks();
        assert!(!clicks.is_empty(), "no click: {}", rep.detail());
        assert!(
            clicks[0].0 <= 700 && clicks[0].1 <= 600,
            "clicked the wrong window: {clicks:?}"
        );
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?}), want the top-left window closed",
            rep.status(),
            rep.detail()
        );
    }

    /// "Open firefox" on workspace 2 with Firefox minimized on workspace 1: the
    /// minimized window is brought back through the window manager instead of
    /// starting a second Firefox (Go:
    /// `TestR5iOpenFirefoxFromWorkspace2RestoresMinimizedOnWorkspace1`).
    #[test]
    fn r5i_open_firefox_from_workspace2_restores_minimized_on_workspace1() {
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let act_w = act.clone();
        let windows: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> = Arc::new(
            move |_ctx: &Ctx| {
                let restored = act_w.commands().iter().any(|c| {
                    c.contains("wmctrl -i -a 0x9")
                        || c.contains("windowactivate 9")
                        || c.contains("windowmap 9")
                });
                if restored {
                    Ok(r#"{"windows":[{"id":9,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","desktop":0,"x":0,"y":27,"width":1920,"height":1053,"active":true}],"desktop":0,"desktops":4}"#.to_string())
                } else {
                    Ok(r#"{"windows":[{"id":9,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","desktop":0,"visible":false,"state":["_NET_WM_STATE_HIDDEN"],"x":0,"y":27,"width":1920,"height":1053}],"desktop":1,"desktops":4}"#.to_string())
                }
            },
        );
        let img = Arc::new(new_synth_screen(1920, 1080).with_panel().img);
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "open-ff-ws2".to_string(),
            request: "open firefox".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(still_capture(img)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(4),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(20),
            ..Default::default()
        });
        r.run(&Ctx::background())
            .expect("open firefox from workspace 2");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?}), want completed",
            rep.status(),
            rep.detail()
        );
        let commands = act.commands();
        let restored = commands.iter().any(|c| {
            c.contains("wmctrl -i -a 0x9")
                || c.contains("windowactivate 9")
                || c.contains("windowmap 9")
        });
        assert!(
            restored,
            "commands = {commands:?}, want the minimized window brought back through the window manager"
        );
        for c in &commands {
            let tm = c.trim();
            let start = tm == "firefox"
                || tm.starts_with("firefox ")
                || c.contains("&& firefox")
                || c.contains("; firefox")
                || c.contains("nohup firefox");
            assert!(
                !start,
                "commands = {commands:?}: a second Firefox was started instead of showing the minimized window"
            );
        }
        assert!(
            rep.detail().contains("shown again"),
            "detail = {:?}, want the window reported shown again",
            rep.detail()
        );
    }

    /// A fake actuator whose host commands (wmctrl, xdotool) do not advance
    /// the fake screen: only the pointer does (Go's `clickAdvanceActuator`).
    struct ClickAdvanceActuator {
        inner: Arc<FakeActuator>,
        commands: Mutex<Vec<String>>,
    }

    impl Actuator for ClickAdvanceActuator {
        fn click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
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
        fn run(&self, _ctx: &Ctx, command: &str) -> anyhow::Result<()> {
            self.commands
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(command.to_string());
            Ok(())
        }
        fn run_sync(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
            self.run(ctx, command)
        }
    }

    /// A click meant to maximize closes the window instead (the wrong button):
    /// the engine must tell the mistake from a mere miss — name the closed
    /// window, try to reopen it — instead of only reporting "no window
    /// detected" (Go: `TestMistakeClosedWindowIsNamedAndReopened`).
    #[test]
    fn mistake_closed_window_is_named_and_reopened() {
        let _scale = WaitScaleGuard::new(0.15); // the fake desktop answers at once: only waits are shortened
        let s = new_test_space();
        let w = Rect::new(300, 150, 1000, 700);
        let f0 = Arc::new(new_synth_screen(1920, 1080).with_panel().with_window(w).img);
        let f1 = Arc::new(new_synth_screen(1920, 1080).with_panel().img); // the click closed it
        let f2 = Arc::new(new_synth_screen(1920, 1080).with_panel().with_window(w).img);
        let src = FrameSource::new(vec![
            f0,
            f1,
            f2.clone(),
            f2.clone(),
            f2.clone(),
            f2.clone(),
            f2.clone(),
            f2,
        ]);
        // Only a pointer action changes the fake screen (the click that closes
        // the window); the window-manager commands the engine runs by id leave
        // it as it is.
        let inner = FakeActuator::new();
        inner.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let act = Arc::new(ClickAdvanceActuator {
            inner: inner.clone(),
            commands: Mutex::new(Vec::new()),
        });
        let rep = FakeReporter::new();
        let src_w = src.clone();
        let windows: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> = Arc::new(
            move |_ctx: &Ctx| {
                let open = src_w.acted_count() != 1;
                if !open {
                    return Ok(r#"{"windows":[]}"#.to_string());
                }
                Ok(r#"{"windows":[{"id":7,"title":"Terminal - root@host: ~","class":"xfce4-terminal","name":"xfce4-terminal","visible":true,"state":[],"position":{"x":300,"y":150},"size":{"width":700,"height":550},"windowType":"NORMAL"}]}"#.to_string())
            },
        );
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "mistake".to_string(),
            request: "maximize the window".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            ..Default::default()
        });
        let _ = r.run(&Ctx::background());
        let ep = r.episode();
        let mut notes: Vec<String> = Vec::new();
        let mut add_event = |e: &TimelineEvent| {
            if e.kind == "mistake" || e.kind == "self-correct" {
                notes.push(e.note.clone());
            }
        };
        for e in &ep.timeline {
            add_event(e);
        }
        // The episode timeline keeps only its last 200 events and every
        // verification poll adds an `observe` event: when the polls are quick
        // the mistake event is pushed out of it before the run ends. It was
        // still reported — the snapshots sent to the reporter while the task
        // ran carry the timeline of the moment they were taken.
        for snap in rep.snaps() {
            if let Some(task) = &snap.task {
                for e in &task.timeline {
                    add_event(e);
                }
            }
        }
        for a in &ep.attempts {
            notes.push(a.note.clone());
        }
        let joined = format!("{} | {}", notes.join(" | "), rep.detail());
        assert!(
            joined.contains("mistake") && joined.contains("closed"),
            "the closed window was not named as a mistake: {joined}"
        );
        let commands = act
            .commands
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if commands.is_empty() {
            // no command known to reopen it on this machine
        } else {
            assert!(
                joined.contains("reopened"),
                "reopened but not reported: {joined}\ncommands = {commands:?}"
            );
        }
    }
}

/// Go: `r4d_fixes_test.go` — a minimized window on another workspace is
/// brought back by its id (`showMinimized`).
#[cfg(test)]
mod r4d_show_minimized_tests {
    use super::*;
    use crate::test_support::{FakeActuator, FakeReporter, new_synth_screen, new_test_space};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    /// Go: `TestR4dShowMinimizedBringsBackWindowOnOtherWorkspace`.
    #[test]
    fn r4d_show_minimized_brings_back_window_on_other_workspace() {
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let restored = Arc::new(AtomicBool::new(false));
        let act_w = act.clone();
        let restored_w = restored.clone();
        let windows = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
            let cmds = act_w.commands();
            if cmds
                .iter()
                .any(|c| c.contains("wmctrl -i -a 0x9") || c.contains("windowactivate 9"))
            {
                restored_w.store(true, Ordering::SeqCst);
            }
            if restored_w.load(Ordering::SeqCst) {
                return Ok(r#"{"windows":[{"id":9,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","desktop":0,"x":100,"y":100,"width":800,"height":600,"active":true}],"desktop":0,"desktops":2}"#.to_string());
            }
            Ok(r#"{"windows":[{"id":9,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","desktop":0,"visible":false,"state":["_NET_WM_STATE_HIDDEN"],"x":100,"y":100,"width":800,"height":600}],"desktop":1,"desktops":2}"#.to_string())
        });
        let img = new_synth_screen(1920, 1080).with_panel().img;
        let img_cap = img.clone();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "open-ff".into(),
            request: "open firefox".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(Arc::new(move |_ctx: &Ctx| Ok(Arc::new(img_cap.clone())))),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(4),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(6),
            ..Default::default()
        });
        // The minimized window on workspace 1 (desktop 0) while workspace 2
        // (desktop 1) is current: show_minimized brings it back by id.
        let (shown, via) = r.show_minimized(&Ctx::background(), "app.firefox", "Firefox");
        assert!(
            shown,
            "show_minimized = false ({via}), want the window brought back from workspace 1"
        );
        assert!(
            restored.load(Ordering::SeqCst),
            "commands = {:?}, want wmctrl -i -a 0x9 / xdotool windowactivate 9",
            act.commands()
        );
    }
}

/// Go: `think_test.go` — close everything, the cover prober on headerless
/// windows, durable facts across a restart, the core workflows, the elastic
/// desktop tasks, the backward-chaining planner, self-heal + panic recovery,
/// stacked windows and background commands, the real-time synth prober clock,
/// dragging to a side, and the window-header delta / lock screen.
#[cfg(test)]
mod think_suite_tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;
    use std::time::Duration;

    /// "close everything" closes every window on screen, not the desktop
    /// (Go: `TestCloseEverything`).
    #[test]
    fn close_everything() {
        let s = new_test_space();
        let before = Arc::new(
            new_synth_screen(1920, 1080)
                .with_panel()
                .with_window(Rect::new(400, 200, 1200, 800))
                .with_window(Rect::new(100, 500, 500, 900))
                .img,
        );
        let after = Arc::new(
            new_synth_screen(1920, 1080)
                .with_panel()
                .with_window(Rect::new(100, 500, 500, 900))
                .img,
        );
        let closed = Arc::new(new_synth_screen(1920, 1080).with_panel().img);
        let src = FrameSource::new(vec![before, after.clone(), after, closed]);
        let act = FakeActuator::new();
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let rep = FakeReporter::new();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "close-all".to_string(),
            request: "close everything".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            ..Default::default()
        });
        let _ = r.run(&Ctx::background());
        assert_eq!(rep.status(), "completed", "status = {:?} ({:?})", rep.status(), rep.detail());
        assert!(
            act.clicks().len() + act.keys().len() >= 2,
            "two windows needed closing: clicks={:?} keys={:?}",
            act.clicks(),
            act.keys()
        );
    }

    /// A window without a header is still a window: it covers the desktop
    /// (Go: `TestCoverProberFindsHeaderlessWindows`).
    #[test]
    fn cover_prober_finds_headerless_windows() {
        let s = new_test_space();
        let mut img = new_synth_screen(1920, 1080).img;
        // A big uniform patch of another color, with text lines in it, no header.
        fill(&mut img, Rect::new(600, 300, 1500, 900), WINDOW_BODY);
        for i in 0..6 {
            fill(
                &mut img,
                Rect::new(640, 340 + i * 60, 1400, 352 + i * 60),
                TEXT_DARK,
            );
        }
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::new(960, 540),
            true,
            Duration::ZERO,
        );
        let ctx = Ctx::background();
        let _ = s.ensure_evidence(&ctx, &obs, C_WINDOW, 0);
        let cover_evidence = obs
            .evidence(C_WINDOW)
            .iter()
            .filter(|e| e.prober_id == "pixel.cover")
            .count();
        let mut found = None;
        for inst in s.new_evaluator(&obs).evaluate(&ctx, C_WINDOW, 8) {
            if inst.identified && inst.rect.x0 <= 620 && inst.rect.x1 >= 1400 {
                found = Some(inst);
            }
        }
        assert!(
            cover_evidence > 0 && found.is_some(),
            "headerless window not found (cover evidence {cover_evidence}, instance {found:?})"
        );
    }

    /// Durable facts survive a restart: what was learned about the environment
    /// is back in working memory when the space is opened again, without
    /// replaying it as news on the timeline
    /// (Go: `TestDurableFactsSurviveRestart`).
    #[test]
    fn durable_facts_survive_restart() {
        let dir = TempDir::new("durable");
        let path = dir.path.join("space.db").to_string_lossy().to_string();
        let s = open(&path, "1920x1080").expect("open space");
        s.memory().set_fact("env.de", "xfce", serde_json::json!("xfce"), 0.95, "probe", Duration::ZERO);
        s.memory().set_fact("last.opened", "program", serde_json::json!("terminal"), 0.95, "action", Duration::ZERO);
        s.memory().set_fact(
            "focused.rect",
            "window",
            serde_json::json!("1 1 2 2"),
            0.9,
            "action",
            Duration::from_secs(60),
        );
        s.close().expect("close the store");
        let s2 = open(&path, "1920x1080").expect("open the space again");
        let f = s2.memory().get_fact("env.de").expect("env.de not restored");
        assert_eq!(f.value.as_str(), Some("xfce"), "env.de");
        let f = s2.memory().get_fact("last.opened").expect("last.opened not restored");
        assert_eq!(f.value.as_str(), Some("terminal"), "last.opened");
        assert!(
            s2.memory().get_fact("focused.rect").is_none(),
            "a short-lived fact must not be restored"
        );
        let snap = s2.memory().snapshot();
        assert!(snap.timeline.is_empty(), "restored knowledge is history, not news: {:?}", snap.timeline);
        let _ = s2.close();
    }

    /// Go: `TestCoreWorkflows` (think_test.go).
    #[test]
    fn core_workflows() {
        // 1. Launching an uninstalled app fails fast with a clear message and
        // no UI clicks.
        {
            let s = new_test_space();
            let rep = FakeReporter::new();
            let act = FakeActuator::new();
            let t0 = std::time::Instant::now();
            let mut r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: "uninst".to_string(),
                request: "launch definitelynotinstalledxyz999".to_string(),
                reporter: Some(rep.clone()),
                actuator: Some(act.clone()),
                no_sentinel: true,
                capture: Some(still_capture(Arc::new(new_synth_screen(1920, 1080).img))),
                poll_base: Duration::from_millis(1),
                poll_max: Duration::from_millis(2),
                ..Default::default()
            });
            let _ = r.run(&Ctx::background());
            assert!(
                rep.detail().contains("not installed"),
                "expected 'not installed' refusal, got status={:?} detail={:?}",
                rep.status(),
                rep.detail()
            );
            assert!(
                act.clicks().len() + act.keys().len() + act.commands().len() == 0,
                "should not act for uninstalled app: clicks={:?} keys={:?} commands={:?}",
                act.clicks(),
                act.keys(),
                act.commands()
            );
            // Go's 2 s bound assumes an idle machine; on a loaded box a
            // refusal that does no waiting still measures several seconds.
            // Keep the assertion as a stall detector with generous headroom.
            assert!(
                t0.elapsed() <= Duration::from_secs(20),
                "uninstalled app check took too long: {:?}",
                t0.elapsed()
            );
        }
        // 2. Close N windows closes exactly N out of 3 windows.
        {
            let s = new_test_space();
            let (w1, w2, w3) = (
                Rect::new(50, 80, 550, 480),
                Rect::new(650, 80, 1150, 480),
                Rect::new(1250, 80, 1750, 480),
            );
            let f0 = Arc::new(
                new_synth_screen(1920, 1080)
                    .with_panel()
                    .with_window(w1)
                    .with_window(w2)
                    .with_window(w3)
                    .img,
            );
            let f1 = Arc::new(new_synth_screen(1920, 1080).with_panel().with_window(w2).with_window(w3).img);
            let f2 = Arc::new(new_synth_screen(1920, 1080).with_panel().with_window(w3).img);
            let src = FrameSource::new(vec![f0, f1.clone(), f1, f2.clone(), f2]);
            let act = FakeActuator::new();
            act.set_advance({
                let src = src.clone();
                move || src.advance()
            });
            let rep = FakeReporter::new();
            let mut r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: "close-2".to_string(),
                request: "close 2 windows".to_string(),
                reporter: Some(rep.clone()),
                actuator: Some(act.clone()),
                no_sentinel: true,
                capture: Some(frame_capture(&src)),
                poll_base: Duration::from_millis(1),
                poll_max: Duration::from_millis(2),
                retry_delay: Duration::from_millis(1),
                ..Default::default()
            });
            let _ = r.run(&Ctx::background());
            assert_eq!(rep.status(), "completed", "status={:?} detail={:?}", rep.status(), rep.detail());
            assert!(
                rep.detail().contains("closed 2 window"),
                "expected 2 windows closed, got {:?}",
                rep.detail()
            );
        }
        // 3. Find file in filesystem finds it locally and caches in ConceptMemory.
        {
            let s = new_test_space();
            let dir = TempDir::new("core-find");
            let sub = dir.path.join("nested");
            std::fs::create_dir_all(&sub).expect("mkdir nested");
            let target = sub.join("target_needle.txt");
            std::fs::write(&target, b"ok").expect("write the needle");
            let target = target.to_string_lossy().to_string();
            let dir_s = dir.path.to_string_lossy().to_string();
            let rep = FakeReporter::new();
            let act = FakeActuator::new();
            let mut r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: "find-fs".to_string(),
                request: format!("find target_needle.txt in {dir_s}"),
                reporter: Some(rep.clone()),
                actuator: Some(act.clone()),
                no_sentinel: true,
                capture: Some(still_capture(Arc::new(new_synth_screen(1920, 1080).img))),
                poll_base: Duration::from_millis(1),
                poll_max: Duration::from_millis(2),
                ..Default::default()
            });
            let _ = r.run(&Ctx::background());
            assert!(
                rep.status() == "completed" && rep.detail().contains("target_needle.txt"),
                "status={:?} detail={:?}",
                rep.status(),
                rep.detail()
            );
            let f = s.memory().get_fact("last.found").expect("last.found not cached in memory");
            let found = f
                .value
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(","))
                .unwrap_or_default();
            assert!(found.contains(&target), "last.found = {f:?}, want it to name {target:?}");
        }
        // 4. Create dir with name and path runs mkdir with exact case-preserving path.
        {
            let s = new_test_space();
            let dir = TempDir::new("core-mkdir");
            let dir_s = dir.path.to_string_lossy().to_string();
            let rep = FakeReporter::new();
            let act = FakeActuator::new();
            let mut r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: "mk-named".to_string(),
                request: format!("create dir with name My_Test_Dir in {dir_s}"),
                reporter: Some(rep.clone()),
                actuator: Some(act.clone()),
                no_sentinel: true,
                capture: Some(still_capture(Arc::new(new_synth_screen(1920, 1080).img))),
                poll_base: Duration::from_millis(1),
                poll_max: Duration::from_millis(2),
                max_time: Duration::from_secs(3),
                ..Default::default()
            });
            let _ = r.run(&Ctx::background());
            let want_path = dir.path.join("My_Test_Dir").to_string_lossy().to_string();
            let commands = act.commands();
            let found = commands
                .iter()
                .any(|c| c.contains("mkdir") && c.contains(&want_path));
            assert!(
                found,
                "expected mkdir for {want_path:?}, got commands={commands:?} detail={:?}",
                rep.detail()
            );
        }
    }

    /// Go: `TestElasticDesktopTasks` (think_test.go).
    #[test]
    fn elastic_desktop_tasks() {
        // 1. "select an icon of the folder on the screen" resolves to
        // desktop.icon + act.select and clicks it.
        {
            let s = new_test_space();
            let res = resolve_local(s.graph(), "select an icon of the folder on the screen").expect("resolved");
            assert!(
                (res.action_id == "act.select" || res.action_id == "act.click") && res.concept_id == "desktop.icon",
                "select folder icon -> {res:?}"
            );
            let img0 = Arc::new(
                new_synth_screen(1920, 1080)
                    .with_desktop_icon(Rect::new(120, 140, 168, 188))
                    .img,
            );
            let mut img1 = new_synth_screen(1920, 1080)
                .with_desktop_icon(Rect::new(120, 140, 168, 188))
                .img;
            fill(&mut img1, Rect::new(120, 140, 168, 188), [90, 140, 220, 255]); // selection highlight change
            let src = FrameSource::new(vec![img0, Arc::new(img1)]);
            let act = FakeActuator::new();
            act.set_advance({
                let src = src.clone();
                move || src.advance()
            });
            let rep = FakeReporter::new();
            let mut r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: "sel".to_string(),
                request: "select an icon of the folder on the screen".to_string(),
                reporter: Some(rep.clone()),
                actuator: Some(act.clone()),
                no_sentinel: true,
                capture: Some(frame_capture(&src)),
                poll_base: Duration::from_millis(1),
                poll_max: Duration::from_millis(2),
                retry_delay: Duration::from_millis(1),
                ..Default::default()
            });
            let _ = r.run(&Ctx::background());
            assert!(
                rep.status() == "completed" && !act.clicks().is_empty(),
                "status={:?} detail={:?} clicks={:?}",
                rep.status(),
                rep.detail(),
                act.clicks()
            );
        }
        // 2. "show time on the panel" locates the panel clock (the panel item
        // that reads a time), clicks it, and reports local time.
        if let Some(raw) = crash_page_test_font() {
            let s = new_test_space();
            let mut img = new_synth_screen(1920, 1080).with_panel().img;
            draw_test_line(&mut img, &raw, 14, "16:09", 1740, 5);
            let act = FakeActuator::new();
            let rep = FakeReporter::new();
            let mut r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: "clock".to_string(),
                request: "show time on the panel".to_string(),
                reporter: Some(rep.clone()),
                actuator: Some(act.clone()),
                no_sentinel: true,
                capture: Some(still_capture(Arc::new(img))),
                poll_base: Duration::from_millis(1),
                poll_max: Duration::from_millis(2),
                ..Default::default()
            });
            let _ = r.run(&Ctx::background());
            assert!(
                rep.status() == "completed" && rep.detail().contains("current time:"),
                "status={:?} detail={:?}",
                rep.status(),
                rep.detail()
            );
            assert!(
                !act.clicks().is_empty() && act.clicks()[0].0 >= 1700,
                "expected click on right panel clock, got clicks={:?}",
                act.clicks()
            );
        }
        // 3. "update packages" resolves cleanly and selects an update command.
        {
            let s = new_test_space();
            let res = resolve_local(s.graph(), "update packages").expect("update packages");
            assert!(
                res.action_id == "act.update" || res.action_id == "act.upgrade",
                "update packages -> {res:?}"
            );
            let mut r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: "upd".to_string(),
                request: "update packages".to_string(),
                reporter: Some(FakeReporter::new()),
                actuator: Some(FakeActuator::new()),
                no_sentinel: true,
                ..Default::default()
            });
            let cmds = r.commands_for(&res, &Plan { command: true, ..Default::default() });
            assert!(!cmds.is_empty(), "no package update commands found for {res:?}");
        }
        // 4. KDE activeDE via ConceptMemory selects dolphin without needing kde onScreen.
        {
            let s = new_test_space();
            s.memory().set_fact("env.de", "kde", serde_json::json!("kde"), 1.0, "probe", Duration::ZERO);
            let mut r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: "kde-fm".to_string(),
                request: "open file manager".to_string(),
                reporter: Some(FakeReporter::new()),
                actuator: Some(FakeActuator::new()),
                no_sentinel: true,
                ..Default::default()
            });
            assert_eq!(r.active_de(), "kde", "active_de");
            let res = Resolution {
                concept_id: "desktop.file-manager".to_string(),
                act_on: "desktop.file-manager".to_string(),
                action_id: "act.open".to_string(),
                ..Default::default()
            };
            let cmds = r.commands_for(&res, &Plan { command: true, ..Default::default() });
            for c in &cmds {
                assert!(
                    !c.contains("thunar") && !c.contains("exo-open"),
                    "xfce command {c:?} should be skipped on KDE: {cmds:?}"
                );
            }
        }
    }

    /// Go: `TestBackwardChainingPlanner` (think_test.go).
    #[test]
    fn backward_chaining_planner() {
        let s = new_test_space();
        let res = resolve_local(s.graph(), "create a folder named projectA").expect("resolve create folder");
        // When file manager is NOT on screen, backward planner expands the
        // prerequisite step for GUI ways and ranks the fast direct mkdir way high.
        let no_fm = |_: &str| false;
        let plans_no_fm = s.backward_plan(Some(&res), Some(&no_fm), "kde");
        assert!(!plans_no_fm.is_empty(), "expected backward plans for create folder");
        let has_prereq = plans_no_fm
            .iter()
            .any(|gp| gp.steps.len() >= 2 && gp.steps[0].target == "desktop.file-manager");
        assert!(
            has_prereq,
            "expected at least one GUI plan to backward-chain desktop.file-manager prerequisite: {plans_no_fm:?}"
        );
        // When file manager IS already on screen, GUI ways drop the prerequisite cost.
        let with_fm = |id: &str| id == "desktop.file-manager";
        let plans_with_fm = s.backward_plan(Some(&res), Some(&with_fm), "kde");
        assert!(
            !plans_with_fm.is_empty() && plans_with_fm[0].utility > 0.0,
            "expected positive utility plans when FM is open: {plans_with_fm:?}"
        );
    }

    /// A prober that panics is recovered (Go: `panicProber`).
    struct PanicProber;

    impl Prober for PanicProber {
        fn id(&self) -> &str {
            "test.panic"
        }
        fn kind(&self) -> &str {
            "pixel"
        }
        fn desc(&self) -> &str {
            "panics intentionally"
        }
        fn needs(&self) -> Vec<String> {
            Vec::new()
        }
        fn probe(
            &self,
            _ctx: &Ctx,
            _obs: &Observation,
            _px: &Pixels,
            _scope: &Scope,
        ) -> anyhow::Result<Vec<Evidence>> {
            panic!("boom");
        }
    }

    /// Go: `TestSelfHealAndPanicRecovery` (think_test.go).
    #[test]
    fn self_heal_and_panic_recovery() {
        let s = new_test_space();
        let obs = Observation::new_shared(0, Some(Arc::new(Frame::filled(8, 8, [0, 0, 0, 255]))), None);
        let px = Pixels::new(obs.clone(), "test.panic");
        assert!(
            safe_probe(&PanicProber, &Ctx::background(), &obs, &px, &Scope::default()).is_err(),
            "expected error from recovered panic"
        );
        s.memory().set_fact(
            "expired.fact",
            "",
            serde_json::json!("old"),
            1.0,
            "test",
            Duration::from_millis(1),
        );
        std::thread::sleep(Duration::from_millis(5));
        assert!(s.self_heal(), "expected SelfHeal to prune expired fact");
        assert!(
            s.memory().get_fact("expired.fact").is_none(),
            "expired fact should have been removed by SelfHeal"
        );
        let h = s.health();
        assert!(h.prober_panics >= 1 && h.heal_count >= 1, "unexpected health counters: {h:?}");
    }

    /// Go: `TestCloseStackedWindowsAndBackgroundCmd` (think_test.go).
    #[test]
    fn close_stacked_windows_and_background_cmd() {
        // 1. Compound shell command binary extraction for Xfce/KDE backdrop commands.
        assert_eq!(
            command_binary("mon=$(xrandr --query | awk '/ connected/{print $1; exit}'); xfconf-query -c xfce4-desktop"),
            "xfconf-query",
            "command_binary(xfce)"
        );
        assert_eq!(
            command_binary("for d in $(xfconf-query -l); do xfconf-query -p $d; done"),
            "xfconf-query",
            "command_binary(for-loop)"
        );
        // 2. Closing 2 out of 3 stacked (overlapping) windows closes exactly 2
        // and leaves the 3rd.
        let s = new_test_space();
        let w_rect = Rect::new(300, 150, 1000, 700);
        let make_win = |body: [u8; 4]| -> Arc<Frame> {
            let mut sc = new_synth_screen(1920, 1080).with_panel().with_window(w_rect);
            fill(
                &mut sc.img,
                Rect::new(w_rect.x0 + 10, w_rect.y0 + 50, w_rect.x1 - 10, w_rect.y1 - 10),
                body,
            );
            Arc::new(sc.img)
        };
        let f0 = make_win([230, 230, 230, 255]); // top window 1
        let f1 = make_win([40, 48, 60, 255]); // stacked window 2 revealed underneath
        let f2 = make_win([200, 220, 190, 255]); // stacked window 3 revealed underneath
        let src = FrameSource::new(vec![f0, f1.clone(), f1, f2.clone(), f2]);
        let act = FakeActuator::new();
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let rep = FakeReporter::new();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "close-stacked".to_string(),
            request: "close 2 windows".to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            ..Default::default()
        });
        let _ = r.run(&Ctx::background());
        assert!(
            rep.status() == "completed" && rep.detail().contains("closed 2 window"),
            "status={:?} detail={:?}",
            rep.status(),
            rep.detail()
        );
    }

    /// Go: `TestRealTimeSynthProberClock` (think_test.go).
    #[test]
    fn real_time_synth_prober_clock() {
        let s = new_test_space();
        let mut sc = new_synth_screen(1920, 1080).with_panel();
        // Draw a crisp "12:34" glyph pattern on the right side of the top panel.
        let fg = TEXT_DARK;
        // Two digits before the colon.
        fill(&mut sc.img, Rect::new(1830, 8, 1836, 20), fg);
        fill(&mut sc.img, Rect::new(1840, 8, 1848, 20), fg);
        // Two vertical colon dots (upper + lower, gap in the centre).
        fill(&mut sc.img, Rect::new(1853, 9, 1855, 12), fg);
        fill(&mut sc.img, Rect::new(1853, 16, 1855, 19), fg);
        // Two digits after the colon.
        fill(&mut sc.img, Rect::new(1860, 8, 1868, 20), fg);
        fill(&mut sc.img, Rect::new(1872, 8, 1880, 20), fg);
        let obs = s.new_observation(
            Some(Arc::new(sc.img)),
            "",
            Point::new(960, 540),
            true,
            Duration::ZERO,
        );
        let ctx = Ctx::background();
        let _ = s.ensure_evidence(&ctx, &obs, "de.panel-clock", 0);
        let mut synth_ev: Option<Arc<Evidence>> = None;
        for ev in obs.evidence("de.panel-clock") {
            if ev.prober_id == "pixel.synth" {
                synth_ev = Some(ev);
                break;
            }
        }
        let Some(synth_ev) = synth_ev else {
            let h = synthesize_hypothesis(s.graph(), "de.panel-clock", "");
            let px = Pixels::new(obs.clone(), "debug");
            let ev2 = SynthProber.probe(
                &ctx,
                &obs,
                &px,
                &Scope {
                    space: Some(s.clone()),
                    concept_id: "de.panel-clock".to_string(),
                    ..Default::default()
                },
            );
            panic!(
                "pixel.synth missed; h={h:?} direct=({:?}, {:?}) runs={:?}",
                ev2.as_ref().map(|v| v.len()),
                ev2.as_ref().err().map(|e| e.to_string()),
                obs.runs()
            );
        };
        let steps: Vec<String> = synth_ev
            .details
            .get("steps")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let joined = steps.join(",");
        assert!(
            joined.contains("colon-2dots") && joined.contains("digits-after-colon"),
            "expected active time-pattern proof (colon-2dots + digits-after-colon), got steps={steps:?} conf={:.2} rect={:?}",
            synth_ev.conf,
            synth_ev.rect
        );
        assert!(
            synth_ev.conf >= 0.85,
            "expected high confidence after colon+digits proof, got {:.2}",
            synth_ev.conf
        );
    }

    /// Go: `TestDragToSideAndRegionClose` (think_test.go).
    #[test]
    fn drag_to_side_and_region_close() {
        // 1. "drag a window to the left side of the screen" resolves to
        // desktop.window + corner=left-center and drags it to the left edge.
        {
            let s = new_test_space();
            let res = resolve_local(s.graph(), "drag a window to the left side of the screen").expect("resolved");
            assert!(
                res.concept_id == C_WINDOW
                    && (res.action_id == "act.drag" || res.action_id == "act.move")
                    && res.params.get("corner").and_then(|v| v.as_str()) == Some("left-center"),
                "resolve drag to left side -> {res:?}"
            );
            let w_before = Rect::new(900, 220, 1500, 720);
            let w_after = Rect::new(16, 220, 616, 720);
            let f0 = Arc::new(new_synth_screen(1920, 1080).with_panel().with_window(w_before).img);
            let f1 = Arc::new(new_synth_screen(1920, 1080).with_panel().with_window(w_after).img);
            let src = FrameSource::new(vec![f0, f1.clone(), f1]);
            let act = FakeActuator::new();
            act.set_advance({
                let src = src.clone();
                move || src.advance()
            });
            let rep = FakeReporter::new();
            let mut r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: "drag-left".to_string(),
                request: "drag a window to the left side of the screen".to_string(),
                reporter: Some(rep.clone()),
                actuator: Some(act.clone()),
                no_sentinel: true,
                capture: Some(frame_capture(&src)),
                poll_base: Duration::from_millis(1),
                poll_max: Duration::from_millis(2),
                retry_delay: Duration::from_millis(1),
                ..Default::default()
            });
            let _ = r.run(&Ctx::background());
            assert_eq!(rep.status(), "completed", "status={:?} detail={:?}", rep.status(), rep.detail());
        }
        // 2. "close all windows at the left side of the screen" closes ONLY
        // the left windows and never clicks or fails on the right-side window.
        {
            let s = new_test_space();
            let w_l1 = Rect::new(40, 80, 520, 440);
            let w_l2 = Rect::new(60, 520, 540, 900);
            let w_right = Rect::new(1250, 180, 1820, 760);
            let f0 = Arc::new(
                new_synth_screen(1920, 1080)
                    .with_panel()
                    .with_window(w_l1)
                    .with_window(w_l2)
                    .with_window(w_right)
                    .img,
            );
            let f1 = Arc::new(new_synth_screen(1920, 1080).with_panel().with_window(w_l2).with_window(w_right).img);
            let f2 = Arc::new(new_synth_screen(1920, 1080).with_panel().with_window(w_right).img);
            let src = FrameSource::new(vec![f0, f1.clone(), f1, f2.clone(), f2.clone(), f2]);
            let act = FakeActuator::new();
            act.set_advance({
                let src = src.clone();
                move || src.advance()
            });
            let rep = FakeReporter::new();
            let mut r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: "close-left".to_string(),
                request: "close all windows at the left side of the screen".to_string(),
                reporter: Some(rep.clone()),
                actuator: Some(act.clone()),
                no_sentinel: true,
                capture: Some(frame_capture(&src)),
                poll_base: Duration::from_millis(1),
                poll_max: Duration::from_millis(2),
                retry_delay: Duration::from_millis(1),
                ..Default::default()
            });
            let _ = r.run(&Ctx::background());
            assert_eq!(rep.status(), "completed", "status={:?} detail={:?}", rep.status(), rep.detail());
            assert!(act.clicks().len() >= 2, "expected 2 left-window closes, got clicks={:?}", act.clicks());
            for c in act.clicks() {
                assert!(
                    c.0 < 960,
                    "clicked right-side window at {c:?} when asked to close only left-side windows"
                );
            }
        }
        // 3. A minor hover/focus change inside a window must NEVER falsely
        // confirm stacked closure.
        {
            let s = new_test_space();
            let w = Rect::new(300, 150, 1000, 700);
            let f0 = Arc::new(new_synth_screen(1920, 1080).with_panel().with_window(w).img);
            let mut f1 = new_synth_screen(1920, 1080).with_panel().with_window(w).img;
            fill(&mut f1, Rect::new(960, 154, 992, 178), [220, 60, 60, 255]); // hover highlight on the close button only
            let obs0 = s.new_observation(Some(f0), "", Point::new(500, 500), true, Duration::ZERO);
            let obs1 = s.new_observation(Some(Arc::new(f1)), "", Point::new(975, 166), true, Duration::ZERO);
            assert!(
                !interior_replaced(&obs1, &obs0, w),
                "hover highlight falsely triggered interior_replaced"
            );
        }
    }

    /// Go: `TestWindowHeaderDeltaAndLockScreen` (think_test.go).
    #[test]
    fn window_header_delta_and_lock_screen() {
        // 1. A large flat-theme window (>55% of the screen, zero header
        // contrast) is detected via corner background consensus AND gets a
        // top-band header.
        {
            let s = new_test_space();
            let mut sc = new_synth_screen(1920, 1080).with_panel();
            let big = Rect::new(180, 70, 1740, 1010);
            fill(&mut sc.img, big, [42, 46, 54, 255]);
            let obs = s.new_observation(
                Some(Arc::new(sc.img)),
                "",
                Point::new(960, 540),
                true,
                Duration::ZERO,
            );
            let ctx = Ctx::background();
            let _ = s.ensure_evidence(&ctx, &obs, C_WINDOW, 0);
            let wins = s.new_evaluator(&obs).evaluate(&ctx, C_WINDOW, 8);
            let mut found: Option<Arc<Instance>> = None;
            for w in &wins {
                if w.identified && w.rect.iou(&big) > 0.7 {
                    found = Some(w.clone());
                    break;
                }
            }
            let Some(found) = found else {
                panic!("large flat window not detected: {wins:?}");
            };
            // The header must be detected at the top of the window even with
            // zero colour contrast.
            let _ = s.ensure_evidence(&ctx, &obs, "desktop.window-header", 0);
            let hdr = s.find_inside(&ctx, Some(&obs), "desktop.window-header", found.rect.pad(4));
            let ok = hdr
                .as_ref()
                .is_some_and(|h| h.rect.y0 <= big.y0 + 10 && h.rect.h() >= 14);
            assert!(
                ok,
                "expected top-band header for flat window, got {hdr:?} (ev={})",
                obs.evidence("desktop.window-header").len()
            );
        }
        // 2. The delta-window prober detects a newly appeared rectangular
        // cluster on a noisy/striped wallpaper with zero prior desktop memory.
        {
            let s = new_test_space();
            let make_wallpaper = || -> Frame {
                let mut img = Frame::filled(1920, 1080, [0, 0, 0, 255]);
                for y in 0..1080 {
                    for x in 0..1920 {
                        img.set(
                            x,
                            y,
                            [((x / 8) % 256) as u8, ((y / 6) % 256) as u8, 120, 255],
                        );
                    }
                }
                img
            };
            let f0 = make_wallpaper();
            let mut f1 = make_wallpaper();
            let win_rect = Rect::new(450, 180, 1350, 820);
            fill(&mut f1, win_rect, [245, 245, 248, 255]);
            let obs0 = s.new_observation(Some(Arc::new(f0)), "", Point::new(100, 100), true, Duration::ZERO);
            let obs1 = s.new_observation(Some(Arc::new(f1)), "", Point::new(100, 100), true, Duration::ZERO);
            obs1.set_diff_ref(Some(obs0));
            let ctx = Ctx::background();
            let _ = s.ensure_evidence(&ctx, &obs1, C_WINDOW, 0);
            let found_delta = obs1
                .evidence(C_WINDOW)
                .iter()
                .any(|ev| ev.prober_id == "pixel.delta-window" && ev.rect.iou(&win_rect) > 0.7);
            assert!(
                found_delta,
                "delta-window prober missed new window on wallpaper: {:?}",
                obs1.evidence(C_WINDOW)
            );
        }
        // 3. The lock screen (even with a centered password box) is detected
        // and unlocked.
        {
            let s = new_test_space();
            let mut locked = new_synth_screen(1920, 1080).img;
            fill(&mut locked, Rect::new(760, 480, 1160, 560), [240, 240, 245, 255]);
            let unlocked = new_synth_screen(1920, 1080).with_panel().img;
            let src = FrameSource::new(vec![Arc::new(locked), Arc::new(unlocked.clone()), Arc::new(unlocked)]);
            let act = FakeActuator::new();
            act.set_advance({
                let src = src.clone();
                move || src.advance()
            });
            let rep = FakeReporter::new();
            let mut r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: "unlock".to_string(),
                request: "unlock the lock screen".to_string(),
                reporter: Some(rep.clone()),
                actuator: Some(act.clone()),
                no_sentinel: true,
                capture: Some(frame_capture(&src)),
                poll_base: Duration::from_millis(1),
                poll_max: Duration::from_millis(2),
                retry_delay: Duration::from_millis(1),
                ..Default::default()
            });
            let _ = r.run(&Ctx::background());
            assert!(
                rep.status() == "completed" && rep.detail().contains("unlocked"),
                "status={:?} detail={:?} clicks={:?} keys={:?}",
                rep.status(),
                rep.detail(),
                act.clicks(),
                act.keys()
            );
        }
    }
}

/// Go: `r3ah_fixes_test.go` — closing the panel's clock popup alone, and the
/// panel clock being probed even when the frame's evidence is stale.
#[cfg(test)]
mod r3ah_think_tests {
    use super::*;
    use crate::test_support::{
        CloseWin, FakeDesktop, PANEL_COLOR, close_button_rect, crash_page_test_font,
        draw_test_line, fill, new_synth_screen, new_test_space, run_close_request,
    };

    fn close_win(id: i32, title: &str, class: &str, instance: &str, rect: Rect) -> CloseWin {
        CloseWin {
            id,
            title: title.to_string(),
            class: class.to_string(),
            instance: instance.to_string(),
            rect,
            ..CloseWin::default()
        }
    }

    /// "close the clock popup" closes the panel's popup window alone: the
    /// calculator it overlaps stays (the popup was taken for a dialog over it,
    /// and closing "the dialog" closed the calculator). With no popup open,
    /// nothing is closed at all.
    ///
    /// Go: `TestCloseClockPopupClosesOnlyThePopup` (r3ah_fixes_test.go).
    #[test]
    fn close_clock_popup_closes_only_the_popup() {
        let calc_rect = Rect::new(960, 27, 1920, 1080);
        for request in ["close the clock popup", "close the popup", "close the calendar"] {
            let d = FakeDesktop::new(vec![
                close_win(1, "galculator", "Galculator", "galculator", calc_rect),
                CloseWin {
                    wtype: "UTILITY".into(),
                    ..close_win(
                        2,
                        "xfce4-panel",
                        "Xfce4-panel",
                        "xfce4-panel",
                        Rect::new(1692, 27, 1920, 183),
                    )
                },
            ]);
            let (rep, act) = run_close_request(&d, request);
            assert_eq!(
                rep.status(),
                STATUS_COMPLETED,
                "{request:?}: status = {:?} ({:?})",
                rep.status(),
                rep.detail()
            );
            assert!(
                !d.has(2),
                "{request:?}: the popup is still open (detail {:?}, commands {:?})",
                rep.detail(),
                act.commands()
            );
            assert!(
                d.has(1),
                "{request:?}: the calculator under the popup was closed: clicks {:?} keys {:?} commands {:?} (detail {:?})",
                act.clicks(),
                act.keys(),
                act.commands(),
                rep.detail()
            );
            for c in act.clicks() {
                assert!(
                    !close_button_rect(calc_rect).pad(2).contains_point(c.0, c.1),
                    "{request:?}: clicked the calculator's close button at {c:?}"
                );
            }
        }
        // Nothing to close: the calculator stays, and the answer says so.
        let d = FakeDesktop::new(vec![close_win(
            1,
            "galculator",
            "Galculator",
            "galculator",
            calc_rect,
        )]);
        let (rep, act) = run_close_request(&d, "close the clock popup");
        assert!(
            d.has(1),
            "the calculator was closed with no popup open: clicks {:?} keys {:?} commands {:?}",
            act.clicks(),
            act.keys(),
            act.commands()
        );
        assert!(
            rep.status() == STATUS_COMPLETED && rep.detail().contains("nothing to close"),
            "status {} detail {:?}; want it said that no popup is open",
            rep.status(),
            rep.detail()
        );
    }

    /// The panel clock's own prober is run before the clock is chosen: on a
    /// frame that did not change the concepts are kept and their probers are
    /// not run again — and the stale pixel.synth proposal on the workspace
    /// switcher (a panel item) was clicked as the clock while the real clock
    /// sat at the right end of the panel.
    ///
    /// Go: `TestPanelClockProbedEvenWhenEvidenceIsStale` (r3ah_fixes_test.go).
    #[test]
    fn panel_clock_probed_even_when_evidence_is_stale() {
        let Some(raw) = crash_page_test_font() else {
            eprintln!("skipping: no bold sans test font on this machine");
            return;
        };
        let s = new_test_space();
        let mut img = new_synth_screen(1920, 1080).img;
        fill(&mut img, Rect::new(0, 0, 1920, 27), PANEL_COLOR);
        for i in 0..4 {
            fill(
                &mut img,
                Rect::new(1612 + i * 48, 3, 1612 + i * 48 + 42, 24),
                [220, 220, 220, 255],
            );
        }
        draw_test_line(&mut img, &raw, 10, "2026-12-31", 1820, 1);
        draw_test_line(&mut img, &raw, 10, "20:22", 1832, 13);
        let clock_rect = Rect::new(1816, 0, 1882, 27);
        let sw_rect = Rect::new(1612, 0, 1802, 27);
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        obs.set_read_text(true);
        let ctx = Ctx::background();
        obs.add(Evidence::new(
            "desktop.panel",
            "pixel.panel",
            0.9,
            Rect::new(0, 0, 1920, 27),
        ));
        let mut sw = Evidence::new("desktop.panel-button", "pixel.panel-items", 0.9, sw_rect);
        sw.set_detail(
            "contentRect",
            rect_details(Rect::new(sw_rect.x0 + 3, 0, sw_rect.x1 - 3, 27)),
        );
        obs.add(sw);
        let mut clk = Evidence::new("desktop.panel-button", "pixel.panel-items", 0.9, clock_rect);
        clk.set_detail(
            "contentRect",
            rect_details(Rect::new(clock_rect.x0 + 3, 0, clock_rect.x1 - 3, 27)),
        );
        obs.add(clk);
        // The stale synthetic proposal left from the frame before (the switcher).
        obs.add(Evidence::new(
            "de.panel-clock",
            "pixel.synth",
            0.71,
            Rect::new(sw_rect.x0 + 1, 0, sw_rect.x1 - 1, 27),
        ));
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        let got = r
            .panel_clock_on_panel(&ctx, &obs)
            .unwrap_or_else(|| panic!("panelClockOnPanel found nothing"));
        let anchor = got
            .anchor
            .as_ref()
            .map(|a| a.prober_id.clone())
            .unwrap_or_default();
        assert!(
            clock_rect.pad(8).overlaps(&got.rect) && got.rect.x0 >= 1700,
            "panelClockOnPanel picked {:?} (anchor {anchor}), not the panel clock at {clock_rect:?}",
            got.rect
        );
    }
}

/// Go: `compound_test.go` — the compound chains on a fake file-system desktop:
/// clauses joined into one task, "it" meaning the folder just made, the file
/// manager's folder as the context after the terminal, a failing middle step
/// stopping the chain, and a chain's clauses as subgoals of the task goal.
#[cfg(test)]
mod compound_chain_tests {
    use super::*;
    use crate::apps::terminalfs::test_harness::{
        set_home, FakeFsActuator, FakeFsDesktop, TempDir as HarnessTemp, TextDrawer,
    };
    use crate::test_support::{init_test_scale, new_test_space, FakeReporter};
    use std::collections::BTreeSet;
    use std::sync::{Arc, Mutex};

    /// The session of a fake file-system desktop task: the desktop's screen and
    /// window list and its actuator (Go's `fsSession`).
    struct FsSess {
        d: Arc<Mutex<FakeFsDesktop>>,
    }

    impl Session for FsSess {
        fn capture_screenshot(&self, _ctx: &Ctx) -> anyhow::Result<Arc<Frame>> {
            let img = self.d.lock().unwrap_or_else(|e| e.into_inner()).screen();
            Ok(Arc::new(img))
        }
        fn windows_json(&self, _ctx: &Ctx) -> anyhow::Result<String> {
            Ok(self.d.lock().unwrap_or_else(|e| e.into_inner()).windows_json())
        }
        fn cursor_position(&self) -> (i32, i32) {
            (960, 540)
        }
        fn task_actuator(&self) -> Option<Arc<dyn Actuator>> {
            Some(Arc::new(FakeFsActuator { d: self.d.clone() }))
        }
        fn prepare_artifacts_dir(&self, _task_id: &str) -> anyhow::Result<String> {
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!("fs-session-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir)?;
            Ok(dir.to_string_lossy().into_owned())
        }
    }

    /// Runs a task through the engine on a fake file-system desktop (Go's
    /// `runFSTask`): the task's error is ignored — the outcome is in the
    /// reporter.
    fn run_fs_task(
        s: &Arc<Space>,
        d: &Arc<Mutex<FakeFsDesktop>>,
        mut task: Task,
    ) -> Arc<FakeReporter> {
        init_test_scale();
        let rep = FakeReporter::new();
        set_default(Some(s.clone()));
        let deps = Dependencies {
            reporter: Some(rep.clone()),
            session: Some(Arc::new(FsSess { d: d.clone() })),
            ..Default::default()
        };
        let _ = Engine::new().run(&Ctx::background(), &mut task, &deps);
        s.stop_sentinel();
        s.stop_crash_watch();
        set_default(None);
        rep
    }

    /// A fake file-system desktop with a monospace test font, or `None` when
    /// the machine has none (Go's `newFakeFSDesktop`: it skips then).
    fn desktop(home: &str) -> Option<Arc<Mutex<FakeFsDesktop>>> {
        let draw = TextDrawer::new()?;
        Some(FakeFsDesktop::new(home, draw))
    }

    fn with_d<T>(d: &Arc<Mutex<FakeFsDesktop>>, f: impl FnOnce(&mut FakeFsDesktop) -> T) -> T {
        let mut g = d.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut g)
    }

    /// "create a folder called work in <dir>, then create a file called
    /// notes.txt in it": "it" is the folder just made, so the file lands
    /// inside it.
    ///
    /// Go: `TestChainCreateFileInCreatedFolder` (compound_test.go).
    #[test]
    fn chain_create_file_in_created_folder() {
        for second in [
            "create a file called notes.txt in it",
            "create a file notes.txt in it",
        ] {
            let home = HarnessTemp::short();
            let Some(d) = desktop(&home.s()) else { return };
            let s = new_test_space();
            let msg = format!("create a folder called work in {}, then {second}", home.s());
            let rep = run_fs_task(
                &s,
                &d,
                Task {
                    id: "ch-1".into(),
                    message: msg.clone(),
                    ..Default::default()
                },
            );
            assert_eq!(
                rep.status(),
                STATUS_COMPLETED,
                "{msg:?}: status = {:?} ({:?})",
                rep.status(),
                rep.detail()
            );
            let dir = std::path::Path::new(&home.s()).join("work");
            assert!(
                std::fs::metadata(&dir).map(|m| m.is_dir()).unwrap_or(false),
                "{msg:?}: the folder was not made"
            );
            let file = dir.join("notes.txt");
            assert!(
                std::fs::metadata(&file).map(|m| !m.is_dir()).unwrap_or(false),
                "{msg:?}: the file is not in the folder: {}",
                rep.detail()
            );
            let outside = std::path::Path::new(&home.s()).join("notes.txt");
            assert!(
                std::fs::metadata(&outside).is_err(),
                "{msg:?}: notes.txt was made in {} instead of inside work",
                home.s()
            );
        }
    }

    /// "open a file manager and create a folder called alpha, then open a
    /// terminal and list it": the list step lists alpha (the thing the chain
    /// made), not the terminal's own folder.
    ///
    /// Go: `TestChainListCreatedFolderAfterOpeningTerminal` (compound_test.go).
    #[test]
    fn chain_list_created_folder_after_opening_terminal() {
        let home = HarnessTemp::short();
        let _home_guard = set_home(&home.s());
        let Some(d) = desktop(&home.s()) else { return };
        let s = new_test_space();
        let rep = run_fs_task(
            &s,
            &d,
            Task {
                id: "ch-list".into(),
                message: "open a file manager and create a folder called alpha, then open a terminal and list it".into(),
                ..Default::default()
            },
        );
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        let alpha = std::path::Path::new(&home.s()).join("alpha");
        assert!(
            std::fs::metadata(&alpha).map(|m| m.is_dir()).unwrap_or(false),
            "the folder alpha was not made ({})",
            rep.detail()
        );
        let alpha = alpha.to_string_lossy().into_owned();
        let joined = with_d(&d, |d| d.typed.join(" | "));
        assert!(
            joined.contains(&alpha),
            "the terminal did not list alpha: typed {joined:?} (detail {:?})",
            rep.detail()
        );
        assert!(
            rep.detail().contains(&alpha),
            "detail = {:?}, want the listed folder named",
            rep.detail()
        );
    }

    /// After "open the file manager at <dir>" the terminal is no longer the
    /// context: "create a file called readme.txt" makes the file in the folder
    /// the file manager shows, not a folder at the terminal and not in /app.
    ///
    /// Go: `TestChainTerminalThenFileManagerCreateFile` (compound_test.go).
    #[test]
    fn chain_terminal_then_file_manager_create_file() {
        let home = HarnessTemp::short();
        let _home_guard = set_home(&home.s());
        let Some(d) = desktop(&home.s()) else { return };
        let s = new_test_space();
        let mixed = home.join("mixed");
        let msg = format!(
            "open a terminal and create a folder called mixed in {}, then open the file manager at {mixed} and create a file called readme.txt",
            home.s()
        );
        let rep = run_fs_task(
            &s,
            &d,
            Task {
                id: "ch-mix".into(),
                message: msg,
                ..Default::default()
            },
        );
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        let readme = std::path::Path::new(&mixed).join("readme.txt");
        assert!(
            std::fs::metadata(&readme).map(|m| !m.is_dir()).unwrap_or(false),
            "readme.txt was not made in {mixed} ({})",
            rep.detail()
        );
        // The chain knows how to take itself back: the file and folder it made,
        // and the two windows it opened (terminal and file manager).
        let (steps, skipped) = s.inverse_steps("ch-mix");
        assert!(skipped.is_empty(), "skipped = {skipped:?}");
        let mut removes = 0usize;
        let mut closes: BTreeSet<String> = BTreeSet::new();
        for st in &steps {
            if !st.remove_path.is_empty() {
                removes += 1;
            }
            if st.request.contains("close") {
                closes.insert(st.request.to_lowercase());
            }
        }
        assert_eq!(
            removes, 2,
            "removes = {removes} ({steps:?}), want the file and the folder"
        );
        let mut has_term = false;
        let mut has_fm = false;
        for msg in &closes {
            if msg.contains("terminal") {
                has_term = true;
            }
            if msg.contains("file manager") {
                has_fm = true;
            }
        }
        assert!(
            has_term && has_fm,
            "close steps = {closes:?}, want both the terminal and the file manager closed (steps {steps:?})"
        );
    }

    /// A failing middle step stops the chain: the report says which step
    /// failed and that the rest was not tried, and the last step does not run.
    ///
    /// Go: `TestChainMiddleStepFailureStopsChain` (compound_test.go).
    #[test]
    fn chain_middle_step_failure_stops_chain() {
        let home = HarnessTemp::short();
        let _home_guard = set_home(&home.s());
        let Some(d) = desktop(&home.s()) else { return };
        let s = new_test_space();
        let msg =
            "open a file manager, rename the file nosuchfile.txt to x.txt, then open a terminal";
        let rep = run_fs_task(
            &s,
            &d,
            Task {
                id: "ch-fail".into(),
                message: msg.into(),
                ..Default::default()
            },
        );
        assert_eq!(
            rep.status(),
            STATUS_BROKEN,
            "status = {:?} ({:?}), want broken",
            rep.status(),
            rep.detail()
        );
        assert!(
            rep.detail().contains("nosuchfile.txt"),
            "detail = {:?}, want it to name the step that failed",
            rep.detail()
        );
        assert!(
            rep.detail().contains("not tried"),
            "detail = {:?}, want it to say the remaining step was not tried",
            rep.detail()
        );
        assert!(
            with_d(&d, |d| d.term.is_none()),
            "the terminal was opened although the step before it failed"
        );
    }

    /// A chain's clauses become subgoals of the task goal: met when the chain
    /// succeeds, and the task goal failed when a middle step fails (the clause
    /// after the failure is not turned into a done goal).
    ///
    /// Go: `TestChainGoalsMeetOrFail` (compound_test.go).
    #[test]
    fn chain_goals_meet_or_fail() {
        let home = HarnessTemp::short();
        let _home_guard = set_home(&home.s());
        let Some(d) = desktop(&home.s()) else { return };
        let s = new_test_space();
        let msg = format!(
            "create a folder called work in {}, then create a file called notes.txt in {}",
            home.s(),
            home.join("work")
        );
        let rep = run_fs_task(
            &s,
            &d,
            Task {
                id: "g-ok".into(),
                message: msg.clone(),
                ..Default::default()
            },
        );
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "chain status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        let mut task_goal: Option<Goal> = None;
        for g in s.memory().goals_list() {
            if g.kind == GOAL_TASK && g.title == msg {
                task_goal = Some(g);
            }
        }
        let Some(task_goal) = task_goal else {
            panic!("no task goal for the chain")
        };
        assert_eq!(
            task_goal.status, GOAL_MET,
            "task goal status = {:?}, want met ({task_goal:?})",
            task_goal.status
        );
        let subs = s.memory().child_goals(&task_goal.id);
        assert_eq!(
            subs.len(),
            2,
            "subgoals = {subs:?}, want one per clause"
        );

        let fail_msg =
            "open a file manager, rename the file nosuchfile.txt to x.txt, then open a terminal";
        let rep = run_fs_task(
            &s,
            &d,
            Task {
                id: "g-fail".into(),
                message: fail_msg.into(),
                ..Default::default()
            },
        );
        assert_eq!(
            rep.status(),
            STATUS_BROKEN,
            "failing chain status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        let mut failed_task: Option<Goal> = None;
        for g in s.memory().goals_list() {
            if g.kind == GOAL_TASK && g.title == fail_msg {
                failed_task = Some(g);
            }
        }
        let Some(failed_task) = failed_task else {
            panic!("no task goal for the failing chain")
        };
        assert_eq!(
            failed_task.status, GOAL_FAILED,
            "failing chain task goal status = {:?}, want failed",
            failed_task.status
        );
        let subs = s.memory().child_goals(&failed_task.id);
        assert_eq!(
            subs.len(),
            2,
            "subgoals of the failing chain = {subs:?}, want the failed step and not the step after it"
        );
        assert!(
            subs[0].status == GOAL_MET && subs[1].status == GOAL_FAILED,
            "subgoal statuses = {:?}, {:?}; want met then failed",
            subs[0].status,
            subs[1].status
        );
    }
}

#[cfg(test)]
mod command_cache_tests {
    use super::*;
    use crate::apps::terminalfs::test_harness::{
        FakeFsDesktop, TempDir, TextDrawer, new_test_space, runner,
    };

    /// Go: `TestRunVisibleForgetsCommandCacheBeforeDone` (neovim_test.go) —
    /// `runVisible` drops the command-probe cache before the done-check reads
    /// it, so the check sees the fresh probe and not a poisoned "sh" entry.
    #[test]
    fn test_run_visible_forgets_command_cache_before_done() {
        let home = TempDir::short();
        let s = new_test_space();
        let d = FakeFsDesktop::new(
            &home.s(),
            TextDrawer::new().expect("a monospace test font (DejaVuSansMono or LiberationMono)"),
        );
        {
            let mut g = d.lock().unwrap_or_else(|e| e.into_inner());
            g.open_terminal(&home.s());
        }
        let (mut r, _rep) = runner(&d, &s, "echo hello", false);
        seed_command_works_cache_for_test("sh", false);
        let check = || command_works_cached("sh");
        let ctx = Ctx::background();
        let (did, res) = r.run_visible(&ctx, "echo hello", "testing the command cache", Some(&check));
        forget_command_works();
        assert!(did, "runVisible did not run the command: {res:?}");
        assert!(
            res.is_ok(),
            "runVisible = (true, {:?}), want the done-check to see the fresh probe",
            res.err()
        );
    }
}
