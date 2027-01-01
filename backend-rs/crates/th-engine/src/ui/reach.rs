//! Port of `backend/internal/execution-engine/concept-space/v1/reach.go`.
//!
//! Reaching what is not on screen. Nothing here knows any concept: the runner
//! asks the graph where a thing comes from (what expects it after which
//! action), which commands do a thing (and how likely each is here), and how a
//! window is carried — the graph holds the knowledge.

use crate::*;
use rand::Rng;
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

/// The marker error of a placement that would leave the window where it is
/// (Go's `errAlreadyThere`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlreadyThere;

impl fmt::Display for AlreadyThere {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "already there")
    }
}

impl std::error::Error for AlreadyThere {}

/// Reports whether an error is (or wraps) Go's `errAlreadyThere`.
pub fn is_already_there(e: &anyhow::Error) -> bool {
    e.downcast_ref::<AlreadyThere>().is_some()
}

fn already_there() -> anyhow::Error {
    anyhow::Error::new(AlreadyThere)
}

impl Runner {
    /// Lists the windows identified on the latest frame.
    ///
    /// Go: `windowsBefore`.
    pub fn windows_before(&self) -> Vec<Arc<Instance>> {
        let Some(obs) = self.s.latest_frame() else {
            return Vec::new();
        };
        let ev = self.s.new_evaluator(&obs);
        ev.evaluate(&Ctx::background(), C_WINDOW, 16)
            .into_iter()
            .filter(|inst| inst.identified)
            .collect()
    }

    /// Reports whether a rect is one of the windows identified before the
    /// action.
    ///
    /// Go: `existedBefore`.
    pub fn existed_before(&self, rect: Rect) -> bool {
        // The same thing: a menu that opened inside a window that was already
        // there is new, so only a real overlap of the two counts.
        for b in &self.before {
            if b.rect.iou(&rect) >= 0.5 {
                return true;
            }
        }
        false
    }

    /// Reports whether a concept can be acted on now: it is on screen, or it is
    /// the desktop or the display, which always are.
    ///
    /// Go: `available`.
    pub fn available(&self, id: &str) -> bool {
        id == "desktop" || id == "display" || self.on_screen(id)
    }

    /// Brings on screen what a way needs but cannot find. The graph says what
    /// expects that thing after which action on what: the applications button
    /// expects the applications menu after a click, the desktop expects its run
    /// dialog after a key. The expecting thing, when it is on screen, is acted
    /// on through its own way, and the expectation is verified like any other.
    /// It reports whether the thing now exists.
    ///
    /// Go: `produce`.
    pub fn produce(&mut self, ctx: &Ctx, res: &Resolution, plan: &Plan) -> bool {
        let need = plan.target.clone();
        if need.is_empty() || ctx.is_done() {
            return false;
        }
        if self.identified_now(&need) {
            return true; // it is on screen already (a menu left open, a dialog)
        }
        self.produced.insert(need.clone(), true);
        let g = Arc::clone(self.s.graph());
        // What produces it: the thing itself, and what holds it directly as a
        // part (a menu holds its entries). An expectation of a *kind* of it (a
        // launcher expects "a window" after a click) does not produce this
        // particular thing and is not followed.
        let mut sources: Vec<String> = vec![need.clone()];
        for e in g.in_(&need, REL_HAS_PART) {
            sources.push(e.from.clone());
        }
        struct Source {
            from: String,
            action: String,
            edge: Arc<Edge>,
        }
        let mut cands: Vec<Source> = Vec::new();
        for cid in uniq_strings(sources) {
            for e in g.in_(&cid, REL_EXPECT) {
                if !self.available(&e.from) || e.from == need {
                    continue;
                }
                for a in e.meta_strings("after") {
                    cands.push(Source {
                        from: e.from.clone(),
                        action: a,
                        edge: e.clone(),
                    });
                }
            }
        }
        cands.sort_by(|a, b| {
            self.s
                .edge_prob(&b.edge)
                .partial_cmp(&self.s.edge_prob(&a.edge))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        if cands.is_empty() {
            self.event(
                "reach",
                &need,
                "",
                &format!(
                    "{} is not on screen, and nothing on screen is known to produce it",
                    short_name(&need)
                ),
            );
        }
        for c in &cands {
            if ctx.is_done() {
                return false;
            }
            let mut way: Option<Plan> = None;
            for p in self.s.plans(&c.action, &c.from) {
                if p.primitive == "act.wait" || (p.command && self.commands_for(res, &p).is_empty())
                {
                    continue;
                }
                way = Some(p);
                break;
            }
            let Some(mut way) = way else {
                self.event(
                    "reach",
                    &need,
                    "",
                    &format!(
                        "{} would produce the {}, but no way to {} it is known",
                        short_name(&c.from),
                        short_name(&need),
                        short_name(&c.action)
                    ),
                );
                continue;
            };
            let key = c.edge.meta_string("key");
            if !key.is_empty() {
                if !matches!(way.params.get("key"), Some(Value::String(_))) {
                    way.params.insert("key".into(), Value::String(key));
                }
            }
            let mut name = short_name(&c.from);
            if let Some(concept) = self.s.graph().get(&c.from) {
                if !concept.name.is_empty() {
                    name = concept.name.clone();
                }
            }
            let mut what = short_name(&need);
            if let Some(concept) = self.s.graph().get(&need) {
                if !concept.name.is_empty() {
                    what = concept.name.clone();
                }
            }
            let desc = self.describe_plan(&way);
            self.event(
                "reach",
                &need,
                "",
                &format!(
                    "{} is not on screen; the {} produces it: {}",
                    what, name, desc
                ),
            );
            self.subtask(
                2,
                &format!("No {} on screen: {} to get it", what, desc),
                true,
                None,
            );
            let Some(inst) = self.recognize(ctx, &c.from) else {
                self.event(
                    "reach",
                    &c.from,
                    "",
                    &format!("the {} is not on screen either", name),
                );
                continue;
            };
            let syn = Resolution {
                concept_id: c.from.clone(),
                concept_name: name.clone(),
                action_id: c.action.clone(),
                action_name: c.action.clone(),
                act_on: c.from.clone(),
                by: "graph".into(),
                confidence: self.s.edge_prob(&c.edge),
                reason: format!("to get {}", what),
                ..Default::default()
            };
            let (ok, att) = self.act_and_verify(ctx, &syn, &way, &inst, 0);
            if ok {
                self.event("reach", &need, "", &format!("{} now on screen", what));
                return true;
            }
            self.event(
                "reach",
                &c.from,
                "",
                &format!("did not get the {}: {}", what, att.note),
            );
        }
        false
    }

    /// Opens the submenu of the open menu that shows the target: the graph says
    /// what shows it (every settings page is shown by "Settings", the category
    /// of the applications menu); when that thing's name is an entry of the
    /// open menu, the entry is clicked and its submenu appears — the way a
    /// person reads a menu: category first, then the page.
    ///
    /// Go: `openCategory`.
    pub fn open_category(&mut self, ctx: &Ctx, res: &Resolution) -> bool {
        let Some(obs) = self.s.latest_frame() else {
            return false;
        };
        if self.deps.actuator.is_none() || !self.on_screen(C_MENU) {
            return false;
        }
        let mut menus: Vec<Rect> = Vec::new();
        for m in obs.evidence(C_MENU) {
            if m.conf >= 0.5 {
                menus.push(m.rect);
            }
        }
        if menus.is_empty() {
            return false;
        }
        let mut names: Vec<String> = Vec::new();
        for e in self.s.graph().in_(&res.concept_id, REL_SHOWS) {
            if let Some(c) = self.s.graph().get(&e.from) {
                if !c.name.is_empty() {
                    names.push(c.name.clone());
                }
            }
        }
        for alias in [
            "settings",
            "preferences",
            "system",
            "accessories",
            "administration",
        ] {
            names.push(alias.to_string());
        }
        for l in obs.evidence("desktop.label") {
            let t = l.detail_string("text").to_lowercase();
            if t.is_empty() {
                continue;
            }
            let mut in_menu = false;
            for m in &menus {
                if m.contains_point((l.rect.x0 + l.rect.x1) / 2, (l.rect.y0 + l.rect.y1) / 2) {
                    in_menu = true;
                    break;
                }
            }
            if !in_menu {
                continue;
            }
            for n in &names {
                let nn = n.to_lowercase();
                if nn.chars().count() < 4 || t.chars().count() < 3 {
                    continue;
                }
                let prefix_fuzzy = t.chars().count() >= 4
                    && nn.starts_with(&t.chars().take(t.chars().count() - 1).collect::<String>());
                if t != nn && !(t.starts_with(&nn) || nn.starts_with(&t)) && !prefix_fuzzy {
                    continue; // the letter reader may drop or add a letter; a shared prefix of most of the word is enough
                }
                if self.category_tried.get(&l.rect).copied().unwrap_or(false) {
                    continue;
                }
                self.category_tried.insert(l.rect, true);
                let (cx, cy) = l.rect.center();
                self.event(
                    "reach",
                    &res.concept_id,
                    "",
                    &format!(
                        "the {} shows it: open that category of the menu (click the entry at {})",
                        n,
                        fmt_rect(l.rect)
                    ),
                );
                self.subtask(
                    2,
                    &format!("Open the {} category of the menu", n),
                    true,
                    None,
                );
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.move_to(ctx, cx, cy);
                    sleep_ctx(ctx, Duration::from_millis(200));
                    let _ = act.click(ctx, cx, cy);
                }
                sleep_ctx(ctx, Duration::from_millis(500));
                let _ = self.observe(ctx, true);
                return true;
            }
        }
        false
    }

    /// Reports whether any instance of a concept is identified on the latest
    /// frame.
    ///
    /// Go: `identifiedNow`.
    pub fn identified_now(&self, concept_id: &str) -> bool {
        let Some(obs) = self.s.latest_frame() else {
            return false;
        };
        let max_anchors = self.s.config().max_anchors;
        self.s
            .new_evaluator(&obs)
            .evaluate(&Ctx::background(), concept_id, max_anchors)
            .into_iter()
            .any(|inst| inst.identified)
    }

    /// Closes a menu or dialog a way opened and left open, through the graph's
    /// own way of closing it (a key), before the next way is tried.
    ///
    /// Go: `closeAfter`.
    pub fn close_after(&mut self, ctx: &Ctx, plan: &Plan) {
        let t = plan.target.clone();
        if t.is_empty() || ctx.is_done() {
            return;
        }
        if !self.s.graph().is_a(&t, C_MENU)
            && !self.s.graph().is_a(&t, "desktop.dialog")
            && t != C_MENU
        {
            return;
        }
        if !self.on_screen(&t)
            || (t != C_MENU
                && !self.s.graph().is_a(&t, C_MENU)
                && !self.s.graph().is_a(&t, "desktop.dialog"))
        {
            return;
        }
        // What the pixels took for a menu may be an application's window (the
        // Application Finder: a search field over a list): Escape would close
        // the window, not a menu. A "menu" that is a window the window manager
        // lists is left alone.
        if t == C_MENU {
            if let Some(obs) = self.s.latest_frame() {
                let on_screen: Vec<Arc<Instance>> = self
                    .ep
                    .as_ref()
                    .map(|e| e.on_screen.clone())
                    .unwrap_or_default();
                for inst in &on_screen {
                    if inst.identified && inst.concept_id == C_MENU {
                        for w in x11_windows_of(&obs) {
                            if w.app() && !w.override_redirect && w.rect().iou(&inst.rect) >= 0.5 {
                                self.event(
                                    "reach",
                                    C_MENU,
                                    "",
                                    &format!(
                                        "the menu at {} is the window {:?} the window manager lists: not closed with Escape",
                                        fmt_rect(inst.rect),
                                        w.title
                                    ),
                                );
                                return;
                            }
                        }
                    }
                }
            }
        }
        for p in self.s.plans("act.close", &t) {
            if p.primitive != "act.key" {
                continue;
            }
            let mut key = match p.params.get("key") {
                Some(Value::String(s)) => s.clone(),
                _ => String::new(),
            };
            let mut mods: Vec<String> = Vec::new();
            if let Some((k, m)) = normalize_key(&key) {
                key = k;
                mods = m;
            }
            if key.is_empty() {
                continue;
            }
            let cname = self.concept_name(&t);
            self.record_action(&t, &cname, &format!("close {}: {}", cname, key));
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.tap_key(ctx, &key, Some(&mods));
            }
            sleep_ctx(ctx, Duration::from_millis(400));
            self.failed.clear();
            return;
        }
    }

