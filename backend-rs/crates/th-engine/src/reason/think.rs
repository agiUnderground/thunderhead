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
use std::sync::Arc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use regex::Regex;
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
                if res.params.get("path").and_then(|v| v.as_str()).map(|p| !p.is_empty()).unwrap_or(false) {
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
                                    &format!("{} is on screen already in the terminal: {}", res.concept_name, ev),
                                );
                                return true;
                            }
                        }
                        self.event("judge", thing, "", &format!("{} is not on screen in any terminal window", res.concept_name));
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
                        if !named.is_empty() && (named == **thing || self.s.graph().is_a(&named, thing)) {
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
                        &format!("{} is on screen already ({} window(s))", res.concept_name, open),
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
                    if let Some(want) = res.params.get("domain").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                        let mut shown = String::new();
                        if let Some(anchor) = &inst.anchor {
                            shown = anchor.detail_string("site");
                        }
                        if shown.is_empty() || !same_site(&shown, want) {
                            self.event(
                                "judge",
                                thing,
                                "",
                                &format!("the browser shows {:?}, not {}: the site named is opened", shown, want),
                            );
                            return false;
                        }
                    }
                }
                if self.s.graph().has_part_to(thing, C_WINDOW) && !self.s.graph().is_a(thing, C_WINDOW) {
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
                            if !named.is_empty() && (named == **thing || self.s.graph().is_a(&named, thing)) {
                                open = true;
                                break;
                            }
                        }
                    }
                    if !open {
                        return false;
                    }
                }
                self.event("judge", thing, "", &format!("{} is on screen already (p={:.2})", res.concept_name, inst.posterior));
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
                        &format!("no {} on screen: nothing to {}", res.concept_name, res.action_name),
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
    pub fn close_all(&mut self, ctx: &Ctx, res: &Resolution, minimize: bool, others: bool) -> anyhow::Result<()> {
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
    for w in ["yes", "confirm", "confirmed", "i am sure", "i'm sure", "really", "definitely", "please do", "do it", "force"] {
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
    pub fn close_windows(&mut self, ctx: &Ctx, res: &Resolution, count: i32, minimize: bool, others: bool) -> anyhow::Result<()> {
        let deadline: Option<Instant> = if !self.deps.max_time.is_zero() { Some(Instant::now() + self.deps.max_time) } else { None };
        let timed_out = || deadline.map(|d| Instant::now() > d).unwrap_or(false);
        let screen = obs_rect_size(self);
        let where_ = res.params.get("where").and_then(|v| v.as_str()).unwrap_or("").to_string();
        // "the bigger terminal window", "the smallest one": the size picks
        // which window is meant (its area on screen — a maximized window is
        // the biggest there is), like a side or a corner does.
        let size = res.params.get("size").and_then(|v| v.as_str()).unwrap_or("").to_string();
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
        let close_action = if minimize { "act.minimize" } else { "act.close" };
        let (verb, verb_fail) = if minimize { ("minimized", "be minimized") } else { ("closed", "be closed") };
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
                return self.cancel(ctx);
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
                            if w.id != d.win.id && w.app() && !w.minimized && !confirm_dialog_window(&w) && self.same_program_window(&w, &d.win) {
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
                            return self.fail(ctx, &note);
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
                        &format!("{} {} window(s) exactly as the window manager lists them", targets.len(), res.concept_name),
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
                        &format!("close {}: no {} is open — nothing to close", ep_request(self), what),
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
                let in_region_targets: Vec<Arc<Instance>> = targets.iter().filter(|t| in_region(t.rect)).cloned().collect();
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
                                    let note = format!("kept {} open — you asked me not to close it ({:?})", what, c.text);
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
                            report.push(format!("{} minimized window(s) closed through the window manager", gone));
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
                            &format!("{} window(s) are minimized already ({}): the desktop is shown", mins.len(), x11_titles(&mins)),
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
            let is_x11 = |i: &Arc<Instance>| i.anchor.as_ref().map(|a| a.prober_id == "x11.windows").unwrap_or(false);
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
                    if u.rect.iou(&t.rect) >= 0.5 || u.rect.contains_rect(&t.rect) || t.rect.contains_rect(&u.rect) {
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
                            if tid == 0 && (d.win.rect().contains_rect(&t.rect) || d.win.rect().iou(&t.rect) >= 0.5) {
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
                    &format!("round {}: {} thing(s) to act on ({})", round, targets.len(), named.join("; ")),
                );
            }
            for t in targets.clone() {
                if ctx.is_done() {
                    return self.cancel(ctx);
                }
                if timed_out() || (count > 0 && closed >= count) {
                    break;
                }
                let goal = if minimize && t.concept_id == C_WINDOW { "act.minimize" } else { "act.close" };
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
                            return self.fail(ctx, &note);
                        }
                    }
                }
                if !dialog_open && !minimize {
                    if let Some(anchor) = &t.anchor {
                        if anchor.prober_id == "x11.windows" {
                            let self_id = anchor.details.get("id").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                            let all = x11_windows_of(&obs_now);
                            // Stacked instances of one program lie at the same
                            // place: the window manager closes this one by its
                            // id — exactly this window and no other.
                            if stacked_x11_window(t.rect, &all, self_id) && self.deps.actuator.is_some() {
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
                            let on_screen = t.rect.intersection(&Rect::new(0, 0, obs_now.w, obs_now.h));
                            if done {
                                // closed above through the window manager by its id
                            } else if uncovered && count == 1 && !where_.is_empty() && on_screen.area() * 10 >= t.rect.area() * 6 {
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
                                    params: HashMap::from([("key".to_string(), Value::from("alt+f4"))]),
                                    p: 0.5,
                                    scope: C_WINDOW.into(),
                                    ..Default::default()
                                };
                                self.plan = Some(key_way.clone());
                                let sub_res = Resolution {
                                    concept_id: t.concept_id.clone(),
                                    concept_name: t.concept_name.clone(),
                                    action_id: goal.to_string(),
                                    action_name: short_name(goal),
                                    act_on: t.concept_id.clone(),
                                    ..Default::default()
                                };
                                let wait_way = Plan { goal: goal.to_string(), primitive: "act.wait".into(), p: 0.5, scope: C_WINDOW.into(), ..Default::default() };
                                let (ok, _att) = self.act_and_verify(ctx, &sub_res, &wait_way, &t, 0);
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
                if !done && !dialog_open && !minimize && !popup_only && self.deps.actuator.is_some() {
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
                    self.plan = Some(way.clone());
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
                if !done && !dialog_open && !minimize && !popup_only && self.deps.actuator.is_some() {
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
                            wid = anchor.details.get("id").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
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
                if !done && !dialog_open && !minimize && t.concept_id == C_WINDOW && self.deps.actuator.is_some() {
                    let mut wid = 0u32;
                    if let Some(anchor) = &t.anchor {
                        if anchor.prober_id == "x11.windows" {
                            wid = anchor.details.get("id").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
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
                                    params: HashMap::from([("key".to_string(), Value::from("alt+f4"))]),
                                    p: 0.5,
                                    scope: C_WINDOW.into(),
                                    ..Default::default()
                                };
                                self.plan = Some(key_way.clone());
                                let sub_res = Resolution {
                                    concept_id: t.concept_id.clone(),
                                    concept_name: t.concept_name.clone(),
                                    action_id: goal.to_string(),
                                    action_name: short_name(goal),
                                    act_on: t.concept_id.clone(),
                                    ..Default::default()
                                };
                                let (ok, _att) = self.act_and_verify(ctx, &sub_res, &key_way, &t, 0);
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
                        if let Some(d) = self.close_confirm_dialog_for(ctx, &fresh, Some(&t), &program_id) {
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
                                return self.fail(ctx, &note);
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
                    report.push(format!("{} at ({},{}) could not {}", t.concept_name, t.rect.x0, t.rect.y0, verb_fail));
                } else if count == 0 || closed < count {
                    // Re-observe fresh frame immediately after closing a window
                    // so any stacked window uncovered underneath is detected.
                    break;
                }
            }
        }
        if !unclosed.is_empty() && (count == 0 || closed < count) {
            return self.fail(
                ctx,
                &format!(
                    "did not succeed: {} minimized window(s) could not {} ({})",
                    unclosed.len(),
                    verb_fail,
                    x11_titles(&unclosed)
                ),
            );
        }
        if count > 0 {
            if closed >= count {
                return self.finish(
                    STATUS_COMPLETED,
                    &format!("{}: {} {} window(s) ({})", ep_request(self), verb, closed, report.join("; ")),
                );
            }
            // Check if any windows still remain; if none remain, we closed
            // every open window.
            if let Some(obs) = self.observe(ctx, true) {
                let left = self.remaining_windows_for(ctx, &obs, res, &program_id, &where_, close_action, &[keep_id.as_str()]);
                if left == 0 {
                    if closed == 0 {
                        if !program_id.is_empty() && !report.is_empty() {
                            // A close was attempted on the window and it is
                            // gone now: the close took effect even though its
                            // confirmation was missed.
                            return self.finish(
                                STATUS_COMPLETED,
                                &format!("{}: closed the {} ({})", ep_request(self), res.concept_name, report.join("; ")),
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
                                &format!("nothing to {} — no {} is on screen", res.action_name, res.concept_name),
                            );
                            return self.finish(
                                STATUS_COMPLETED,
                                &format!("{}: nothing to close — no {} is on screen", ep_request(self), res.concept_name),
                            );
                        }
                        return self.finish(STATUS_COMPLETED, &format!("{}: no windows were open", ep_request(self)));
                    }
                    return self.finish(
                        STATUS_COMPLETED,
                        &format!("{}: {} {} window(s) (no more windows were open)", ep_request(self), verb, closed),
                    );
                }
                return self.fail(
                    ctx,
                    &format!(
                        "did not succeed: {} {} of {} requested window(s), {} still open ({})",
                        verb,
                        closed,
                        count,
                        left,
                        report.join("; ")
                    ),
                );
            }
        }
        // Look once more: nothing the request targets (in the requested
        // region) should remain. For one program only its own windows count.
        if let Some(obs) = self.observe(ctx, true) {
            let left = self.remaining_windows_for(ctx, &obs, res, &program_id, &where_, close_action, &[keep_id.as_str()]);
            if left > 0 {
                let mut notes = report.join("; ");
                if notes.is_empty() {
                    notes = "nothing to close".to_string();
                }
                return self.fail(ctx, &format!("did not succeed: {} window(s) still open ({})", left, notes));
            }
        }
        if report.is_empty() && closed == 0 && !program_id.is_empty() {
            // Nothing of the program is open: there is nothing to close, and
            // the program is not opened just to be closed.
            self.event(
                "judge",
                &res.concept_id,
                "",
                &format!("nothing to {} — no {} is on screen", res.action_name, res.concept_name),
            );
            return self.finish(
                STATUS_COMPLETED,
                &format!("{}: nothing to close — no {} is on screen", ep_request(self), res.concept_name),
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
                &format!("{}: {} {} window(s) ({})", ep_request(self), verb, closed, report.join("; ")),
            );
        }
        self.finish(STATUS_COMPLETED, &format!("{}: {}", ep_request(self), report.join("; ")))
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

fn sort_close_targets(targets: &mut [Arc<Instance>], size: &str, where_: &str, screen: Rect, obs: &Observation) {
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
    if r.ep.as_ref().map(|e| !e.request.is_empty()).unwrap_or(false) {
        r.ep.as_ref().map(|e| e.request.clone()).unwrap_or_else(|| "close".to_string())
    } else {
        "close".to_string()
    }
}

impl Runner {
    /// Lists the application windows the window manager holds minimized: they
    /// run, but nothing of them is on screen except — where the desktop has
    /// one — their panel entry. `concept_id` "" or "program" means any
    /// program; `where_` names a screen region as the request does.
    pub fn minimized_windows(&self, obs: &Observation, concept_id: &str, where_: &str) -> Vec<X11Window> {
        let screen = obs_rect_size(self);
        let mut out: Vec<X11Window> = Vec::new();
        for w in x11_windows_of(obs) {
            if !w.app() || !w.minimized || w.width <= 0 || w.height <= 0 {
                continue;
            }
            if !concept_id.is_empty() && concept_id != "program" && !self.window_names_program(&w, concept_id) {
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
                if cmd.is_empty() || cmd.contains('{') || cmd.contains('}') || !e.meta_string("action").is_empty() {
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
    pub fn wait_for_program_window(&mut self, ctx: &Ctx, concept_id: &str, timeout: Duration) -> bool {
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
        self.x11_program_windows(obs, concept_id).into_iter().filter(|w| !w.minimized).collect()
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
                &format!("wmctrl -i -a 0x{:x} 2>/dev/null || xdotool windowactivate {} 2>/dev/null", best.id, best.id),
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
                        &format!("{} was open but covered by {:?}: its window is brought to the front", name, cover),
                    );
                    return (true, format!("its window is brought to the front (it was covered by {:?})", cover));
                }
            }
        }
        (false, String::new())
    }

    /// Shows a minimized window again through the window manager by its id
    /// (wmctrl -a de-iconifies and activates it).
    pub fn restore_minimized_window(&mut self, ctx: &Ctx, w: &X11Window, name: &str) -> (bool, String) {
        if self.deps.actuator.is_none() || w.id == 0 {
            return (false, String::new());
        }
        self.event(
            "act",
            C_WINDOW,
            "x11.windows",
            &format!("restore the minimized {} window (id {}) through the window manager", name, w.id),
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
                            let _ = act.run_sync(ctx, &format!("xdotool windowactivate {} 2>/dev/null", w.id));
                        }
                        activated = true;
                        break;
                    }
                    restored = true;
                }
            }
            if restored {
                return (true, "its window is shown again (restored from minimized)".to_string());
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
                let via = format!("brought back through the window manager (wmctrl -i -a 0x{:x})", w.id);
                let mut where_ = String::new();
                if w.desktop >= 0 && cur >= 0 && w.desktop != cur {
                    where_ = format!(" on workspace {} (now on workspace {})", w.desktop + 1, cur + 1);
                }
                self.event("act", concept_id, "x11.windows", &format!("the {} is minimized{}: {}", name, where_, via));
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
                        if concept_id.is_empty() || concept_id == "program" || self.window_names_program(&v, concept_id) {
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
            self.event("act", concept_id, "pixel.letters", &format!("click the panel entry of the minimized {}", name));
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.click(ctx, cx, cy);
            }
        } else {
            via = "Alt+Tab".to_string();
            self.event("act", concept_id, "", &format!("no panel entry names the minimized {}: switch windows with Alt+Tab", name));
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
                if concept_id.is_empty() || concept_id == "program" || self.window_names_program(&w, concept_id) {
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
    pub fn program_instances(&self, ctx: &Ctx, obs: &Observation, concept_id: &str, max_anchors: i32) -> Vec<Arc<Instance>> {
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
                if !w.app() || w.minimized || w.width <= 20 || w.height <= 20 || seen.contains(&w.id) {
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
        if res.concept_id == "desktop" || res.concept_id == "display" || res.concept_id == C_WINDOW {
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
    pub fn constraint_blocking_window(&self, action_id: &str, obs: &Observation, t: &Instance) -> (Option<SemanticElement>, String) {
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
    pub fn constraint_blocking_x11_window(&self, action_id: &str, w: &X11Window) -> (Option<SemanticElement>, String) {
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
    pub fn remaining_windows(&mut self, ctx: &Ctx, obs: &Observation, res: &Resolution, program_id: &str, where_: &str) -> i32 {
        self.remaining_windows_for(ctx, obs, res, program_id, where_, "act.close", &[])
    }

    pub fn remaining_windows_for(
        &mut self,
        ctx: &Ctx,
        obs: &Observation,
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
                    if self.constraint_blocking_x11_window(action_id, &w).0.is_some() {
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
                if self.constraint_blocking_x11_window(action_id, &w).0.is_some() {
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
                &format!("close the window {:?} (id {}) through the window manager", w.title, w.id),
            );
            let cmd = format!("wmctrl -i -c 0x{:x} 2>/dev/null || xdotool windowclose {}", w.id, w.id);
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
                left = x11_windows_of(&obs).into_iter().filter(|w| w.app() && ids.contains(&w.id)).collect();
            }
            None => left = ws.to_vec(),
        }
        (ids.len() as i32 - left.len() as i32, left)
    }

    /// Reconciles the pixel window targets with the window manager's list:
    /// splits a pixel target that spans several of the window manager's
    /// windows into those windows, and adds windows the pixels did not find.
    pub fn reconcile_with_x11(&self, targets: Vec<Arc<Instance>>, obs: &Observation, res: &Resolution, program_id: &str) -> Vec<Arc<Instance>> {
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
        let mut band = Rect::new(rct.x0, rct.y0, rct.x1, rct.y1.min(rct.y0 + 30)).intersection(&screen);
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
        self.event("act", C_WINDOW, "x11.windows", &format!("close the window (id {}) through the window manager", id));
        let cmd = format!("wmctrl -i -c 0x{:x} 2>/dev/null || xdotool windowclose {}", id, id);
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
        self.event("act", C_WINDOW, "x11.windows", &format!("minimize the window (id {}) through the window manager", id));
        let cmd = format!("xdotool windowminimize {} 2>/dev/null || wmctrl -i -r 0x{:x} -b add,hidden", id, id);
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
    pub fn realize_kind(&self, kind: &str) -> String {
        let g = self.s.graph();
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
                if req.is_empty() || req == "none" || (!de.is_empty() && req == de) || self.on_screen(&req) {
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
            &Resolution { concept_id: act_on.to_string(), act_on: act_on.to_string(), action_id: "act.install".into(), concept_name: res.concept_name.clone(), ..Default::default() },
            &Plan { command: true, ..Default::default() },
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
            self.s.memory().record_event("plan", act_on, &res.concept_name, &msg, 0);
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
    pub fn any_command_installed(&self, concept_id: &str) -> bool {
        let cmds = self.commands_for(
            &Resolution { concept_id: concept_id.to_string(), act_on: concept_id.to_string(), action_id: "act.open".into(), ..Default::default() },
            &Plan { command: true, ..Default::default() },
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
                !cmd.is_empty() && !self.command_delegates(concept_id, cmd) && command_works_cached(&command_binary(cmd))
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
        let name = res.params.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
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
                self.s.memory().set_fact(&fact_key, "program", serde_json::json!(cmd), 1.0, "probe", Duration::from_secs(120));
            } else {
                self.s.memory().set_fact(&fact_key, "program", Value::Bool(false), 1.0, "probe", Duration::from_secs(120));
            }
        }
        if !installed {
            let msg = format!("{:?} is not installed on this computer (checked PATH and desktop applications)", name);
            self.event("judge", "program", "env.installed", &msg);
            return self.fail(ctx, &msg);
        }
        self.event("plan", "program", "env.installed", &format!("found {:?} installed ({}): launching", name, cmd));
        if self.deps.actuator.is_none() {
            return self.fail(ctx, &format!("found {:?} ({}) but no actuator is available", name, cmd));
        }
        self.before = self.windows_before();
        self.s.memory().record_action("program", &name, &format!("launch {}", cmd));
        if let Some(act) = self.deps.actuator.clone() {
            if let Err(err) = act.run(ctx, &cmd) {
                return self.fail(ctx, &format!("could not launch {:?} ({}): {}", name, cmd, err));
            }
        }
        // Confirm a new window appears (best-effort short wait).
        let exp = Arc::new(ExpectationState { concept_id: C_WINDOW.into(), concept_name: format!("{} window", name), min_ms: 250, max_ms: 4000, ..Default::default() });
        if let Some(ep) = self.ep.as_mut() {
            ep.expectations = vec![exp.clone()];
        }
        let inst = Arc::new(Instance { concept_id: "program".into(), concept_name: name.clone(), ..Default::default() });
        if self.verify(ctx, res, &[exp], &inst, Utc::now()) {
            self.s.memory().set_fact("last.opened", "program", serde_json::json!(name), 0.95, "action", Duration::ZERO);
            return self.finish(STATUS_COMPLETED, &format!("launched {} ({})", name, cmd));
        }
        self.fail(ctx, &format!("started {} ({}), but no window appeared within 4s", name, cmd))
    }

    /// Performs a fast, bounded local filesystem search without invoking an
    /// LLM or hanging on virtual filesystems.
    pub fn find_in_filesystem(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let query = res.params.get("query").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        if query.is_empty() {
            return self.fail(ctx, "no file or pattern name was given to search for");
        }
        let raw_path = res.params.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let root = expand_path(raw_path);
        self.event("plan", &res.concept_id, "env.fs-find", &format!("searching for {:?} under {}", query, root));
        self.subtask(2, &format!("Search {} for {:?}", root, query), true, None);
        let search_start = Instant::now();
        let low_query = query.to_lowercase();
        let is_glob = query.contains('*') || query.contains('?') || query.contains('[');
        let skip_dirs: HashSet<&str> = ["/proc", "/sys", "/dev", "/run", "/snap"].into_iter().collect();
        let skip_names: HashSet<&str> = [".git", "node_modules", ".cache", "__pycache__"].into_iter().collect();
        let root_depth = path_depth(&root);
        let max_depth = if root == "/" { 6 } else { 8 };
        const MAX_MATCHES: usize = 20;
        let mut matches: Vec<String> = Vec::new();
        let mut stack: Vec<(PathBuf, i32)> = vec![(PathBuf::from(&root), 0)];
        let mut visited = 0usize;
        while let Some((dir, depth)) = stack.pop() {
            if ctx.is_done() || search_start.elapsed() > Duration::from_secs(5) || matches.len() >= MAX_MATCHES {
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
                if ctx.is_done() || search_start.elapsed() > Duration::from_secs(5) || matches.len() >= MAX_MATCHES {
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
        self.s.memory().set_fact("last.found.query", &res.concept_id, serde_json::json!(query), 1.0, "probe", Duration::from_secs(300));
        self.s.memory().set_fact("last.found", &res.concept_id, serde_json::json!(matches), 1.0, "probe", Duration::from_secs(300));
        if matches.is_empty() {
            let msg = format!("no files matching {:?} found in {} ({}ms)", query, root, dur_ms);
            self.event_nums("met", &res.concept_id, "env.fs-find", &msg, &[0, 5000, dur_ms]);
            self.s.memory().record_event("goal-met", &res.concept_id, &res.concept_name, &msg, dur_ms);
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
        self.event_nums("met", &res.concept_id, "env.fs-find", &msg, &[0, 5000, dur_ms]);
        self.s.memory().record_event("goal-met", &res.concept_id, &res.concept_name, &msg, dur_ms);
        self.finish(STATUS_COMPLETED, &msg)
    }

    /// Brings the window of the program a request names ("switch to the
    /// terminal window") to the front: the window manager is asked to
    /// activate it, and the window manager's own list is read to confirm the
    /// window is the active one.
    pub fn switch_to_window(&mut self, ctx: &Ctx, res: &Resolution, act_on: &str) -> anyhow::Result<()> {
        let obs = match self.observe(ctx, true) {
            Some(o) => o,
            None => return self.cancel(ctx),
        };
        let mut cands: Vec<X11Window> = Vec::new();
        for w in self.x11_program_windows(&obs, act_on) {
            if w.width > 60 && w.height > 40 {
                cands.push(w);
            }
        }
        if cands.is_empty() && (act_on == C_WINDOW || act_on == "desktop" || act_on == "display" || act_on.is_empty()) {
            for w in x11_windows_of(&obs) {
                if w.app() && w.width > 60 && w.height > 40 {
                    cands.push(w);
                }
            }
        }
        if cands.is_empty() {
            return self.fail(ctx, &format!("no window of the {} is on screen to switch to", res.concept_name));
        }
        // The frontmost window of the program (highest stacking rank).
        cands.sort_by(|a, b| tag_rank(b.stack_rank).cmp(&tag_rank(a.stack_rank)));
        let w = cands[0].clone();
        self.event("act", act_on, "", &format!("switch to the {} window ({:?}): the window manager activates it", res.concept_name, w.title));
        self.subtask(3, &format!("Switch to the {} window", res.concept_name), true, None);
        if self.deps.actuator.is_none() {
            return self.fail(ctx, "no way to switch windows here");
        }
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.run_sync(
                ctx,
                &format!("wmctrl -i -a 0x{:x} 2>/dev/null || xdotool windowactivate {} 2>/dev/null", w.id, w.id),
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
            return self.fail(ctx, &format!("the {} window could not be made the active window", res.concept_name));
        }
        self.finish(STATUS_COMPLETED, &format!("switched to the {} window ({})", res.concept_name, w.title))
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
        let same = |id: &str| matches!(id, "" | "workspace" | "desktop" | "display" | "window" | "background") || id == C_WINDOW;
        if !same(&res.act_on) {
            return res.act_on.clone();
        }
        if !same(&res.concept_id) {
            return res.concept_id.clone();
        }
        if let Some(id) = window_concept_in_text(self.s.graph(), text) {
            if !id.is_empty() {
                return id;
            }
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
    pub fn move_window_to_workspace(&mut self, ctx: &Ctx, prog: &str, target: i32, n: i32) -> (String, bool) {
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
        let mut add = |wins: &mut Vec<MoveTarget>, seen: &mut HashSet<u32>, id: u32, title: &str| {
            if id == 0 || !seen.insert(id) {
                return;
            }
            wins.push(MoveTarget { id, title: title.to_string() });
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
            for c in x11_window_desktops(&th_config::display()) {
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
                &format!("no window of {} on the desktop to move to workspace {}", prog, target + 1),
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
                &format!("move the window {:?} (id {}) to workspace {} of {} through the window manager", w.title, w.id, target + 1, n),
            );
            let cmd = format!("wmctrl -i -r 0x{:x} -t {} 2>/dev/null || xdotool set_desktop_for_window {} {}", w.id, target, w.id, target);
            let res = match (&raw, &actuator) {
                (Some(r), _) => r.run_sync(ctx, &cmd),
                (None, Some(a)) => a.run_sync(ctx, &cmd),
                _ => Ok(()),
            };
            if let Err(err) = res {
                self.event("judge", "workspace", "", &format!("the window manager could not move the window: {}", err));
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
                &format!("{} of {} window(s) did not reach workspace {} of {}", left.len(), wins.len(), target + 1, n),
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
            return (format!("moved the window {:?} to workspace {} of {}", wins[0].title, target + 1, n), true);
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
        (format!("moved the {} windows ({}) to workspace {} of {}", wins.len(), titles.join(", "), target + 1, n), true)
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
                            &format!("the switcher shades cell {} as the current workspace now", target + 1),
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
    pub fn panel_clock_on_panel(&mut self, ctx: &Ctx, obs: &Observation) -> Option<Arc<Instance>> {
        // The clock's own prober is run here: on a frame that did not change
        // the concepts are kept and their probers are not run again, and the
        // clock's text may have been unreadable on the frame that did.
        let _ = self.s.ensure_evidence(ctx, obs, "de.panel-clock", 0);
        let mut panels: Vec<Rect> = Vec::new();
        for pn in obs.evidence(C_PANEL) {
            let pr = pn.rect.clamp(obs.w, obs.h);
            if pr.w() < 200.max(obs.w / 2) || pr.h() < 14 || pr.h() > obs.h / 6 || strip_in_window(obs, pr) {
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
            if on_panel(&inst) && best.as_ref().map(|b| inst.posterior > b.posterior).unwrap_or(true) {
                best = Some(inst);
            }
        }
        best
    }
}

pub fn x11_titles(ws: &[X11Window]) -> String {
    ws.iter().map(|w| format!("{:?}", w.title)).collect::<Vec<_>>().join(", ")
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
        Some(a) if a.prober_id == "x11.windows" => a.details.get("minimized").and_then(|v| v.as_bool()).unwrap_or(false),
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
        Some(a) if a.prober_id == "x11.windows" => a.details.get("id").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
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
    let t = w.r#type.to_lowercase();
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
    let t = w.r#type.to_lowercase();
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
    let mut base = Path::new(&exe).file_name().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
    if let Some(stripped) = base.strip_suffix(".wrapper") {
        base = stripped.to_string();
    }
    Path::new(&format!("/snap/bin/{}", base)).exists()
}

/// Finds an executable on PATH (Go's `exec.LookPath`).
pub fn which(name: &str) -> Option<String> {
    if name.contains('/') {
        let p = Path::new(name);
        return if p.is_file() { Some(name.to_string()) } else { None };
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

/// `command_works` with the short cache: the planner asks about the same
/// commands many times in one pass, and each answer starts a process.
pub fn command_works_cached(name: &str) -> bool {
    let key = name.split_whitespace().next().unwrap_or("").to_string();
    {
        let cache = command_works_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, good)) = cache.get(&key) {
            if at.elapsed() < COMMAND_WORKS_TTL {
                return *good;
            }
        }
    }
    let good = command_works(name);
    command_works_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(key, (Instant::now(), good));
    good
}

/// Drops the cached answers: an install just changed what the computer has.
pub fn forget_command_works() {
    command_works_cache().lock().unwrap_or_else(|e| e.into_inner()).clear();
    find_app_cache().lock().unwrap_or_else(|e| e.into_inner()).clear();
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

/// The desktop-entry directories `find_installed_app` scans.
fn xdg_app_dirs() -> Vec<String> {
    let mut dirs = vec!["/usr/share/applications".to_string(), "/usr/local/share/applications".to_string()];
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
    find_app_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(key, (Instant::now(), cmd.clone(), ok));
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
        if c.is_empty() || c.contains('/') || c.chars().any(|ch| " \t\n;&|$`".contains(ch)) || !seen.insert(c.clone()) {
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
            if base == low || entry_name.to_lowercase() == low || base.ends_with(&format!(".{}", low)) {
                // Strip %u/%f/%F field codes and verify binary exists.
                let clean: Vec<&str> = exec_line.split_whitespace().filter(|f| !f.starts_with('%')).collect();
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
pub fn filter_snap_stub_installs(ways: &[String], pkg: &str, is_stub: fn(&str) -> bool) -> (Vec<String>, Vec<String>) {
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
    if let Ok(out) = std::process::Command::new("apt-cache").arg("show").arg(pkg).output() {
        if out.status.success() && !out.stdout.is_empty() {
            return apt_show_is_snap_stub(&String::from_utf8_lossy(&out.stdout));
        }
    }
    // The package name may be provided by a snap wrapper under another name:
    // the candidate policy names that package.
    match std::process::Command::new("apt-cache").arg("policy").arg(pkg).output() {
        Ok(pol) if pol.status.success() && !pol.stdout.is_empty() => {
            String::from_utf8_lossy(&pol.stdout).to_lowercase().contains("snap")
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
                if line.contains("snap") && (line.contains("install") || line.contains("transitional")) {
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
        "in the background", "in background", "behind the scenes", "without a terminal", "no terminal",
        "without showing", "without opening", "silently", "no windows", "no gui", "headless",
        "directly", "as fast as possible", "efficiently", "without any ui",
        "maximally effective", "maximally effectively", "most effective", "most effectively",
        "as effectively as possible", "as efficiently as possible", "most efficient", "most efficiently",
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
pub fn read_terminal_said(obs: Option<&Observation>, r: Rect) -> String {
    let obs = match obs {
        Some(o) => o,
        None => return String::new(),
    };
    let r = r.clamp(obs.w, obs.h);
    if r.w() < 40 || r.h() < 20 {
        return String::new();
    }
    let px = Pixels::new(Arc::new(obs.clone()), "desktop.output");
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
    dir.join(format!("{}{}-{}", prefix, pid, seq)).to_string_lossy().into_owned()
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
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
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
        "command not found", "no such file or directory", "permission denied", "cannot ", "can't open",
        "is a directory", "not a directory", "syntax error", "invalid option", "unrecognized option",
        "operation not permitted", "read-only file system", "no space left", "segmentation fault",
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
        "unable to locate package", "no installation candidate", "has no installation candidate",
        "cannot locate", "not available, but is referred to", "could not resolve", "no match for argument",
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
    for w in ["except", "other than", "apart from", "but not", "but the ", "excluding", "leave the ", "leaving the ", "keeping the "] {
        if low.contains(w) {
            return true;
        }
    }
    false
}

/// Reports whether a button read on a window's header band is the right-most
/// button there: no other window button was seen to its right.
pub fn rightmost_header_button(s: &Space, obs: &Observation, band: Rect, btn: Rect) -> bool {
    if btn.is_empty() {
        return false;
    }
    for b in s.new_evaluator(obs).evaluate(&Ctx::background(), "desktop.window-button", 12) {
        if !b.identified || b.rect.is_empty() {
            continue;
        }
        if b.rect.x0 >= btn.x1 - 2 && b.rect.x1 <= btn.x1 + 120 && band.pad(6).contains_rect(&b.rect) {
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
                Some(o) => w.stack_rank > o.stack_rank || (w.stack_rank == o.stack_rank && o.id == id && w.id != id),
            };
            if better {
                owner = Some(w.clone());
            }
        }
    }
    owner.map(|o| o.id != id).unwrap_or(false)
}

/// Reports whether a program is a small utility (a calculator): one whose
/// windows are not to be kept open by habit.
pub fn small_utility_program(g: &Graph, id: &str) -> bool {
    for kind in ["utilities", "utility", "calculator", "accessories"] {
        if g.is_a(id, kind) {
            return true;
        }
    }
    false
}

/// Keeps a window opened by a request that asks for it (not a helper window).
pub fn keep_opened_window(request: &str) -> bool {
    let low = request.to_lowercase();
    for w in ["open", "launch", "start", "run"] {
        if low.contains(w) {
            return true;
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
    rec(&pattern.chars().collect::<Vec<_>>(), &text.chars().collect::<Vec<_>>())
}

/// The number of path components of a path (its depth under /).
fn path_depth(p: &str) -> i32 {
    Path::new(p).components().filter(|c| matches!(c, std::path::Component::Normal(_))).count() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_matching_short_names_are_whole_words() {
        assert!(name_matches_window("firefox", "mozilla firefox"));
        assert!(name_matches_window("vi", "vi notes.txt"));
        assert!(!name_matches_window("vi", "vivaldi"), "a short name must not match inside a word");
        assert!(!name_matches_window("", "x"));
        assert!(name_matches_window("gimp", "gimp-2.10"));
    }

    #[test]
    fn popup_windows_and_requests() {
        let w = X11Window { r#type: "popup".into(), width: 200, height: 150, title: "Calendar".into(), ..Default::default() };
        assert!(popup_like_window(&w));
        let w = X11Window { r#type: "normal".into(), width: 900, height: 600, title: "Terminal".into(), ..Default::default() };
        assert!(!popup_like_window(&w));
        let res = Resolution { concept_id: "desktop.popup".into(), ..Default::default() };
        assert!(popup_only_request("close the clock popup", Some(&res)));
        let res2 = Resolution { concept_id: "desktop.menu".into(), ..Default::default() };
        assert!(!popup_only_request("close the menu", Some(&res2)));
        assert!(popup_only_request("close the calendar", Some(&res2)));
    }

    #[test]
    fn junk_lines_and_shell_errors() {
        assert!(junk_text_line("--"));
        assert!(junk_text_line("|."));
        assert!(!junk_text_line("hello world"));
        assert_eq!(shell_error_in("ls: cannot access 'x': No such file or directory").is_empty(), false);
        assert_eq!(shell_error_in("all good"), "");
        assert!(looks_like_missing_index("E: Unable to locate package firefox"));
        assert!(!looks_like_missing_index("No space left on device"));
    }

    #[test]
    fn in_screen_region_layout() {
        let screen = Rect::new(0, 0, 1920, 1080);
        assert!(in_screen_region(Rect::new(10, 10, 100, 100), "top-left", screen));
        assert!(!in_screen_region(Rect::new(10, 10, 100, 100), "bottom-right", screen));
        assert!(in_screen_region(Rect::new(1800, 900, 1900, 1000), "bottom-right", screen));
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
        assert!(install_command_for_package("sudo {installer} install -y {name}"));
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
        let ways = vec!["sudo {installer} install -y {name}".to_string(), "curl x | tar z".to_string()];
        let out = prefer_archive_installs(&ways);
        out[0] == "curl x | tar z"
    }
}
