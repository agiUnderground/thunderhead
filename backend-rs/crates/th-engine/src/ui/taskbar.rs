//! Port of `backend/internal/execution-engine/concept-space/v1/taskbar.go`.
//!
//! The taskbar's button for a window. Xfce's panel lists a button for every
//! open window, named with its title ("galculator"). Clicking it toggles the
//! window: the active window is minimized, a minimized or covered one is shown
//! and raised. "click the calculator button on the panel", "minimize the
//! calculator by clicking its taskbar button", "click it again": the button is
//! found by its label on a panel (never the applications button or the
//! switcher beside it), clicked, and the window's state read back from the
//! window manager.

use crate::*;
use chrono::Utc;
use regex::Regex;
use std::sync::LazyLock;
use std::time::Duration;

static RE_TASKBAR_MENTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(task ?bar|task button|taskbar (?:button|item)|window button|panel button|(?:button|entry|item) on the panel|(?:button|entry|item) in the panel|(?:button|entry|item) in the taskbar|(?:button|entry|item) on the taskbar|on the panel|in the panel|in the taskbar|on the taskbar)\b").expect("taskbar mention regex")
});

static RE_TASKBAR_PRONOUN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:please\s+)?(?:click|press|hit|push|toggle)\s+(?:it|that|the button|its button|the panel button|its panel button|the taskbar button|its taskbar button)\s*(?:again|once more)?\s*[?.!]*$").expect("taskbar pronoun regex")
});

static RE_DATE_OR_TIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\d{1,4}[-/.]\d{1,2}[-/.]\d{1,4}$|^\d{1,2}:\d{2}$").expect("clock regex")
});

/// Reads a request about a program's taskbar button into the program and
/// whether the taskbar is what the request names; the program is the one the
/// request names, or — for "click it again" — the one the previous request was
/// about (which named the panel itself).
///
/// Go: `taskbarButtonRequest` (returns `(string, bool)`).
pub fn taskbar_button_request(g: &Graph, request: &str, previous: &str) -> Option<String> {
    let low = request.trim().to_lowercase();
    if low.is_empty() {
        return None;
    }
    let mentions = RE_TASKBAR_MENTION.is_match(&low);
    let prev_low = previous.to_lowercase();
    if !mentions {
        // "click it again" after "click the calculator button on the panel".
        if !(RE_TASKBAR_PRONOUN.is_match(&low) && RE_TASKBAR_MENTION.is_match(&prev_low)) {
            return None;
        }
    }
    let text = if RE_TASKBAR_PRONOUN.is_match(&low) { previous } else { request };
    let tokens = tokenize(text);
    let vocab = vocabulary(g);
    let progs = programs_in_text(g, &tokens, &vocab);
    // The panel and the taskbar are not programs; a program named elsewhere in
    // the sentence ("click the panel button of the calculator") counts.
    let first = progs.first()?;
    Some(first.id.clone())
}