    /// Returns the detected desktop environment (from the graph, working
    /// memory, on-screen env prober, or standard XDG environment variables).
    ///
    /// Go: `activeDE`.
    pub fn active_de(&self) -> String {
        let de = self.s.graph().de().to_lowercase();
        if !de.is_empty() {
            return de;
        }
        if let Some(f) = self.s.memory().get_fact("env.de") {
            if let Some(s) = f.value.as_str() {
                if !s.is_empty() {
                    return s.to_lowercase();
                }
            }
        }
        for env_var in [
            "XDG_CURRENT_DESKTOP",
            "DESKTOP_SESSION",
            "XDG_SESSION_DESKTOP",
        ] {
            let v = std::env::var(env_var).unwrap_or_default().to_lowercase();
            if v.contains("kde") || v.contains("plasma") {
                return "kde".to_string();
            }
            if v.contains("xfce") {
                return "xfce".to_string();
            }
            if v.contains("gnome") {
                return "gnome".to_string();
            }
            if v.contains("mate") {
                return "mate".to_string();
            }
            if v.contains("cinnamon") {
                return "cinnamon".to_string();
            }
        }
        String::new()
    }

    /// The commands that do the target's action, the way's own command text
    /// filled in: the target's (and action's) `done-by` edges, prioritized by
    /// whether the command's binary is actually installed on this machine and
    /// whether it matches the active desktop environment.
    ///
    /// Go: `commandsFor`.
    pub fn commands_for(&mut self, res: &Resolution, plan: &Plan) -> Vec<String> {
        if !plan.command {
            return Vec::new();
        }
        let mut target = res.act_on.clone();
        if res.action_id == "act.set" {
            target = res.concept_id.clone();
        }
        let de = self.active_de();
        struct Cand {
            cmd: String,
            p: f64,
            installed: bool,
            install: bool,  // installs the program with a package manager: last resort
            de_match: i32,  // 2 = matches active DE, 1 = generic, 0 = other DE
            named: bool,    // the request names this very command ("open thunar")
            delegate: bool, // hands off to the desktop's default; not the program itself
            skip: bool,
            why: String,
        }
        let mut cands: Vec<Cand> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut sources: Vec<String> = vec![target.clone()];
        sources.extend(self.s.graph().lineage(&target));
        if !res.action_id.is_empty() {
            sources.push(res.action_id.clone());
        }
        for cid in &sources {
            let from_kind = cid != &target;
            for e in self.s.graph().out(cid, REL_DONE_BY) {
                let cmd = e.meta_string("cmd");
                if cmd.is_empty() || seen.contains(&cmd) {
                    continue;
                }
                let names_cmd = self.names_cmd(res, &cmd);
                // A kind's own command starts the kind's program, not this one:
                // a web browser's "exo-open --launch WebBrowser" opens whatever
                // browser the desktop has, which is not Firefox. A command
                // inherited from a kind is kept only when it is a template
                // ({name}, {installer} …) or names this program.
                if from_kind
                    && self.s.graph().is_a(&target, "program")
                    && !cmd.contains('{')
                    && !self.names_program_cmd(&target, &cmd)
                {
                    continue;
                }
                // If an edge is scoped to a specific action (e.g. act.update vs
                // act.upgrade), only use it for that action.
                let ea = e.meta_string("action");
                if !ea.is_empty() && !res.action_id.is_empty() && ea != res.action_id {
                    continue;
                }
                seen.insert(cmd.clone());
                let mut c = Cand {
                    cmd: cmd.clone(),
                    p: self.s.edge_prob(&e),
                    installed: false,
                    install: false,
                    de_match: 1,
                    named: names_cmd,
                    delegate: e.meta_bool("delegate"),
                    skip: false,
                    why: String::new(),
                };
                let req = e.meta_string("requires").to_lowercase();
                if !req.is_empty() && req != "none" {
                    if !de.is_empty() && req == de {
                        c.de_match = 2;
                    } else if req.starts_with("distro.") {
                        // A distribution-family command (Ubuntu's chromium is a
                        // snap stub, Fedora's is a package…): used only on that
                        // family (Ubuntu is a Debian-family distribution, so a
                        // distro.debian way applies there too). An unknown
                        // distribution does not skip it.
                        let fam = host_distro_family();
                        if fam.is_empty() || fam == req || self.s.graph().is_a(&fam, &req) {
                            c.de_match = 2;
                        } else {
                            c.de_match = 0;
                            c.skip = true;
                            c.why = req.clone();
                        }
                    } else if self.on_screen(&req) {
                        c.de_match = 2;
                    } else if !de.is_empty()
                        && (req == "xfce"
                            || req == "kde"
                            || req == "gnome"
                            || req == "mate"
                            || req == "cinnamon")
                    {
                        c.de_match = 0;
                        c.skip = true;
                        c.why = req.clone();
                    } else {
                        c.de_match = 0;
                    }
                }
                // Check whether the command's primary executable is installed
                // locally.
                let first = command_binary(&cmd);
                c.install = cmd.contains("{installer}");
                if first.starts_with("{name}") {
                    // "{name}" is the program's own name as a command: installed
                    // only when that command is (an uninstalled program's own
                    // name looked like a template that "is installed", which
                    // made the installer count as unnecessary).
                    let mut name = String::new();
                    if let Some(cc) = self.s.graph().get(&target) {
                        name = cc.name.to_lowercase();
                        if name.contains(' ') {
                            name = short_name(&cc.id).to_lowercase();
                        }
                    }
                    c.installed = !name.is_empty() && command_works_cached(&name);
                } else if first.starts_with('{') {
                    c.installed = true; // template resolved later by fillCommand ({installer}, {downloader}, …)
                } else if !first.is_empty() {
                    // A command that exists but cannot run (a snap stub for a
                    // program that needs snapd) is not the program installed.
                    c.installed = command_works_cached(&first);
                }
                cands.push(c);
            }
        }
        cands.sort_by(|a, b| {
            b.named
                .cmp(&a.named)
                .then_with(|| b.installed.cmp(&a.installed))
                .then_with(|| a.delegate.cmp(&b.delegate))
                .then_with(|| b.de_match.cmp(&a.de_match))
                .then_with(|| b.p.partial_cmp(&a.p).unwrap_or(std::cmp::Ordering::Equal))
        });
        // Check if at least one non-skipped command is installed locally; if
        // so, drop uninstalled commands so we never waste seconds on missing
        // binaries.
        let any_installed = cands.iter().any(|c| !c.skip && c.installed && !c.install);
        let mut out: Vec<String> = Vec::new();
        for c in &cands {
            // Installing a program is the last resort: never while a command
            // that starts it is installed (it was tried after a mere
            // verification miss).
            if c.install && any_installed {
                self.event(
                    "plan",
                    &target,
                    "",
                    &format!("command {:?} skipped: the program is installed", c.cmd),
                );
                continue;
            }
            if c.skip {
                if let Some(concept) = self.s.graph().get(&c.why) {
                    self.event(
                        "plan",
                        &target,
                        "",
                        &format!("command {:?} skipped: for {}", c.cmd, concept.name),
                    );
                }
                continue;
            }
            if any_installed && !c.installed {
                continue;
            }
            out.push(root_browser_flags(&c.cmd));
        }
        out
    }

    /// The command that opens an address in a browser: an installed browser's
    /// own binary first (chromium, firefox, google-chrome — the programs the
    /// ways know and the engine itself installs, a Chromium snapshot in
    /// /usr/local/bin included), and only when none is installed the desktop's
    /// generic opener (xdg-open). xdg-open cannot open a browser installed from
    /// its own archive (a Chromium snapshot has no .desktop entry): on Xfce it
    /// falls back to "www-browser" and fails in a terminal window ("Failed to
    /// execute child process www-browser: No such file or directory").
    ///
    /// Go: `browserCommand`.
    pub fn browser_command(&self) -> String {
        for tool in [
            "chromium",
            "firefox",
            "google-chrome",
            "chromium-browser",
            "brave-browser",
        ] {
            if tool_available(tool) {
                return tool.to_string();
            }
        }
        if tool_available("xdg-open") {
            return "xdg-open".to_string();
        }
        String::new()
    }

