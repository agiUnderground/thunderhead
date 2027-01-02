//! Port of `backend/internal/execution-engine/concept-space/v1/x11win.go`.
//!
//! The window manager's window list as the engine reads it: parsing the two
//! spellings of the window list (the engine's own snapshot and the host's
//! window list), telling application windows from the shell's own windows,
//! naming the program a window belongs to, and proposing what the window
//! manager knows (`x11.windows` prober, session dialogs).

use crate::*;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};

// ---------------------------------------------------------------------------
// Parsing the window list
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawPosition {
    x: i32,
    y: i32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawSize {
    width: i32,
    height: i32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawWindow {
    id: u32,
    title: String,
    class: String,
    instance: String,
    name: String,
    #[serde(rename = "type")]
    type_: String,
    #[serde(rename = "windowType")]
    window_type: String,
    visible: Option<bool>,
    active: bool,
    state: Vec<String>,
    shaded: bool,
    #[serde(rename = "overrideRedirect")]
    override_redirect: bool,
    #[serde(rename = "stackRank")]
    stack_rank: i32,
    #[serde(rename = "transientFor")]
    transient_for: u32,
    /// i64: the host list spells "all desktops" as 0xFFFFFFFF.
    desktop: Option<i64>,
    modal: bool,
    above: bool,
    below: bool,
    fullscreen: bool,
    opacity: Option<f64>,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    position: RawPosition,
    size: RawSize,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawSnapshot {
    windows: Vec<RawWindow>,
}

/// Parses the window manager's window list of an observation (Go's
/// `x11WindowsOf`).
///
/// Two spellings of the same list are in use: the engine's own X11 snapshot
/// (`x`/`y`/`width`/`height`, `instance`, `type`) and the host's window list
/// (`position`/`size`, `name`, `windowType`, `visible`, `active`, `state`).
/// Both are read.
pub fn x11_windows_of(obs: &Observation) -> Vec<X11Window> {
    parse_windows_json(&obs.windows())
}

/// Parses a window-list JSON document in either spelling.
pub fn parse_windows_json(raw: &str) -> Vec<X11Window> {
    if raw.is_empty() {
        return Vec::new();
    }
    let Ok(snap) = serde_json::from_str::<RawSnapshot>(raw) else {
        return Vec::new();
    };
    let mut out: Vec<X11Window> = Vec::with_capacity(snap.windows.len());
    for w in snap.windows {
        let mut xw = X11Window {
            id: w.id,
            title: w.title,
            class: w.class,
            instance: w.instance,
            type_: w.type_,
            x: w.x,
            y: w.y,
            width: w.width,
            height: w.height,
            active: w.active,
            state: w.state.clone(),
            shaded: w.shaded,
            override_redirect: w.override_redirect,
            stack_rank: w.stack_rank,
            transient_for: w.transient_for,
            desktop: -2,
            modal: w.modal,
            above: w.above,
            below: w.below,
            fullscreen: w.fullscreen,
            ..Default::default()
        };
        if let Some(op) = w.opacity {
            xw.opacity = op;
            xw.opacity_known = true;
        }
        if let Some(d) = w.desktop {
            // X11's "all desktops" is 0xFFFFFFFF (the engine's own snapshot
            // uses -1): a sticky window (a panel, a launcher popup) belongs to
            // every desktop and must not be skipped as another desktop's.
            let d = if d < 0 || d >= 0x7fff_ffff { -1 } else { d as i32 };
            xw.desktop = d;
        }
        if xw.instance.is_empty() {
            xw.instance = w.name;
        }
        if xw.type_.is_empty() {
            xw.type_ = w.window_type;
        }
        if xw.width == 0 && w.size.width > 0 {
            xw.x = w.position.x;
            xw.y = w.position.y;
            xw.width = w.size.width;
            xw.height = w.size.height;
        }
        for st in &w.state {
            let u = st.to_uppercase();
            if u.contains("ABOVE") {
                xw.above = true;
            }
            if u.contains("BELOW") {
                xw.below = true;
            }
            if u.contains("FULLSCREEN") {
                xw.fullscreen = true;
            }
        }
        xw.shaded = w.shaded || x11_shaded_state(&w.state);
        // A shaded (rolled up) window is unmapped too (the host list reports
        // it visible=false) but it is on screen as its title bar: not a
        // minimized window.
        if (w.visible == Some(false) || x11_hidden_state(&w.state)) && !xw.shaded {
            xw.minimized = true;
        }
        xw.maximized = xw.maximized || x11_maximized_state(&w.state);
        out.push(xw);
    }
    out
}

// ---------------------------------------------------------------------------
// X11Window helpers (Go defines these in x11win.go)
// ---------------------------------------------------------------------------

impl X11Window {
    /// The window's screen area.
    pub fn rect(&self) -> Rect {
        Rect::new(self.x, self.y, self.x + self.width, self.y + self.height)
    }

    /// Whether the window is an application's window (not a panel, the
    /// desktop or a popup, which the window manager lists as well). The type
    /// comes as `"normal"`, `"NORMAL"` or the atom
    /// `"_NET_WM_WINDOW_TYPE_NORMAL"`.
    pub fn app(&self) -> bool {
        let mut t = self.type_.to_lowercase();
        if let Some(i) = t.rfind('_')
            && t.starts_with("_net_")
        {
            t = t[i + 1..].to_string();
        }
        if !t.is_empty() && t != "normal" && t != "dialog" {
            return false;
        }
        // A window the window manager describes with neither a class, an
        // instance nor a title is a frame or a container around a client (the
        // window manager's own window for it), not an application's window:
        // it would otherwise "cover" the very window it belongs to.
        if self.class.is_empty() && self.instance.is_empty() && self.title.trim().is_empty() {
            return false;
        }
        // The root/desktop is listed as a class-less window covering the
        // screen: not an application's window.
        if self.class.is_empty()
            && self.instance.is_empty()
            && (self.width as i64) * (self.height as i64) >= 1920 * 1080 / 2
        {
            return false;
        }
        let hay = format!("{} {} {}", self.class, self.instance, self.title).to_lowercase();
        if shell_classes().iter().any(|sh| hay.contains(sh)) {
            return false; // the desktop, a panel, the session, the window manager: the shell, not a program's window
        }
        true
    }
}

/// The desktop's own processes (their windows are not application windows:
/// the desktop, the panels, the session, settings daemons).
pub fn shell_classes() -> &'static [&'static str] {
    &[
        "xfdesktop",
        "xfce4-panel",
        "xfce4-session",
        "xfsettingsd",
        "xfwm4",
        "wrapper-2.0",
        "xfce4-settings-helper",
        "plasmashell",
        "kwin",
        "gnome-shell",
        "mutter",
        "xfconfd",
        "at-spi",
        "dbus",
    ]
}

/// A window of the window manager's list for the UI/debug.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct X11WindowView {
    pub title: String,
    pub class: String,
    pub rect: Rect,
    pub minimized: bool,
}

/// Lists the window manager's windows of the observation (Go's
/// `Observation.X11Windows`).
pub fn x11_window_views(obs: &Observation) -> Vec<X11WindowView> {
    x11_windows_of(obs)
        .into_iter()
        .map(|w| X11WindowView {
            title: w.title.clone(),
            class: w.class.clone(),
            rect: w.rect(),
            minimized: w.minimized,
        })
        .collect()
}

impl Observation {
    /// The window manager's windows of this observation for the UI/debug
    /// (Go's `X11Windows`).
    pub fn x11_windows(&self) -> Vec<X11WindowView> {
        x11_window_views(self)
    }
}

// ---------------------------------------------------------------------------
// Session dialogs (log out / shut down: modal, they swallow every click)
// ---------------------------------------------------------------------------

/// The windows a desktop session asks in (log out, restart, shut down):
/// modal, they swallow every click and key meant for anything else, and
/// Alt+F4 on an empty desktop opens one.
pub const SESSION_DIALOG_CLASSES: &[&str] = &[
    "xfce4-session",
    "xfce4-session-logout",
    "ksmserver",
    "gnome-session-quit",
    "logout",
    "shutdown",
    "shutdown-dialog",
    "sessreg",
];

/// The session's modal dialog on screen, if any. The fallback reads the X
/// tree directly, which only makes sense when the window list is the host's
/// (it skips windows it cannot describe, the session's dialog among them): a
/// synthetic window list is complete as given.
pub fn session_dialog(obs: &Observation, host_x11: bool) -> Option<X11Window> {
    let ws = x11_windows_of(obs);
    if let Some(w) = session_dialog_in(&ws) {
        return Some(w);
    }
    if !host_x11 {
        return None;
    }
    let display = th_config::display();
    match x11_snapshot(&display) {
        Ok(snap) if !snap.is_empty() => session_dialog_in(&parse_windows_json(&snap)),
        _ => None,
    }
}

/// The session's modal dialog among a window list, if any (Go's
/// `sessionDialogIn`).
pub fn session_dialog_in(ws: &[X11Window]) -> Option<X11Window> {
    for w in ws {
        if w.minimized || w.width < 150 || w.height < 80 {
            continue;
        }
        let hay = format!("{} {} {}", w.class, w.instance, w.title).to_lowercase();
        if hay.contains("log out") || hay.contains("logout") {
            return Some(w.clone());
        }
        if SESSION_DIALOG_CLASSES.iter().any(|c| hay.contains(c)) {
            return Some(w.clone());
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Detail helpers
// ---------------------------------------------------------------------------

/// Copy a details map and set the given key/value pairs on the copy (Go's
/// `copyDetails(d map[string]any, kv ...any)`).
pub fn copy_details(base: &HashMap<String, Value>, pairs: &[(&str, Value)]) -> HashMap<String, Value> {
    let mut out = base.clone();
    for (k, v) in pairs {
        out.insert((*k).to_string(), v.clone());
    }
    out
}

// ---------------------------------------------------------------------------
// Naming the program a window belongs to
// ---------------------------------------------------------------------------

/// Returns the program concept a window is named after, the most specific
/// match first; "" when none. The window manager's WM_CLASS (class, instance)
/// names the program; the title is read only when the class and instance name
/// no program at all (a browser page titled after Thunar is still the
/// browser's window).
pub fn program_named_by(g: &Graph, w: &X11Window) -> String {
    // A crash-reporter dialog ("GIMP Crash Debug", class "Gimp-debug-tool")
    // names the program it belongs to, but it is not the program open: the
    // program crashed. Counting it as the program's window made "open gimp"
    // answer "already so — GIMP is on screen" with only the crash dialog
    // there.
    if crash_reporter_title(w) {
        return String::new();
    }
    let c = program_named_by_identity(g, w);
    if !c.is_empty() {
        return c;
    }
    program_named_in(g, &w.title.to_lowercase())
}

/// Whether a window of the program is on screen: the program itself is
/// there. Its name read in a web page's text (pixel.letters naming a concept
/// the page mentions) is page content, not the program.
pub fn program_window_on_screen(g: &Graph, obs: &Observation, id: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    for w in x11_windows_of(obs) {
        if w.minimized || w.width < 40 || w.height < 40 {
            continue;
        }
        let p = program_named_by(g, &w);
        if !p.is_empty() && (p == id || g.is_a(&p, id) || g.is_a(id, &p)) {
            return true;
        }
    }
    false
}

/// The program concept named by the window's WM_CLASS class or instance; ""
/// when none.
pub fn program_named_by_identity(g: &Graph, w: &X11Window) -> String {
    program_named_in(g, &format!("{} {}", w.class, w.instance).to_lowercase())
}

/// The program concept one of whose names (name or alias) appears in `hay`,
/// the longest match first; "" when none. Between two programs named by the
/// same word (a calculator's name and its desktop twin's: "calculator" is a
/// name of both), the more specific one — the program that is a kind of the
/// other, app.calculator over desktop.calculator — is the program the window
/// is named after.
pub fn program_named_in(g: &Graph, hay: &str) -> String {
    let table = program_names(g);
    let mut best = String::new();
    let mut best_len = 0usize;
    for (n, c) in &table.names {
        if n.is_empty() || !hay.contains(n.as_str()) {
            continue;
        }
        if n.len() > best_len {
            best = c.id.clone();
            best_len = n.len();
        } else if n.len() == best_len && !best.is_empty() && c.id != best && g.is_a(&c.id, &best) {
            best = c.id.clone();
        }
    }
    best
}

/// The lower-cased names and aliases of every program concept, built once per
/// graph state: naming the program of a window is asked for every candidate
/// concept of a request and every window the engine looks at, and lowering
/// and scanning every alias of the graph each time was the largest cost of a
/// resolve seen from the runner.
struct ProgramNameTable {
    concepts: Vec<Arc<Concept>>,
    names: Vec<(String, Arc<Concept>)>,
}

const PROGRAM_NAMES_MAX: usize = 8;

static PROGRAM_NAMES: std::sync::Mutex<Option<(HashMap<usize, Arc<ProgramNameTable>>, Vec<usize>)>> =
    std::sync::Mutex::new(None);

fn program_names(g: &Graph) -> Arc<ProgramNameTable> {
    let key = g as *const Graph as usize;
    let concepts = g.concepts();
    {
        let guard = PROGRAM_NAMES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((by_g, _)) = guard.as_ref()
            && let Some(t) = by_g.get(&key)
            && t.concepts.len() == concepts.len()
            && t.concepts
                .iter()
                .zip(concepts.iter())
                .all(|(a, b)| Arc::ptr_eq(a, b))
        {
            return t.clone();
        }
    }
    let mut names: Vec<(String, Arc<Concept>)> = Vec::new();
    for c in &concepts {
        if c.id == "program" || !g.is_a(&c.id, "program") {
            continue;
        }
        for n in std::iter::once(&c.name).chain(c.aliases.iter()) {
            names.push((n.trim().to_lowercase(), c.clone()));
        }
    }
    let table = Arc::new(ProgramNameTable { concepts, names });
    let mut guard = PROGRAM_NAMES.lock().unwrap_or_else(|e| e.into_inner());
    let (by_g, keys) = guard.get_or_insert_with(|| (HashMap::new(), Vec::new()));
    if keys.len() >= PROGRAM_NAMES_MAX && !by_g.contains_key(&key) {
        let old = keys.remove(0);
        by_g.remove(&old);
    }
    if !by_g.contains_key(&key) {
        keys.push(key);
    }
    by_g.insert(key, table.clone());
    table
}

// ---------------------------------------------------------------------------
// The x11.windows prober
// ---------------------------------------------------------------------------

fn x11_evidence(
    concept_id: &str,
    prober_id: &str,
    conf: f64,
    rect: Rect,
    details: HashMap<String, Value>,
) -> Evidence {
    let mut e = Evidence::new(concept_id, prober_id, conf, rect);
    e.details = details;
    e.at = Utc::now();
    e
}

/// Proposes what the window manager lists: every application window is a
/// running program, and a window titled or classed after a program is that
/// program. Unlike pixels it also knows the minimized windows, which have
/// nothing on screen but their panel entry.
pub struct X11WindowsProber;

impl Prober for X11WindowsProber {
    fn id(&self) -> &str {
        "x11.windows"
    }

    fn kind(&self) -> &str {
        "env"
    }

    fn desc(&self) -> &str {
        "The window manager's window list: every application window is a running program; one titled or classed after a program is that program (minimized windows included)."
    }

    fn needs(&self) -> Vec<String> {
        Vec::new()
    }

    fn probe(
        &self,
        _ctx: &Ctx,
        obs: &Observation,
        _px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let Some(space) = scope.space.as_ref() else {
            return Ok(Vec::new());
        };
        let g = space.graph();
        let mut out: Vec<Evidence> = Vec::new();
        for w in x11_windows_of(obs) {
            if w.width <= 0 || w.height <= 0 {
                continue;
            }
            let rect = w.rect().clamp(obs.w, obs.h);
            if rect.is_empty() {
                continue;
            }
            // A popup the window manager does not manage (override-redirect)
            // is a menu or a dropdown: it is on screen exactly as long as it
            // is listed, whatever its pixels look like and whoever owns it.
            if w.override_redirect && w.width >= 60 && w.height >= 40 && !w.minimized {
                // The window manager's word that this is a popup menu is
                // strong: its type says so outright, else an unmanaged popup
                // of this size is one in practice (the applications menu has
                // no type set).
                let mut conf = 0.9;
                let t = w.type_.to_lowercase();
                if t.contains("menu") || t.contains("dropdown") || t.contains("popup") {
                    conf = 0.95;
                }
                out.push(x11_evidence(
                    "desktop.menu",
                    self.id(),
                    conf,
                    rect,
                    map_of(&[
                        ("static", json!(true)),
                        ("title", json!(w.title)),
                        ("class", json!(w.class)),
                        ("popup", json!(true)),
                        ("type", json!(w.type_)),
                    ]),
                ));
            }
            // A dock window is a panel of the desktop: the window manager
            // knows it exactly. A busy panel (window buttons, clock, tray) no
            // longer reads as one uniform strip of pixels, so without this the
            // panel — and the clock and the applications button on it — is
            // lost once several windows are open.
            if !w.app() && !w.minimized {
                let t = w.type_.to_lowercase();
                if t == "dock" || t == "panel" || t.contains("dock") || t.contains("panel") {
                    let edge = if rect.y0 <= 8 {
                        "top"
                    } else if rect.y1 >= obs.h - 8 {
                        "bottom"
                    } else if rect.x0 <= 8 {
                        "left"
                    } else if rect.x1 >= obs.w - 8 {
                        "right"
                    } else {
                        ""
                    };
                    if !edge.is_empty()
                        && rect.w() >= 200
                        && rect.h() >= 14
                        && rect.h() <= obs.h / 4
                    {
                        out.push(x11_evidence(
                            C_PANEL,
                            self.id(),
                            0.95,
                            rect,
                            map_of(&[
                                ("shape", json!("rectangle")),
                                ("shapeConf", json!(0.95)),
                                ("edge", json!(edge)),
                                ("height", json!(rect.h())),
                                ("width", json!(rect.w())),
                                ("from", json!("window-manager")),
                                ("title", json!(w.title)),
                                ("class", json!(w.class)),
                            ]),
                        ));
                    }
                }
            }
            if !w.app() {
                continue;
            }
            let det = map_of(&[
                ("static", json!(true)),
                ("title", json!(w.title)),
                ("class", json!(w.class)),
                ("instance", json!(w.instance)),
                ("minimized", json!(w.minimized)),
                ("active", json!(w.active)),
                ("id", json!(w.id)),
            ]);
            let mut conf = 0.95;
            if w.minimized {
                conf = 0.9;
            }
            out.push(x11_evidence("program", self.id(), conf, rect, det.clone()));
            // The window manager is the ground truth of what windows exist and
            // where: a window is a window even where the pixels cannot see its
            // frame (covered, black on black, mid-move); a dialog-type or
            // transient window is a dialog. The pixels confirm and describe.
            if !w.minimized && w.width >= 100 && w.height >= 60 && !w.title.is_empty() && !w.class.is_empty()
            {
                out.push(x11_evidence(
                    C_WINDOW,
                    self.id(),
                    0.95,
                    rect,
                    copy_details(&det, &[("from", json!("window-manager"))]),
                ));
                // The header is the top of the window as the window manager
                // bounds it: the window buttons are looked for there (on a
                // black window over a black desktop the pixels cannot find the
                // top).
                let hdr = Rect::new(rect.x0, rect.y0, rect.x1, rect.y1.min(rect.y0 + 34));
                out.push(x11_evidence(
                    "desktop.window-header",
                    self.id(),
                    0.85,
                    hdr,
                    copy_details(&det, &[("from", json!("window-manager"))]),
                ));
                out.push(x11_evidence(
                    "geo.rectangle",
                    self.id(),
                    0.85,
                    rect,
                    copy_details(&det, &[("from", json!("window-manager"))]),
                ));
                let t = w.type_.to_lowercase();
                if t.contains("dialog")
                    || t.contains("utility")
                    || w.title.to_lowercase().contains("log out")
                {
                    let modal = session_dialog_in(std::slice::from_ref(&w)).is_some();
                    out.push(x11_evidence(
                        "desktop.dialog",
                        self.id(),
                        0.9,
                        rect,
                        copy_details(&det, &[("modal", json!(modal))]),
                    ));
                }
            }
            let c = program_named_by(g, &w);
            if !c.is_empty() {
                out.push(x11_evidence(&c, self.id(), conf, rect, det.clone()));
                // A program that is a kind of run dialog (the Application
                // Finder) is a run dialog on screen: the ways written for one
                // apply to it.
                if g.is_a(&c, "desktop.run-dialog") {
                    out.push(x11_evidence(
                        "desktop.run-dialog",
                        self.id(),
                        conf,
                        rect,
                        copy_details(&det, &[("from", json!("window-manager"))]),
                    ));
                }
                // A window of a program that is a kind of a concept is that
                // concept's window too: a Firefox window is a web browser
                // window.
                for e in g.out(&c, REL_IS_A) {
                    if e.to == "program" || e.to == C_WINDOW || e.to == "desktop.window" || e.to == "software" {
                        continue;
                    }
                    if let Some(cc) = g.get(&e.to)
                        && cc.id != "program"
                    {
                        out.push(x11_evidence(
                            &e.to,
                            self.id(),
                            conf * 0.85,
                            rect,
                            copy_details(
                                &det,
                                &[("from", json!("window-manager")), ("kind-of", json!(c))],
                            ),
                        ));
                    }
                }
            }
        }
        Ok(out)
    }
}

/// Builds a details map from `(key, value)` pairs.
fn map_of(pairs: &[(&str, Value)]) -> HashMap<String, Value> {
    pairs.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect()
}

// ---------------------------------------------------------------------------
// Runner: the program's windows by name, terminal, session dialog
// ---------------------------------------------------------------------------

/// The words a program concept is known by: its name and aliases, lowercased
/// and trimmed (Go's `programNames`, on the graph directly).
fn program_names_in(g: &Graph, concept_id: &str) -> Vec<String> {
    let Some(c) = g.get(concept_id) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for n in std::iter::once(&c.name).chain(c.aliases.iter()) {
        let n = n.trim().to_lowercase();
        if !n.is_empty() {
            out.push(n);
        }
    }
    out
}

/// The names of the programs that are kinds of the concept, or that the
/// concept's own commands start: a Firefox window is a web browser window too
/// (Go's `programKindNames`, computed from the graph; the Go memo in
/// `Runner.kindNames` is omitted because Runner methods take `&self`).
fn program_kind_names_in(g: &Graph, concept_id: &str) -> Vec<String> {
    let mut names = program_names_in(g, concept_id);
    for e in g.in_(concept_id, REL_IS_A) {
        names.extend(program_names_in(g, &e.from));
    }
    // A program that is the concept by a statement — Thunar is a file
    // manager, Firefox a web browser — is its window's name too: the window
    // manager names the program, and the program is the thing asked for.
    for e in g.in_(concept_id, REL_IS) {
        names.extend(program_names_in(g, &e.from));
    }
    // A program the concept's own commands start is the concept's window too:
    // "open the text editor" runs mousepad (or gedit on GNOME, kate on KDE)
    // and the window manager names that window after the program ("Untitled -
    // Mousepad"), not after the job. Without this the window the action just
    // opened was not recognised as the concept's, so the engine opened another
    // editor on every try and never confirmed one.
    for e in g.out(concept_id, REL_DONE_BY) {
        let cmd = command_binary(&e.meta_string("cmd"));
        if cmd.is_empty() || cmd.contains(['{', '}']) {
            continue;
        }
        let pid = program_named_in(g, &cmd.to_lowercase());
        if !pid.is_empty() && pid != concept_id {
            names.extend(program_names_in(g, &pid));
        }
    }
    uniq_strings(names)
}

impl Runner {
    /// The words the program is known by: its name and aliases.
    pub fn program_names(&self, concept_id: &str) -> Vec<String> {
        program_names_in(self.s.graph(), concept_id)
    }

    /// The names of the programs that are kinds of the concept, or that the
    /// concept's own commands start: a Firefox window is a web browser window
    /// too.
    pub fn program_kind_names(&self, concept_id: &str) -> Vec<String> {
        program_kind_names_in(self.s.graph(), concept_id)
    }

    /// The windows the window manager attributes to the program: its title,
    /// class or instance name contains one of the program's names ("Terminal
    /// - root@host: ~" / "xfce4-terminal" for the terminal). The pixels are
    /// not always sure what a window is; the window manager is.
    pub fn x11_program_windows(&self, obs: &Observation, concept_id: &str) -> Vec<X11Window> {
        if self.program_kind_names(concept_id).is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for w in x11_windows_of(obs) {
            if !w.app() {
                continue;
            }
            if self.window_names_program(&w, concept_id) {
                out.push(w);
            }
        }
        out
    }

    /// The terminal window a command should be typed in: a visible terminal at
    /// a shell prompt (`None` when there is none — a terminal running a
    /// program, a Python REPL, is not a shell).
    pub fn terminal_for_command(&mut self, ctx: &Ctx) -> Option<X11Window> {
        let obs = match self.recog_ref.clone() {
            Some(o) => o,
            None => self.observe(ctx, true)?,
        };
        self.shell_terminal_in(&obs)
    }

    /// Closes the session's modal dialog with Escape (its Cancel) when one is
    /// on screen; it reports whether one was there.
    pub fn dismiss_session_dialog(&mut self, ctx: &Ctx) -> bool {
        // The window manager's list says whether a session dialog is open: no
        // full look (all probers over the whole screen) is needed for it, and
        // it is checked at most once a second (it is called before every
        // action).
        let now = Utc::now();
        if (now - self.last_session_dialog_check).num_milliseconds() < 1000 {
            return false;
        }
        self.last_session_dialog_check = now;
        let Some(obs) = self.observe(ctx, false) else {
            return false;
        };
        let Some(w) = session_dialog(&obs, self.host_x11) else {
            return false;
        };
        let note = format!(
            "the session's dialog is open at {{{} {} {} {}}} ({}): closed with Escape — it would swallow every action",
            w.rect().x0,
            w.rect().y0,
            w.rect().x1,
            w.rect().y1,
            w.class
        );
        self.event("guard", "desktop.dialog", "x11.windows", &note);
        if let Some(act) = &self.deps.actuator {
            let _ = act.tap_key(ctx, "esc", None);
        }
        sleep_ctx(ctx, Duration::from_millis(600));
        if let Some(again) = self.observe(ctx, false)
            && session_dialog(&again, self.host_x11).is_some()
        {
            self.event("guard", "desktop.dialog", "", "the session's dialog is still open after Escape");
            return true;
        }
        self.event("guard", "desktop.dialog", "", "the session's dialog is gone");
        true
    }

    /// Whether the window manager already listed this window before the action
    /// of the current attempt.
    pub fn window_existed_before(&self, w: &X11Window) -> bool {
        self.x11_before.iter().any(|b| b.id == w.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot_json() -> &'static str {
        r#"{
            "desktop": 0, "desktops": 2, "stacking": [11, 22],
            "windows": [
                {"id": 11, "title": "Terminal - root@host: ~", "class": "Xfce4-terminal", "instance": "xfce4-terminal",
                 "type": "normal", "x": 10, "y": 20, "width": 800, "height": 600, "active": true, "desktop": 0,
                 "state": ["_NET_WM_STATE_ABOVE"], "stackRank": 1},
                {"id": 22, "title": "panel", "class": "xfce4-panel", "instance": "panel", "type": "dock",
                 "x": 0, "y": 1040, "width": 1920, "height": 40, "desktop": -1},
                {"id": 33, "title": "GIMP Crash Debug", "class": "Gimp-debug-tool-3.2", "instance": "gimp-debug-tool",
                 "type": "_NET_WM_WINDOW_TYPE_NORMAL", "x": 100, "y": 100, "width": 300, "height": 200, "desktop": 0,
                 "state": ["_NET_WM_STATE_HIDDEN"]}
            ]
        }"#
    }

    fn host_json() -> &'static str {
        r#"{
            "windows": [
                {"id": 44, "title": "Documents", "class": "Thunar", "name": "thunar", "windowType": "normal",
                 "position": {"x": 50, "y": 60}, "size": {"width": 700, "height": 500},
                 "visible": false, "active": false, "desktop": 4294967295, "state": ["_NET_WM_STATE_MAXIMIZED_VERT", "ABOVE"]},
                {"id": 55, "title": "Open", "class": "Firefox", "name": "Navigator", "windowType": "normal",
                 "position": {"x": 0, "y": 0}, "size": {"width": 1920, "height": 1080}, "visible": true, "active": true, "desktop": 1}
            ]
        }"#
    }

    fn obs_with(windows: &str) -> std::sync::Arc<Observation> {
        let obs = Observation::new_shared(0, None, None);
        obs.set_windows(windows);
        obs
    }

    /// An observation with a 1920x1080 frame (the probers read the frame size).
    fn screen_obs_with(windows: &str) -> std::sync::Arc<Observation> {
        let frame = std::sync::Arc::new(Frame::new(1920, 1080));
        let obs = Observation::new_shared(0, Some(frame), None);
        obs.set_windows(windows);
        obs
    }

    #[test]
    fn parses_the_engine_snapshot_spelling() {
        let ws = x11_windows_of(&obs_with(snapshot_json()));
        assert_eq!(ws.len(), 3);
        let term = &ws[0];
        assert_eq!(term.id, 11);
        assert_eq!(term.title, "Terminal - root@host: ~");
        assert_eq!(term.class, "Xfce4-terminal");
        assert_eq!(term.instance, "xfce4-terminal");
        assert_eq!(term.type_, "normal");
        assert_eq!(term.rect(), Rect::new(10, 20, 810, 620));
        assert!(term.active);
        assert!(term.above, "ABOVE in the state list sets above");
        assert!(!term.minimized);
        assert_eq!(term.desktop, 0);
        assert_eq!(term.stack_rank, 1);

        let panel = &ws[1];
        assert_eq!(panel.desktop, -1);
        assert!(!panel.app(), "a dock/panel window is the shell's, not an app's");

        let crash = &ws[2];
        assert_eq!(crash.type_, "_NET_WM_WINDOW_TYPE_NORMAL", "the snapshot spelling keeps the atom");
        assert_eq!(crash.type_.to_lowercase().rsplit('_').next(), Some("normal"));
        assert!(crash.minimized, "HIDDEN marks the window minimized");
        assert!(crash.app(), "a crash dialog with a class is still an app window");
    }

    #[test]
    fn parses_the_host_window_list_spelling() {
        let ws = x11_windows_of(&obs_with(host_json()));
        assert_eq!(ws.len(), 2);
        let thunar = &ws[0];
        assert_eq!(thunar.instance, "thunar", "instance falls back to name");
        assert_eq!(thunar.x, 50);
        assert_eq!(thunar.y, 60);
        assert_eq!(thunar.width, 700);
        assert_eq!(thunar.height, 500);
        assert!(thunar.minimized, "visible=false marks the window minimized");
        assert_eq!(thunar.desktop, -1, "0xFFFFFFFF is all desktops");
        assert!(thunar.maximized);
        assert!(thunar.above);
        let ff = &ws[1];
        assert_eq!(ff.desktop, 1);
        assert!(!ff.minimized);
        assert_eq!(ff.instance, "Navigator");
    }

    #[test]
    fn missing_or_bad_window_list_is_empty() {
        let obs = Observation::new_shared(0, None, None);
        assert!(x11_windows_of(&obs).is_empty());
        obs.set_windows("{not json");
        assert!(x11_windows_of(&obs).is_empty());
    }

    #[test]
    fn app_filters_shell_windows() {
        let app = X11Window { class: "Xfce4-terminal".into(), instance: "xfce4-terminal".into(), title: "x".into(), width: 800, height: 600, ..Default::default() };
        assert!(app.app());
        let shell = X11Window { class: "xfce4-panel".into(), ..Default::default() };
        assert!(!shell.app());
        let desktop = X11Window { class: "Xfdesktop".into(), title: "Desktop".into(), width: 1920, height: 1080, ..Default::default() };
        assert!(!desktop.app());
        let nameless_full = X11Window { width: 1920, height: 1080, ..Default::default() };
        assert!(!nameless_full.app(), "a class-less full-screen window is the root/desktop");
        let nameless = X11Window { width: 100, height: 100, ..Default::default() };
        assert!(!nameless.app(), "no class, instance or title: a WM frame");
        let popup = X11Window { class: "x".into(), type_: "popup_menu".into(), ..Default::default() };
        assert!(!popup.app(), "popups are not application windows");
        let dialog_atom = X11Window { class: "App".into(), type_: "_NET_WM_WINDOW_TYPE_DIALOG".into(), ..Default::default() };
        assert!(dialog_atom.app());
        let unnamed_menu = X11Window { title: "Menu".into(), type_: "normal".into(), ..Default::default() };
        assert!(unnamed_menu.app(), "a title alone names a window");
    }

    #[test]
    fn session_dialog_matches_classes_and_logout_words() {
        let ws = vec![
            X11Window { id: 1, class: "Xfce4-terminal".into(), width: 400, height: 300, ..Default::default() },
            X11Window { id: 2, class: "xfce4-session".into(), title: "Log Out".into(), width: 400, height: 300, ..Default::default() },
        ];
        assert_eq!(session_dialog_in(&ws).map(|w| w.id), Some(2));
        // Small or minimized windows are ignored.
        let small = vec![X11Window { class: "xfce4-session".into(), width: 100, height: 60, ..Default::default() }];
        assert!(session_dialog_in(&small).is_none());
        let minimized = vec![X11Window { class: "xfce4-session".into(), width: 400, height: 300, minimized: true, ..Default::default() }];
        assert!(session_dialog_in(&minimized).is_none());
        assert!(session_dialog_in(&[]).is_none());
        // No host fallback when the list is synthetic.
        let obs = obs_with(&serde_json::to_string(&serde_json::json!({"windows": []})).unwrap());
        assert!(session_dialog(&obs, false).is_none());
    }

    #[test]
    fn copy_details_merges_without_touching_the_base() {
        let base = map_of(&[("title", json!("win")), ("id", json!(7))]);
        let d = copy_details(&base, &[("from", json!("window-manager")), ("id", json!(8))]);
        assert_eq!(d.get("title"), Some(&json!("win")));
        assert_eq!(d.get("from"), Some(&json!("window-manager")));
        assert_eq!(d.get("id"), Some(&json!(8)));
        assert_eq!(base.get("id"), Some(&json!(7)));
        assert!(base.get("from").is_none());
    }

    fn program_graph() -> Graph {
        let g = Graph::new();
        g.add_concept(Concept { id: "program".into(), name: "program".into(), ..Default::default() });
        g.add_concept(Concept { id: "desktop.terminal".into(), name: "terminal".into(), aliases: vec!["xfce4-terminal".into()], ..Default::default() });
        g.add_edge("desktop.terminal", "program", REL_IS_A, 0.95, HashMap::new());
        g.add_concept(Concept { id: "desktop.web-browser".into(), name: "web browser".into(), ..Default::default() });
        g.add_edge("desktop.web-browser", "program", REL_IS_A, 0.95, HashMap::new());
        g.add_concept(Concept { id: "app.firefox".into(), name: "firefox".into(), ..Default::default() });
        g.add_edge("app.firefox", "desktop.web-browser", REL_IS_A, 0.95, HashMap::new());
        g.add_concept(Concept { id: "desktop.file-manager".into(), name: "file manager".into(), aliases: vec!["thunar".into()], ..Default::default() });
        g.add_edge("desktop.file-manager", "program", REL_IS_A, 0.95, HashMap::new());
        g
    }

    #[test]
    fn program_named_in_picks_the_longest_and_most_specific_match() {
        let g = program_graph();
        assert_eq!(program_named_in(&g, "terminal - root@host: ~"), "desktop.terminal");
        assert_eq!(program_named_in(&g, "xfce4-terminal"), "desktop.terminal");
        assert_eq!(program_named_in(&g, "mozilla firefox"), "app.firefox");
        assert_eq!(program_named_in(&g, "documents - thunar"), "desktop.file-manager");
        assert_eq!(program_named_in(&g, "something else"), "");

        // Two programs named by the same word: the more specific kind wins.
        let g2 = Graph::new();
        g2.add_concept(Concept { id: "program".into(), name: "program".into(), ..Default::default() });
        g2.add_concept(Concept { id: "desktop.calculator".into(), name: "calculator".into(), ..Default::default() });
        g2.add_edge("desktop.calculator", "program", REL_IS_A, 0.95, HashMap::new());
        g2.add_concept(Concept { id: "app.calculator".into(), name: "calculator".into(), ..Default::default() });
        g2.add_edge("app.calculator", "desktop.calculator", REL_IS_A, 0.95, HashMap::new());
        assert_eq!(program_named_in(&g2, "calculator"), "app.calculator");
    }

    #[test]
    fn program_named_by_uses_identity_first_then_title() {
        let g = program_graph();
        let by_class = X11Window { class: "Xfce4-terminal".into(), title: "some page about thunar".into(), ..Default::default() };
        assert_eq!(program_named_by(&g, &by_class), "desktop.terminal", "class/instance wins over the title");
        let by_title = X11Window { class: "Gecko".into(), title: "Mozilla Firefox".into(), ..Default::default() };
        assert_eq!(program_named_by(&g, &by_title), "app.firefox");
        let unknown = X11Window { class: "x".into(), title: "y".into(), ..Default::default() };
        assert_eq!(program_named_by(&g, &unknown), "");
        // A crash-reporter window is never the program it names.
        let crash = X11Window { class: "Gimp-debug-tool-3.2".into(), title: "GIMP Crash Debug".into(), ..Default::default() };
        assert_eq!(program_named_by(&g, &crash), "");
    }

    #[test]
    fn program_window_on_screen_looks_through_kinds() {
        let g = program_graph();
        let obs = obs_with(&serde_json::to_string(&serde_json::json!({"windows": [
            {"id": 5, "title": "Mozilla Firefox", "class": "firefox", "type": "normal", "x": 0, "y": 0, "width": 900, "height": 700}
        ]})).unwrap());
        assert!(program_window_on_screen(&g, &obs, "desktop.web-browser"), "a Firefox window is a browser window");
        assert!(program_window_on_screen(&g, &obs, "app.firefox"));
        assert!(!program_window_on_screen(&g, &obs, "desktop.terminal"));
        assert!(!program_window_on_screen(&g, &obs, ""));
    }

    #[test]
    fn x11_windows_view_lists_the_window_manager_windows() {
        let views = x11_window_views(&obs_with(snapshot_json()));
        assert_eq!(views.len(), 3);
        assert_eq!(views[0].title, "Terminal - root@host: ~");
        assert_eq!(views[0].class, "Xfce4-terminal");
        assert_eq!(views[0].rect, Rect::new(10, 20, 810, 620));
        assert!(views[2].minimized);
        let v = serde_json::to_value(&views[0]).expect("serialize");
        assert_eq!(v["title"], "Terminal - root@host: ~");
        assert_eq!(v["minimized"], false);
        assert_eq!(v["rect"]["x1"], 810);
    }

    #[test]
    fn x11_windows_prober_proposes_from_the_window_manager() {
        let space = Space::new_space(None, "1920x1080", default_config()).expect("space");
        let obs = screen_obs_with(snapshot_json());
        let px = Pixels::new(obs.clone(), "x11.windows");
        let scope = Scope { space: Some(space), ..Default::default() };
        let evs = X11WindowsProber
            .probe(&Ctx::background(), &obs, &px, &scope)
            .expect("probe");
        let find = |cid: &str| evs.iter().find(|e| e.concept_id == cid);
        let panel = find(C_PANEL).expect("panel from the dock window");
        assert_eq!(panel.rect, Rect::new(0, 1040, 1920, 1080));
        assert_eq!(panel.detail_string("edge"), "bottom");
        assert_eq!(panel.detail_string("from"), "window-manager");
        assert_eq!(panel.conf, 0.95);
        let win = find(C_WINDOW).expect("window from the app window");
        assert_eq!(win.rect, Rect::new(10, 20, 810, 620));
        assert!(evs.iter().any(|e| e.concept_id == "program"));
        assert!(evs.iter().any(|e| e.concept_id == "desktop.window-header" && e.rect.h() == 34));
        // The terminal window is named as its program — the app the window's
        // class names — and as the kinds of program it is (Go's kind-of
        // evidence, confidence * 0.85).
        assert!(evs.iter().any(|e| e.concept_id == "app.xfce4-terminal" && e.conf == 0.95));
        assert!(
            evs.iter().any(|e| e.concept_id == "desktop.terminal" && (e.conf - 0.95 * 0.85).abs() < 1e-9),
            "a terminal window is a kind of desktop.terminal: {evs:?}"
        );
        // The minimized crash dialog is a minimized program window, never the
        // program it names (GIMP) and never a visible window.
        let crash_prog: Vec<&Evidence> =
            evs.iter().filter(|e| e.concept_id == "program" && e.rect == Rect::new(100, 100, 400, 300)).collect();
        assert_eq!(crash_prog.len(), 1);
        assert_eq!(crash_prog[0].conf, 0.9);
        assert!(crash_prog[0].detail_bool("minimized"));
        assert!(!evs.iter().any(|e| e.concept_id == C_WINDOW && e.rect == Rect::new(100, 100, 400, 300)));
        // The dock panel is only a panel: not a program, not a window.
        assert!(!evs.iter().any(|e| (e.concept_id == "program" || e.concept_id == C_WINDOW) && e.rect == Rect::new(0, 1040, 1920, 1080)));
    }

    #[test]
    fn x11_windows_prober_needs_no_space() {
        let obs = obs_with(snapshot_json());
        let px = Pixels::new(obs.clone(), "x11.windows");
        let evs = X11WindowsProber.probe(&Ctx::background(), &obs, &px, &Scope::default()).expect("probe");
        assert!(evs.is_empty());
        assert_eq!(X11WindowsProber.id(), "x11.windows");
        assert_eq!(X11WindowsProber.kind(), "env");
        assert!(X11WindowsProber.needs().is_empty());
    }

    /// Port of `TestX11WindowParsingStackingMetadata` (layers_test.go).
    #[test]
    fn x11_window_parsing_stacking_metadata() {
        let wj = r#"{"windows":[{"id":7,"title":"Dlg","class":"app","type":"dialog","x":10,"y":20,"width":300,"height":200,"stackRank":4,"transientFor":3,"desktop":1,"modal":true,"opacity":0.8}],"desktop":1}"#;
        let ws = x11_windows_of(&obs_with(wj));
        assert_eq!(ws.len(), 1, "windows = {ws:?}");
        let w = &ws[0];
        assert_eq!(
            (w.stack_rank, w.transient_for, w.desktop, w.modal, w.opacity),
            (4, 3, 1, true, 0.8)
        );
        assert!(w.opacity_known);
        assert_eq!(w.rect(), Rect::new(10, 20, 310, 220));
    }

    #[test]
    fn program_kind_names_add_kinds_statements_and_commands() {
        let g = program_graph();
        // Kinds of the concept: the browser window named "firefox".
        let browser = program_kind_names_in(&g, "desktop.web-browser");
        assert!(browser.contains(&"web browser".to_string()), "names = {browser:?}");
        assert!(browser.contains(&"firefox".to_string()), "names = {browser:?}");

        // A program the concept's own commands start is the concept's window too.
        g.add_concept(Concept { id: "desktop.text-editor".into(), name: "text editor".into(), ..Default::default() });
        g.add_edge("desktop.text-editor", "program", REL_IS_A, 0.95, HashMap::new());
        g.add_concept(Concept { id: "app.mousepad".into(), name: "mousepad".into(), ..Default::default() });
        g.add_edge("app.mousepad", "program", REL_IS_A, 0.95, HashMap::new());
        g.add_edge("desktop.text-editor", "act.run", REL_DONE_BY, 0.8, edge_meta(&[("cmd", "mousepad %F".into())]));
        let editor = program_kind_names_in(&g, "desktop.text-editor");
        assert!(editor.contains(&"text editor".to_string()));
        assert!(editor.contains(&"mousepad".to_string()), "names = {editor:?}");

        // A statement "X is the concept" names X's program too (RelIs).
        g.add_concept(Concept { id: "desktop.calculator".into(), name: "calculator".into(), ..Default::default() });
        g.add_edge("desktop.calculator", "program", REL_IS_A, 0.95, HashMap::new());
        g.add_concept(Concept { id: "app.calculator".into(), name: "calculator".into(), ..Default::default() });
        g.add_edge("app.calculator", "desktop.calculator", REL_IS, 0.9, HashMap::new());
        let calc = program_kind_names_in(&g, "desktop.calculator");
        assert!(calc.contains(&"calculator".to_string()));
        // No duplicates after merging the same name from several sources.
        let mut sorted = calc.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), calc.len(), "names = {calc:?}");
    }

    #[test]
    fn override_redirect_popups_are_menus() {
        let space = Space::new_space(None, "1920x1080", default_config()).expect("space");
        let obs = screen_obs_with(&serde_json::to_string(&serde_json::json!({"windows": [
            {"id": 9, "title": "Applications", "class": "xfce4-panel", "type": "popup_menu", "x": 10, "y": 10,
             "width": 300, "height": 400, "overrideRedirect": true}
        ]})).unwrap());
        let px = Pixels::new(obs.clone(), "x11.windows");
        let scope = Scope { space: Some(space), ..Default::default() };
        let evs = X11WindowsProber.probe(&Ctx::background(), &obs, &px, &scope).expect("probe");
        let menu = evs.iter().find(|e| e.concept_id == "desktop.menu").expect("menu");
        assert_eq!(menu.conf, 0.95);
        assert!(menu.detail_bool("popup"));
        assert!(menu.detail_bool("static"));
    }
}