impl Runner {
    /// Does a request about a program's taskbar button: the window's state is
    /// read, the button on the panel is clicked, and the new state is what the
    /// click means there (the active window minimized, a minimized one shown).
    /// `handled` is false when the request is not one.
    ///
    /// Go: `taskbarButtonStep` (returns `(bool, error)`).
    pub fn taskbar_button_step(&mut self, ctx: &Ctx, res: &Resolution, _act_on: &str) -> (bool, anyhow::Result<()>) {
        if self.deps.actuator.is_none() {
            return (false, Ok(()));
        }
        match res.action_id.as_str() {
            "act.click" | "act.minimize" | "act.restore" | "act.maximize" | "act.press" | "act.focus"
            | "act.switch-window" | "act.show" | "act.key" => {}
            _ => return (false, Ok(())),
        }
        let Some(pid) = taskbar_button_request(self.s.graph(), &self.deps.request, &self.deps.previous) else {
            return (false, Ok(()));
        };
        let mut name = short_name(&pid);
        if let Some(c) = self.s.graph().get(&pid) {
            if !c.name.is_empty() {
                name = c.name.clone();
            }
        }
        let Some(obs) = self.observe(ctx, true) else {
            return (true, Err(self.cancel(ctx)));
        };
        let wins = self.x11_program_windows(&obs, &pid);
        if wins.is_empty() {
            let e = self.fail(
                ctx,
                &format!("no {} window is open: there is no button for it on the panel", name),
            );
            return (true, Err(e));
        }
        let mut win = wins[0].clone();
        for w in &wins {
            if w.active {
                win = w.clone();
                break;
            }
        }
        let (btn, how) = self.taskbar_button_for(&obs, &win, &name);
        if btn.is_empty() {
            let e = self.fail(
                ctx,
                &format!("the {}'s button could not be found on the panel ({})", name, how),
            );
            return (true, Err(e));
        }
        let was_minimized = win.minimized;
        // Minimizing through the button only minimizes the active window: a
        // window that is not active is raised first, as a person would see it.
        if res.action_id == "act.minimize" && !win.minimized && !win.active {
            if let Some(raw) = self.raw.clone() {
                self.event(
                    "act",
                    &pid,
                    "x11.windows",
                    &format!(
                        "the {} window is raised first: a taskbar click minimizes only the active window",
                        name
                    ),
                );
                let _ = raw.run_sync(ctx, &format!("wmctrl -i -a {}", win.id));
                sleep_ctx(ctx, Duration::from_millis(400));
            }
        }
        let (cx, cy) = btn.center();
        self.event(
            "act",
            "desktop.taskbar-button",
            "pixel.panel-items",
            &format!(
                "click the {}'s button on the panel at ({},{}): {}",
                name,
                cx,
                cy,
                rect_s(btn)
            ),
        );
        let Some(act) = self.deps.actuator.clone() else {
            return (true, Ok(()));
        };
        if let Err(err) = act.click(ctx, cx, cy) {
            let e = self.fail(ctx, &format!("the {}'s panel button could not be clicked: {}", name, err));
            return (true, Err(e));
        }
        // Verify from the window manager: the window's state changed as the
        // click means (minimized ↔ shown and active).
        let deadline = Utc::now() + chrono::Duration::seconds(3);
        let mut after: Vec<X11Window> = Vec::new();
        while Utc::now() < deadline {
            sleep_ctx(ctx, Duration::from_millis(200));
            let Some(o) = self.observe(ctx, false) else {
                break;
            };
            after = self.x11_program_windows(&o, &pid);
            if !after.is_empty() {
                let mut a = after[0].clone();
                for w in &after {
                    if w.id == win.id {
                        a = w.clone();
                    }
                }
                if a.minimized != was_minimized
                    || (was_minimized && a.active)
                    || (!was_minimized && res.action_id == "act.minimize" && a.minimized)
                {
                    break;
                }
            }
        }
        let msg;
        if after.is_empty() {
            msg = format!("clicked the {}'s button on the panel", name);
        } else {
            let mut a = after[0].clone();
            for w in &after {
                if w.id == win.id {
                    a = w.clone();
                }
            }
            msg = if a.minimized && !was_minimized {
                format!("clicked the {}'s button on the panel: the window is minimized now", name)
            } else if !a.minimized && was_minimized {
                format!("clicked the {}'s button on the panel: the window is shown again", name)
            } else if a.active && !win.active {
                format!("clicked the {}'s button on the panel: the window is in front now", name)
            } else if !a.active && win.active && !a.minimized {
                format!("clicked the {}'s button on the panel: the window is no longer in front", name)
            } else {
                format!("clicked the {}'s button on the panel", name)
            };
        }
        self.event_nums("met", "desktop.taskbar-button", "x11.windows", &msg, &[80, 2000, 0]);
        self.s
            .memory()
            .record_event("goal-met", "desktop.taskbar-button", "taskbar button", &msg, 0);
        let out = format!("{}: {}", ep_request(self), msg);
        (true, self.finish(STATUS_COMPLETED, &out))
    }