    /// Substitutes what the request names into a command line: the program's
    /// own name ({name}), the color ({color}) and a flat image of it ({image}).
    ///
    /// Go: `fillCommand`.
    pub fn fill_command(&mut self, res: &Resolution, cmd: &str) -> anyhow::Result<String> {
        let mut cmd = cmd.to_string();
        // Tools are interchangeable: the knowledge says which tools can do a
        // thing, the machine says which of them it has — the first one present
        // is used, and the way is skipped when none is.
        if cmd.contains("{downloader}") {
            let tool = pick_tool(&["curl".to_string(), "wget".to_string(), "aria2c".to_string()]);
            if tool.is_empty() {
                anyhow::bail!("no download tool (curl, wget, aria2c) is installed");
            }
            cmd = cmd.replace("{downloader}", &tool);
        }
        let installing = cmd.contains("{installer}");
        if installing {
            let tool = pick_tool(&[
                "apt-get".to_string(),
                "apt".to_string(),
                "dnf".to_string(),
                "yum".to_string(),
                "pacman".to_string(),
                "zypper".to_string(),
            ]);
            if tool.is_empty() {
                anyhow::bail!("no package manager (apt, dnf, pacman, zypper) is installed");
            }
            cmd = faster_install_command(&tool, &cmd);
        }
        if cmd.contains("{browser}") {
            let tool = self.browser_command();
            if tool.is_empty() {
                anyhow::bail!("no web browser command is installed");
            }
            cmd = cmd.replace("{browser}", &root_browser_flags(&tool));
        }
        // Opening a named file or place ("open /root/shopping.txt in a text
        // editor"): the program's command gets the path as its argument
        // ("mousepad /root/shopping.txt") when the command does not name it
        // itself.
        if res.action_id == "act.open" {
            let p = str_param(&res.params, "path");
            if !p.is_empty()
                && !cmd.contains("{path}")
                && !cmd.contains("{name}")
                && !cmd.contains("{url}")
                && !cmd.contains("{domain}")
            {
                cmd = format!("{} {}", cmd.trim(), shell_quote(&expand_path(&p)));
            }
        }
        if !cmd.contains('{') {
            return Ok(cmd);
        }
        let mut target = res.act_on.clone();
        if res.action_id == "act.set" {
            target = res.concept_id.clone();
        }
        if cmd.contains("{name}") {
            // The name the request gave, else the thing's own name (a program
            // installed under its name).
            let mut name = str_param(&res.params, "name");
            if name.is_empty() {
                if let Some(c) = self.s.graph().get(&target) {
                    name = c.name.to_lowercase();
                    if name.contains(' ') {
                        name = short_name(&c.id).to_lowercase();
                    }
                }
            }
            if installing {
                // Installing: the package is named after the program's command
                // (firefox, thunar, galculator), not after its description ("web
                // browser" is not a package).
                let pkg = launch_package(self, &target);
                if !pkg.is_empty() {
                    name = pkg;
                }
            }
            if name.contains(|c: char| "\"'`$;&|<>".contains(c)) {
                anyhow::bail!("not a usable name: {:?}", name);
            }
            // If a target directory path was specified (e.g. "create dir foo in
            // /tmp"), join path and name so mkdir/touch creates it in the
            // requested place.
            let p = str_param(&res.params, "path");
            if !p.is_empty() && res.action_id == "act.create" {
                name = Path::new(&expand_path(&p))
                    .join(&name)
                    .to_string_lossy()
                    .into_owned();
            }
            // Quote names containing spaces safely for sh -c.
            if name.contains(' ') || name.contains('\t') {
                name = format!("'{}'", name.replace('\'', "'\\''"));
            }
            cmd = cmd.replace("{name}", &name);
        }
        // A website address: the domain as given and the full address (with
        // its scheme — https when none was written: a browser opens a bare
        // domain over the web).
        if cmd.contains("{url}") || cmd.contains("{domain}") {
            let mut url = str_param(&res.params, "url");
            let mut domain = str_param(&res.params, "domain");
            if url.is_empty() {
                url = domain.clone();
            }
            if domain.is_empty() {
                domain = url.clone();
            }
            let u = url.trim().to_string();
            if !u.is_empty() {
                let mut u = u;
                if !u.contains("://") {
                    // A local page or a device on the network (an IP host, a
                    // host with a port: "127.0.0.1:8001", "192.168.1.10") is
                    // served over plain HTTP: a browser would not fail it on
                    // TLS.
                    let scheme = if site_is_local_or_port(&u) {
                        "http://"
                    } else {
                        "https://"
                    };
                    u = format!("{scheme}{u}");
                }
                if u.contains(|c: char| "\"'`$;&|<> \t".contains(c)) {
                    anyhow::bail!("not a usable website address: {:?}", u);
                }
                cmd = cmd.replace("{url}", &u);
            }
            let d = domain.trim().to_string();
            if !d.is_empty() {
                if d.contains(|c: char| "\"'`$;&|<> \t/".contains(c)) {
                    anyhow::bail!("not a usable domain name: {:?}", d);
                }
                cmd = cmd.replace("{domain}", &d);
            }
        }
        if let Some(Value::String(value)) = res.params.get("value") {
            if !value.is_empty() {
                let mut hex = String::new();
                if value == "random" {
                    // A random color is picked once and remembered on the
                    // request: the command that checks a tool and the command
                    // that runs (and a retry) all use the same color.
                    hex = remembered_value_hex(res);
                    if hex.is_empty() {
                        hex = random_hex_color();
                        remember_value_hex(res, &hex);
                    }
                } else if let Some(c) = self.s.graph().get(value) {
                    hex = c.attr_string("rgb");
                }
                if !hex.is_empty() {
                    cmd = cmd.replace("{color}", &hex);
                    if cmd.contains("{image}") {
                        let path = self.color_image(&hex)?;
                        cmd = cmd.replace("{image}", &path);
                    }
                }
            }
        }
        if cmd.contains("{color}") || cmd.contains("{image}") {
            anyhow::bail!("the request names no color for the command");
        }
        Ok(cmd)
    }

    /// Writes a small image of one color, for desktops whose background is set
    /// as a picture.
    ///
    /// Go: `colorImage`.
    pub fn color_image(&self, hex: &str) -> anyhow::Result<String> {
        let dir = std::env::temp_dir().join("concept-space");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("color{}.png", hex.to_lowercase().replace('#', "")));
        if path.exists() {
            return Ok(path.to_string_lossy().into_owned());
        }
        let Some(rgbv) = parse_hex_color(hex) else {
            anyhow::bail!("not a color: {}", hex);
        };
        let img = image::RgbaImage::from_pixel(32, 32, image::Rgba([rgbv.r, rgbv.g, rgbv.b, 255]));
        img.save(&path)?;
        Ok(path.to_string_lossy().into_owned())
    }

    /// Where a window is grabbed (its header, away from its buttons) and where
    /// that point goes so the window lands where the request says: a corner, a
    /// point, or a shift.
    ///
    /// Go: `dragGeometry`.
    pub fn drag_geometry(
        &mut self,
        res: &Resolution,
        plan: &Plan,
        inst: &Instance,
    ) -> anyhow::Result<(i32, i32, i32, i32)> {
        let screen = obs_rect_size(self);
        // A window the window manager lists: its whole frame is what moves or
        // resizes, kept inside the work area — never a word or a menu line read
        // on it (a fragment whose height is not the window's).
        if let Some(obs) = self.action_observation() {
            if let Some(w) = self.x11_window_for(&obs, inst) {
                return self.window_drag_geometry(res, plan, inst, &w, screen);
            }
        }
        // A corner grab resizes: the window's bottom-right corner is dragged to
        // the requested size (width/height, or smaller), by the requested
        // amount.
        if s_param(&plan.params, "grab") == "bottom-right" {
            // "wider by 300px", "a third taller": deltas in pixels or as a
            // fraction of the window; width/height name the new size outright.
            let mut dx = 0i32; // only what was asked changes ("shorter" must not also widen)
            let mut dy = 0i32;
            if let Some(n) = res.params.get("dx").and_then(|v| v.as_i64()) {
                if n != 0 {
                    dx = n as i32;
                }
            }
            if let Some(n) = res.params.get("dy").and_then(|v| v.as_i64()) {
                if n != 0 {
                    dy = n as i32;
                }
            }
            if let Some(f) = f_param(&res.params, "fx") {
                if f != 0.0 {
                    dx = (f * inst.rect.w() as f64) as i32;
                }
            }
            if let Some(f) = f_param(&res.params, "fy") {
                if f != 0.0 {
                    dy = (f * inst.rect.h() as f64) as i32;
                }
            }
            if let Some(f) = f_param(&res.params, "toFx") {
                if f != 0.0 && dx == 0 {
                    // "a third wider": a fraction of the window
                    dx = (f * inst.rect.w() as f64) as i32;
                }
            }
            if let Some(f) = f_param(&res.params, "toFy") {
                if f != 0.0 && dy == 0 {
                    dy = (f * inst.rect.h() as f64) as i32;
                }
            }
            if dx == 0 && dy == 0 {
                dx = 160; // a plain "resize" grows a little
                dy = 120;
            }
            if let Some(w) = res.params.get("width").and_then(|v| v.as_i64()) {
                if w > 100 {
                    dx = w as i32 - inst.rect.w();
                }
            }
            if let Some(h) = res.params.get("height").and_then(|v| v.as_i64()) {
                if h > 80 {
                    dy = h as i32 - inst.rect.h();
                }
            }
            if s_param(&res.params, "direction") == "smaller" {
                dx = -120;
                dy = -90;
            }
            // Human perception: a resized window stays usable and on screen.
            dx = (200 - inst.rect.w()).max((screen.x1 - 8 - inst.rect.x1).min(dx));
            dy = (120 - inst.rect.h()).max((screen.y1 - 8 - inst.rect.y1).min(dy));
            // The frame's outer edge is the resize handle; a few pixels
            // further in is the body.
            let gx = inst.rect.x1 - 2;
            let gy = inst.rect.y1 - 2;
            return Ok((
                gx,
                gy,
                (screen.x1 - 4).min(gx + dx),
                (screen.y1 - 4).min(gy + dy),
            ));
        }
        let mut extent = inst.rect;
        if let Some(rr) = &self.recog_ref {
            extent = self.s.extent_on(&Ctx::background(), Some(rr), inst);
        }
        let mut header = Rect::new(
            extent.x0,
            extent.y0,
            extent.x1,
            extent.y0 + 12.max(extent.h() / 10),
        );
        if let Some(rr) = &self.recog_ref {
            if let Some(h) = self.s.find_inside(
                &Ctx::background(),
                Some(rr),
                "desktop.window-header",
                extent.pad(4),
            ) {
                header = h.rect;
            }
        }
        // Not on a button: the first of a few points along the header that lies
        // in no identified window button.
        let mut buttons: Vec<Rect> = Vec::new();
        if let Some(rr) = &self.recog_ref {
            for b in
                self.s
                    .new_evaluator(rr)
                    .evaluate(&Ctx::background(), "desktop.window-button", 12)
            {
                if b.identified && header.pad(6).contains_rect(&b.rect) {
                    buttons.push(b.rect.pad(6));
                }
            }
        }
        let (_, mut gy) = header.center();
        let mut gx = header.x0;
        for fx in [0.15f64, 0.3, 0.45, 0.6, 0.75] {
            let x = header.x0 + (fx * header.w() as f64) as i32;
            let mut free = true;
            for b in &buttons {
                if b.contains_point(x, gy) {
                    free = false;
                    break;
                }
            }
            if free {
                gx = x;
                break;
            }
        }
        if buttons_cover_all(&buttons, header) {
            let (cx, cy) = header.center();
            gx = cx;
            gy = cy;
        }
        let (tx, ty) = self.drag_origin_target(res, plan, inst, screen, gx, gy)?;
        Ok((gx, gy, tx, ty))
    }
}

impl Runner {
    /// Where the pointer that grabbed the header goes: the second half of Go's
    /// `dragGeometry` — the window's corner lands on the requested place and
    /// the drag ends at the grab point shifted by the same amount.
    fn drag_origin_target(
        &self,
        res: &Resolution,
        plan: &Plan,
        inst: &Instance,
        screen: Rect,
        gx: i32,
        gy: i32,
    ) -> anyhow::Result<(i32, i32)> {
        // Where the window's corner goes.
        let mut origin_x = inst.rect.x0;
        let mut origin_y = inst.rect.y0;
        // The way's own parameters come first (a plan edge's meta: the seeded
        // `act.center → act.drag` way says `corner: center`); the request
        // names the corner and the pixel offsets only where the way does not,
        // and overrides the fractions.
        let mut params: HashMap<String, Value> = plan.params.clone();
        if let Some(Value::String(v)) = res.params.get("corner") {
            if !v.is_empty() && !params.contains_key("corner") {
                params.insert("corner".into(), Value::String(v.clone()));
            }
        }
        for k in ["toX", "toY", "dx", "dy"] {
            if let Some(v) = res.params.get(k) {
                if v.as_i64().is_some() && !params.contains_key(k) {
                    params.insert(k.to_string(), v.clone());
                }
            }
        }
        for k in ["fx", "fy", "toFx", "toFy"] {
            if let Some(v) = res.params.get(k) {
                if v.as_f64().is_some() {
                    params.insert(k.to_string(), v.clone());
                }
            }
        }
        let margin = 16;
        let mut top_margin = margin;
        if let Some(rr) = &self.recog_ref {
            for pn in rr.evidence("desktop.panel") {
                if pn.rect.y0 <= 8 && pn.rect.y1 < screen.h() / 4 && pn.rect.y1 + 6 > top_margin {
                    top_margin = pn.rect.y1 + 6;
                }
            }
        }
        match s_param(&params, "corner").as_str() {
            "top-left" => {
                origin_x = margin;
                origin_y = top_margin;
            }
            "top-right" => {
                origin_x = margin.max(screen.x1 - inst.rect.w() - margin);
                origin_y = top_margin;
            }
            "bottom-left" => {
                origin_x = margin;
                origin_y = top_margin.max(screen.y1 - inst.rect.h() - margin);
            }
            "bottom-right" => {
                origin_x = margin.max(screen.x1 - inst.rect.w() - margin);
                origin_y = top_margin.max(screen.y1 - inst.rect.h() - margin);
            }
            "center" | "middle" => {
                origin_x = (screen.w() - inst.rect.w()) / 2;
                origin_y = top_margin.max((screen.h() - inst.rect.h()) / 2);
            }
            "top-center" => {
                origin_x = (screen.w() - inst.rect.w()) / 2;
                origin_y = top_margin;
            }
            "bottom-center" => {
                origin_x = (screen.w() - inst.rect.w()) / 2;
                origin_y = top_margin.max(screen.y1 - inst.rect.h() - margin);
            }
            "left-center" => {
                origin_x = margin;
                origin_y = top_margin.max((screen.h() - inst.rect.h()) / 2);
            }
            "right-center" => {
                origin_x = margin.max(screen.x1 - inst.rect.w() - margin);
                origin_y = top_margin.max((screen.h() - inst.rect.h()) / 2);
            }
            _ => {}
        }
        let (x, y) = (int_param(&params, "toX"), int_param(&params, "toY"));
        if x != 0 && y != 0 {
            origin_x = x;
            origin_y = y;
        }
        let (dx, dy) = (int_param(&params, "dx"), int_param(&params, "dy"));
        if dx != 0 || dy != 0 {
            origin_x = inst.rect.x0 + dx;
            origin_y = inst.rect.y0 + dy;
        }
        // Fractions of the screen: "by a third" moves, "to the left third"
        // places.
        if let Some(f) = f_param(&params, "fx") {
            if f != 0.0 {
                origin_x = inst.rect.x0 + (f * screen.w() as f64) as i32;
            }
        }
        if let Some(f) = f_param(&params, "fy") {
            if f != 0.0 {
                origin_y = inst.rect.y0 + (f * screen.h() as f64) as i32;
            }
        }
        if let Some(f) = f_param(&params, "toFx") {
            if f != 0.0 {
                if f < 0.0 {
                    origin_x = (-f * screen.w() as f64) as i32;
                } else {
                    origin_x = ((1.0 - f) * screen.w() as f64) as i32 - inst.rect.w();
                }
            }
        }
        if let Some(f) = f_param(&params, "toFy") {
            if f != 0.0 {
                if f < 0.0 {
                    origin_y = (-f * screen.h() as f64) as i32;
                } else {
                    origin_y = ((1.0 - f) * screen.h() as f64) as i32 - inst.rect.h();
                }
            }
        }
        // Human perception: a moved window stays whole on the screen and under
        // the panel, as a person would leave it — unless the request says
        // otherwise.
        if !explicitly_offscreen(res) {
            if inst.rect.w() <= screen.w() - 2 * margin {
                origin_x = margin.max((screen.x1 - inst.rect.w() - margin).min(origin_x));
            } else {
                origin_x = 0.max((screen.x1 - inst.rect.w()).min(origin_x));
            }
            if inst.rect.h() <= screen.h() - top_margin - margin {
                origin_y = top_margin.max((screen.y1 - inst.rect.h() - margin).min(origin_y));
            } else {
                origin_y = 0.max((screen.y1 - inst.rect.h()).min(origin_y));
            }
        }
        if origin_x == inst.rect.x0 && origin_y == inst.rect.y0 {
            return Err(already_there());
        }
        let tx = 8.max((screen.x1 - 8).min(gx + (origin_x - inst.rect.x0)));
        let ty = top_margin.max((screen.y1 - 8).min(gy + (origin_y - inst.rect.y0)));
        Ok((tx, ty))
    }

    /// Where the pointer grabs a window's frame and where that point goes for
    /// the window to land at the requested place/size: the whole frame has to
    /// be at the requested place, kept inside the work area (the screen minus
    /// panels), not a fragment of it.
    ///
    /// Go: `windowDragGeometry`.
    pub fn window_drag_geometry(
        &mut self,
        res: &Resolution,
        plan: &Plan,
        _inst: &Instance,
        w: &X11Window,
        screen: Rect,
    ) -> anyhow::Result<(i32, i32, i32, i32)> {
        let obs = self.action_observation();
        let mut work = match &obs {
            Some(o) => desktop_work_area(o),
            None => Rect::default(),
        };
        if work.is_empty() {
            work = screen;
        }
        let cur = w.rect();
        let placed = match &obs {
            Some(o) => place_target_free(res, plan, cur, work, o, w.id),
            None => place_target(res, plan, cur, work),
        };
        let target = match placed {
            Err(e) if is_already_there(&e) => return Err(already_there()),
            Err(e) => return Err(e),
            Ok(t) => t,
        };
        let resize =
            res.action_id == "act.resize" || s_param(&plan.params, "grab") == "bottom-right";
        let (gx, gy, mut tx, mut ty) = if resize {
            let (gx, gy) = (cur.x1 - 2, cur.y1 - 2);
            (
                gx,
                gy,
                gx + (target.w() - cur.w()),
                gy + (target.h() - cur.h()),
            )
        } else {
            let (gx, gy) = self.header_grab_point(obs.as_ref(), cur);
            (gx, gy, gx + (target.x0 - cur.x0), gy + (target.y0 - cur.y0))
        };
        tx = 4.max((screen.x1 - 4).min(tx));
        ty = 4.max((screen.y1 - 4).min(ty));
        Ok((gx, gy, tx, ty))
    }

    /// A point on the window's header away from its buttons (the first of a few
    /// points along the header that lies on no button).
    ///
    /// Go: `headerGrabPoint`.
    pub fn header_grab_point(&self, obs: Option<&Arc<Observation>>, win: Rect) -> (i32, i32) {
        let mut header = Rect::new(
            win.x0,
            win.y0,
            win.x1,
            win.y0 + 34.min(12.max(win.h() / 10)),
        );
        if let Some(obs) = obs {
            if let Some(h) = self.s.find_inside(
                &Ctx::background(),
                Some(obs),
                "desktop.window-header",
                win.pad(6),
            ) {
                if h.rect.w() >= win.w() * 60 / 100 && h.rect.h() <= 60.max(win.h() / 2) {
                    header = h.rect;
                }
            }
        }
        let (_, gy) = header.center();
        let mut buttons: Vec<Rect> = Vec::new();
        if let Some(obs) = obs {
            for b in
                self.s
                    .new_evaluator(obs)
                    .evaluate(&Ctx::background(), "desktop.window-button", 12)
            {
                if b.identified && header.pad(6).contains_rect(&b.rect) {
                    buttons.push(b.rect.pad(6));
                }
            }
        }
        let mut gx = header.x0;
        for fx in [0.15f64, 0.3, 0.45, 0.6, 0.75] {
            let x = header.x0 + (fx * header.w() as f64) as i32;
            let mut free = true;
            for b in &buttons {
                if b.contains_point(x, gy) {
                    free = false;
                    break;
                }
            }
            if free {
                gx = x;
                break;
            }
        }
        if buttons_cover_all(&buttons, header) {
            return header.center();
        }
        (gx, gy)
    }

    /// Where the window should be after the drag.
    ///
    /// Go: `dragExpectation` (may return nil).
    pub fn drag_expectation(
        &mut self,
        res: &Resolution,
        plan: &Plan,
        inst: &Instance,
    ) -> Option<Arc<ExpectationState>> {
        let obs = self.action_observation();
        let screen = obs_rect_size(self);
        let mut work = match &obs {
            Some(o) => desktop_work_area(o),
            None => Rect::default(),
        };
        if work.is_empty() {
            work = screen;
        }
        // A window the window manager lists is judged by its whole frame: where
        // the request put it, whole inside the work area (when the window
        // manager's minimum size kept it larger than asked, the size it reached
        // is what is expected, and it is said plainly).
        if let Some(o) = &obs {
            if let Some(w) = self.x11_window_for(o, inst) {
                let mut target = match place_target_free(res, plan, w.rect(), work, o, w.id) {
                    Err(e) if is_already_there(&e) => w.rect(),
                    Err(_) => return None,
                    Ok(t) => t,
                };
                let mut clamped = false;
                if let Some(g) = &self.last_geom {
                    if g.id == w.id && g.clamped {
                        target = g.actual;
                        clamped = true;
                    }
                }
                let resize = res.action_id == "act.resize"
                    || s_param(&plan.params, "grab") == "bottom-right";
                let relation = if resize { "resized" } else { "at-rect" };
                let mut name = inst.concept_name.clone();
                if name.is_empty() {
                    name = "window".to_string();
                }
                if clamped {
                    if let Some(g) = &self.last_geom {
                        if !g.note.is_empty() {
                            name = format!("{} {}", name, g.note);
                        }
                    }
                }
                let match_size = resize
                    || res.action_id == "act.tile"
                    || res.action_id == "act.maximize"
                    || res.action_id == "act.center";
                return Some(Arc::new(ExpectationState {
                    concept_id: C_WINDOW.to_string(),
                    concept_name: name,
                    relation: relation.to_string(),
                    rect: target,
                    window_id: w.id,
                    match_size,
                    inside_work: !explicitly_offscreen(res),
                    min_ms: 200,
                    max_ms: 3500,
                    ..Default::default()
                }));
            }
        }
        let Ok((gx, gy, tx, ty)) = self.drag_geometry(res, plan, inst) else {
            return None;
        };
        let mut expected = inst.rect;
        if plan.goal == "act.resize" {
            expected.x1 = tx + 6; // the corner landed where the drag ended
            expected.y1 = ty + 6;
        } else {
            expected.x0 += tx - gx;
            expected.y0 += ty - gy;
            expected.x1 += tx - gx;
            expected.y1 += ty - gy;
        }
        // What must be at the expected place is the thing that was dragged: a
        // window, or the icon itself ("drag the home icon to the bottom right":
        // a tooltip appearing under the pointer is not the icon moving).
        if self.s.graph().is_a(&inst.concept_id, C_WINDOW) || inst.concept_id == C_WINDOW {
            if let Some(c) = self.s.graph().get(C_WINDOW) {
                return Some(Arc::new(ExpectationState {
                    concept_id: C_WINDOW.to_string(),
                    concept_name: c.name.clone(),
                    relation: "at-rect".into(),
                    rect: expected,
                    min_ms: 200,
                    max_ms: 3500,
                    ..Default::default()
                }));
            }
            return Some(Arc::new(ExpectationState {
                concept_id: C_WINDOW.to_string(),
                concept_name: "window".into(),
                relation: "at-rect".into(),
                rect: expected,
                min_ms: 200,
                max_ms: 3500,
                ..Default::default()
            }));
        }
        Some(Arc::new(ExpectationState {
            concept_id: inst.concept_id.clone(),
            concept_name: inst.concept_name.clone(),
            relation: "at-rect".into(),
            rect: expected,
            min_ms: 300,
            max_ms: 3500,
            ..Default::default()
        }))
    }