    /// Finds the taskbar button of a window on a panel: the panel item holding
    /// a label that reads as the window's title (or the program's name) — never
    /// the applications button, the workspace switcher, the clock or the tray.
    /// `how` says what was looked for.
    ///
    /// Go: `taskbarButtonFor`.
    pub fn taskbar_button_for(&self, obs: &Observation, win: &X11Window, name: &str) -> (Rect, String) {
        let title = win.title.trim().to_lowercase();
        let want = [title.clone(), name.to_lowercase()];
        let label_matches = |text: &str| -> bool {
            let t = text.trim().to_lowercase();
            if t.is_empty() {
                return false;
            }
            for w in &want {
                if w.is_empty() {
                    continue;
                }
                if t == *w || t.starts_with(w.as_str()) || w.starts_with(t.as_str()) || t.contains(w.as_str()) {
                    return true;
                }
            }
            false
        };
        // What is not a task button on a panel.
        let excluded = self.non_taskbar_panel_rects(obs);
        let overlap = |a: Rect| -> bool {
            for e in &excluded {
                if a.intersection(e).area() * 10 >= a.area() * 4 {
                    return true;
                }
            }
            false
        };
        // The labels read on the panel: the one that names the window is on
        // its button; the button is the panel item containing it.
        let mut best = Rect::default();
        let mut best_score = 0.0f64;
        for l in obs.evidence("desktop.label") {
            let t = l.detail_string("text");
            if !label_matches(&t) {
                continue;
            }
            for b in obs.evidence(C_PANEL_BUTTON) {
                if b.conf < 0.5 || !b.rect.contains_rect(&l.rect) || b.rect.w() < 40 || overlap(b.rect) {
                    continue;
                }
                let mut score = b.conf;
                if t == title {
                    score += 0.2;
                }
                if score > best_score {
                    best = b.rect;
                    best_score = score;
                }
            }
        }
        if !best.is_empty() {
            return (best, format!("the panel button labelled {:?}", title));
        }
        // The label was read but the panel item around it was not proposed:
        // the taskbar button is the panel's height around the label (a click on
        // the label is a click on its button), not touching the excluded items.
        for l in obs.evidence("desktop.label") {
            if !label_matches(&l.detail_string("text")) {
                continue;
            }
            for pn in obs.evidence("desktop.panel") {
                if pn.conf < 0.5 || !pn.rect.contains_rect(&l.rect) {
                    continue;
                }
                let btn = Rect::new(
                    pn.rect.x0.max(l.rect.x0 - 8),
                    pn.rect.y0,
                    pn.rect.x1.min(l.rect.x1 + 28),
                    pn.rect.y1,
                );
                if overlap(btn) {
                    continue;
                }
                return (btn, format!("the panel's item labelled {:?}", title));
            }
        }
        // The label the reader did not read: a wide panel item next to the
        // applications button whose content is text-like (a title), not an icon.
        for b in obs.evidence(C_PANEL_BUTTON) {
            if b.conf < 0.5 || b.rect.w() < 60 || overlap(b.rect) {
                continue;
            }
            if let Some(w) = b.details.get("contentW").and_then(|v| v.as_f64()) {
                if w > 0.0 && w < b.rect.w() as f64 * 0.5 {
                    continue; // an icon-sized content: a launcher, not a titled button
                }
            }
            if best.is_empty() || b.rect.x0 < best.x0 {
                best = b.rect;
            }
        }
        if !best.is_empty() {
            return (
                best,
                "the first wide panel item after the applications button (its label was not read)".to_string(),
            );
        }
        (Rect::default(), "no panel item names the window".to_string())
    }

    /// Lists the panel parts that are never a window's taskbar button: the
    /// applications button, the workspace switcher and its cells, the clock,
    /// the tray, launchers and the panel itself.
    ///
    /// Go: `nonTaskbarPanelRects`.
    pub fn non_taskbar_panel_rects(&self, obs: &Observation) -> Vec<Rect> {
        let mut out: Vec<Rect> = Vec::new();
        for cid in [
            C_APPLICATIONS_BUTTON,
            "de.workspace-switcher",
            "workspace",
            "de.panel-clock",
            "desktop.system-tray",
            "desktop.launcher",
            "desktop.panel",
        ] {
            for e in obs.evidence(cid) {
                if cid == "desktop.panel" {
                    continue; // the panel contains everything; it does not exclude
                }
                out.push(e.rect);
            }
        }
        // The clock's text and the switcher's cells, read as labels.
        for l in obs.evidence("desktop.label") {
            let t = l.detail_string("text").to_lowercase();
            if t.is_empty() || t.chars().count() > 40 {
                continue;
            }
            if RE_DATE_OR_TIME.is_match(&t) || t == "applications" {
                out.push(l.rect.pad(20));
            }
        }
        out
    }
}

/// A rect as Go's `%v` prints it (`{x0 y0 x1 y1}`).
fn rect_s(r: Rect) -> String {
    format!("{{{} {} {} {}}}", r.x0, r.y0, r.x1, r.y1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// A request about a program's taskbar button names the program and the
    /// taskbar; "click it again" means the panel button of the program the
    /// previous request named, but only when that request was about the panel.
    ///
    /// Go: `TestTaskbarButtonRequest` (r3ah_fixes_test.go).
    #[test]
    fn taskbar_button_request_cases() {
        let g = seed_graph();
        for (text, want) in [
            ("click the calculator button on the panel", "app.calculator"),
            ("minimize the calculator by clicking its taskbar button", "app.calculator"),
            ("click the terminal's button in the taskbar", "desktop.terminal"),
            ("press the firefox button on the panel", "app.firefox"),
        ] {
            assert_eq!(
                taskbar_button_request(&g, text, "").as_deref(),
                Some(want),
                "taskbarButtonRequest({text:?})"
            );
        }
        assert_eq!(
            taskbar_button_request(&g, "click it again", "click the calculator button on the panel").as_deref(),
            Some("app.calculator")
        );
        for prev in ["open the calculator", "calculate 5 + 5"] {
            assert_eq!(taskbar_button_request(&g, "click it again", prev), None, "after {prev:?}");
        }
        for text in ["open the calculator", "close the calculator", "click the calculator window", "show the panel"] {
            assert_eq!(taskbar_button_request(&g, text, ""), None, "taskbarButtonRequest({text:?})");
        }
    }

    fn panel_obs() -> Arc<Observation> {
        let obs = Observation::new_shared(0, None, None);
        let add = |cid: &str, r: Rect, conf: f64, text: &str| {
            let mut e = Evidence::new(cid, "pixel.panel-items", conf, r);
            if !text.is_empty() {
                e.set_detail("text", text);
            }
            obs.add(e);
        };
        add(C_APPLICATIONS_BUTTON, Rect::new(0, 0, 111, 27), 0.9, "");
        add(C_PANEL_BUTTON, Rect::new(0, 0, 111, 27), 0.9, "");
        add(C_PANEL_BUTTON, Rect::new(113, 0, 310, 27), 0.8, "");
        add("desktop.label", Rect::new(120, 4, 200, 22), 0.9, "galculator");
        add("de.workspace-switcher", Rect::new(1612, 0, 1802, 27), 0.92, "");
        add(C_PANEL_BUTTON, Rect::new(1612, 0, 1802, 27), 0.65, "");
        obs
    }

    fn test_space() -> Arc<Space> {
        Space::new_space(None, "", Config::default()).expect("seeded space")
    }

    /// The taskbar button of a window is the panel item holding its title,
    /// never the applications button beside it or the switcher at the other
    /// end.
    ///
    /// Go: `TestTaskbarButtonForFindsTheTitledItem` (r3ah_fixes_test.go).
    #[test]
    fn taskbar_button_for_finds_the_titled_item() {
        let s = test_space();
        let obs = panel_obs();
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "click the calculator button on the panel".into(),
            ..Default::default()
        });
        let win = X11Window { title: "galculator".into(), class: "Galculator".into(), ..Default::default() };
        let (btn, how) = r.taskbar_button_for(&obs, &win, "calculator");
        assert_eq!(
            btn,
            Rect::new(113, 0, 310, 27),
            "taskbarButtonFor = {} ({how}); want the item labelled galculator",
            fmt_rect(btn)
        );
        // Nothing names the window: no button is guessed at the applications
        // button.
        let obs2 = Observation::new_shared(0, None, None);
        obs2.add(Evidence::new(C_APPLICATIONS_BUTTON, "pixel.panel-items", 0.9, Rect::new(0, 0, 111, 27)));
        obs2.add(Evidence::new(C_PANEL_BUTTON, "pixel.panel-items", 0.9, Rect::new(0, 0, 111, 27)));
        let win2 = X11Window { title: "galculator".into(), ..Default::default() };
        let (btn, _) = r.taskbar_button_for(&obs2, &win2, "calculator");
        assert!(
            btn.is_empty() || btn.x0 >= 111,
            "an untitled panel: the applications button {} was taken for the window's button",
            fmt_rect(btn)
        );
    }

    /// The label alone also names the button: the panel's height around the
    /// label, never reaching into the applications button.
    ///
    /// Go: `TestTaskbarButtonFromTheLabelAlone` (r3ah_fixes_test.go).
    #[test]
    fn taskbar_button_from_the_label_alone() {
        let s = test_space();
        let obs = Observation::new_shared(0, None, None);
        obs.add(Evidence::new("desktop.panel", "pixel.panel", 0.9, Rect::new(0, 0, 1920, 27)));
        obs.add(Evidence::new(C_APPLICATIONS_BUTTON, "pixel.panel-items", 0.9, Rect::new(0, 0, 111, 27)));
        let mut label = Evidence::new("desktop.label", "pixel.text", 0.9, Rect::new(120, 4, 200, 22));
        label.set_detail("text", "galculator");
        obs.add(label);
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "click the calculator button on the panel".into(),
            ..Default::default()
        });
        let win = X11Window { title: "galculator".into(), class: "Galculator".into(), ..Default::default() };
        let (btn, how) = r.taskbar_button_for(&obs, &win, "calculator");
        let (cx, cy) = btn.center();
        assert!(
            !btn.is_empty() && cy == 13 && (113..=300).contains(&cx),
            "taskbarButtonFor from the label alone = {} ({how})",
            fmt_rect(btn)
        );
        assert!(btn.x0 >= 111, "the button {} reaches into the applications button", fmt_rect(btn));
    }
}