    /// Reports whether the request names this command's program.
    ///
    /// Go: `namesCmd`.
    pub fn names_cmd(&self, res: &Resolution, cmd: &str) -> bool {
        let bin = command_binary(cmd).to_lowercase();
        if bin.is_empty() {
            return false;
        }
        for t in &res.tokens {
            let t = t.as_str();
            if t == bin
                || (bin.starts_with(t) && t.len() >= 4)
                || (t.starts_with(&bin) && bin.len() >= 4)
            {
                return true;
            }
        }
        false
    }

    /// Reports whether a command line starts a program by one of the program's
    /// own names (the binary is the program or one of its aliases).
    ///
    /// Go: `namesProgramCmd`.
    pub fn names_program_cmd(&self, concept_id: &str, cmd: &str) -> bool {
        let fields: Vec<&str> = cmd.split_whitespace().collect();
        if fields.is_empty() {
            return false;
        }
        let mut bin = fields[0].to_lowercase();
        if let Some(i) = bin.rfind('/') {
            bin = bin[i + 1..].to_string();
        }
        if bin.is_empty() {
            return false;
        }
        for n in self.program_names(concept_id) {
            if n.is_empty() {
                continue;
            }
            if bin.contains(&n) || n.contains(&bin) {
                return true;
            }
        }
        false
    }
}

/// The primary executable name from a shell command line (skipping shell
/// keywords like "for"/"if", variable assignments like "mon=$(...)", and env
/// prefixes like "DEBIAN_FRONTEND=noninteractive").
///
/// Go: `commandBinary`.
pub fn command_binary(cmd: &str) -> String {
    let keywords = [
        "for", "in", "do", "done", "if", "then", "else", "fi", "while", "case", "env", "sudo",
    ];
    // Strip $(...) subshells so inner pipelines (e.g. mon=$(xrandr | awk ...))
    // don't hide the main executable (xfconf-query).
    let mut stripped: Vec<u8> = Vec::with_capacity(cmd.len());
    let bytes = cmd.as_bytes();
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'$' && bytes[i + 1] == b'(' {
            depth += 1;
            i += 2;
            continue;
        }
        if depth > 0 {
            if bytes[i] == b'(' {
                depth += 1;
            } else if bytes[i] == b')' {
                depth -= 1;
            }
            i += 1;
            continue;
        }
        stripped.push(bytes[i]);
        i += 1;
    }
    let stripped = String::from_utf8_lossy(&stripped).into_owned();
    for stmt in stripped.split(|c| c == ';' || c == '&' || c == '|') {
        let mut in_for_list = false; // "for d in <words>": the words are values, not commands
        for f in stmt.split_whitespace() {
            match f {
                "for" | "while" | "until" => {
                    in_for_list = true;
                    continue;
                }
                "do" => {
                    in_for_list = false;
                    continue;
                }
                _ => {}
            }
            if in_for_list || keywords.contains(&f) {
                continue;
            }
            if f.starts_with('{') {
                return f.to_string();
            }
            if f.contains('=') || f.starts_with('$') || f.starts_with('-') || f.len() == 1 {
                continue;
            }
            return f.trim_matches(|c: char| "\"'()`".contains(c)).to_string();
        }
    }
    String::new()
}

static RUNNING_AS_ROOT: LazyLock<bool> = LazyLock::new(|| {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                l.strip_prefix("Uid:")
                    .and_then(|rest| rest.split_whitespace().next().map(|u| u == "0"))
            })
        })
        .unwrap_or(false)
});

/// Test seam for [`running_as_root`] (Go's `runningAsRoot` package variable,
/// which the tests replace).
static RUNNING_AS_ROOT_OVERRIDE: Mutex<Option<fn() -> bool>> = Mutex::new(None);

/// Replaces what [`running_as_root`] reports (`None` restores the real check).
pub fn set_running_as_root(f: Option<fn() -> bool>) {
    *RUNNING_AS_ROOT_OVERRIDE
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = f;
}

/// Whether the engine runs as root (a container): a Chromium-based browser
/// refuses to start as root without --no-sandbox.
///
/// Go: `runningAsRoot`.
fn running_as_root() -> bool {
    if let Some(f) = *RUNNING_AS_ROOT_OVERRIDE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
    {
        return f();
    }
    *RUNNING_AS_ROOT
}

/// Reports whether a command launches a Chromium/Chrome browser (by the binary
/// it runs, whatever its arguments).
///
/// Go: `chromiumFamily`.
pub fn chromium_family(cmd: &str) -> bool {
    let bin = command_binary(cmd);
    let base = Path::new(&bin)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    matches!(
        base.as_str(),
        "chromium"
            | "chromium-browser"
            | "google-chrome"
            | "google-chrome-stable"
            | "brave-browser"
    )
}

/// Adds what a Chromium-family browser needs to open straight into a usable
/// window on a fresh profile: without --no-first-run a new profile shows the
/// full-screen "Start Chromium" welcome screen — no tab strip, no address bar,
/// the page's own button the only way on — so no site can be opened and no tab
/// counted until someone clicks it. Any user, root or not.
///
/// Go: `browserLaunchFlags`.
pub fn browser_launch_flags(cmd: &str) -> String {
    if cmd.contains("--no-first-run") || !chromium_family(cmd) {
        return cmd.to_string();
    }
    format!("{cmd} --no-first-run")
}

/// Adds --no-sandbox to a Chromium/Chrome launch command when running as root:
/// without it the browser exits at once ("Running as root without --no-sandbox
/// is not supported") and no window can open. --test-type keeps the browser
/// from showing its "unsupported command-line flag" warning bar for it. A
/// normal (non-root) session launches the browser with only the fresh-profile
/// flags (`browserLaunchFlags`).
///
/// Go: `rootBrowserFlags`.
pub fn root_browser_flags(cmd: &str) -> String {
    let cmd = browser_launch_flags(cmd);
    if !running_as_root() || cmd.contains("--no-sandbox") {
        return cmd;
    }
    if chromium_family(&cmd) {
        if cmd.contains("--test-type") {
            return format!("{cmd} --no-sandbox");
        }
        return format!("{cmd} --no-sandbox --test-type");
    }
    cmd
}

/// Fills in an install command for the package manager that will run it. By
/// default a package manager pulls in every recommended package of the
/// program: on a fresh container that is two to five times as many packages as
/// the program needs — GIMP is 84 packages and ~2-3 minutes with recommends, 42
/// packages and ~1 minute without — and a program works the same without them
/// (VLC's interface and output plugins, its dependencies, stay: 119 packages
/// without the recommends, 216 with). The non-interactive front end is set for
/// apt so a package that asks a question never blocks the install; dnf and
/// zypper get their own "no weak dependencies" flags. A command that already
/// carries its choice (the release-archive ways name --no-install-recommends
/// themselves) is left as written.
///
/// Go: `fasterInstallCommand`.
pub fn faster_install_command(tool: &str, cmd: &str) -> String {
    let mut cmd = cmd.to_string();
    if cmd.contains("{installer}") {
        cmd = cmd.replace("{installer}", tool);
    }
    if !cmd.contains("install") {
        return cmd;
    }
    match tool {
        "apt-get" | "apt" => {
            if !cmd.contains("--no-install-recommends") {
                cmd = add_arg_after_verb(&cmd, "install", "--no-install-recommends");
            }
            if !cmd.contains("DEBIAN_FRONTEND=") {
                cmd = format!("DEBIAN_FRONTEND=noninteractive {cmd}");
            }
        }
        "dnf" | "yum" => {
            if !cmd.contains("install_weak_deps") {
                cmd = add_arg_after_verb(&cmd, "install", "--setopt=install_weak_deps=False");
            }
        }
        "zypper" => {
            if !cmd.contains("--no-recommends") {
                cmd = add_arg_after_verb(&cmd, "install", "--no-recommends");
            }
        }
        _ => {}
    }
    cmd
}

/// Inserts an argument right after a command word ("install" in
/// `apt-get install -y gimp`), keeping the rest of the command as written.
///
/// Go: `addArgAfterVerb`.
pub fn add_arg_after_verb(cmd: &str, verb: &str, arg: &str) -> String {
    let re = Regex::new(&format!(r"(\b{})(\s+)", regex::escape(verb))).ok();
    let Some(re) = re else {
        return cmd.to_string();
    };
    if !re.is_match(cmd) {
        return cmd.to_string();
    }
    re.replace_all(cmd, format!("${{1}} {arg}${{2}}").as_str())
        .into_owned()
}

/// Reports whether a written website address is a local page or a device on the
/// network — an IP host, "localhost" or a host with an explicit port — which is
/// served over plain HTTP.
///
/// Go: `siteIsLocalOrPort`.
pub fn site_is_local_or_port(u: &str) -> bool {
    let host = site_address_host(u);
    if host.is_empty() {
        return false;
    }
    let (h, port) = split_host_port(&host);
    if !port.is_empty() || h == "localhost" {
        return true;
    }
    is_ipv4_host(&h)
}

/// A random #rrggbb color (a color chosen for a request that asked for one,
/// "change background to random color").
///
/// Go: `randomHexColor`.
pub fn random_hex_color() -> String {
    let mut b = [0u8; 3];
    rand::rng().fill_bytes(&mut b);
    format!("#{:02x}{:02x}{:02x}", b[0], b[1], b[2])
}

/// The random colors picked per request (Go keeps them in
/// `res.Params["valueHex"]`, which a borrowed `Resolution` cannot carry here).
fn value_hex_colors() -> &'static Mutex<HashMap<String, String>> {
    static COLORS: LazyLock<Mutex<HashMap<String, String>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &COLORS
}

/// The key a request's picked random color is remembered under: the same
/// concept, action and request words get the same color on the next fill.
fn value_hex_key(res: &Resolution) -> String {
    format!("{}|{}|{}", res.concept_id, res.action_id, res.tokens.join(" "))
}

/// The random color already picked for this request ("" when none yet).
/// Go: `hex, _ = res.Params["valueHex"].(string)`.
fn remembered_value_hex(res: &Resolution) -> String {
    match value_hex_colors().lock() {
        Ok(g) => g.get(&value_hex_key(res)).cloned().unwrap_or_default(),
        Err(_) => String::new(),
    }
}

/// Remembers the random color picked for a request: the same request gets the
/// same color on its next fill (Go: `res.Params["valueHex"] = hex`).
fn remember_value_hex(res: &Resolution, hex: &str) {
    if let Ok(mut g) = value_hex_colors().lock() {
        if g.len() > 64 {
            g.clear();
        }
        g.insert(value_hex_key(res), hex.to_string());
    }
}

/// Reports whether the request asks for a window to leave the screen or be
/// partly hidden — the one case where it should not stay whole.
///
/// Go: `explicitlyOffscreen`.
pub fn explicitly_offscreen(res: &Resolution) -> bool {
    for t in &res.tokens {
        match t.as_str() {
            "offscreen" | "off-screen" | "outside" | "hidden" | "partly" | "partially"
            | "beyond" | "past" | "overhang" => return true,
            _ => {}
        }
    }
    false
}

/// Reports whether every point of the header samples lies on a button.
///
/// Go: `buttonsCoverAll`.
pub fn buttons_cover_all(buttons: &[Rect], header: Rect) -> bool {
    if buttons.is_empty() {
        return false;
    }
    let y0 = header.y0 + header.h() / 2;
    for fx in [0.15f64, 0.3, 0.45, 0.6, 0.75] {
        let x = header.x0 + (fx * header.w() as f64) as i32;
        let mut free = true;
        for b in buttons {
            if b.contains_point(x, y0) {
                free = false;
            }
        }
        if free {
            return false;
        }
    }
    true
}

/// The name a program's package is installed under: the binary of the first
/// way to start it (firefox, thunar, mousepad).
///
/// Go: `launchPackage`.
pub fn launch_package(r: &mut Runner, target: &str) -> String {
    let res = Resolution {
        concept_id: target.to_string(),
        act_on: target.to_string(),
        action_id: "act.open".to_string(),
        concept_name: target.to_string(),
        ..Default::default()
    };
    let plan = Plan {
        command: true,
        ..Default::default()
    };
    for c in r.commands_for(&res, &plan) {
        if c.contains('{') {
            continue;
        }
        let b = command_binary(&c);
        if !b.is_empty() && !b.contains('{') && !b.contains('}') {
            return b;
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Xfce background command starts with a monitor lookup, then a
    /// for-loop whose word list is on the header's line before "do": the binary
    /// of the command is the loop body's xfconf-query, never a word of the list.
    ///
    /// Go: `TestCommandBinarySkipsFlowedForList` (r3v_fixes_test.go).
    #[test]
    fn r3v_command_binary_skips_flowed_for_list() {
        let cmd = r#"mon=$(xrandr --query | awk '/ connected/{print $1; exit}'); for d in $(xfconf-query -c xfce4-desktop -l 2>/dev/null | grep -E '^/backdrop/[^/]+/[^/]+/workspace[0-9]+/color1$' | sed -E 's#/color1$##' | sort -u) /backdrop/screen0/monitor$mon/workspace0; do xfconf-query -c xfce4-desktop -p $d/color1 -s '#2060e0' --create -t string; done"#;
        assert_eq!(
            command_binary(cmd),
            "xfconf-query",
            "commandBinary(xfce backdrop)"
        );
        assert_eq!(
            command_binary("until test -e /tmp/x; do xdotool key Escape; done"),
            "xdotool"
        );
        assert_eq!(command_binary("while true; do sleep 1; done"), "sleep");
    }

    /// The binaries of the graph's background ways are never a for-list value.
    ///
    /// Go: `TestBackgroundCommandBinarySkipsForList` (background_command_test.go).
    #[test]
    fn background_command_binary_skips_for_list() {
        let g = seed_graph();
        for e in g.out("desktop.wallpaper", REL_DONE_BY) {
            let cmd = e.meta_string("cmd");
            let bin = command_binary(&cmd);
            assert!(
                !bin.starts_with('/'),
                "commandBinary({cmd:?}) = {bin:?}: a for-list value is not the binary"
            );
            if cmd.contains("xfconf-query") {
                assert_eq!(bin, "xfconf-query", "commandBinary({cmd:?})");
            }
        }
    }

    /// An install command gets the package manager's non-interactive and
    /// no-recommends flags; a way that already names its choice is left as
    /// written.
    ///
    /// Go: `TestFasterInstallCommand` (browser_install_test.go).
    #[test]
    fn faster_install_command_fills_the_package_manager_flags() {
        for (tool, input, want) in [
            (
                "apt-get",
                "{installer} install -y {name}",
                "DEBIAN_FRONTEND=noninteractive apt-get install --no-install-recommends -y {name}",
            ),
            (
                "apt",
                "{installer} install -y {name}",
                "DEBIAN_FRONTEND=noninteractive apt install --no-install-recommends -y {name}",
            ),
            (
                "apt-get",
                "DEBIAN_FRONTEND=noninteractive {installer} install -y --no-install-recommends chromium",
                "DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends chromium",
            ),
            ("apt-get", "{installer} update", "apt-get update"),
            (
                "dnf",
                "{installer} install -y {name}",
                "dnf install --setopt=install_weak_deps=False -y {name}",
            ),
            (
                "zypper",
                "{installer} install -y {name}",
                "zypper install --no-recommends -y {name}",
            ),
        ] {
            assert_eq!(
                faster_install_command(tool, input),
                want,
                "fasterInstallCommand({tool:?}, {input:?})"
            );
        }
    }

    /// A local page or a device on the network (an IP host, localhost, a host
    /// with a port) is served over plain HTTP; a public host name is not.
    ///
    /// Go: `siteIsLocalOrPort` (r5c_fixes_test.go site addresses).
    #[test]
    fn site_is_local_or_port_cases() {
        for (u, want) in [
            ("http://127.0.0.1:8001/", true),
            ("http://192.168.1.10:8080/x", true),
            ("127.0.0.1:8001", true),
            ("192.168.1.10", true),
            ("localhost:8001", true),
            ("localhost", true),
            ("example.com:8080/x", true),
            ("kernel.org", false),
            ("https://example.com/page", false),
        ] {
            assert_eq!(site_is_local_or_port(u), want, "siteIsLocalOrPort({u:?})");
        }
    }

    fn test_space() -> Arc<Space> {
        Space::new_space_with(None, "", Config::default(), false).expect("seeded space")
    }

    fn package_manager() -> String {
        pick_tool(&[
            "apt-get".to_string(),
            "apt".to_string(),
            "dnf".to_string(),
            "yum".to_string(),
            "pacman".to_string(),
            "zypper".to_string(),
        ])
    }

    /// The generic program install way, filled in for the package manager on
    /// this machine: apt-get without recommends, named package, non-interactive.
    ///
    /// Go: `TestFasterInstallCommand` (browser_install_test.go), fillCommand
    /// half.
    #[test]
    fn fill_command_installs_a_program_with_the_package_manager() {
        let tool = package_manager();
        if tool.is_empty() {
            return; // no package manager on this machine
        }
        let s = test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s),
            no_sentinel: true,
            ..Default::default()
        });
        let res = Resolution {
            concept_id: "app.gimp".into(),
            act_on: "app.gimp".into(),
            action_id: "act.install".into(),
            concept_name: "GIMP".into(),
            ..Default::default()
        };
        let got = r
            .fill_command(&res, "{installer} install -y {name}")
            .expect("fillCommand");
        assert!(
            got.contains(&tool) && got.contains("gimp"),
            "fillCommand = {got:?}, want {tool} installing gimp"
        );
        if tool == "apt-get" || tool == "apt" {
            assert!(
                got.contains("--no-install-recommends")
                    && got.contains("DEBIAN_FRONTEND=noninteractive"),
                "fillCommand = {got:?}, want an apt install without recommends and non-interactive"
            );
        }
        assert!(
            got.matches("--no-install-recommends").count() <= 1,
            "fillCommand = {got:?}: the flag was added twice"
        );
    }

    /// The package named in an install command is the program's package (the
    /// binary it is started with: galculator), not its display name
    /// ("Calculator").
    ///
    /// Go: `TestInstallCommandNamesThePackage` (browser_install_test.go).
    #[test]
    fn install_command_names_the_package() {
        if package_manager().is_empty() {
            return; // no package manager on this machine
        }
        let s = test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            no_sentinel: true,
            ..Default::default()
        });
        let mut n = 0;
        for id in [
            "app.calculator",
            "app.system-monitor",
            "app.gimp",
            "app.vlc",
            "app.text-editor",
        ] {
            let Some(c) = s.graph().get(id) else { continue };
            if !s.graph().is_a(id, "program") {
                continue;
            }
            let pkg = launch_package(&mut r, id);
            if pkg.is_empty() {
                continue;
            }
            n += 1;
            let res = Resolution {
                concept_id: id.into(),
                act_on: id.into(),
                action_id: "act.install".into(),
                concept_name: c.name.clone(),
                ..Default::default()
            };
            let got = r
                .fill_command(&res, "{installer} install -y {name}")
                .expect("fillCommand");
            let t = got.trim();
            let ok = t.ends_with(&format!(" {pkg}")) || t.ends_with(&format!(" '{pkg}'"));
            assert!(
                ok,
                "fillCommand({id}) = {got:?}, want the package {pkg:?} at the end (not the display name {:?})",
                c.name
            );
            if got.contains(&c.name) && c.name.to_lowercase() != pkg {
                panic!(
                    "fillCommand({id}) = {got:?} names the display name {:?} instead of the package",
                    c.name
                );
            }
        }
        assert!(n > 0, "no program with an install way to check");
    }

    /// A Chromium-family command gets the fresh-profile and (as root) the
    /// no-sandbox flags, once.
    ///
    /// Go: `rootBrowserFlags` / `browserLaunchFlags` (browser_install_test.go).
    #[test]
    fn browser_flags_add_once() {
        assert_eq!(browser_launch_flags("firefox"), "firefox");
        let c = browser_launch_flags("chromium");
        assert_eq!(c, "chromium --no-first-run");
        assert_eq!(browser_launch_flags(&c), c, "the flag is not added twice");
        assert!(chromium_family("chromium-browser --new-window"));
        assert!(!chromium_family("firefox"));
    }

    /// Changing the desktop background's color on Xfce tries the command that
    /// creates the connected monitor's backdrop first (Go
    /// `TestBackgroundColorTriesConnectedMonitorCommandFirst`).
    #[test]
    fn background_color_tries_connected_monitor_command_first() {
        struct EnvGuard(Vec<(&'static str, Option<std::ffi::OsString>)>);
        impl Drop for EnvGuard {
            fn drop(&mut self) {
                for (n, v) in &self.0 {
                    match v {
                        Some(v) => unsafe { std::env::set_var(n, v) },
                        None => unsafe { std::env::remove_var(n) },
                    }
                }
            }
        }
        let mut saved = Vec::new();
        for (n, v) in [("XDG_CURRENT_DESKTOP", "XFCE"), ("DESKTOP_SESSION", ""), ("XDG_SESSION_DESKTOP", "")] {
            saved.push((n, std::env::var_os(n)));
            unsafe { std::env::set_var(n, v) };
        }
        let _guard = EnvGuard(saved);
        let s = crate::test_support::new_test_space();
        let mut r = Runner::new(RunnerDeps { space: Some(s.clone()), request: "change the desktop background color to pink".into(), ..Default::default() });
        let res = resolve_local(s.graph(), "change the desktop background color to pink").expect("did not resolve");
        let all = s.plans(&res.action_id, &res.concept_id);
        let plans = r.usable_plans(&all, &res, &res.act_on);
        for p in &plans {
            if p.primitive != "act.run" || !p.command {
                continue;
            }
            let cmds = r.commands_for(&res, p);
            if cmds.is_empty() {
                continue;
            }
            assert!(
                cmds[0].contains("mon=$(xrandr"),
                "first background command = {:?}, want the connected monitor variant",
                clip_text(&cmds[0], 120)
            );
            return;
        }
        panic!("no background command way");
    }
}

#[cfg(test)]
mod browser_install_tests {
    use super::*;
    use crate::test_support::*;
    use serde_json::json;

    /// Opening a site on a computer with no browser installed cannot run the
    /// browser command: the path is to install a web browser first (the
    /// browser's own release archive or its package), and then the site opens
    /// in it.
    ///
    /// Go: `TestSiteOnFreshComputerInstallsBrowserFirst` (browser_install_test.go).
    #[test]
    fn test_site_on_fresh_computer_installs_browser_first() {
        let Some(_fresh) = FreshPath::new(&["apt-get"]) else {
            eprintln!("skipping: no apt-get on this machine to put on the fresh PATH");
            return;
        };
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "go to https://duckduckgo.com/?q=what+is+vlc".to_string(),
            ..Default::default()
        });
        let res = resolve_local(s.graph(), "go to https://duckduckgo.com/?q=what+is+vlc").expect("resolution");
        assert!(
            res.act_on == "web.site" && res.action_id == "act.open",
            "resolution = {res:?}, want opening the site"
        );
        assert!(
            !r.any_command_installed("desktop.web-browser"),
            "a fresh PATH with no browser must count as no browser installed"
        );
        let facts = r.plan_facts(None);
        let (ok, miss) = r.goal_executable(&res, &facts);
        assert!(!ok, "goalExecutable = true ({miss:?}) on a computer with no browser");
        // The site's command way says what it lacks: a web browser.
        let mut site_plan: Option<Plan> = None;
        for p in s.plans(&res.action_id, &res.act_on) {
            if p.primitive == "act.run" && p.command {
                site_plan = Some(p);
            }
        }
        let Some(site_plan) = site_plan else { panic!("no command way to open the site") };
        let miss = r.plan_requirement(&res, &site_plan, &facts);
        assert_eq!(miss, "desktop.web-browser", "planRequirement(site command way) = {miss:?}, want the web browser missing");
        let path = r.plan_path(&res, &facts);
        assert!(!path.is_empty(), "no path to open a site on a computer without a browser");
        let req = path[0].request.to_lowercase();
        assert!(
            req.contains("install") && req.contains("browser"),
            "path[0] = {:?}, want installing a web browser first (path: {path:?})",
            path[0].request
        );
        // The browser kind is realized by a browser of its own (the archive or
        // the package), not by a generic launcher.
        let sub = r.realize_kind("desktop.web-browser");
        assert!(
            !sub.is_empty() && sub != "desktop.web-browser",
            "realizeKind(web browser) = {sub:?}, want a real browser program"
        );
    }

    /// With a browser installed the site opens directly: no install step is
    /// planned and the way is executable.
    ///
    /// Go: `TestSiteWithBrowserInstalledNeedsNoInstall` (browser_install_test.go).
    #[test]
    fn test_site_with_browser_installed_needs_no_install() {
        let Some(_fresh) = FreshPath::new(&["apt-get", "firefox=/bin/true"]) else {
            eprintln!("skipping: no apt-get on this machine to put on the fresh PATH");
            return;
        };
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "go to https://duckduckgo.com/?q=what+is+vlc".to_string(),
            ..Default::default()
        });
        let res = resolve_local(s.graph(), "go to https://duckduckgo.com/?q=what+is+vlc").expect("no resolution for the site");
        assert!(
            r.any_command_installed("desktop.web-browser"),
            "a browser on PATH must count as installed"
        );
        let facts = r.plan_facts(None);
        let (ok, miss) = r.goal_executable(&res, &facts);
        assert!(ok, "goalExecutable = false ({miss:?}) with a browser installed");
        let path = r.plan_path(&res, &facts);
        assert!(path.is_empty(), "path = {path:?}, want none with a browser installed");
    }

    /// An install command is written for the package manager that will run
    /// it: apt installs without the recommended packages and non-interactively;
    /// dnf and zypper get their own "no weak dependencies" flags.
    ///
    /// Go: `TestFasterInstallCommand` (browser_install_test.go).
    #[test]
    fn test_faster_install_command() {
        for (tool, input, want) in [
            ("apt-get", "{installer} install -y {name}", "DEBIAN_FRONTEND=noninteractive apt-get install --no-install-recommends -y {name}"),
            ("apt", "{installer} install -y {name}", "DEBIAN_FRONTEND=noninteractive apt install --no-install-recommends -y {name}"),
            (
                "apt-get",
                "DEBIAN_FRONTEND=noninteractive {installer} install -y --no-install-recommends chromium",
                "DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends chromium",
            ),
            ("apt-get", "{installer} update", "apt-get update"),
            ("dnf", "{installer} install -y {name}", "dnf install --setopt=install_weak_deps=False -y {name}"),
            ("zypper", "{installer} install -y {name}", "zypper install --no-recommends -y {name}"),
        ] {
            let got = faster_install_command(tool, input);
            assert_eq!(got, want, "fasterInstallCommand({tool:?}, {input:?}) = {got:?}, want {want:?}");
        }
        // The generic program install way, filled in for the package manager
        // on this machine: apt-get without recommends, named package, one terminal.
        let candidates: Vec<String> = ["apt-get", "apt", "dnf", "yum", "pacman", "zypper"].iter().map(|s| s.to_string()).collect();
        let tool = pick_tool(&candidates);
        if !tool.is_empty() {
            let s = new_test_space();
            let mut r = Runner::new(RunnerDeps { space: Some(s.clone()), ..Default::default() });
            let res = Resolution {
                concept_id: "app.gimp".to_string(),
                act_on: "app.gimp".to_string(),
                action_id: "act.install".to_string(),
                concept_name: "GIMP".to_string(),
                ..Default::default()
            };
            let got = r.fill_command(&res, "{installer} install -y {name}").expect("fillCommand");
            assert!(
                got.contains(&tool) && got.contains("gimp"),
                "fillCommand = {got:?}, want {tool} installing gimp"
            );
            if tool == "apt-get" || tool == "apt" {
                assert!(
                    got.contains("--no-install-recommends") && got.contains("DEBIAN_FRONTEND=noninteractive"),
                    "fillCommand = {got:?}, want an apt install without recommends and non-interactive"
                );
            }
            assert!(
                got.matches("--no-install-recommends").count() <= 1,
                "fillCommand = {got:?}: the flag was added twice"
            );
        }
    }

    /// Opening an address prefers an installed browser's own binary over the
    /// desktop's generic opener: xdg-open cannot know a browser installed from
    /// its own release archive.
    ///
    /// Go: `TestBrowserCommandPrefersTheBrowserBinary` (browser_install_test.go).
    #[test]
    fn test_browser_command_prefers_the_browser_binary() {
        // The guard must be bound: the fresh PATH is restored when it drops.
        let Some(_fresh) = FreshPath::new(&["xdg-open=/bin/true", "chromium=/bin/true"]) else {
            eprintln!("skipping: no xdg-open or chromium on this machine to put on the fresh PATH");
            return;
        };
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps { space: Some(s.clone()), ..Default::default() });
        let res = Resolution {
            concept_id: "web.site".to_string(),
            act_on: "web.site".to_string(),
            action_id: "act.open".to_string(),
            concept_name: "website".to_string(),
            params: [("url".to_string(), json!("https://duckduckgo.com/?q=what+is+vlc")), ("domain".to_string(), json!("duckduckgo.com"))]
                .into_iter()
                .collect(),
            ..Default::default()
        };
        let got = r.fill_command(&res, "{browser} {url}").expect("fillCommand");
        assert!(
            got.starts_with("chromium ") && got.contains("https://duckduckgo.com/?q=what+is+vlc"),
            "fillCommand = {got:?}, want the installed chromium opening the address (not xdg-open)"
        );
        assert!(!got.contains("xdg-open"), "fillCommand = {got:?}, want chromium, not the generic xdg-open opener");
        drop(_fresh);
        // With no browser installed the generic opener is the last resort.
        let Some(_fresh2) = FreshPath::new(&["xdg-open=/bin/true"]) else {
            eprintln!("skipping: no xdg-open on this machine to put on the fresh PATH");
            return;
        };
        let got = r.fill_command(&res, "{browser} {url}").expect("fillCommand with only xdg-open");
        assert!(got.starts_with("xdg-open "), "fillCommand with only xdg-open = {got:?}; want the generic opener");
        drop(_fresh2);
        let Some(_fresh3) = FreshPath::new(&[]) else {
            return;
        };
        assert!(
            r.fill_command(&res, "{browser} {url}").is_err(),
            "fillCommand with no browser and no xdg-open must fail honestly"
        );
        drop(_fresh3);
    }
}

/// background_color_test.go: the background's random/named color — resolution,
/// command filling, verification on the background's own pixels and the
/// color-changed expectation.
#[cfg(test)]
mod background_color_tests {
    use super::*;
    use crate::test_support::{
        DesktopEnvGuard, FakeActuator, FakeReporter, FrameSource, fill, frame_capture, new_synth_screen, new_test_space,
    };
    use serde_json::json;

    /// Whether `s` is a "#rrggbb" color (Go's `hexColorRe`).
    fn is_hex_color(s: &str) -> bool {
        s.len() == 7
            && s.starts_with('#')
            && s[1..].chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    }

    /// Whether `s` carries a "#rrggbb" color anywhere (Go's
    /// `regexp.MustCompile(`#[0-9a-f]{6}`).MatchString`).
    fn has_hex_color(s: &str) -> bool {
        s.char_indices()
            .any(|(i, _)| s.get(i..i + 7).map(is_hex_color).unwrap_or(false))
    }

    /// A desktop screen with a solid background color and the usual panel
    /// (Go `coloredDesktop`).
    fn colored_desktop(bg: [u8; 4]) -> Frame {
        let mut img = new_synth_screen(1920, 1080).with_panel().img;
        fill(&mut img, Rect::new(0, 27, 1920, 1080), bg);
        img
    }

    /// A request's resolution with the background color parameters the tests
    /// build directly.
    fn background_color_res(value: &str) -> Resolution {
        let mut res = Resolution {
            concept_id: "background".into(),
            concept_name: "background".into(),
            act_on: "background".into(),
            action_id: "act.set".into(),
            ..Default::default()
        };
        res.params.insert("property".into(), json!("color"));
        res.params.insert("value".into(), json!(value));
        res
    }

    /// The window list of an empty desktop.
    fn empty_windows() -> Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> {
        Arc::new(|_ctx: &Ctx| Ok("{\"windows\":[]}".to_string()))
    }

    /// "change background to random color" is setting the background's color
    /// to a random one — not the state "in background" that tokenizes to the
    /// same word as the object being changed (Go
    /// `TestBackgroundRandomColorResolves`).
    #[test]
    fn background_random_color_resolves() {
        let g = seed_graph();
        for (text, concept, value) in [
            ("change background to random color", "background", "random"),
            ("change the background to a random colour", "background", "random"),
            ("set the background to random color", "background", "random"),
            ("change the desktop background to random color", "desktop.wallpaper", "random"),
        ] {
            let res = resolve_local(&g, text).unwrap_or_else(|| panic!("{text:?} did not resolve"));
            let prop = res.params.get("property").and_then(|v| v.as_str()).unwrap_or("");
            let val = res.params.get("value").and_then(|v| v.as_str()).unwrap_or("");
            assert!(
                res.action_id == "act.set" && prop == "color" && val == value,
                "{text:?} → {}/{} params={:?}, want act.set with color={value}",
                res.concept_id,
                res.action_id,
                res.params
            );
            assert_eq!(res.concept_id, concept, "{text:?} → object {}, want {concept}", res.concept_id);
        }
        // A named color still resolves to the color concept (the object word
        // "background" never becomes the value).
        for (text, want) in [
            ("change background to red", "color.red"),
            ("change the desktop background to blue", "color.blue"),
            ("make the background black", "color.black"),
        ] {
            let res = resolve_local(&g, text).unwrap_or_else(|| panic!("{text:?} did not resolve"));
            let prop = res.params.get("property").and_then(|v| v.as_str()).unwrap_or("");
            let val = res.params.get("value").and_then(|v| v.as_str()).unwrap_or("");
            assert!(
                val == want && prop == "color",
                "{text:?} → {res:?}, want value {want}"
            );
        }
    }

    /// A random color is filled into the desktop's command as #rrggbb (and as
    /// a flat image of it when the command takes {image}); the same color is
    /// used every time the command is filled for the request, and a named
    /// color is still its own hex (Go
    /// `TestBackgroundColorCommandFillWithRandomColor`).
    #[test]
    fn background_color_command_fill_with_random_color() {
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "change background to random color".into(),
            ..Default::default()
        });
        let res = background_color_res("random");

        let cmd1 = r.fill_command(&res, "xsetroot -solid {color}").expect("fillCommand");
        let hex = cmd1.strip_prefix("xsetroot -solid ").unwrap_or("").to_string();
        assert!(is_hex_color(&hex), "command = {cmd1:?}, want a #rrggbb color filled in");
        let cmd2 = r.fill_command(&res, "xsetroot -solid {color}").expect("fillCommand");
        assert_eq!(cmd2, cmd1, "a second fill gave {cmd2:?}, want the same color {cmd1:?}");
        // The wallpaper command gets a flat image of that color.
        let img_cmd = r
            .fill_command(&res, "plasma-apply-wallpaperimage {image}")
            .expect("fillCommand({image})");
        let path = img_cmd.strip_prefix("plasma-apply-wallpaperimage ").unwrap_or("").to_string();
        assert!(
            path.contains(hex.trim_start_matches('#')),
            "image command = {img_cmd:?}, want the image of color {hex}"
        );
        assert!(
            std::path::Path::new(&path).exists(),
            "the image of the color was not written: {path}"
        );
        // A named color is still substituted with its own hex.
        let named = background_color_res("color.red");
        let cmd = r.fill_command(&named, "xsetroot -solid {color}").expect("fillCommand(named)");
        assert_eq!(cmd, "xsetroot -solid #e02020", "named color fill = {cmd:?}, want #e02020");
    }

    /// Setting the background's color by the desktop's command is confirmed by
    /// the background's own pixels changing color — not by waiting for a state
    /// concept that the screen never shows (Go
    /// `TestBackgroundRandomColorSetByCommandIsVerified`).
    #[test]
    fn background_random_color_set_by_command_is_verified() {
        let _env = DesktopEnvGuard::empty();
        let s = new_test_space();
        let before = colored_desktop([0, 0, 0, 255]);
        let after = colored_desktop([30, 90, 200, 255]);
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(before), Arc::new(after)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "bg-random".into(),
            request: "change background to random color".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(empty_windows()),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(20),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("change background to random color");
        assert_eq!(rep.status(), STATUS_COMPLETED, "status = {} ({})", rep.status(), rep.detail());
        assert!(
            act.right_clicks().is_empty(),
            "right-clicked the desktop for a color: {:?}",
            act.right_clicks()
        );
        let commands = act.commands();
        assert!(
            !commands.is_empty() && has_hex_color(&commands[0]),
            "commands = {commands:?}, want the background command with a random #rrggbb color"
        );
        let met = r
            .episode()
            .expectations
            .iter()
            .any(|e| e.relation == "color-changed" && e.status == "met");
        assert!(
            met,
            "expectations = {:?}, want the color-changed expectation met",
            r.episode().expectations
        );
    }

    /// The right-click way (open the desktop's context menu) does not set a
    /// color: when the desktop's own command is there, the menu-click way is
    /// left out (Go `TestBackgroundColorDoesNotRightClickWhenCommandIsKnown`).
    #[test]
    fn background_color_does_not_right_click_when_command_is_known() {
        let _env = DesktopEnvGuard::empty();
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "change background to random color".into(),
            ..Default::default()
        });
        let res = resolve_local(s.graph().as_ref(), "change background to random color").expect("did not resolve");
        let all = s.plans(&res.action_id, "background");
        let plans = r.usable_plans(&all, &res, "background");
        assert!(!plans.is_empty(), "no usable way to set the background's color");
        let mut have_cmd = false;
        for p in &plans {
            assert_ne!(
                p.primitive, "act.right-click",
                "a right-click is still tried for a color: {p:?}"
            );
            if p.primitive == "act.run" && p.command {
                have_cmd = true;
            }
        }
        assert!(have_cmd, "the desktop's command way is not among the ways: {plans:?}");
    }

    /// The desktop commands are filled in for the request: every placeholder
    /// is substituted (a random color becomes #rrggbb, {image} becomes the
    /// flat PNG of that color), and a color passed as a shell argument is
    /// quoted — a bare #rrggbb starts a shell comment (Go
    /// `TestBackgroundCommandsFilledAndColorQuoted`).
    #[test]
    fn background_commands_filled_and_color_quoted() {
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "change background to random color".into(),
            ..Default::default()
        });
        let res = background_color_res("random");
        // The color is picked once for the request: every command carries the
        // same #rrggbb (the Rust port keeps the picked color on the request
        // instead of writing it into the borrowed resolution's params).
        let first = r
            .fill_command(&res, "xsetroot -solid {color}")
            .expect("fillCommand of the color command");
        let hex = first.strip_prefix("xsetroot -solid ").unwrap_or("").to_string();
        assert!(is_hex_color(&hex), "command = {first:?}, want a #rrggbb color filled in");

        let mut cmds: Vec<String> = Vec::new();
        for e in s.graph().out("background", REL_DONE_BY) {
            let c = e.meta_string("cmd");
            if !c.is_empty() {
                cmds.push(c);
            }
        }
        assert!(!cmds.is_empty(), "no background commands in the graph");
        let mut found_xsetroot = false;
        for raw in &cmds {
            let filled = r
                .fill_command(&res, raw)
                .unwrap_or_else(|e| panic!("fillCommand({raw:?}): {e}"));
            for ph in [
                "{color}",
                "{image}",
                "{name}",
                "{installer}",
                "{downloader}",
                "{browser}",
                "{url}",
                "{domain}",
            ] {
                assert!(!filled.contains(ph), "the placeholder {ph} was left in {filled:?}");
            }
            // Every color in the command is the request's color.
            if raw.contains("{color}") {
                assert!(filled.contains(&hex), "command {filled:?} does not carry the color {hex}");
            }
            // A color that is a bare shell argument is quoted: it is never
            // preceded by whitespace outside quotes.
            if let Some(i) = filled.find(&hex) {
                if i > 0 {
                    let prev = filled.as_bytes()[i - 1] as char;
                    assert!(
                        "\"'\\".contains(prev),
                        "the color {hex} is not quoted in {filled:?} (a shell reads # as a comment)"
                    );
                }
            }
            // The KDE commands specifically: the color wallpaper script and
            // the wallpaper image must both get their value.
            if raw.contains("plasma-apply-wallpaperimage") {
                let path = filled.trim_start_matches("plasma-apply-wallpaperimage").trim().to_string();
                assert!(
                    path.ends_with(".png"),
                    "plasma-apply-wallpaperimage got {path:?}, want the flat PNG of the color"
                );
                assert!(
                    std::path::Path::new(&path).exists(),
                    "wallpaper image {path:?} was not written"
                );
            } else if raw.contains("writeConfig") {
                assert!(
                    filled.contains(&format!("\"Color\",\"{hex}\"")),
                    "the KDE color script got {filled:?}, want writeConfig with {hex}"
                );
            } else if raw.contains("xsetroot -solid") {
                found_xsetroot = true;
                assert!(
                    filled.contains(&format!("xsetroot -solid '{hex}'")),
                    "xsetroot command = {filled:?}, want the color quoted"
                );
            }
        }
        assert!(found_xsetroot, "no xsetroot command in the graph");
    }

    /// A background that changed is confirmed on the screen itself: with
    /// windows covering part of the desktop the change shows in the share
    /// between them (Go `TestColorChangedOnBackgroundWithWindowsOnScreen`).
    #[test]
    fn color_changed_on_background_with_windows_on_screen() {
        let s = new_test_space();
        let desk = |bg: [u8; 4]| -> Frame {
            let mut img = new_synth_screen(1920, 1080).with_panel().img;
            fill(&mut img, Rect::new(0, 27, 1920, 1080), bg);
            // A window covering ~60% of the screen (a terminal and a calculator).
            fill(&mut img, Rect::new(0, 27, 1300, 1040), [0x30, 0x30, 0x30, 255]);
            img
        };
        let before = s.new_observation(
            Some(Arc::new(desk([0x2f, 0x3a, 0x52, 255]))),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let after = s.new_observation(
            Some(Arc::new(desk([0xde, 0xe6, 0x5d, 255]))),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let screen = Rect::new(0, 0, 1920, 1080);
        let (ok, why) = color_changed_in(&after, &before, screen, "");
        assert!(ok, "a yellow background with windows on the screen was not seen as changed: {why}");
        let (ok, why) = color_changed_in(&after, &before, screen, "#dee65d");
        assert!(ok, "the named color was not seen on the background: {why}");
        // A spot fully under the window did not change: the old 40 px spot
        // could sit there while the background changed around it.
        let under_window = Rect::new(200, 200, 240, 240);
        let (ok, _) = color_changed_in(&after, &before, under_window, "");
        assert!(!ok, "the covered spot reported a change");
        // An unchanged screen is not a change.
        let (ok, _) = color_changed_in(&before, &before, screen, "");
        assert!(!ok, "an unchanged background reported a change");
    }

    /// The color-change expectation of a background request watches the whole
    /// screen (not a 40 px spot of it): the background is what lies between
    /// the windows (Go `TestBackgroundColorExpectationCoversTheScreen`).
    #[test]
    fn background_color_expectation_covers_the_screen() {
        let _env = DesktopEnvGuard::empty();
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "change background to random color".into(),
            ..Default::default()
        });
        let res = resolve_local(s.graph().as_ref(), "change background to random color").expect("did not resolve");
        let spot = Arc::new(Instance {
            concept_id: "background".into(),
            concept_name: "background".into(),
            rect: Rect::new(940, 520, 980, 560),
            ..Default::default()
        });
        let mut params = std::collections::HashMap::new();
        params.insert("host".to_string(), json!(true));
        let plan = Plan {
            goal: "act.set".into(),
            primitive: "act.run".into(),
            command: true,
            params,
            ..Default::default()
        };
        let exps = r.expectations(&res, &plan, &spot);
        let mut cc: Option<Arc<ExpectationState>> = None;
        for e in &exps {
            if e.relation == "color-changed" {
                cc = Some(e.clone());
            }
        }
        let cc = cc.unwrap_or_else(|| panic!("no color-changed expectation: {exps:?}"));
        assert!(
            cc.rect.w() >= 1000 && cc.rect.h() >= 600,
            "color-changed expectation rect = {:?}, want the whole screen",
            cc.rect
        );
    }
}
